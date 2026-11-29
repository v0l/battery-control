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
    let demo = args.iter().any(|a| a == "--demo");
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
