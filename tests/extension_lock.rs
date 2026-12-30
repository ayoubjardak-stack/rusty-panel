//! The process an extension runs in gives up its rights before the extension starts. This tries
//! what a break-out would try, from inside it.

#[test]
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
fn the_extension_process_is_locked_in() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_rusty-panel")).arg("--extension-probe").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "locked=yes file=false net=false fork=false signal=false");
}
