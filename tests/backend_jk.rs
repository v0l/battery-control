use async_trait::async_trait;
use battery_control::backends::JkBattery;
use battery_control::{Battery, Capabilities, Command, Error, Reading};
use jk_bms::Transport;
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

mod common;

#[derive(Deserialize)]
struct Fixture {
    info_request: String,
    cell_request: String,
    info: String,
    settings: String,
    cell_charging_on: Frame,
    cell_charging_off: Frame,
    control: Vec<Control>,
    setting: Vec<Setting>,
}

#[derive(Deserialize)]
struct Setting {
    frame: String,
}

#[derive(Deserialize)]
struct Frame {
    frame: String,
}

#[derive(Deserialize)]
struct Control {
    name: String,
    id: String,
    on: bool,
    frame: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/jk_bms/tests/fixtures/jk02_24s_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

type AfterWrite = Vec<(Vec<u8>, Vec<u8>, Vec<Vec<u8>>)>;

struct Fake {
    replies: Vec<(Vec<u8>, Vec<Vec<u8>>)>,
    pending: VecDeque<Vec<u8>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
    after_write: AfterWrite,
}

#[async_trait]
impl Transport for Fake {
    async fn open(&mut self) -> jk_bms::Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> jk_bms::Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> jk_bms::Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        for (frame, request, chunks) in &self.after_write {
            if frame == data {
                for entry in self.replies.iter_mut().filter(|(r, _)| r == request) {
                    entry.1 = chunks.clone();
                }
            }
        }
        for (request, chunks) in &self.replies {
            if request == data {
                self.pending.extend(chunks.clone());
            }
        }
        Ok(data.len())
    }
    async fn read(&mut self, buf: &mut [u8]) -> jk_bms::Result<usize> {
        match self.pending.pop_front() {
            Some(chunk) => {
                buf[..chunk.len()].copy_from_slice(&chunk);
                Ok(chunk.len())
            }
            None => Ok(0),
        }
    }
}

fn chunks(frame: &str) -> Vec<Vec<u8>> {
    bytes(frame).chunks(100).map(|c| c.to_vec()).collect()
}

async fn pack(f: &Fixture) -> (JkBattery, Arc<Mutex<Vec<Vec<u8>>>>) {
    pack_after(f, Vec::new()).await
}

fn cell_frame_with(f: &Fixture, charging: bool, discharging: bool) -> Vec<Vec<u8>> {
    let mut frame = bytes(&f.cell_charging_on.frame);
    frame[166] = charging as u8;
    frame[167] = discharging as u8;
    let sum = frame[..299].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    frame[299] = sum;
    frame.chunks(100).map(|c| c.to_vec()).collect()
}

async fn pack_after(
    f: &Fixture,
    after_write: AfterWrite,
) -> (JkBattery, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let replies = vec![
        (bytes(&f.info_request), chunks(&f.info)),
        (bytes(&f.cell_request), [chunks(&f.cell_charging_on.frame), chunks(&f.settings)].concat()),
    ];
    let t = Fake { replies, pending: VecDeque::new(), writes: writes.clone(), after_write };
    (JkBattery::from_transport("serial", "fixture", Box::new(t)).await.unwrap(), writes)
}

#[tokio::test]
async fn battery_status_matches_the_fixture_exchange() {
    let f = fixture();
    let (mut b, writes) = pack(&f).await;
    let st = b.status().await.unwrap();
    assert_eq!(st.get(Reading::Soc), Some(84.0));
    assert!((st.get(Reading::Voltage).unwrap() - 52.8).abs() < 1e-3);
    assert!((st.get(Reading::Current).unwrap() + 5.0).abs() < 1e-3);
    assert!((st.get(Reading::PowerOut).unwrap() - 264.0).abs() < 0.1);
    assert_eq!(st.get(Reading::Cycles), Some(42.0));
    assert_eq!(st.cells.len(), 16);
    assert!((st.cells[0].voltage.unwrap() - 3.3).abs() < 1e-3);
    assert_eq!(st.switch("charging"), Some(true));
    assert_eq!(st.switch("discharging"), Some(true));
    assert!((st.temperature("temp.mosfet").unwrap() - 35.0).abs() < 1e-3);
    assert_eq!(st.alarms, vec!["Cell Undervoltage".to_string()]);
    assert_eq!(b.info().model.as_deref(), Some("JK-B2A16S"));
    assert!(st.setting("max_charge_current").is_some());
    assert_eq!(writes.lock().unwrap()[0], bytes(&f.info_request));
}

#[tokio::test]
async fn mosfet_toggles_write_exactly_the_documented_frames() {
    let f = fixture();
    for c in f.control.iter().filter(|c| c.id == "charging" || c.id == "discharging") {
        let state = (c.id != "charging" || c.on, c.id != "discharging" || c.on);
        let after = vec![(bytes(&c.frame), bytes(&f.cell_request), cell_frame_with(&f, state.0, state.1))];
        let (mut b, writes) = pack_after(&f, after).await;
        b.status().await.unwrap();
        b.execute(Command::Toggle { id: c.id.clone(), on: c.on }).await.unwrap();
        let sent = writes.lock().unwrap();
        assert!(sent.contains(&bytes(&c.frame)), "{}", c.name);
    }
}

#[tokio::test]
async fn mosfet_switch_confirmed_by_the_reply_takes_its_state_from_the_reply() {
    common::capture_log();
    let f = fixture();
    let c = f.control.iter().find(|c| c.name == "charging_off").unwrap();
    let after = vec![(bytes(&c.frame), bytes(&f.cell_request), chunks(&f.cell_charging_off.frame))];
    let (mut b, _) = pack_after(&f, after).await;
    b.status().await.unwrap();
    b.execute(Command::Toggle { id: "charging".into(), on: false }).await.unwrap();
    let lines = common::control_lines("toggle charging off");
    assert!(lines.iter().any(|l| l.contains("reply=acknowledged")), "{lines:?}");
    let st = b.status().await.unwrap();
    assert_eq!(st.switch("charging"), Some(false));
}

#[tokio::test]
async fn mosfet_switch_the_device_ignores_is_not_confirmed_and_state_is_unchanged() {
    common::capture_log();
    let f = fixture();
    let (mut b, _) = pack(&f).await;
    b.status().await.unwrap();
    let err = b.execute(Command::Toggle { id: "charging".into(), on: false }).await.unwrap_err();
    assert!(matches!(err, Error::NotConfirmed { .. }), "{err:?}");
    let lines = common::control_lines("toggle charging off");
    assert!(lines.iter().any(|l| l.contains("not confirmed")), "{lines:?}");
    let st = b.status().await.unwrap();
    assert_eq!(st.switch("charging"), Some(true));
}

#[tokio::test]
async fn mosfet_switch_with_a_corrupted_reply_is_an_error_never_ok() {
    let f = fixture();
    let c = f.control.iter().find(|c| c.name == "charging_off").unwrap();
    let mut bad = bytes(&f.cell_charging_off.frame);
    bad[200] ^= 0x01;
    let chunks_bad: Vec<Vec<u8>> = bad.chunks(100).map(|c| c.to_vec()).collect();
    let after = vec![(bytes(&c.frame), bytes(&f.cell_request), chunks_bad)];
    let (mut b, _) = pack_after(&f, after).await;
    b.status().await.unwrap();
    let res = b.execute(Command::Toggle { id: "charging".into(), on: false }).await;
    assert!(res.is_err(), "{res:?}");
}

#[tokio::test]
async fn balancer_toggle_writes_the_documented_frame() {
    let f = fixture();
    let c = f.control.iter().find(|c| c.id == "balancer").unwrap();
    let mut settings = bytes(&f.settings);
    settings[126] = c.on as u8;
    settings[299] = settings[..299].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    let reply: Vec<Vec<u8>> = [chunks(&f.cell_charging_on.frame), settings.chunks(100).map(|c| c.to_vec()).collect()].concat();
    let (mut b, writes) = pack_after(&f, vec![(bytes(&c.frame), bytes(&f.cell_request), reply)]).await;
    b.status().await.unwrap();
    b.execute(Command::Toggle { id: "balancer".into(), on: c.on }).await.unwrap();
    assert!(writes.lock().unwrap().contains(&bytes(&c.frame)));
}

#[tokio::test]
async fn numeric_setting_writes_the_documented_frame() {
    let f = fixture();
    let (mut b, writes) = pack(&f).await;
    b.status().await.unwrap();
    b.execute(Command::Set { id: "max_charge_current".into(), value: "50.0".into() }).await.unwrap();
    let want = bytes(&f.setting[0].frame);
    assert_eq!(writes.lock().unwrap().last().unwrap(), &want);
}

#[tokio::test]
async fn unknown_setting_is_an_error_and_writes_nothing() {
    let f = fixture();
    let (mut b, writes) = pack(&f).await;
    b.status().await.unwrap();
    let before = writes.lock().unwrap().len();
    assert!(b.execute(Command::Set { id: "no_such_setting".into(), value: "1".into() }).await.is_err());
    assert!(b.execute(Command::Toggle { id: "no_such_switch".into(), on: true }).await.is_err());
    assert_eq!(writes.lock().unwrap().len(), before);
}

#[tokio::test]
async fn capability_list_matches_the_commands_the_backend_accepts() {
    let f = fixture();
    let (b, _) = pack(&f).await;
    let caps = b.capabilities();
    assert!(caps.contains(
        Capabilities::TOGGLE_CHARGE | Capabilities::TOGGLE_DISCHARGE | Capabilities::TOGGLE_BALANCER
    ));
    assert!(!caps.contains(Capabilities::SET_CHARGE_LIMIT));
}
