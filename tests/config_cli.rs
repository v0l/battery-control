use std::path::{Path, PathBuf};
use std::process::Command;

fn sandbox(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bc-config-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn real_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BATTERY_CONTROL_STATE_DIR") {
        return PathBuf::from(dir);
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir)
        .join("battery_control")
}

fn hashes(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|read| {
            read.filter_map(|e| e.ok())
                .map(|e| {
                    let path = e.path();
                    let body = std::fs::read(&path).unwrap_or_default();
                    let mut hash = u64::MAX;
                    for byte in &body {
                        hash = hash.rotate_left(5) ^ *byte as u64;
                    }
                    format!(
                        "{} {} {:016x}",
                        path.file_name().unwrap_or_default().to_string_lossy(),
                        body.len(),
                        hash
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_battery"))
        .args(args)
        .env("BATTERY_CONTROL_STATE_DIR", dir)
        .env("HOME", dir.join("home"))
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("run the battery CLI")
}

fn text(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn the_cli_reads_and_writes_the_same_store_as_the_app() {
    let dir = sandbox("cli");
    std::fs::create_dir_all(dir.join("home")).unwrap();
    let real_before = hashes(&real_dir());

    let set = run(&dir, &["config", "set", "log_level", "debug"]);
    assert!(set.status.success(), "{}", text(&set));
    assert_eq!(text(&set), "log_level=debug");

    let got = run(&dir, &["config", "get", "log_level"]);
    assert_eq!(text(&got), "log_level=debug");

    let all = run(&dir, &["config", "get"]);
    let all = text(&all);
    for key in ["log_level", "log_retain", "log_keep", "log_dir", "probe_serial", "demo", "last"] {
        assert!(all.contains(key), "{all} lists {key}");
    }

    let unknown = run(&dir, &["config", "set", "colour", "red"]);
    assert!(!unknown.status.success(), "an unknown key must fail");
    let message = String::from_utf8_lossy(&unknown.stderr).to_string();
    assert!(message.contains("colour"), "{message} names the key");
    assert!(message.contains("log_level"), "{message} lists the known keys");

    assert_eq!(hashes(&real_dir()), real_before, "the real config dir is untouched");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_then_import_moves_the_settings_between_machines() {
    let dir = sandbox("move");
    std::fs::create_dir_all(dir.join("home")).unwrap();
    run(&dir, &["config", "set", "log_retain", "2d"]);
    let out = dir.join("settings.toml");
    let exported = run(&dir, &["config", "export", out.to_str().unwrap()]);
    assert!(exported.status.success(), "{}", text(&exported));

    let other = sandbox("moved");
    std::fs::create_dir_all(other.join("home")).unwrap();
    let before = run(&other, &["config", "get", "log_retain"]);
    assert!(!before.status.success(), "a fresh store has no log_retain");
    let imported = run(&other, &["config", "import", out.to_str().unwrap()]);
    assert!(imported.status.success(), "{}", text(&imported));
    assert_eq!(text(&run(&other, &["config", "get", "log_retain"])), "log_retain=2d");

    let bad = other.join("junk.toml");
    std::fs::write(&bad, "colour = \"red\"\n").unwrap();
    let refused = run(&other, &["config", "import", bad.to_str().unwrap()]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("colour"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other);
}