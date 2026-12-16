use battery_control::{discover, resolve, Battery, Command, DiscoverOptions, Result};
use battery_control::settings::Settings as _;
use clap::{Parser, Subcommand};
use std::time::Duration;

mod output;

#[derive(Parser)]
#[command(
    name = "battery",
    version,
    about = "Monitor and control batteries across many BMS/station backends — no backend flag, ever"
)]
struct Cli {
    /// Seconds to scan BLE.
    #[arg(long, global = true, default_value_t = 6)]
    ble_secs: u64,

    /// Skip probing serial ports.
    #[arg(long, global = true, default_value_t = false)]
    no_serial: bool,

    /// Output as JSON.
    #[arg(long, global = true, default_value_t = false)]
    json: bool,

    #[arg(long, global = true, default_value_t = false)]
    demo: bool,

    /// -v info, -vv debug.
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,

    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Discover batteries on all transports and list them by hardware id.
    Scan,
    /// Show a battery's status. QUERY is a hardware id (or unique prefix/name).
    Status { query: String },
    /// Stream a battery's status until interrupted.
    Monitor {
        query: String,
        #[arg(long, default_value_t = 2)]
        interval: u64,
    },
    /// Control a battery.
    ///
    /// TARGET is a port/switch id (e.g. `ac`, `dc`, `usb_c1`, `charging`,
    /// `heater`, `display`) or a named setting (e.g. `charge_limit`, `light`).
    /// If VALUE is on/off it's a toggle, otherwise it's a set. Examples:
    /// `battery set <id> ac on`, `battery set <id> charge_limit 80`,
    /// `battery set <id> light high`.
    Set {
        query: String,
        target: String,
        value: String,
    },
    Log {
        #[command(subcommand)]
        action: LogCmd,
    },
    /// Read and write the settings the app and this CLI share.
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Print a setting, or every setting with no argument.
    Get {
        key: Option<String>,
    },
    /// Write a setting to the store.
    Set {
        key: String,
        value: String,
    },
    /// Write every setting to a file.
    Export {
        dest: String,
    },
    /// Read settings from a file into the store.
    Import {
        source: String,
    },
}

#[derive(Subcommand)]
enum LogCmd {
    Path,
    Tail {
        #[arg(long, default_value_t = 20)]
        lines: usize,
    },
    Export {
        dest: String,
    },
    Level,
}

fn main() {
    let cli = Cli::parse();
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let code = rt.block_on(async { run(cli).await });
    match code {
        Ok(()) => {}
        Err(e) => {
            log::error!("fatal: {e}");
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

fn opts(cli: &Cli) -> DiscoverOptions {
    DiscoverOptions {
        ble_secs: cli.ble_secs,
        bluetooth: !cli.demo,
        probe_serial: !cli.no_serial && !cli.demo,
        ..Default::default()
    }
}

async fn run(cli: Cli) -> Result<()> {
    battery_control::logging::init();
    if !cli.demo {
        startup_block(&cli);
    }
    if let Cmd::Log { action } = &cli.command {
        match action {
            LogCmd::Path => match battery_control::logging::path() {
                Some(p) => println!("{}", p.display()),
                None => {
                    println!("no file log");
                    std::process::exit(1);
                }
            },
            LogCmd::Tail { lines } => {
                let Some(path) = battery_control::logging::path() else {
                    println!("no file log");
                    std::process::exit(1);
                };
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| battery_control::Error::Backend(format!("{}: {e}", path.display())))?;
                let start = text.lines().count().saturating_sub(*lines);
                for line in text.lines().skip(start) {
                    println!("{line}");
                }
            }
            LogCmd::Export { dest } => {
                let Some(path) = battery_control::logging::path() else {
                    println!("no file log");
                    std::process::exit(1);
                };
                std::fs::copy(&path, dest).map_err(|e| {
                    battery_control::Error::Backend(format!("export to {dest}: {e}"))
                })?;
                println!("exported {} to {dest}", path.display());
            }
            LogCmd::Level => {
                println!(
                    "{}",
                    battery_control::logging::configured_level()
                        .to_string()
                        .to_ascii_lowercase()
                );
            }
        }
        return Ok(());
    }
    match &cli.command {
        Cmd::Scan => {
            eprintln!("discovering batteries...");
            let devices = discover(&opts(&cli)).await?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&devices).unwrap());
            } else {
                output::print_scan(&devices);
            }
        }
        Cmd::Status { query } => {
            let mut bat = connect(&cli, query).await?;
            let s = bat.status().await?;
            output::print_status(bat.info(), &s, cli.json);
        }
        Cmd::Monitor { query, interval } => {
            use futures_util::StreamExt;
            let mut bat = connect(&cli, query).await?;
            eprintln!("streaming '{}' (Ctrl-C to stop)", bat.info().model.as_deref().unwrap_or("device"));
            // Unified stream: native push when the backend has one, else
            // poll-and-diff. Fold updates into a running snapshot and reprint
            // at most once per `interval`.
            let interval = Duration::from_secs(*interval);
            let info = bat.info().clone();
            let mut live = battery_control::BatteryStatus::default();
            let mut last_print: Option<std::time::Instant> = None;
            let mut dirty = false;
            let mut updates = bat.updates(interval);
            loop {
                let next = tokio::time::timeout(interval, updates.next()).await;
                match next {
                    Ok(Some(Ok(u))) => {
                        live.apply(&u);
                        dirty = true;
                    }
                    Ok(Some(Err(e))) => {
                        eprintln!("status error: {e}");
                        break;
                    }
                    Ok(None) => break,
                    Err(_elapsed) => {} // no update this tick; maybe flush below
                }
                let due = last_print.is_none_or(|t| t.elapsed() >= interval);
                if dirty && due {
                    output::print_status(&info, &live, cli.json);
                    last_print = Some(std::time::Instant::now());
                    dirty = false;
                }
            }
        }
        Cmd::Set {
            query,
            target,
            value,
        } => {
            let cmd = build_command(target, value)?;
            let mut bat = connect(&cli, query).await?;
            bat.execute(cmd).await?;
            println!("ok: {query} {target} {value}");
        }
        Cmd::Config { action } => config(action)?,
        Cmd::Log { .. } => unreachable!("handled above"),
    }
    Ok(())
}

fn config(action: &ConfigCmd) -> Result<()> {
    let mut store = battery_control::settings::FileSettings::in_dir(&battery_control::settings::state_dir());
    match action {
        ConfigCmd::Get { key } => match key {
            Some(key) => match store.get(key) {
                Some(value) => {
                    println!("{key}={value}");
                    Ok(())
                }
                None => Err(battery_control::Error::InvalidArgument(format!(
                    "no setting {key:?}; known settings: {}",
                    store.known().join(", ")
                ))),
            },
            None => {
                for key in store.known() {
                    match store.get(&key) {
                        Some(value) => println!("{key}={value}"),
                        None => println!("{key}="),
                    }
                }
                Ok(())
            }
        },
        ConfigCmd::Set { key, value } => {
            store.set(key, value)?;
            store.flush();
            println!("{key}={value}");
            Ok(())
        }
        ConfigCmd::Export { dest } => {
            store.export(std::path::Path::new(dest))?;
            println!("exported to {dest}");
            Ok(())
        }
        ConfigCmd::Import { source } => {
            store.import(std::path::Path::new(source))?;
            store.flush();
            println!("imported {source}");
            Ok(())
        }
    }
}

fn startup_block(cli: &Cli) {
    log::info!(
        "battery {} starting: os={} demo={} ble_scan={} serial_probe={} level={} json={}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        cli.demo,
        !cli.demo,
        !cli.no_serial && !cli.demo,
        battery_control::logging::configured_level(),
        cli.json,
    );
    if let Some(path) = battery_control::logging::path() {
        log::info!("log file: {}", path.display());
    }
}

async fn connect(cli: &Cli, query: &str) -> Result<Box<dyn Battery>> {
    eprintln!("discovering batteries...");
    let devices = discover(&opts(cli)).await?;
    let chosen = resolve(&devices, query)?;
    eprintln!(
        "connecting to {} [{}] ({})...",
        chosen.label, chosen.id, chosen.backend
    );
    chosen.connect(cli.ble_secs).await
}

fn build_command(target: &str, value: &str) -> Result<Command> {
    let id = target.to_ascii_lowercase().replace('-', "_");
    match value.to_ascii_lowercase().as_str() {
        "on" | "true" | "1" => Ok(Command::Toggle { id, on: true }),
        "off" | "false" | "0" => Ok(Command::Toggle { id, on: false }),
        _ => Ok(Command::Set {
            id,
            value: value.to_string(),
        }),
    }
}