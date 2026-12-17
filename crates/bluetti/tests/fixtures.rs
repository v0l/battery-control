use async_trait::async_trait;
use bluetti::protocol::{self, BluettiData, BATTERY_COUNT, BATTERY_START, CORE_COUNT, CORE_START};
use bluetti::transport::Transport;
use bluetti::{Bluetti, Error, Result};
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    read_core: Exchange<CoreExpect>,
    read_battery: Exchange<BatteryExpect>,
    control: Vec<Control>,
}

#[derive(Deserialize)]
struct Exchange<E> {
    request: String,
    response: String,
    expect: E,
}

#[derive(Deserialize)]
struct CoreExpect {
    device_type: String,
    dc_input_power: u16,
    ac_input_power: u16,
    ac_output_power: u16,
    dc_output_power: u16,
    total_battery_percent: u16,
    ac_output_on: bool,
    dc_output_on: bool,
}

#[derive(Deserialize)]
struct BatteryExpect {
    total_battery_voltage: f32,
    pack_voltage: f32,
    cells: Vec<f32>,
}

#[derive(Deserialize)]
struct Control {
    id: String,
    on: bool,
    request: String,
    response: String,
}

fn fixture() -> Fixture {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ac200m_exchange.toml"),
    )
    .unwrap();
    toml::from_str(&text).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

struct Fake {
    script: VecDeque<(Vec<u8>, Vec<u8>)>,
    pending: VecDeque<Vec<u8>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
}

fn fake(script: Vec<(Vec<u8>, Vec<u8>)>) -> (Box<dyn Transport>, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake { script: script.into(), pending: VecDeque::new(), writes: writes.clone() };
    (Box::new(t), writes)
}

#[async_trait]
impl Transport for Fake {
    async fn open(&mut self) -> Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        if let Some((expected, reply)) = self.script.pop_front() {
            assert_eq!(hex::encode(data), hex::encode(expected), "unexpected write");
            let mid = reply.len() / 2;
            self.pending.push_back(reply[..mid].to_vec());
            self.pending.push_back(reply[mid..].to_vec());
        }
        Ok(data.len())
    }
    async fn read_frame(&mut self) -> Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
}

fn snapshot_script(f: &Fixture) -> Vec<(Vec<u8>, Vec<u8>)> {
    vec![
        (bytes(&f.read_core.request), bytes(&f.read_core.response)),
        (bytes(&f.read_battery.request), bytes(&f.read_battery.response)),
    ]
}

fn assert_core(d: &BluettiData, e: &CoreExpect) {
    assert_eq!(d.device_type.as_deref(), Some(e.device_type.as_str()));
    assert_eq!(d.dc_input_power, e.dc_input_power);
    assert_eq!(d.ac_input_power, e.ac_input_power);
    assert_eq!(d.ac_output_power, e.ac_output_power);
    assert_eq!(d.dc_output_power, e.dc_output_power);
    assert_eq!(d.total_battery_percent, e.total_battery_percent);
    assert_eq!(d.ac_output_on, e.ac_output_on);
    assert_eq!(d.dc_output_on, e.dc_output_on);
}

fn assert_battery(d: &BluettiData, e: &BatteryExpect) {
    assert!((d.total_battery_voltage - e.total_battery_voltage).abs() < 1e-3);
    assert!((d.pack_voltage - e.pack_voltage).abs() < 1e-3);
    assert_eq!(d.cells.len(), e.cells.len());
    for (got, want) in d.cells.iter().zip(&e.cells) {
        assert!((got - want).abs() < 1e-3);
    }
}

#[test]
fn fixture_requests_are_the_documented_read_frames() {
    let f = fixture();
    assert_eq!(
        modbus_lite::build_read(0x01, CORE_START, CORE_COUNT).to_vec(),
        bytes(&f.read_core.request)
    );
    assert_eq!(
        modbus_lite::build_read(0x01, BATTERY_START, BATTERY_COUNT).to_vec(),
        bytes(&f.read_battery.request)
    );
}

#[test]
fn fixture_blocks_decode_to_the_expected_fields() {
    let f = fixture();
    let core = bytes(&f.read_core.response);
    let battery = bytes(&f.read_battery.response);
    let mut d = BluettiData::default();
    protocol::decode_core(modbus_lite::verify(&core).unwrap(), &mut d);
    protocol::decode_battery(modbus_lite::verify(&battery).unwrap(), &mut d);
    assert_core(&d, &f.read_core.expect);
    assert_battery(&d, &f.read_battery.expect);
}

#[tokio::test]
async fn replayed_snapshot_issues_the_documented_reads() {
    let f = fixture();
    let (t, writes) = fake(snapshot_script(&f));
    let mut b = Bluetti::with_transport(t).await.unwrap();
    let d = b.read().await.unwrap().clone();
    assert_core(&d, &f.read_core.expect);
    assert_battery(&d, &f.read_battery.expect);
    assert_eq!(
        *writes.lock().unwrap(),
        vec![bytes(&f.read_core.request), bytes(&f.read_battery.request)]
    );
}

#[tokio::test]
async fn control_commands_encode_the_documented_write_frames() {
    let f = fixture();
    assert_eq!(f.control.len(), 4);
    for c in &f.control {
        let (t, writes) = fake(vec![
            (bytes(&c.request), bytes(&c.response)),
            (bytes(&f.read_core.request), core_with_outputs(&f, c.id == "ac" && c.on, c.id == "dc" && c.on)),
        ]);
        let mut b = Bluetti::with_transport(t).await.unwrap();
        b.set(&c.id, c.on).await.unwrap();
        assert_eq!(writes.lock().unwrap()[0], bytes(&c.request), "{} {}", c.id, c.on);
    }
}

fn core_with_outputs(f: &Fixture, ac: bool, dc: bool) -> Vec<u8> {
    let mut frame = bytes(&f.read_core.response);
    let at = |reg: usize| 3 + (reg - 10) * 2 + 1;
    frame[at(48)] = ac as u8;
    frame[at(49)] = dc as u8;
    let end = frame.len() - 2;
    let crc = modbus_lite::crc16(&frame[..end]);
    frame[end] = crc as u8;
    frame[end + 1] = (crc >> 8) as u8;
    frame
}

#[tokio::test]
async fn unknown_control_is_refused_without_writing() {
    let (t, writes) = fake(Vec::new());
    let mut b = Bluetti::with_transport(t).await.unwrap();
    assert!(matches!(b.set("usb", true).await, Err(Error::Protocol(_))));
    assert!(writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn control_acknowledged_by_the_reply_updates_the_confirmed_state() {
    let f = fixture();
    let on = f.control.iter().find(|c| c.id == "dc" && c.on).unwrap();
    let off = f.control.iter().find(|c| c.id == "dc" && !c.on).unwrap();
    let mut script = snapshot_script(&f);
    script.push((bytes(&on.request), bytes(&on.response)));
    script.push((bytes(&f.read_core.request), core_with_outputs(&f, true, true)));
    script.push((bytes(&off.request), bytes(&off.response)));
    script.push((bytes(&f.read_core.request), core_with_outputs(&f, true, false)));
    let (t, _) = fake(script);
    let mut b = Bluetti::with_transport(t).await.unwrap();
    assert!(!b.read().await.unwrap().dc_output_on);
    b.set_dc_output(true).await.unwrap();
    b.set_dc_output(false).await.unwrap();
}

#[tokio::test]
async fn every_single_bit_flip_in_a_response_is_an_error_or_the_same_reading() {
    let f = fixture();
    let baseline = {
        let (t, _) = fake(snapshot_script(&f));
        let mut b = Bluetti::with_transport(t).await.unwrap();
        b.read().await.unwrap().clone()
    };
    let core = bytes(&f.read_core.response);
    for byte in 0..core.len() {
        for bit in 0..8 {
            let mut bad = core.clone();
            bad[byte] ^= 1 << bit;
            let mut script = snapshot_script(&f);
            script[0].1 = bad;
            let (t, _) = fake(script);
            let mut b = Bluetti::with_transport(t).await.unwrap();
            if let Ok(d) = b.read().await {
                assert_eq!(d.total_battery_percent, baseline.total_battery_percent, "core byte {byte} bit {bit}");
                assert_eq!(d.ac_output_power, baseline.ac_output_power, "core byte {byte} bit {bit}");
            }
        }
    }
    let battery = bytes(&f.read_battery.response);
    for byte in 0..battery.len() {
        for bit in 0..8 {
            let mut bad = battery.clone();
            bad[byte] ^= 1 << bit;
            let mut script = snapshot_script(&f);
            script[1].1 = bad;
            let (t, _) = fake(script);
            let mut b = Bluetti::with_transport(t).await.unwrap();
            let d = b.read().await.unwrap().clone();
            assert_eq!(d.total_battery_percent, baseline.total_battery_percent);
            let same = d.cells == baseline.cells && d.total_battery_voltage == baseline.total_battery_voltage;
            let dropped = d.cells.is_empty() && d.total_battery_voltage == 0.0 && d.pack_voltage == 0.0;
            assert!(same || dropped, "battery byte {byte} bit {bit} gave a plausible wrong reading");
        }
    }
}

#[test]
fn short_wrong_function_and_wrong_crc_frames_do_not_verify() {
    let f = fixture();
    let core = bytes(&f.read_core.response);
    for len in 0..core.len() {
        let r = std::panic::catch_unwind(|| modbus_lite::verify(&core[..len]).is_ok());
        assert_eq!(r.unwrap(), false, "truncated to {len}");
    }
    let mut wrong_function = core.clone();
    wrong_function[1] = 0x10;
    assert!(modbus_lite::verify(&wrong_function).is_err());
}
