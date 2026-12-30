//! The program one extension runs in: `rusty-panel --extension-host`.
//!
//! Each extension gets a process of its own, so a crash or an endless loop never touches the panel
//! or the servers. The process runs the extension's JavaScript with QuickJS, which has no files,
//! no network and no programs of its own. Before the first line of the extension runs, the process
//! also gives up its rights in Linux (see `lock_down`), in case the JavaScript engine has a hole.
//! All it has left is a pipe to the panel: one JSON message per line, both ways.

use rquickjs::{function::Func, CatchResultExt, Context, Ctx, Function, Module, Object, Persistent, Runtime, Value};
use serde_json::{json, Value as Json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const ARG: &str = "--extension-host";
/// How long one piece of an extension's code may run, not counting time spent waiting for the panel.
const BUDGET: Duration = Duration::from_secs(5);
const MEMORY: usize = 64 * 1024 * 1024;
const MAX_QUEUE: usize = 1000;
const PRELUDE: &str = include_str!("prelude.js");

/// The pipe to the panel.
struct Io {
    buf: RefCell<Vec<u8>>,
    /// Messages that came while the extension was waiting for an answer.
    queue: RefCell<VecDeque<Json>>,
    deadline: Cell<Instant>,
    /// Set when the current code ran out of time.
    late: Cell<bool>,
    next: Cell<u64>,
    /// The page request being handled, so the panel can apply that user's rights.
    page: Cell<Option<u64>>,
}

impl Io {
    fn send(&self, line: &str) {
        let mut out = std::io::stdout().lock();
        if out.write_all(line.as_bytes()).and_then(|_| out.write_all(b"\n")).and_then(|_| out.flush()).is_err() {
            std::process::exit(0); // the panel is gone
        }
    }

    fn log(&self, level: &str, text: &str) {
        self.send(&json!({ "t": "log", "level": level, "text": text }).to_string());
    }

    /// The next message, or None when `wait` is over first.
    fn read(&self, wait: Option<Duration>) -> Option<Json> {
        let end = wait.map(|w| Instant::now() + w);
        loop {
            if let Some(line) = self.line() {
                let Ok(v) = serde_json::from_slice::<Json>(&line) else { continue };
                if v["t"] == "ping" {
                    self.send(r#"{"t":"pong"}"#);
                    continue;
                }
                return Some(v);
            }
            if !self.fill(end.map(|e| e.saturating_duration_since(Instant::now()))) {
                return None;
            }
        }
    }

    fn line(&self) -> Option<Vec<u8>> {
        let mut b = self.buf.borrow_mut();
        let end = b.iter().position(|c| *c == b'\n')?;
        let rest = b.split_off(end + 1);
        let mut line = std::mem::replace(&mut *b, rest);
        line.pop();
        Some(line)
    }

    /// Wait for more bytes. False when the time is over.
    #[cfg(unix)]
    fn fill(&self, wait: Option<Duration>) -> bool {
        let ms = wait.map(|w| w.as_millis().min(60_000) as i32 + 1).unwrap_or(60_000);
        let mut p = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        // SAFETY: p is one valid pollfd.
        let n = unsafe { libc::poll(&mut p, 1, ms) };
        if n <= 0 {
            return wait.is_none();
        }
        let mut chunk = [0u8; 64 * 1024];
        // SAFETY: chunk is a valid buffer of this length.
        let n = unsafe { libc::read(0, chunk.as_mut_ptr().cast(), chunk.len()) };
        if n <= 0 {
            std::process::exit(0); // the panel closed the pipe
        }
        self.buf.borrow_mut().extend_from_slice(&chunk[..n as usize]);
        true
    }
    #[cfg(not(unix))]
    fn fill(&self, _wait: Option<Duration>) -> bool {
        std::process::exit(1)
    }

    /// Ask the panel to do something, and wait for its answer.
    fn call(&self, name: String, args: String) -> String {
        let n = self.next.get() + 1;
        self.next.set(n);
        let args: Json = serde_json::from_str(&args).unwrap_or(Json::Null);
        self.send(&json!({ "t": "call", "n": n, "fn": name, "args": args, "page": self.page.get() }).to_string());
        let asked = Instant::now();
        loop {
            let Some(mut v) = self.read(None) else { continue };
            if v["t"] == "ret" && v["n"] == n {
                self.deadline.set(self.deadline.get() + asked.elapsed());
                return v["r"].take().to_string();
            }
            let mut q = self.queue.borrow_mut();
            if q.len() < MAX_QUEUE {
                q.push_back(v);
            }
        }
    }
}

/// The functions prelude.js gives back.
struct Hooks {
    event: Persistent<Function<'static>>,
    page: Persistent<Function<'static>>,
    wait: Persistent<Function<'static>>,
    tick: Persistent<Function<'static>>,
}

/// An extension's own files, for `import`.
struct Files(HashMap<String, String>);

impl rquickjs::loader::Resolver for Files {
    fn resolve<'js>(&mut self, _: &Ctx<'js>, base: &str, name: &str, _: Option<rquickjs::loader::ImportAttributes<'js>>) -> rquickjs::Result<String> {
        let mut parts: Vec<&str> = if name.starts_with('.') { base.split('/').collect() } else { vec![""] };
        parts.pop();
        for p in name.split('/') {
            match p {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                p => parts.push(p),
            }
        }
        let full = parts.join("/");
        if self.0.contains_key(&full) { Ok(full) } else { Err(rquickjs::Error::new_resolving(base, name)) }
    }
}

impl rquickjs::loader::Loader for Files {
    fn load<'js>(&mut self, ctx: &Ctx<'js>, name: &str, _: Option<rquickjs::loader::ImportAttributes<'js>>) -> rquickjs::Result<Module<'js>> {
        let text = self.0.get(name).ok_or_else(|| rquickjs::Error::new_loading(name))?;
        Module::declare(ctx.clone(), name, text.as_bytes())
    }
}

/// Run some of the extension's code within its time, then the promises it left.
fn within_time<'js>(ctx: &Ctx<'js>, io: &Io, what: &str, f: impl FnOnce() -> rquickjs::Result<()>) -> Result<(), String> {
    io.deadline.set(Instant::now() + BUDGET);
    io.late.set(false);
    let mut r = f().catch(ctx).map_err(|e| e.to_string());
    while let Err(e) = ctx.drain_jobs() {
        if !io.late.get() {
            // Mostly out of memory: too little left even to pass the error on.
            r = Err(format!("{what} stopped: {e}. It may have used all its memory ({} MB).", MEMORY / 1024 / 1024));
            continue;
        }
        // SAFETY: asks this live runtime whether anything is left to run.
        if unsafe { rquickjs::qjs::JS_IsJobPending(rquickjs::qjs::JS_GetRuntime(ctx.as_raw().as_ptr())) } {
            // What's left can't be taken out of the queue, so the whole extension has to go.
            io.send(&json!({ "t": "stuck", "text": format!("{what} kept running for more than {} seconds.", BUDGET.as_secs()) }).to_string());
            std::process::exit(4);
        }
    }
    if io.late.get() { Err(format!("{what} ran for more than {} seconds, so it was stopped.", BUDGET.as_secs())) } else { r }
}

pub fn run() -> ! {
    let io = Rc::new(Io {
        buf: Default::default(),
        queue: Default::default(),
        deadline: Cell::new(Instant::now() + BUDGET),
        late: Cell::new(false),
        next: Cell::new(0),
        page: Cell::new(None),
    });
    let init = loop {
        match io.read(None) {
            Some(v) if v["t"] == "init" => break v,
            _ => continue,
        }
    };
    let fatal = |text: String| -> ! {
        io.send(&json!({ "t": "fatal", "text": text }).to_string());
        std::process::exit(3)
    };
    if let Err(e) = lock_down() {
        io.log("warn", &format!("[Rusty Panel] This computer can't lock the extension in completely ({e}). It still can't reach anything but what you allowed, as long as the JavaScript engine has no hole."));
    }

    let rt = Runtime::new().unwrap_or_else(|e| fatal(e.to_string()));
    rt.set_memory_limit(MEMORY);
    rt.set_max_stack_size(1024 * 1024);
    let i = io.clone();
    rt.set_interrupt_handler(Some(Box::new(move || {
        let late = Instant::now() > i.deadline.get();
        if late {
            i.late.set(true);
        }
        late
    })));
    // Promises that failed with nobody listening. One that is caught a moment later is taken out again.
    let lost: Rc<RefCell<Vec<(usize, String)>>> = Default::default();
    let l = lost.clone();
    rt.set_host_promise_rejection_tracker(Some(Box::new(move |_, promise, reason, handled| {
        // SAFETY: only used as a number, to tell promises apart.
        let id = unsafe { rquickjs::qjs::JS_VALUE_GET_PTR(promise.as_raw()) } as usize;
        let mut l = l.borrow_mut();
        l.retain(|(i, _)| *i != id);
        if !handled && l.len() < 20 {
            l.push((id, error_text(&reason)));
        }
    })));
    let files: HashMap<String, String> = serde_json::from_value(init["files"].clone()).unwrap_or_default();
    let main = files.get("main.js").cloned().unwrap_or_default();
    rt.set_loader(Files(files.clone()), Files(files));
    let ctx = Context::full(&rt).unwrap_or_else(|e| fatal(e.to_string()));

    let hooks: Hooks = ctx
        .with(|ctx| -> Result<Hooks, String> {
            let host = Object::new(ctx.clone()).map_err(|e| e.to_string())?;
            let info = init["info"].to_string();
            let (a, b) = (io.clone(), io.clone());
            let setup = || -> rquickjs::Result<Hooks> {
                host.set("info", Func::from(move || info.clone()))?;
                host.set("send", Func::from(move |s: String| a.send(&s)))?;
                host.set("call", Func::from(move |name: String, args: String| b.call(name, args)))?;
                let start: Function = ctx.eval(PRELUDE)?;
                let o: Object = start.call((host.clone(),))?;
                let f = |name: &str| -> rquickjs::Result<Persistent<Function<'static>>> { Ok(Persistent::save(&ctx, o.get::<_, Function>(name)?)) };
                Ok(Hooks { event: f("event")?, page: f("page")?, wait: f("wait")?, tick: f("tick")? })
            };
            setup().catch(&ctx).map_err(|e| e.to_string())
        })
        .unwrap_or_else(|e| fatal(e));

    let started = ctx.with(|ctx| -> Result<(), String> {
        let failed = Rc::new(RefCell::new(None));
        let f = failed.clone();
        within_time(&ctx, &io, "main.js", || {
            let p = Module::evaluate(ctx.clone(), "main.js", main)?;
            let onfail = Function::new(ctx.clone(), move |e: Value| {
                *f.borrow_mut() = Some(error_text(&e));
            })?;
            p.then()?.call::<_, ()>((rquickjs::function::This(p.clone()), rquickjs::Undefined, onfail))
        })?;
        let e = failed.borrow_mut().take();
        e.map_or(Ok(()), Err)
    });
    if let Err(e) = started {
        fatal(e);
    }
    io.send(r#"{"t":"ready"}"#);

    loop {
        for (_, e) in lost.borrow_mut().drain(..) {
            io.log("error", &format!("A promise failed and nothing caught it: {e}"));
        }
        let wait = ctx.with(|ctx| hooks.wait.clone().restore(&ctx).and_then(|f| f.call::<_, f64>(())).unwrap_or(-1.0));
        if wait == 0.0 {
            let r = ctx.with(|ctx| within_time(&ctx, &io, "A timer", || hooks.tick.clone().restore(&ctx)?.call::<_, ()>(())));
            report(&io, r);
        }
        let queued = io.queue.borrow_mut().pop_front();
        let Some(msg) = queued.or_else(|| io.read((wait >= 0.0).then(|| Duration::from_millis(wait as u64)))) else { continue };
        match msg["t"].as_str() {
            Some("event") => {
                let what = format!("The \"{}\" event", msg["name"].as_str().unwrap_or(""));
                let r = ctx.with(|ctx| within_time(&ctx, &io, &what, || hooks.event.clone().restore(&ctx)?.call::<_, ()>((msg.to_string(),))));
                report(&io, r);
            }
            Some("page") => {
                io.page.set(msg["n"].as_u64());
                let what = format!("\"{}\" for the page", msg["name"].as_str().unwrap_or(""));
                let r = ctx.with(|ctx| within_time(&ctx, &io, &what, || hooks.page.clone().restore(&ctx)?.call::<_, ()>((msg.to_string(),))));
                io.page.set(None);
                if let Err(e) = &r {
                    io.send(&json!({ "t": "res", "n": msg["n"], "err": e }).to_string());
                }
                report(&io, r);
            }
            _ => {}
        }
    }
}

fn report(io: &Io, r: Result<(), String>) {
    if let Err(e) = r {
        if io.late.get() {
            io.send(&json!({ "t": "slow", "text": e }).to_string());
        } else {
            io.log("error", &e);
        }
    }
}

fn error_text(v: &Value) -> String {
    if let Some(e) = v.as_exception() {
        let stack = e.stack().unwrap_or_default();
        return format!("{}{}{}", e.message().unwrap_or_default(), if stack.is_empty() { "" } else { "\n" }, stack.trim_end());
    }
    v.ctx().json_stringify(v.clone()).ok().flatten().and_then(|s| s.to_string().ok()).unwrap_or_else(|| "unknown error".into())
}

/// Give up every right this process doesn't need. From here on it can only use the pipe it has.
#[cfg(target_os = "linux")]
fn lock_down() -> std::io::Result<()> {
    extern "C" {
        fn tzset();
    }
    let check = |r: libc::c_int| if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
    // SAFETY: plain system calls on this process; every pointer is to a live local value.
    unsafe {
        tzset(); // reads the time zone file while it still can
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
        check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
    }
    // On kernels with Landlock, no file can be reached. This opens one descriptor for a moment.
    crate::sandbox::shut_out()?;
    // SAFETY: as above.
    unsafe {
        let limit = |what, to: u64| {
            let l = libc::rlimit { rlim_cur: to, rlim_max: to };
            check(libc::setrlimit(what, &l))
        };
        // Its three pipes are open already, so 3 means it can't open anything else.
        limit(libc::RLIMIT_NOFILE, 3)?;
        limit(libc::RLIMIT_FSIZE, 0)?;
        limit(libc::RLIMIT_CORE, 0)?;
        limit(libc::RLIMIT_AS, 512 * 1024 * 1024)?;
    }
    seccomp::install()
}
#[cfg(not(target_os = "linux"))]
fn lock_down() -> std::io::Result<()> {
    Err(std::io::Error::other("only Linux can"))
}

/// A list of the few things the process may still ask Linux for: its pipe, memory, the clock and
/// ending. Everything else, like opening files, using the network, starting programs and sending
/// signals, is refused.
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod seccomp {
    use libc::{sock_filter, sock_fprog};

    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xC000_00B7;

    const LOAD: u16 = 0x20; // load a word of the call's description
    const EQUAL: u16 = 0x15;
    const ANY_BIT: u16 = 0x45;
    const RETURN: u16 = 0x06;
    const ALLOW: u32 = 0x7fff_0000;
    const KILL: u32 = 0x8000_0000;
    const REFUSE: u32 = 0x0005_0000 | libc::EPERM as u32;

    const ALLOWED: &[i64] = &[
        libc::SYS_read, libc::SYS_write, libc::SYS_ppoll, #[cfg(target_arch = "x86_64")] libc::SYS_poll, libc::SYS_futex, libc::SYS_munmap,
        libc::SYS_mremap, libc::SYS_brk, libc::SYS_madvise, libc::SYS_clock_gettime, libc::SYS_gettimeofday, libc::SYS_getrandom, libc::SYS_sched_yield,
        libc::SYS_exit, libc::SYS_exit_group, libc::SYS_rt_sigreturn, libc::SYS_rt_sigprocmask, libc::SYS_sigaltstack, libc::SYS_restart_syscall,
    ];

    fn op(code: u16, k: u32, jt: u8, jf: u8) -> sock_filter {
        sock_filter { code, jt, jf, k }
    }

    pub fn install() -> std::io::Result<()> {
        let mut f = vec![op(LOAD, 4, 0, 0), op(EQUAL, ARCH, 1, 0), op(RETURN, KILL, 0, 0), op(LOAD, 0, 0, 0)];
        for nr in ALLOWED {
            f.push(op(EQUAL, *nr as u32, 0, 1));
            f.push(op(RETURN, ALLOW, 0, 0));
        }
        // New memory is fine, as long as it can't hold a program (PROT_EXEC in the third argument).
        for nr in [libc::SYS_mmap, libc::SYS_mprotect] {
            f.push(op(EQUAL, nr as u32, 0, 4));
            f.push(op(LOAD, 32, 0, 0));
            f.push(op(ANY_BIT, libc::PROT_EXEC as u32, 0, 1));
            f.push(op(RETURN, KILL, 0, 0));
            f.push(op(RETURN, ALLOW, 0, 0));
        }
        f.push(op(RETURN, REFUSE, 0, 0));
        let prog = sock_fprog { len: f.len() as u16, filter: f.as_mut_ptr() };
        // SAFETY: prog points at f, which lives through the call.
        let r = unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &prog as *const sock_fprog, 0, 0) };
        if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    }
}
#[cfg(all(target_os = "linux", not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
mod seccomp {
    pub fn install() -> std::io::Result<()> {
        Err(std::io::Error::other("not made for this processor"))
    }
}

/// Tries what a break-out would try, after `lock_down`. Used by the tests only.
pub const PROBE_ARG: &str = "--extension-probe";
#[cfg(unix)]
pub fn probe() -> ! {
    let locked = lock_down().map_or_else(|e| e.to_string(), |_| "yes".into());
    let file = std::fs::read("/etc/passwd").is_ok() || std::fs::write("/tmp/rusty-probe", "x").is_ok();
    let net = std::net::TcpListener::bind("127.0.0.1:0").is_ok() || std::net::UdpSocket::bind("127.0.0.1:0").is_ok();
    // SAFETY: plain system calls; signal 0 only asks whether a signal could be sent.
    let (fork, signal) = unsafe { (libc::fork(), libc::kill(libc::getppid(), 0) == 0) };
    println!("locked={locked} file={file} net={net} fork={} signal={signal}", fork >= 0);
    std::process::exit(0)
}
#[cfg(not(unix))]
pub fn probe() -> ! {
    std::process::exit(0)
}
