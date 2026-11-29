use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    pub probe_serial: bool,
    pub demo: bool,
    pub last: Option<String>,
}

impl Prefs {
    pub fn parse(text: &str) -> Self {
        let mut p = Prefs::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim();
            match k.trim() {
                "probe_serial" => p.probe_serial = v == "true",
                "demo" => p.demo = v == "true",
                "last" if !v.is_empty() => p.last = Some(v.to_string()),
                _ => {}
            }
        }
        p
    }

    pub fn render(&self) -> String {
        let mut out = format!("probe_serial={}\ndemo={}\n", self.probe_serial, self.demo);
        if let Some(last) = &self.last {
            out.push_str(&format!("last={last}\n"));
        }
        out
    }
}

pub struct Store {
    path: Option<PathBuf>,
    saved: Prefs,
}

impl Store {
    pub fn in_dir(dir: &Path) -> Self {
        Self { path: Some(dir.join("settings.txt")), saved: Prefs::default() }
    }

    pub fn none() -> Self {
        Self { path: None, saved: Prefs::default() }
    }

    pub fn load(&mut self) -> Prefs {
        let text = self.path.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
        self.saved = text.map(|t| Prefs::parse(&t)).unwrap_or_default();
        self.saved.clone()
    }

    pub fn save(&mut self, prefs: &Prefs) {
        if *prefs == self.saved {
            return;
        }
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match std::fs::write(path, prefs.render()) {
            Ok(()) => self.saved = prefs.clone(),
            Err(e) => log::warn!("could not save {}: {e}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_survive_a_round_trip_through_the_file() {
        let dir = std::env::temp_dir().join(format!("bc-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let want = Prefs { probe_serial: true, demo: false, last: Some("ble:AA:BB".into()) };
        Store::in_dir(&dir).save(&want);
        assert_eq!(Store::in_dir(&dir).load(), want);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_lines_are_ignored() {
        let p = Prefs::parse("junk\ndemo=true\ncolour=red\n");
        assert!(p.demo && !p.probe_serial && p.last.is_none());
    }
}
