use std::process::Command;

fn battery_bin() -> &'static str {
    env!("CARGO_BIN_EXE_battery")
}

fn sandbox(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bc-clitest-{}-{}",
        tag,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new(battery_bin())
        .args(args)
        .env("BATTERY_LOG_DIR", dir)
        .env("BATTERY_LOG", "info")
        .env_remove("RUST_LOG")
        .output()
        .expect("run the battery CLI");
    assert!(
        out.status.success(),
        "battery {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn scan_status_and_set_work_against_the_simulated_devices() {
    let dir = sandbox("walk");
    let scan = run(&dir, &["--demo", "scan"]);
    assert!(scan.contains("demo:pack"), "scan must list the simulated pack:\n{scan}");
    assert!(scan.contains("demo:station"), "scan must list the simulated station:\n{scan}");

    let status = run(&dir, &["--demo", "status", "demo:pack"]);
    assert!(status.contains("Demo 16S LiFePO4"), "status must show the pack:\n{status}");
    assert!(status.contains("Charge limit"), "status must show the settings:\n{status}");

    let set = run(&dir, &["--demo", "set", "demo:pack", "charging", "off"]);
    assert!(set.contains("ok: demo:pack charging off"), "set must confirm:\n{set}");

    let log = run(&dir, &["--demo", "log", "tail", "--lines", "10"]);
    assert!(
        log.contains("control: device=DEMO-0001 cmd=toggle charging off allowed_by=TOGGLE_CHARGE reply=acknowledged"),
        "the write and its confirmation must be in the log:\n{log}"
    );

    let path = run(&dir, &["--demo", "log", "path"]);
    assert!(path.trim().ends_with("battery-control.log"), "log path:\n{path}");

    let level = run(&dir, &["--demo", "log", "level"]);
    assert_eq!(level.trim(), "info", "log level:\n{level}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_write_the_device_does_not_confirm_exits_non_zero_and_says_so() {
    let dir = sandbox("unconfirmed");
    let out = Command::new(battery_bin())
        .args(["--demo", "set", "demo:pack", "stuck", "on"])
        .env("BATTERY_LOG_DIR", &dir)
        .env("BATTERY_LOG", "info")
        .env_remove("RUST_LOG")
        .output()
        .expect("run the battery CLI");
    assert!(!out.status.success(), "an unconfirmed write must exit non-zero");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stdout.contains("ok:"), "must not print success:\n{stdout}");
    assert!(stderr.contains("error: not confirmed"), "stderr:\n{stderr}");
    let text = std::fs::read_to_string(dir.join("battery-control.log")).unwrap();
    assert!(text.contains("reply=not confirmed"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refused_write_is_logged_as_a_failure() {
    let dir = sandbox("refused");
    let out = Command::new(battery_bin())
        .args(["--demo", "set", "demo:pack", "nope", "on"])
        .env("BATTERY_LOG_DIR", &dir)
        .env("BATTERY_LOG", "info")
        .env_remove("RUST_LOG")
        .output()
        .expect("run the battery CLI");
    assert!(!out.status.success(), "a refused write must exit non-zero");
    let text = std::fs::read_to_string(dir.join("battery-control.log")).unwrap();
    assert!(
        text.contains("control: device=DEMO-0001 cmd=toggle nope on allowed_by=port controllability is per-port reply=failed"),
        "the refusal must be in the log:\n{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}