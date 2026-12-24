//! Readiness must mean persisted state loaded successfully, not just socket bind.
use std::process::Command;

#[test]
fn failed_backend_initialization_does_not_announce_readiness() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("goddard-readiness-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    // This file loads inside WakuBackend::new, after the listener is bound.
    std::fs::create_dir(root.join("auto-prompts.json")).unwrap();
    let daemon = option_env!("CARGO_BIN_EXE_goddard-daemon")
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("GODDARD_READINESS_DAEMON"))
        .expect("set GODDARD_READINESS_DAEMON when compiling this check outside Cargo");
    let mut command = Command::new(daemon);
    command
        .env_clear()
        .env("HOME", &root)
        .env("GODDARD_DATA_DIR", &root)
        .env("GODDARD_DEV_DATA_DIR", &root)
        .env("GODDARD_DAEMON_TOKEN", "readiness-test-token");
    // Winsock needs SystemRoot to load its providers even when application
    // configuration is isolated from the parent environment.
    #[cfg(windows)]
    command.env(
        "SystemRoot",
        std::env::var_os("SystemRoot").expect("Windows test host must define SystemRoot"),
    );
    let mut child = command
        .args(["--bind", "127.0.0.1:0"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut timed_out = false;
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() >= deadline {
            timed_out = true;
            child.kill().unwrap();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !timed_out,
        "daemon did not reject unreadable state: {stderr}"
    );
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("could not load Goddard auto prompt history"),
        "{stderr}"
    );
    assert!(
        output.stdout.is_empty(),
        "failed startup announced readiness"
    );
}
