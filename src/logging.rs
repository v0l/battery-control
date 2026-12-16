//! Persistent, rotating file log for the CLI and app binaries, built on the
//! [`log`] facade these crates already use.
//!
//! `env_logger` formats every record into a `file_rotate` writer (size-based
//! rotation, gzip compression, a fixed number of kept files) plus a console
//! stream, so no call site changes. The same module holds the **control
//! record**: one line per write to a device, naming the command, the
//! capability that allowed it and the device's confirming reply. The
//! [`Battery::execute`](crate::Battery::execute) default calls it, so every
//! backend is covered, and a canary test scans the source for writes that
//! would bypass it.
//!
//! Level comes from `BATTERY_LOG` or `RUST_LOG` (default `info`); the path
//! from `BATTERY_LOG_DIR` (or `BATTERY_CONTROL_STATE_DIR`), then the
//! platform's per-user directory.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread_local;

pub const ENV_DIR: &str = "BATTERY_LOG_DIR";
pub const ENV_LEVEL: &str = "BATTERY_LOG";
pub const DEFAULT_LEVEL: &str = "info";
pub const FILE_NAME: &str = "battery-control.log";
/// Rotated files kept beyond the live one; the live one plus these, all gzip
/// compressed. A safety record only has to reach back a few megabytes: a
/// control line is ~120 bytes, so this holds tens of thousands of writes.
pub const ROTATIONS: usize = 5;
/// 1 MiB per file, the rotation threshold (a file-rotate fact, not a guess:
/// big enough that a burst of writes is one file, small enough to tail).
pub const FILE_BYTES: usize = 1024 * 1024;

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

/// The level from `BATTERY_LOG`, then `RUST_LOG`, then [`DEFAULT_LEVEL`].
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

/// The directory the log lives in: `$BATTERY_LOG_DIR`, then
/// `$BATTERY_CONTROL_STATE_DIR/logs`, then the platform per-user directory.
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

/// The active log file path, if the file log has been initialised.
pub fn path() -> Option<PathBuf> {
    STATE.lock().ok().and_then(|state| state.as_ref().map(|s| s.path.clone()))
}

/// The level the log is running at, if initialised.
pub fn level() -> Option<log::LevelFilter> {
    path().map(|_| configured_level())
}

/// Start the rotating file log plus a console stream. Only the first call
/// installs anything; later calls are no-ops so a GUI and a CLI in one
/// process cannot fight over the logger. Returns the file path when the file
/// log is live.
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
                file_rotate::suffix::AppendCount::new(ROTATIONS),
                file_rotate::ContentLimit::Bytes(FILE_BYTES),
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

/// Whether the file log is live on this thread.
fn installed() -> bool {
    STATE.lock().map(|s| s.is_some()).unwrap_or(false) && STARTED.with(|s| s.get())
}

/// Console-only builds (mobile): the platform logger is already installed
/// there, so the file log is not set up and there is nothing to return.
#[cfg(not(feature = "file-log"))]
pub fn init() -> Option<PathBuf> {
    None
}

/// One line describing a [`Command`](crate::Command) for the log. Values are
/// echoed as the user typed them; ids are already free-form device ids, never
/// keys or serials.
pub fn command_line(cmd: &crate::Command) -> String {
    match cmd {
        crate::Command::Toggle { id, on } => {
            format!("toggle {id} {}", if *on { "on" } else { "off" })
        }
        crate::Command::Set { id, value } => format!("set {id}={value}"),
    }
}

/// The capability whose presence let `id` through, for a [`Command`].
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

/// The device id for a log record: the device's serial when it has one, else
/// its backend name. Raw BLE addresses and port paths stay out of the log.
pub fn device_id(info: &crate::DeviceInfo) -> String {
    info.serial.clone().unwrap_or_else(|| info.backend.clone())
}

/// Record one control write and the device's answer. The safety record for
/// every write: the command, the capability that allowed it, and the reply.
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
    fn control_lines_name_command_capability_and_reply() {
        let cmd = crate::Command::Toggle { id: "charging".into(), on: true };
        assert_eq!(command_line(&cmd), "toggle charging on");
        assert_eq!(gating_capability(&cmd), "TOGGLE_CHARGE");
        let set = crate::Command::Set { id: "charge_limit".into(), value: "80".into() };
        assert_eq!(command_line(&set), "set charge_limit=80");
        assert_eq!(gating_capability(&set), "SET_CHARGE_LIMIT");
    }
}