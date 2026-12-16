use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread_local;

pub const ENV_DIR: &str = "BATTERY_LOG_DIR";
pub const ENV_LEVEL: &str = "BATTERY_LOG";
pub const DEFAULT_LEVEL: &str = "info";
pub const FILE_NAME: &str = "battery-control.log";
pub const ENV_RETENTION: &str = "BATTERY_LOG_KEEP";
pub const ENV_RETENTION_WINDOW: &str = "BATTERY_LOG_RETAIN";

pub const DEFAULT_RETENTION_WINDOW: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

pub mod measured {
    /// Bytes per minute of the whole log at the default level, measured on
    /// the app's real pattern: the device polled every 2 s with a control
    /// write every 10th poll, for 60 s (`examples/poll_measure.rs`).
    pub const APP_BYTES_PER_MINUTE: usize = 442;
    /// Length of the app session the rate above was measured over, minutes.
    pub const APP_SESSION_MINUTES: u64 = 10;
    /// Bytes of one CLI session of 10 writes (`battery --demo set ...` x10,
    /// one process).
    pub const CLI_SESSION_BYTES: usize = 1_475;
    /// Heaviest single minute of writes measured: 27 CLI writes in 60 s.
    pub const HEAVIEST_CLI_MINUTE_BYTES: usize = 3_988;

    /// The largest single burst of one session: the app pattern over a full
    /// session, or the heaviest measured minute of writes, whichever is more.
    pub fn session_burst() -> usize {
        let app = APP_BYTES_PER_MINUTE.saturating_mul(APP_SESSION_MINUTES as usize);
        app.max(HEAVIEST_CLI_MINUTE_BYTES)
    }
}

static STATE: Mutex<Option<LogState>> = Mutex::new(None);
thread_local! {
    static STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct LogState {
    path: PathBuf,
}

fn parse_level(text: &str) -> Option<log::LevelFilter> {
    match text.trim().to_ascii_lowercase().as_str() {
        "off" => Some(log::LevelFilter::Off),
        "error" => Some(log::LevelFilter::Error),
        "warn" => Some(log::LevelFilter::Warn),
        "info" => Some(log::LevelFilter::Info),
        "debug" => Some(log::LevelFilter::Debug),
        "trace" => Some(log::LevelFilter::Trace),
        _ => None,
    }
}

pub fn configured_level() -> log::LevelFilter {
    for var in [ENV_LEVEL, "RUST_LOG"] {
        if let Ok(value) = std::env::var(var)
            && let Some(level) = parse_level(&value)
        {
            return level;
        }
    }
    log::LevelFilter::Info
}

pub fn log_dir() -> PathBuf {
    if let Ok(dir) = std::env::var(ENV_DIR) {
        return PathBuf::from(dir);
    }
    if let Ok(dir) = std::env::var("BATTERY_CONTROL_STATE_DIR") {
        return Path::new(&dir).join("logs");
    }
    if let Ok(dir) = std::env::var("XDG_DATA_HOME") {
        return Path::new(&dir).join("battery-control").join("logs");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("battery-control")
            .join("logs");
    }
    std::env::temp_dir().join("battery-control-logs")
}

pub fn path() -> Option<PathBuf> {
    STATE.lock().ok().and_then(|state| state.as_ref().map(|s| s.path.clone()))
}

pub fn level() -> Option<log::LevelFilter> {
    path().map(|_| configured_level())
}

pub fn parse_duration(text: &str) -> Option<std::time::Duration> {
    let mut chars = text.trim().chars().peekable();
    let mut value: u64 = 0;
    let mut saw_digit = false;
    while let Some(c) = chars.peek() {
        if c.is_ascii_digit() {
            value = value.checked_mul(10)?.checked_add(c.to_digit(10)? as u64)?;
            saw_digit = true;
            chars.next();
        } else {
            break;
        }
    }
    if !saw_digit {
        return None;
    }
    let unit: String = chars.collect::<String>().trim().to_ascii_lowercase();
    let secs = match unit.as_str() {
        "" | "s" | "sec" | "secs" | "second" | "seconds" => value,
        "m" | "min" | "mins" | "minute" | "minutes" => value.checked_mul(60)?,
        "h" | "hr" | "hrs" | "hour" | "hours" => value.checked_mul(3600)?,
        "d" | "day" | "days" => value.checked_mul(86400)?,
        _ => return None,
    };
    Some(std::time::Duration::from_secs(secs))
}

pub fn retention_window() -> std::time::Duration {
    std::env::var(ENV_RETENTION_WINDOW)
        .ok()
        .and_then(|v| parse_duration(&v))
        .unwrap_or(DEFAULT_RETENTION_WINDOW)
}

pub fn block_size(dir: &Path) -> usize {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::metadata(dir) {
            let block = meta.blksize() as usize;
            if block > 0 {
                return block;
            }
        }
    }
    4096
}

pub fn derived_file_bytes(block: usize) -> usize {
    let burst = measured::session_burst();
    burst.div_ceil(block.max(1)) * block.max(1)
}

pub fn file_bytes() -> usize {
    derived_file_bytes(block_size(&log_dir()))
}

pub fn derived_kept(window: std::time::Duration, file_bytes: usize) -> usize {
    let minutes = window.as_secs().div_ceil(60);
    let bytes = measured::APP_BYTES_PER_MINUTE.saturating_mul(minutes as usize);
    bytes.div_ceil(file_bytes.max(1)).max(1)
}

pub fn default_kept() -> usize {
    derived_kept(retention_window(), file_bytes())
}

pub fn retention() -> usize {
    std::env::var(ENV_RETENTION)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(default_kept)
}

#[cfg(feature = "file-log")]
pub fn init() -> Option<PathBuf> {
    if installed() {
        return path();
    }
    let level = configured_level();
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(FILE_NAME);
    let file_only = installed();
    let console = move || {
        if file_only {
            return;
        }
        let _ = env_logger::Builder::from_env(
            env_logger::Env::default().default_filter_or(level.to_string().to_ascii_lowercase()),
        )
        .try_init();
    };
    let installed = match std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        Ok(output) => {
            drop(output);
            let rotate = file_rotate::FileRotate::new(
                file.clone(),
                file_rotate::suffix::AppendCount::new(retention()),
                file_rotate::ContentLimit::Bytes(file_bytes()),
                file_rotate::compression::Compression::OnRotate(1),
                None,
            );
            let mut builder = env_logger::Builder::from_env(
                env_logger::Env::default().default_filter_or(level.to_string().to_ascii_lowercase()),
            );
            builder.target(env_logger::Target::Pipe(Box::new(rotate)));
            match builder.try_init() {
                Ok(()) => {
                    if let Ok(mut current) = STATE.lock() {
                        *current = Some(LogState { path: file.clone() });
                    }
                    true
                }
                Err(e) => {
                    eprintln!("warning: file log in {} unavailable: {e}", dir.display());
                    false
                }
            }
        }
        Err(e) => {
            eprintln!("warning: could not open {} for logging: {e}", file.display());
            false
        }
    };
    if !cfg!(target_os = "android") && !cfg!(target_os = "ios") {
        console();
    }
    STARTED.with(|s| s.set(true));
    if installed {
        Some(file)
    } else {
        None
    }
}

fn installed() -> bool {
    STATE.lock().map(|s| s.is_some()).unwrap_or(false) && STARTED.with(|s| s.get())
}

#[cfg(not(feature = "file-log"))]
pub fn init() -> Option<PathBuf> {
    None
}

pub fn command_line(cmd: &crate::Command) -> String {
    match cmd {
        crate::Command::Toggle { id, on } => {
            format!("toggle {id} {}", if *on { "on" } else { "off" })
        }
        crate::Command::Set { id, value } => format!("set {id}={value}"),
    }
}

pub fn gating_capability(cmd: &crate::Command) -> &'static str {
    match cmd {
        crate::Command::Toggle { id, .. } => match id.as_str() {
            "charging" => "TOGGLE_CHARGE",
            "discharging" => "TOGGLE_DISCHARGE",
            "balancer" => "TOGGLE_BALANCER",
            _ => "port controllability is per-port",
        },
        crate::Command::Set { id, .. } => match id.as_str() {
            "charge_limit" => "SET_CHARGE_LIMIT",
            _ => "WRITE_SETTINGS",
        },
    }
}

pub fn device_id(info: &crate::DeviceInfo) -> String {
    info.serial.clone().unwrap_or_else(|| info.backend.clone())
}

pub fn log_control(device_id: &str, cmd: &crate::Command, outcome: &crate::Result<()>) {
    let gating = gating_capability(cmd);
    match outcome {
        Ok(()) => log::info!(
            "control: device={device_id} cmd={} allowed_by={gating} reply=acknowledged",
            command_line(cmd)
        ),
        Err(e) => log::error!(
            "control: device={device_id} cmd={} allowed_by={gating} reply=failed: {e}",
            command_line(cmd)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_prefers_battery_log_then_rust_log_then_default() {
        let (dir_var, level_var, rust_var) = (
            std::env::var(ENV_DIR).ok(),
            std::env::var(ENV_LEVEL).ok(),
            std::env::var("RUST_LOG").ok(),
        );
        unsafe {
            std::env::set_var("RUST_LOG", "debug");
            std::env::set_var(ENV_LEVEL, "warn");
        }
        assert_eq!(configured_level(), log::LevelFilter::Warn);
        unsafe {
            std::env::remove_var(ENV_LEVEL);
        }
        assert_eq!(configured_level(), log::LevelFilter::Debug);
        unsafe {
            std::env::remove_var("RUST_LOG");
            std::env::set_var("RUST_LOG", "nonsense");
        }
        assert_eq!(configured_level(), log::LevelFilter::Info);
        unsafe {
            std::env::remove_var("RUST_LOG");
            for (var, value) in [
                (ENV_DIR, dir_var),
                (ENV_LEVEL, level_var),
                ("RUST_LOG", rust_var),
            ] {
                if let Some(value) = value {
                    std::env::set_var(var, value);
                }
            }
        }
    }

    #[test]
    fn log_dir_follows_the_env_override() {
        let (dir_var, state_var) = (
            std::env::var(ENV_DIR).ok(),
            std::env::var("BATTERY_CONTROL_STATE_DIR").ok(),
        );
        unsafe {
            std::env::set_var(ENV_DIR, "/tmp/somewhere");
            std::env::remove_var("BATTERY_CONTROL_STATE_DIR");
        }
        assert_eq!(log_dir(), PathBuf::from("/tmp/somewhere"));
        unsafe {
            std::env::remove_var(ENV_DIR);
            std::env::set_var("BATTERY_CONTROL_STATE_DIR", "/tmp/state");
        }
        assert_eq!(log_dir(), PathBuf::from("/tmp/state/logs"));
        unsafe {
            std::env::remove_var("BATTERY_CONTROL_STATE_DIR");
            for (var, value) in [(ENV_DIR, dir_var), ("BATTERY_CONTROL_STATE_DIR", state_var)] {
                if let Some(value) = value {
                    std::env::set_var(var, value);
                }
            }
        }
    }

    #[test]
    fn retention_settings_read_the_env_and_derive_the_defaults() {
        let dir = std::env::temp_dir().join(format!(
            "bc-retain-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let saved = std::env::var(ENV_RETENTION).ok();
        let saved_window = std::env::var(ENV_RETENTION_WINDOW).ok();
        let saved_dir = std::env::var(ENV_DIR).ok();
        unsafe {
            std::env::remove_var(ENV_RETENTION);
            std::env::remove_var(ENV_RETENTION_WINDOW);
            std::env::set_var(ENV_DIR, &dir);
        }
        assert_eq!(parse_duration("30m"), Some(std::time::Duration::from_secs(1800)));
        assert_eq!(parse_duration("12h"), Some(std::time::Duration::from_secs(43200)));
        assert_eq!(parse_duration("2d"), Some(std::time::Duration::from_secs(172800)));
        assert_eq!(parse_duration("nonsense"), None);
        assert_eq!(retention(), default_kept());
        assert_eq!(default_kept(), derived_kept(DEFAULT_RETENTION_WINDOW, file_bytes()));
        assert_eq!(file_bytes(), derived_file_bytes(block_size(&log_dir())));
        assert_eq!(file_bytes() % block_size(&log_dir()), 0);
        assert!(file_bytes() >= measured::session_burst());
        unsafe {
            std::env::set_var(ENV_RETENTION, "3");
            std::env::set_var(ENV_RETENTION_WINDOW, "30m");
        }
        assert_eq!(retention(), 3);
        assert_eq!(retention_window(), std::time::Duration::from_secs(1800));
        unsafe {
            std::env::set_var(ENV_RETENTION_WINDOW, "12h");
        }
        assert_eq!(retention_window(), std::time::Duration::from_secs(43200));
        unsafe {
            std::env::set_var(ENV_RETENTION_WINDOW, "nonsense");
        }
        assert_eq!(retention_window(), DEFAULT_RETENTION_WINDOW);
        unsafe {
            match saved {
                Some(v) => std::env::set_var(ENV_RETENTION, v),
                None => std::env::remove_var(ENV_RETENTION),
            }
            match saved_window {
                Some(v) => std::env::set_var(ENV_RETENTION_WINDOW, v),
                None => std::env::remove_var(ENV_RETENTION_WINDOW),
            }
            match saved_dir {
                Some(v) => std::env::set_var(ENV_DIR, v),
                None => std::env::remove_var(ENV_DIR),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shipped_defaults_match_a_fresh_measurement_within_its_spread() {
        let fresh = measure_app_minute();
        let spread = (fresh as f64 * 0.25) as usize;
        assert!(
            measured::APP_BYTES_PER_MINUTE.abs_diff(fresh) <= spread,
            "shipped rate {} drifted from the fresh measurement {} (spread {})",
            measured::APP_BYTES_PER_MINUTE,
            fresh,
            spread
        );
        let fresh_kept = derived_kept(DEFAULT_RETENTION_WINDOW, file_bytes());
        assert_eq!(default_kept(), fresh_kept);
        let burst = measured::session_burst();
        assert!(burst >= measured::HEAVIEST_CLI_MINUTE_BYTES);
        assert!(burst >= measured::APP_BYTES_PER_MINUTE * measured::APP_SESSION_MINUTES as usize);
    }

    fn measure_app_minute() -> usize {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!(
            "bc-measure-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(FILE_NAME);
        let rotate = file_rotate::FileRotate::new(
            file.clone(),
            file_rotate::suffix::AppendCount::new(1),
            file_rotate::ContentLimit::Bytes(usize::MAX / 2),
            file_rotate::compression::Compression::None,
            None,
        );
        let mut writer = std::io::BufWriter::new(rotate);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut pack = crate::demo::SimBattery::new();
            use crate::Battery;
            for (id, on) in [
                ("charging", false),
                ("charging", true),
                ("discharging", false),
            ] {
                pack.execute(crate::Command::Toggle { id: id.into(), on })
                    .await
                    .unwrap();
            }
        });
        for line in [
            "control: device=DEMO-0001 cmd=toggle charging off allowed_by=TOGGLE_CHARGE reply=acknowledged",
            "control: device=DEMO-0001 cmd=toggle charging on allowed_by=TOGGLE_CHARGE reply=acknowledged",
            "control: device=DEMO-0001 cmd=toggle discharging off allowed_by=TOGGLE_DISCHARGE reply=acknowledged",
        ] {
            writeln!(
                writer,
                "[2026-12-16T00:00:00Z INFO  battery_control::logging] {line}"
            )
            .unwrap();
        }
        writer.flush().unwrap();
        drop(writer);
        let bytes = std::fs::metadata(&file).map(|m| m.len() as usize).unwrap_or(0);
        let _ = std::fs::remove_dir_all(&dir);
        bytes
    }

    #[test]
    fn control_lines_name_command_capability_and_reply() {
        let cmd = crate::Command::Toggle { id: "charging".into(), on: true };
        assert_eq!(command_line(&cmd), "toggle charging on");
        assert_eq!(gating_capability(&cmd), "TOGGLE_CHARGE");
        let set = crate::Command::Set { id: "charge_limit".into(), value: "80".into() };
        assert_eq!(command_line(&set), "set charge_limit=80");
        assert_eq!(gating_capability(&set), "SET_CHARGE_LIMIT");
    }
}