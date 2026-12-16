use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::error::{Error, Result};

pub const SEED_FILE: &str = "battery-control.conf";
pub const STORE_FILE: &str = "settings.toml";
pub const KEY_LOG_LEVEL: &str = "log_level";
pub const KEY_LOG_RETAIN: &str = "log_retain";
pub const KEY_LOG_KEEP: &str = "log_keep";
pub const KEY_LOG_DIR: &str = "log_dir";
pub const KEY_PROBE_SERIAL: &str = "probe_serial";
pub const KEY_DEMO: &str = "demo";
pub const KEY_LAST: &str = "last";

pub trait Settings {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&mut self, key: &str, value: &str) -> Result<()>;
    fn keys(&self) -> Vec<String>;
    fn known(&self) -> Vec<String>;
    fn export(&self, dest: &Path) -> Result<()>;
    fn import(&mut self, source: &Path) -> Result<()>;
    fn flush(&mut self);
}

pub fn state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BATTERY_CONTROL_STATE_DIR") {
        return PathBuf::from(dir);
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("battery_control")
}

pub struct FileSettings {
    store: PathBuf,
    seed: PathBuf,
    values: Arc<Mutex<BTreeMap<String, String>>>,
}

impl FileSettings {
    pub fn new(store: PathBuf, seed: PathBuf) -> Self {
        let mut values = read_file(&store).unwrap_or_default();
        if values.is_empty() {
            values = read_file(&seed).unwrap_or_default();
        }
        let values: BTreeMap<String, String> =
            values.into_iter().filter(|(k, _)| KEYS.contains(&k.as_str())).collect();
        Self { store, seed, values: Arc::new(Mutex::new(values)) }
    }

    pub fn in_dir(dir: &Path) -> Self {
        Self::new(dir.join(STORE_FILE), dir.join(SEED_FILE))
    }

    fn all(&self) -> BTreeMap<String, String> {
        self.values.lock().expect("settings store").clone()
    }

    fn write(&self, path: &Path, values: &BTreeMap<String, String>) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| Error::Backend(format!("{}: {e}", parent.display())))?;
        }
        let mut out = String::new();
        for (key, value) in values {
            out.push_str(key);
            out.push_str(" = \"");
            out.push_str(&value.replace('\\', "\\\\").replace('"', "\\\""));
            out.push_str("\"\n");
        }
        std::fs::write(path, out)
            .map_err(|e| Error::Backend(format!("{}: {e}", path.display())))?;
        Ok(())
    }
}

impl Settings for FileSettings {
    fn get(&self, key: &str) -> Option<String> {
        self.values.lock().expect("settings store").get(key).cloned()
    }

    fn set(&mut self, key: &str, value: &str) -> Result<()> {
        if !KEYS.contains(&key) {
            return Err(Error::InvalidArgument(format!(
                "unknown setting {key:?}; known settings: {}",
                KEYS.join(", ")
            )));
        }
        self.values.lock().expect("settings store").insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn keys(&self) -> Vec<String> {
        self.values.lock().expect("settings store").keys().cloned().collect()
    }

    fn known(&self) -> Vec<String> {
        KEYS.iter().map(|k| k.to_string()).collect()
    }

    fn export(&self, dest: &Path) -> Result<()> {
        self.write(dest, &self.all())
    }

    fn import(&mut self, source: &Path) -> Result<()> {
        let incoming = read_file(source)?;
        for key in incoming.keys() {
            if !KEYS.contains(&key.as_str()) {
                return Err(Error::InvalidArgument(format!(
                    "unknown setting {key:?} in {}; known settings: {}",
                    source.display(),
                    KEYS.join(", ")
                )));
            }
        }
        self.values.lock().expect("settings store").extend(incoming);
        Ok(())
    }

    fn flush(&mut self) {
        let store = self.store.clone();
        let values = self.all();
        let _ = self.write(&store, &values);
    }
}

fn read_file(path: &Path) -> Result<BTreeMap<String, String>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::Backend(format!("{}: {e}", path.display())))?;
    let mut values = BTreeMap::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once('=').ok_or_else(|| {
            Error::InvalidArgument(format!("{}:{} is not key = value", path.display(), number + 1))
        })?;
        values.insert(key.trim().to_string(), unquote(value.trim())?);
    }
    Ok(values)
}

fn unquote(text: &str) -> Result<String> {
    let Some(rest) = text.strip_prefix('"') else {
        return Ok(text.to_string());
    };
    let mut out = String::new();
    let mut chars = rest.chars();
    loop {
        match chars.next() {
            Some('\\') => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => break,
            },
            Some('"') => break,
            Some(other) => out.push(other),
            None => break,
        }
    }
    Ok(out)
}

pub const KEYS: [&str; 7] = [
    KEY_LOG_LEVEL,
    KEY_LOG_RETAIN,
    KEY_LOG_KEEP,
    KEY_LOG_DIR,
    KEY_PROBE_SERIAL,
    KEY_DEMO,
    KEY_LAST,
];

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bc-libsettings-{}-{}-{}",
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

    #[test]
    fn a_seed_is_read_only_when_the_store_is_empty() {
        let dir = sandbox("seed");
        std::fs::write(
            dir.join(SEED_FILE),
            "log_level=debug\nprobe_serial=true\nunknown=1\n",
        )
        .unwrap();
        let mut store = FileSettings::in_dir(&dir);
        assert_eq!(store.get(KEY_LOG_LEVEL).as_deref(), Some("debug"));
        assert_eq!(store.get(KEY_PROBE_SERIAL).as_deref(), Some("true"));
        assert_eq!(store.keys(), vec![KEY_LOG_LEVEL.to_string(), KEY_PROBE_SERIAL.to_string()]);
        store.set(KEY_LAST, "demo:pack").unwrap();
        store.flush();
        let reopened = FileSettings::in_dir(&dir);
        assert_eq!(reopened.get(KEY_LAST).as_deref(), Some("demo:pack"));
        assert_eq!(
            std::fs::read_to_string(dir.join(SEED_FILE)).unwrap(),
            "log_level=debug\nprobe_serial=true\nunknown=1\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_key_is_refused_and_named() {
        let dir = sandbox("unknown");
        let mut store = FileSettings::in_dir(&dir);
        let err = store.set("colour", "red").unwrap_err();
        assert!(err.to_string().contains("colour"), "{err}");
        assert_eq!(store.get("colour"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_seed_line_without_a_value_is_an_error() {
        let dir = sandbox("bad");
        std::fs::write(dir.join(SEED_FILE), "log_level\n").unwrap();
        let err = read_file(&dir.join(SEED_FILE)).unwrap_err();
        assert!(err.to_string().contains("not key = value"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_and_import_round_trip() {
        let dir = sandbox("export");
        let mut store = FileSettings::in_dir(&dir);
        store.set(KEY_LOG_LEVEL, "trace").unwrap();
        store.set(KEY_LOG_DIR, "/var/log/battery").unwrap();
        store.flush();
        let out = dir.join("out.toml");
        store.export(&out).unwrap();
        let other = sandbox("import");
        let mut fresh = FileSettings::in_dir(&other);
        fresh.import(&out).unwrap();
        assert_eq!(fresh.get(KEY_LOG_LEVEL).as_deref(), Some("trace"));
        assert_eq!(fresh.get(KEY_LOG_DIR).as_deref(), Some("/var/log/battery"));
        let bad = other.join("bad.toml");
        std::fs::write(&bad, "colour = \"red\"\n").unwrap();
        assert!(fresh.import(&bad).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }
}