use battery_control::settings::{FileSettings, Settings};
use battery_control_ui::App;
use battery_control_ui::app::View;
use battery_control_ui::platform::{Platform, Radio};
use battery_control_ui::prefs::Store;
use egui_kittest::Harness;
use egui_kittest::kittest::{Queryable, NodeT};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PHONE: egui::Vec2 = egui::vec2(390.0, 844.0);
const DESKTOP: egui::Vec2 = egui::vec2(1280.0, 800.0);
const WALKS: [(&str, egui::Vec2); 2] = [("desktop", DESKTOP), ("phone", PHONE)];

struct Still {
    radio: Radio,
    dir: PathBuf,
}

impl Platform for Still {
    fn bluetooth(&self) -> Radio {
        self.radio
    }

    fn system_serial(&self) -> bool {
        false
    }

    fn data_dir(&self) -> PathBuf {
        self.dir.clone()
    }
}

fn sandbox(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bc-stills-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home")).unwrap();
    dir
}

fn out_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BC_STILLS") {
        return PathBuf::from(dir);
    }
    std::env::temp_dir()
}

fn harness(size: egui::Vec2, dir: &Path, store: Store) -> Harness<'static, App> {
    Harness::builder()
        .with_size(size)
        .wgpu()
        .build_ui_state(
            |ui, app: &mut App| {
                if ui.ctx().cumulative_frame_nr() == 0 {
                    egui_bench::install(ui.ctx());
                }
                app.show(ui);
            },
            App::build(
                egui::Context::default(),
                true,
                Arc::new(Still {
                    radio: Radio::Ready,
                    dir: dir.to_path_buf(),
                }),
                store,
            )
            .unwrap(),
        )
}

fn settle(h: &mut Harness<'static, App>, what: &str, until: impl Fn(&Harness<'static, App>) -> bool) {
    let started = Instant::now();
    while !until(h) {
        if started.elapsed() > Duration::from_secs(20) {
            panic!("never got to {what}");
        }
        std::thread::sleep(Duration::from_millis(30));
        h.run_steps(2);
    }
    h.run_steps(2);
}

fn has(h: &Harness<'static, App>, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

fn save(h: &mut Harness<'static, App>, name: &str) {
    let image = h.render().unwrap_or_else(|e| panic!("render {name}: {e}"));
    let path = out_dir().join(format!("{name}.png"));
    image.save(&path).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    println!("wrote {}", path.display());
}

fn nothing_past_the_edge(h: &Harness<'static, App>, size: egui::Vec2) {
    for node in h.root().children_recursive() {
        let ak = node.accesskit_node();
        let Some(r) = ak.bounding_box() else { continue };
        if r.width() <= 0.0 || r.y0 > size.y as f64 || r.y1 < 0.0 {
            continue;
        }
        assert!(
            r.x1 <= size.x as f64 + 0.5 && r.x0 >= -0.5,
            "{:?} at {r:?} runs past a {} px wide screen",
            ak.label(),
            size.x
        );
    }
}

#[test]
fn the_settings_screen_fits_both_sizes() {
    for (tag, size) in WALKS {
        let dir = sandbox(tag);
        let store = Store::in_dir(&dir);
        let mut h = harness(size, &dir, store.clone());
        settle(&mut h, "the settings card", |h| has(h, "LOG LEVEL") && has(h, "LOG RETENTION"));
        nothing_past_the_edge(&h, size);
        save(&mut h, &format!("settings-{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_setting_changed_in_the_window_is_read_back_after_a_restart() {
    let dir = sandbox("restart");
    let store = Store::in_dir(&dir);
    let mut h = harness(PHONE, &dir, store.clone());
    settle(&mut h, "the settings card", |h| has(h, "LOG RETENTION"));
    let typed = h.query_all_by_label_contains("30m").next().expect("the retention field");
    typed.click();
    h.run_steps(2);
    for ch in "12h".chars() {
        h.event(egui::Event::Text(ch.to_string()));
        h.run_steps(2);
    }
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    save(&mut h, "settings-phone-after");
    store.flush();
    drop(h);

    let reopened = Store::in_dir(&dir);
    assert_eq!(reopened.load().log_retain.as_deref(), Some("12h"));

    let on_disk = FileSettings::in_dir(&dir);
    assert_eq!(Settings::get(&on_disk, "log_retain").as_deref(), Some("12h"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_app_walks_to_a_battery_and_leaves_the_control_in_the_log() {
    let dir = sandbox("walk");
    std::fs::create_dir_all(dir.join("logs")).unwrap();
    unsafe {
        std::env::set_var("BATTERY_LOG_DIR", dir.join("logs"));
        std::env::set_var("BATTERY_LOG", "info");
    }
    battery_control::logging::init();
    let store = Store::in_dir(&dir);
    let mut h = harness(PHONE, &dir, store);
    settle(&mut h, "the demo devices", |h| has(h, "Demo 16S pack"));
    h.get_by_label("CONNECT").click();
    settle(&mut h, "the pack", |h| has(h, "CHARGING"));
    h.get_by_label("CHARGING").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("CHARGING").click();
    settle(&mut h, "charging off", |h| {
        h.state().reading().and_then(|s| s.switch("charging")) == Some(false)
    });
    let path = dir.join("logs").join("battery-control.log");
    let mut log = String::new();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        log = std::fs::read_to_string(&path).unwrap_or_default();
        if log.contains("control: device=DEMO-0001") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    save(&mut h, "walk-phone");
    assert!(
        log.contains("control: device=DEMO-0001"),
        "the control line is missing from {}",
        dir.join("logs").join("battery-control.log").display()
    );
    assert!(log.contains("cmd=toggle charging off"), "{log}");
    assert!(log.contains("allowed_by=TOGGLE_CHARGE"), "{log}");
    assert!(log.contains("reply=acknowledged"), "{log}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_view_is_reachable_at_both_sizes() {
    for (tag, size) in WALKS {
        let dir = sandbox(tag);
        let mut h = harness(size, &dir, Store::in_dir(&dir));
        settle(&mut h, "the demo devices", |h| has(h, "Demo 16S pack"));
        assert!(matches!(h.state().view(), View::Devices | View::Battery));
        let _ = std::fs::remove_dir_all(&dir);
    }
}