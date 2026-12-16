use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread_local;

pub const ENV_DIR: &str = "BATTERY_LOG_DIR";
pub const ENV_LEVEL: &str = "BATTERY_LOG";
pub const DEFAULT_LEVEL: &str = "info";
pub const FILE_NAME: &str = "battery-control.log";
pub const ENV_RETENTION: &str = "BATTERY_LOG_KEEP";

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

pub fn retention() -> usize {
    std::env::var(ENV_RETENTION)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(measured_default().0)
}

fn measured_default() -> (usize, usize) {
    (7, 2_284)
}

pub fn file_bytes() -> usize {
    measured_default().1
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
    fn retention_reads_the_env_and_defaults_to_the_measured_value() {
        let saved = std::env::var(ENV_RETENTION).ok();
        unsafe {
            std::env::remove_var(ENV_RETENTION);
        }
        assert_eq!(retention(), measured_default().0);
        assert_eq!(file_bytes(), measured_default().1);
        unsafe {
            std::env::set_var(ENV_RETENTION, "3");
        }
        assert_eq!(retention(), 3);
        unsafe {
            match saved {
                Some(v) => std::env::set_var(ENV_RETENTION, v),
                None => std::env::remove_var(ENV_RETENTION),
            }
        }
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