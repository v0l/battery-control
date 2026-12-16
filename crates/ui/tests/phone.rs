use battery_control_ui::App;
use battery_control_ui::app::View;
use battery_control_ui::platform::{Os, Platform, Radio};
use battery_control_ui::prefs::Store;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PHONE: egui::Vec2 = egui::vec2(390.0, 844.0);
const WIDE_PHONE: egui::Vec2 = egui::vec2(412.0, 900.0);
const TABLET: egui::Vec2 = egui::vec2(800.0, 1280.0);
const DESKTOP: egui::Vec2 = egui::vec2(1280.0, 800.0);

struct Phone(Radio);

struct Iphone(Radio);

impl Platform for Iphone {
    fn os(&self) -> Os {
        Os::Ios
    }

    fn bluetooth(&self) -> Radio {
        self.0
    }

    fn system_serial(&self) -> bool {
        false
    }

    fn insets(&self) -> [f32; 4] {
        [62.0, 0.0, 34.0, 0.0]
    }
}

impl Platform for Phone {
    fn bluetooth(&self) -> Radio {
        self.0
    }

    fn usb_host(&self) -> bool {
        true
    }

    fn system_serial(&self) -> bool {
        false
    }

    fn insets(&self) -> [f32; 4] {
        [24.0, 0.0, 16.0, 0.0]
    }
}

fn sandbox(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bc-phone-{}-{}-{}",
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

fn harness(size: egui::Vec2, demo: bool, radio: Radio) -> Harness<'static, App> {
    let dir = sandbox("harness");
    Harness::builder().with_size(size).build_ui_state(
        |ui, app: &mut App| {
            if ui.ctx().cumulative_frame_nr() == 0 {
                egui_bench::install(ui.ctx());
            }
            app.show(ui);
        },
        App::build(egui::Context::default(), demo, Arc::new(Phone(radio)), Store::in_dir(&dir))
            .unwrap(),
    )
}

fn labels(h: &Harness<'static, App>) -> Vec<String> {
    h.root().children_recursive().filter_map(|n| n.accesskit_node().label()).collect()
}

fn settle(h: &mut Harness<'static, App>, what: &str, until: impl Fn(&Harness<'static, App>) -> bool) {
    let started = Instant::now();
    while !until(h) {
        if started.elapsed() > Duration::from_secs(10) {
            panic!("never got to {what}; the screen shows {:?}", labels(h));
        }
        std::thread::sleep(Duration::from_millis(30));
        h.run_steps(2);
    }
    h.run_steps(2);
}

fn has(h: &Harness<'static, App>, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

fn charging(h: &Harness<'static, App>) -> Option<bool> {
    h.state().reading()?.switches.iter().find(|s| s.id == "charging").map(|s| s.on)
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

fn walk(size: egui::Vec2) {
    let mut h = harness(size, true, Radio::Ready);
    settle(&mut h, "the demo devices", |h| has(h, "Demo 16S pack") && has(h, "Demo power station"));
    assert_eq!(h.state().view(), View::Devices);
    assert!(!has(&h, "CHARGING"), "a phone shows the device list on its own");
    nothing_past_the_edge(&h, size);
    h.get_by_label("CONNECT").click();
    settle(&mut h, "the pack's cells", |h| charging(h).is_some() && has(h, "CHARGING"));
    assert_eq!(h.state().view(), View::Battery);
    assert_eq!(h.state().reading().unwrap().cells.len(), 16);
    nothing_past_the_edge(&h, size);
    h.get_by_label("CHARGING").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("CHARGING").click();
    settle(&mut h, "charging switched off", |h| charging(h) == Some(false));
    h.get_by_label("DEVICES").click();
    h.run_steps(2);
    assert_eq!(h.state().view(), View::Devices);
    assert!(has(&h, "DISCONNECT"));
    assert!(has(&h, "BATTERY"));
}

#[test]
fn phone_walks_from_devices_to_a_battery_and_flips_charging() {
    walk(PHONE);
}

#[test]
fn wide_phone_walks_from_devices_to_a_battery_and_flips_charging() {
    walk(WIDE_PHONE);
}

#[test]
fn back_returns_from_the_battery_to_the_devices() {
    let mut h = harness(PHONE, true, Radio::Ready);
    settle(&mut h, "the demo devices", |h| has(h, "Demo 16S pack"));
    h.get_by_label("CONNECT").click();
    settle(&mut h, "the battery", |h| charging(h).is_some());
    h.key_press(egui::Key::BrowserBack);
    h.run_steps(2);
    assert_eq!(h.state().view(), View::Devices);
}

#[test]
fn tablet_and_desktop_show_devices_beside_the_battery() {
    for size in [TABLET, DESKTOP] {
        let mut h = harness(size, true, Radio::Ready);
        settle(&mut h, "devices and battery side by side", |h| {
            has(h, "Demo 16S pack") && has(h, "CHARGING")
        });
        nothing_past_the_edge(&h, size);
    }
}

#[test]
fn refused_bluetooth_explains_itself_and_offers_to_ask_again() {
    let mut h = harness(PHONE, false, Radio::Denied);
    settle(&mut h, "the end of the scan", |h| !h.state().scanning());
    assert_eq!(h.state().radio(), Radio::Denied);
    assert!(has(&h, "ALLOW BLUETOOTH"));
    nothing_past_the_edge(&h, PHONE);
}

#[test]
fn a_phone_without_bluetooth_still_offers_usb_and_the_demo() {
    let mut h = harness(PHONE, false, Radio::Missing);
    settle(&mut h, "the end of the scan", |h| !h.state().scanning());
    assert_eq!(h.state().radio(), Radio::Missing);
    assert!(!has(&h, "ALLOW BLUETOOTH"));
    assert!(has(&h, "look for usb serial adapters"));
    assert!(has(&h, "show demo devices"));
}

fn an_iphone(size: egui::Vec2, radio: Radio) -> Harness<'static, App> {
    let dir = sandbox("iphone");
    Harness::builder().with_size(size).build_ui_state(
        |ui, app: &mut App| {
            if ui.ctx().cumulative_frame_nr() == 0 {
                egui_bench::install(ui.ctx());
            }
            app.show(ui);
        },
        App::build(egui::Context::default(), false, Arc::new(Iphone(radio)), Store::in_dir(&dir))
            .unwrap(),
    )
}

#[test]
fn an_iphone_hides_serial_and_sends_a_refusal_to_settings() {
    let size = egui::vec2(440.0, 956.0);
    let mut h = an_iphone(size, Radio::Blocked);
    settle(&mut h, "the end of the scan", |h| !h.state().scanning());
    assert!(has(&h, "OPEN SETTINGS"));
    assert!(!has(&h, "serial"));
    assert!(!has(&h, "Android"));
    assert!(has(&h, "show demo devices"));
    nothing_past_the_edge(&h, size);
}

#[test]
fn an_iphone_still_asking_for_bluetooth_shows_no_card() {
    let mut h = an_iphone(PHONE, Radio::Asking);
    settle(&mut h, "the end of the scan", |h| !h.state().scanning());
    assert!(!has(&h, "BLUETOOTH"));
}
