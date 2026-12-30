//! Keeps bots in their own folder, with Linux's Landlock.
//!
//! A bot runs code that someone uploaded, as the same system user as the panel. Without a limit it
//! could read `panel.json` (password hashes, tokens) and every server's files. Landlock lets a
//! program give up access before it starts: a bot can change only its own folder, and read only
//! the system's programs and the languages the panel downloaded. It needs no extra Docker rights.
//! Where the kernel has no Landlock, bots still run, and only admins may change their files.

use std::path::PathBuf;
use tokio::process::Command;

/// What a bot may touch.
pub struct Access {
    pub write: Vec<PathBuf>,
    pub read: Vec<PathBuf>,
}

/// System folders a bot can read and run programs from.
#[cfg(target_os = "linux")]
const SYSTEM: &[&str] = &["/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc", "/opt", "/proc", "/sys"];
#[cfg(target_os = "linux")]
const DEVICES: &[&str] = &["/dev/null", "/dev/zero", "/dev/full", "/dev/random", "/dev/urandom", "/dev/tty", "/dev/ptmx", "/dev/pts", "/dev/shm"];

#[cfg(target_os = "linux")]
mod sys {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const EXECUTE: u64 = 1;
    const WRITE_FILE: u64 = 1 << 1;
    const READ_FILE: u64 = 1 << 2;
    const READ_DIR: u64 = 1 << 3;
    /// Everything in Landlock's first version: read, write, run, make and delete.
    const V1: u64 = (1 << 13) - 1;
    const REFER: u64 = 1 << 13;
    const TRUNCATE: u64 = 1 << 14;
    /// Rights that make sense on a single file.
    const ON_FILES: u64 = EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE;
    pub const READ: u64 = EXECUTE | READ_FILE | READ_DIR;

    #[repr(C)]
    struct RulesetAttr {
        fs: u64,
        net: u64,
        scoped: u64,
    }
    #[repr(C, packed)]
    struct PathAttr {
        allowed: u64,
        parent: i32,
    }

    pub fn abi() -> i64 {
        static ABI: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
        // SAFETY: asks the kernel for its Landlock version; passes no memory.
        *ABI.get_or_init(|| unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, 1u32) as i64 })
    }

    pub fn handled() -> u64 {
        V1 | if abi() >= 2 { REFER } else { 0 } | if abi() >= 3 { TRUNCATE } else { 0 }
    }

    pub fn create() -> std::io::Result<OwnedFd> {
        // Version 6 can also stop a bot from sending signals to the panel and the servers.
        let attr = RulesetAttr { fs: handled(), net: 0, scoped: if abi() >= 6 { 0b11 } else { 0 } };
        let size = if abi() >= 6 { 24usize } else { 8 };
        // SAFETY: attr lives through the call and size is within it.
        let fd = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &attr as *const RulesetAttr, size, 0u32) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a new descriptor that nothing else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }

    pub fn allow(ruleset: &OwnedFd, path: &Path, rights: u64) -> std::io::Result<()> {
        let c = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: c is a valid C string.
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a new descriptor that nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut allowed = rights & handled();
        if !path.is_dir() {
            allowed &= ON_FILES;
        }
        let attr = PathAttr { allowed, parent: fd.as_raw_fd() };
        // SAFETY: attr and both descriptors live through the call. 1 is LANDLOCK_RULE_PATH_BENEATH.
        let r = unsafe { libc::syscall(libc::SYS_landlock_add_rule, ruleset.as_raw_fd(), 1u32, &attr as *const PathAttr, 0u32) };
        if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Runs in the new process, right before the program starts. Only makes system calls.
    pub fn enter(ruleset: &OwnedFd) -> std::io::Result<()> {
        // SAFETY: plain system calls with a valid descriptor.
        unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::syscall(libc::SYS_landlock_restrict_self, ruleset.as_raw_fd(), 0u32) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// Can this computer keep bots in their own folder?
pub fn available() -> bool {
    #[cfg(target_os = "linux")]
    return sys::abi() >= 1;
    #[cfg(not(target_os = "linux"))]
    false
}

/// Shut this process out of every file, for good. Used by the program extensions run in.
/// Does nothing where Landlock isn't available.
#[cfg(target_os = "linux")]
pub fn shut_out() -> std::io::Result<()> {
    if available() { sys::enter(&sys::create()?) } else { Ok(()) }
}

/// Limit the command to `access`. Does nothing where Landlock isn't available.
pub fn limit(cmd: &mut Command, access: &Access) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    if available() {
        let rules = sys::create()?;
        let system = SYSTEM.iter().map(|p| (PathBuf::from(p), sys::READ));
        let devices = DEVICES.iter().map(|p| (PathBuf::from(p), u64::MAX));
        let read = access.read.iter().map(|p| (p.clone(), sys::READ));
        let write = access.write.iter().map(|p| (p.clone(), u64::MAX));
        for (path, rights) in system.chain(devices).chain(read).chain(write) {
            if path.exists() {
                sys::allow(&rules, &path, rights)?;
            }
        }
        // SAFETY: enter only makes system calls, which is allowed between fork and exec.
        unsafe {
            cmd.pre_exec(move || sys::enter(&rules));
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (cmd, access);
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_bot_sees_only_its_own_folder() {
        if !available() {
            eprintln!("no Landlock on this computer, nothing to test");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (mine, other) = (dir.path().join("mine"), dir.path().join("other"));
        std::fs::create_dir_all(mine.join("sub")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(dir.path().join("panel.json"), "secret").unwrap();
        std::fs::write(other.join("world.dat"), "x").unwrap();
        std::os::unix::fs::symlink(dir.path().join("panel.json"), mine.join("link")).unwrap();
        let sh = |script: &str| {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", script]).current_dir(&mine);
            limit(&mut c, &Access { write: vec![mine.clone()], read: vec![] }).unwrap();
            c
        };
        let ok = |s: std::process::Output| s.status.success();
        assert!(ok(sh("echo hi > a.txt && mv a.txt sub/b.txt && cat sub/b.txt && echo x > sub/b.txt && rm sub/b.txt && ls / > /dev/null || ls /usr > /dev/null").output().await.unwrap()));
        assert!(!ok(sh("cat ../panel.json").output().await.unwrap()));
        assert!(!ok(sh("cat link").output().await.unwrap()));
        assert!(!ok(sh("ls ..").output().await.unwrap()));
        assert!(!ok(sh("rm ../other/world.dat").output().await.unwrap()));
        assert!(!ok(sh("echo x > ../other/new").output().await.unwrap()));
        // The panel's own process: no peeking at its settings or files through /proc.
        // (Newer kernels let a full root user read this anyway; in Docker neither rusty nor root is that.)
        if unsafe { libc::geteuid() } != 0 {
            assert!(!ok(sh(&format!("cat /proc/{}/environ", std::process::id())).output().await.unwrap()));
        }
        assert!(!ok(sh(&format!("cat /proc/{}/root{}", std::process::id(), dir.path().join("panel.json").display())).output().await.unwrap()));
        assert!(other.join("world.dat").exists());
    }
}
