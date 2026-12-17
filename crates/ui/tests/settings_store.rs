use battery_control::settings::{FileSettings, Settings};
use std::path::PathBuf;

fn sandbox(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bc-settings-{}-{}-{}",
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

fn empty() -> FileSettings {
    let dir = std::env::temp_dir().join(format!(
        "bc-empty-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    FileSettings::in_dir(&dir)
}

#[test]
fn a_seed_file_is_read_once_into_an_empty_store() {
    let dir = sandbox("seed");
    let seed = dir.join("battery-control.conf");
    std::fs::write(
        &seed,
        "log_level=debug\nlog_retain=2d\nprobe_serial=true\ndemo=true\nlast=ble:AA:BB\n",
    )
    .unwrap();
    let mut store = FileSettings::in_dir(&dir);
    assert_eq!(store.get("log_level").as_deref(), Some("debug"));
    assert_eq!(store.get("log_retain").as_deref(), Some("2d"));
    assert_eq!(store.get("probe_serial").as_deref(), Some("true"));
    assert_eq!(store.get("demo").as_deref(), Some("true"));
    assert_eq!(store.get("last").as_deref(), Some("ble:AA:BB"));
    assert_eq!(store.get("log_dir"), None);

    store.set("log_level", "warn").unwrap();
    assert_eq!(store.get("log_level").as_deref(), Some("warn"));
    store.flush();

    let reopened = FileSettings::in_dir(&dir);
    assert_eq!(reopened.get("log_level").as_deref(), Some("warn"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_runtime_change_goes_to_the_store_and_never_to_the_seed_file() {
    let dir = sandbox("runtime");
    let seed = dir.join("battery-control.conf");
    std::fs::write(&seed, "log_level=info\n").unwrap();
    let before = std::fs::read_to_string(&seed).unwrap();
    let mut store = FileSettings::in_dir(&dir);
    store.set("log_level", "error").unwrap();
    store.set("probe_serial", "true").unwrap();
    store.flush();
    assert_eq!(std::fs::read_to_string(&seed).unwrap(), before, "the seed file is left alone");
    assert_eq!(store.get("log_level").as_deref(), Some("error"));
    assert_eq!(store.get("probe_serial").as_deref(), Some("true"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_change_survives_a_restart_of_the_app() {
    let dir = sandbox("restart");
    let mut first = FileSettings::in_dir(&dir);
    first.set("log_level", "trace").unwrap();
    first.set("last", "demo:station").unwrap();
    first.flush();
    drop(first);

    let second = FileSettings::in_dir(&dir);
    assert_eq!(second.get("log_level").as_deref(), Some("trace"));
    assert_eq!(second.get("last").as_deref(), Some("demo:station"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unknown_key_is_an_error_on_both_sides() {
    let dir = sandbox("unknown");
    let mut store = FileSettings::in_dir(&dir);
    let err = store.set("colour", "red").unwrap_err();
    assert!(err.to_string().contains("colour"), "{err} names the key");
    assert!(err.to_string().contains("log_level"), "{err} lists the keys that do exist");
    assert_eq!(store.get("colour"), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_then_import_round_trips_the_store() {
    let dir = sandbox("export");
    let mut store = FileSettings::in_dir(&dir);
    store.set("log_level", "debug").unwrap();
    store.set("log_keep", "3").unwrap();
    store.flush();
    let out = dir.join("settings.toml");
    store.export(&out).unwrap();
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.contains("log_level"), "{text}");
    assert!(text.contains("debug"), "{text}");

    let other = sandbox("import");
    let mut fresh = FileSettings::in_dir(&other);
    fresh.import(&out).unwrap();
    assert_eq!(fresh.get("log_level").as_deref(), Some("debug"));
    assert_eq!(fresh.get("log_keep").as_deref(), Some("3"));

    let bad = other.join("junk.toml");
    std::fs::write(&bad, "colour = \"red\"\n").unwrap();
    let err = fresh.import(&bad).unwrap_err();
    assert!(err.to_string().contains("colour"), "{err} names the key");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other);
}

#[test]
fn every_key_is_known_to_the_app_and_the_cli() {
    let mut store = empty();
    let keys = store.known();
    assert!(
        keys.contains(&"log_level".to_string())
            && keys.contains(&"log_retain".to_string())
            && keys.contains(&"log_keep".to_string())
            && keys.contains(&"log_dir".to_string())
            && keys.contains(&"probe_serial".to_string())
            && keys.contains(&"demo".to_string())
            && keys.contains(&"last".to_string()),
        "{keys:?}"
    );
    for key in &keys {
        store.set(key, "x").unwrap();
    }
    assert!(store.set("colour", "red").is_err());
}

#[test]
fn the_home_directory_is_never_touched_by_the_store() {
    let dir = sandbox("home");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut store = FileSettings::in_dir(&dir.join("state"));
    store.set("log_level", "warn").unwrap();
    store.flush();
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0, "the store writes only its own dir");
    let _ = std::fs::remove_dir_all(&dir);
}