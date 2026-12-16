#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn main() -> eframe::Result<()> {
    use battery_control_ui::{App, render_check};

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("battery-control {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|a| a == "--render-check") {
        std::process::exit(if render_check::report() { 0 } else { 1 });
    }
    let log_dir = args
        .iter()
        .find_map(|a| a.strip_prefix("--log-dir="))
        .map(std::path::PathBuf::from)
        .or_else(|| {
            let store = battery_control_ui::prefs::Store::state_dir();
            let prefs = store.load();
            battery_control_ui::prefs::log_dir(&prefs)
        });
    if let Some(dir) = log_dir {
        unsafe {
            std::env::set_var("BATTERY_LOG_DIR", dir);
        }
    }
    let log_path = battery_control::logging::init();
    let store = battery_control_ui::prefs::Store::state_dir();
    let prefs = store.load();
    if let Some(level) = &prefs.log_level {
        unsafe {
            std::env::set_var(battery_control::logging::ENV_LEVEL, level);
        }
    }
    if let Some(retain) = &prefs.log_retain {
        unsafe {
            std::env::set_var(battery_control::logging::ENV_RETENTION_WINDOW, retain);
        }
    }
    match args.first().map(String::as_str) {
        Some("log") => {
            let action = args.get(1).map(|s| s.as_str()).unwrap_or("tail");
            let lines: usize = args.iter().position(|a| a == "--lines").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(20);
            match action {
                "path" => match log_path {
                    Some(p) => println!("{}", p.display()),
                    None => {
                        println!("no file log");
                        std::process::exit(1);
                    }
                },
                "level" => println!("{}", battery_control::logging::configured_level().to_string().to_ascii_lowercase()),
                "tail" => {
                    let Some(path) = log_path else {
                        println!("no file log");
                        std::process::exit(1);
                    };
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    let start = text.lines().count().saturating_sub(lines);
                    for line in text.lines().skip(start) {
                        println!("{line}");
                    }
                }
                "export" => {
                    let Some(dest) = args.get(2) else {
                        eprintln!("usage: battery-control log export <dest>");
                        std::process::exit(1);
                    };
                    let Some(path) = log_path else {
                        println!("no file log");
                        std::process::exit(1);
                    };
                    match std::fs::copy(&path, dest) {
                        Ok(_) => println!("exported {} to {dest}", path.display()),
                        Err(e) => {
                            eprintln!("export failed: {e}");
                            std::process::exit(1);
                        }
                    }
                }
                other => {
                    eprintln!("unknown log action {other}; use path, tail, export or level");
                    std::process::exit(1);
                }
            }
            return Ok(());
        }
        Some("scan" | "status" | "set") => {
            eprintln!("device commands live in the battery CLI; run: battery --help");
            std::process::exit(1);
        }
        _ => {}
    }
    let demo = args.iter().any(|a| a == "--demo");
    if let Some(path) = log_path {
        log::info!(
            "battery-control {} starting: os={} demo={} log={}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            demo,
            path.display()
        );
    }
    std::panic::set_hook(Box::new(|info| {
        log::error!("panic: {info}");
        if let Some(location) = info.location() {
            log::error!("at {}:{}", location.file(), location.line());
        }
    }));
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1100.0, 780.0])
        .with_min_inner_size([360.0, 520.0])
        .with_title("battery control")
        .with_app_id("battery-control");
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png")) {
        viewport = viewport.with_icon(icon);
    }
    let mut wgpu_options = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = render_check::pick_backends();
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        ..Default::default()
    };
    eframe::run_native(
        "battery-control",
        options,
        Box::new(move |cc| {
            egui_bench::install(&cc.egui_ctx);
            App::new(cc.egui_ctx.clone(), demo)
                .map(|app| Box::new(app) as Box<dyn eframe::App>)
                .map_err(Into::into)
        }),
    )
}

#[cfg(target_os = "ios")]
fn main() -> eframe::Result<()> {
    battery_control_ui::ios::run()
}

#[cfg(target_os = "android")]
fn main() {}
