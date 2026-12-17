use battery_control::settings::{
    Settings, state_dir, KEY_DEMO, KEY_LAST, KEY_LOG_DIR, KEY_LOG_KEEP, KEY_LOG_LEVEL,
    KEY_LOG_RETAIN, KEY_PROBE_SERIAL,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    pub probe_serial: bool,
    pub demo: bool,
    pub last: Option<String>,
    pub log_level: Option<String>,
    pub log_retain: Option<String>,
    pub log_keep: Option<String>,
    pub log_dir: Option<String>,
}

impl Prefs {
    pub fn from(store: &dyn Settings) -> Self {
        Self {
            probe_serial: flag(store, KEY_PROBE_SERIAL),
            demo: flag(store, KEY_DEMO),
            last: store.get(KEY_LAST).filter(|v| !v.is_empty()),
            log_level: store.get(KEY_LOG_LEVEL),
            log_retain: store.get(KEY_LOG_RETAIN),
            log_keep: store.get(KEY_LOG_KEEP),
            log_dir: store.get(KEY_LOG_DIR),
        }
    }

    pub fn to_store(&self, store: &mut dyn Settings) {
        let _ = store.set(KEY_PROBE_SERIAL, &self.probe_serial.to_string());
        let _ = store.set(KEY_DEMO, &self.demo.to_string());
        if let Some(last) = &self.last {
            let _ = store.set(KEY_LAST, last);
        }
        for (key, value) in [
            (KEY_LOG_LEVEL, &self.log_level),
            (KEY_LOG_RETAIN, &self.log_retain),
            (KEY_LOG_KEEP, &self.log_keep),
            (KEY_LOG_DIR, &self.log_dir),
        ] {
            if let Some(value) = value {
                let _ = store.set(key, value);
            }
        }
    }
}

fn flag(store: &dyn Settings, key: &str) -> bool {
    store.get(key).is_some_and(|v| v == "true")
}

#[derive(Clone)]
pub struct Store {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    store: Box<dyn Settings + Send>,
    saved: Prefs,
    dirty: bool,
}

impl Store {
    pub fn in_dir(dir: &Path) -> Self {
        Self::with(Box::new(battery_control::settings::FileSettings::in_dir(dir)))
    }

    pub fn state_dir() -> Self {
        Self::in_dir(&state_dir())
    }

    fn with(store: Box<dyn Settings + Send>) -> Self {
        let saved = Prefs::from(store.as_ref());
        Self {
            inner: Arc::new(Mutex::new(Inner {
                store,
                saved,
                dirty: false,
            })),
        }
    }

    pub fn load(&self) -> Prefs {
        self.inner.lock().expect("settings store").saved.clone()
    }

    pub fn save(&self, prefs: &Prefs) {
        let mut inner = self.inner.lock().expect("settings store");
        if *prefs == inner.saved {
            return;
        }
        prefs.to_store(inner.store.as_mut());
        inner.saved = prefs.clone();
        inner.dirty = true;
    }

    pub fn flush(&self) {
        let mut inner = self.inner.lock().expect("settings store");
        if inner.dirty {
            inner.dirty = false;
            inner.store.flush();
        }
    }
}

pub fn log_dir(prefs: &Prefs) -> Option<PathBuf> {
    prefs.log_dir.clone().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use battery_control::settings::SEED_FILE;

    fn sandbox(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bc-prefs-{}-{}-{}",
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
    fn prefs_survive_a_round_trip_through_the_store() {
        let dir = sandbox("round");
        let want = Prefs {
            probe_serial: true,
            demo: false,
            last: Some("ble:AA:BB".into()),
            log_level: Some("debug".into()),
            ..Prefs::default()
        };
        let first = Store::in_dir(&dir);
        first.save(&want);
        first.flush();
        assert_eq!(Store::in_dir(&dir).load(), want);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_seed_file_seeds_the_prefs_once() {
        let dir = sandbox("seed");
        std::fs::write(
            dir.join(SEED_FILE),
            "log_level=warn\nprobe_serial=true\ndemo=true\nlast=ble:CC\n",
        )
        .unwrap();
        let prefs = Store::in_dir(&dir).load();
        assert_eq!(prefs.log_level.as_deref(), Some("warn"));
        assert!(prefs.probe_serial && prefs.demo);
        assert_eq!(prefs.last.as_deref(), Some("ble:CC"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_dir_comes_from_the_store_setting() {
        let dir = sandbox("logdir");
        let store = Store::in_dir(&dir);
        let mut prefs = store.load();
        prefs.log_dir = Some("/var/log/battery".into());
        assert_eq!(log_dir(&prefs), Some(PathBuf::from("/var/log/battery")));
        store.save(&prefs);
        store.flush();
        assert_eq!(
            log_dir(&Store::in_dir(&dir).load()),
            Some(PathBuf::from("/var/log/battery"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}