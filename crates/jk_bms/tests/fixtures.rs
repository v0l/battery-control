use async_trait::async_trait;
use jk_bms::protocol::FrameAssembler;
use jk_bms::{
    build_can_setting_write_frame, build_setting_write_frame, get_cell_info_command,
    get_info_command, getdata, JkBms, JkError, MybmmPack, ProtocolVersion, Result, Transport,
};
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    model: String,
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
struct Frame {
    frame: String,
}

#[derive(Deserialize)]
struct Control {
    name: String,
    id: String,
    on: bool,
    frame: String,
    can_frame: String,
}

#[derive(Deserialize)]
struct Setting {
    name: String,
    value: String,
    frame: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/jk02_24s_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

struct Fake {
    replies: VecDeque<(Vec<u8>, Vec<Vec<u8>>)>,
    pending: VecDeque<Vec<u8>>,
    writes: Writes,
}

fn fake(replies: Vec<(Vec<u8>, Vec<Vec<u8>>)>) -> (Box<dyn Transport>, Writes) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake { replies: replies.into(), pending: VecDeque::new(), writes: writes.clone() };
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
        if let Some(pos) = self.replies.iter().position(|(req, _)| req == data) {
            let (_, chunks) = self.replies.remove(pos).unwrap();
            self.pending.extend(chunks);
        }
        Ok(data.len())
    }
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        match self.pending.pop_front() {
            Some(chunk) => {
                buf[..chunk.len()].copy_from_slice(&chunk);
                Ok(chunk.len())
            }
            None => Ok(0),
        }
    }
}

fn fragments(frame: &[u8]) -> Vec<Vec<u8>> {
    frame.chunks(100).map(|c| c.to_vec()).collect()
}

fn snapshot_script(f: &Fixture) -> Vec<(Vec<u8>, Vec<Vec<u8>>)> {
    vec![
        (bytes(&f.info_request), fragments(&bytes(&f.info))),
        (bytes(&f.cell_request), fragments(&bytes(&f.cell_charging_on.frame))),
    ]
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn assert_cells(p: &MybmmPack) {
    assert_eq!(p.cells, 16);
    for i in 0..16 {
        assert!(close(p.cellvolt[i], (3300 + 2 * i) as f32 / 1000.0));
        assert!(close(p.cellres[i], (60 + i) as f32 / 1000.0));
    }
}

fn assert_live(p: &MybmmPack, charging: bool, soc: f32, current: f32) {
    assert_cells(p);
    assert!(close(p.voltage, 52.8));
    assert!(close(p.current, current));
    assert!(close(p.soc, soc));
    assert_eq!(p.ntemps, 2);
    assert!(close(p.temps[0], 25.0));
    assert!(close(p.temps[1], 26.5));
    assert!(close(p.power_tube_temp, 35.0));
    assert_eq!(p.error_bitmask, 0x0008);
    assert!(close(p.capacity_remaining, 100.0));
    assert!(close(p.total_battery_capacity, 300.0));
    assert_eq!(p.charging_cycles, 42);
    assert!(close(p.soh, 99.0));
    assert_eq!(p.charging, charging);
    assert!(p.discharging);
    assert!(p.balancing);
}

#[test]
fn request_commands_match_the_fixture() {
    let f = fixture();
    assert_eq!(get_info_command().to_vec(), bytes(&f.info_request));
    assert_eq!(get_cell_info_command().to_vec(), bytes(&f.cell_request));
}

#[test]
fn fixture_frames_decode_to_the_expected_fields() {
    let f = fixture();
    let mut pack = MybmmPack::new("fixture");
    assert!(getdata(&mut pack, &bytes(&f.info)).got_info);
    assert_eq!(pack.model, f.model);
    assert_eq!(pack.hwvers, "10.XW");
    assert_eq!(pack.swvers, "10.07");
    assert_eq!(pack.protocol_version, ProtocolVersion::Jk02_24S);
    assert!(getdata(&mut pack, &bytes(&f.cell_charging_on.frame)).got_volts);
    assert_live(&pack, true, 84.0, -5.0);
    assert!(getdata(&mut pack, &bytes(&f.cell_charging_off.frame)).got_volts);
    assert_live(&pack, false, 83.0, 0.0);
    assert!(getdata(&mut pack, &bytes(&f.settings)).got_res);
    let s = pack.settings.unwrap();
    assert!(close(s.cell_uvp, 2.8));
    assert!(close(s.cell_ovp, 3.65));
    assert!(close(s.max_charge_current, 50.0));
    assert!(close(s.max_discharge_current, 100.0));
    assert!(close(s.charge_utp, -20.0));
    assert_eq!(s.cell_count, 16);
    assert!(s.charging_switch && s.discharging_switch && s.balancer_switch);
    assert!(close(s.total_battery_capacity, 310.0));
}

#[test]
fn control_commands_encode_to_the_documented_write_frames() {
    let f = fixture();
    assert_eq!(f.control.len(), 4);
    for c in &f.control {
        let value = if c.on { "on" } else { "off" };
        let frame = build_setting_write_frame(&c.id, value, ProtocolVersion::Jk02_24S).unwrap();
        assert_eq!(hex::encode(frame), c.frame, "{}", c.name);
        let can = build_can_setting_write_frame(&c.id, value, ProtocolVersion::Jk02_24S).unwrap();
        assert_eq!(hex::encode(can), c.can_frame, "{}", c.name);
    }
    for s in &f.setting {
        let frame = build_setting_write_frame(&s.name, &s.value, ProtocolVersion::Jk02_24S).unwrap();
        assert_eq!(hex::encode(frame), s.frame, "{}", s.name);
    }
}

#[test]
fn unsupported_or_unknown_settings_build_no_frame() {
    assert!(build_setting_write_frame("discharge_utp", "-20", ProtocolVersion::Jk02_24S).is_none());
    assert!(build_setting_write_frame("no_such_setting", "1", ProtocolVersion::Jk02_24S).is_none());
    assert!(build_setting_write_frame("max_charge_current", "abc", ProtocolVersion::Jk02_24S).is_none());
}

#[tokio::test]
async fn replayed_exchange_reads_the_pack_and_sends_the_documented_requests() {
    let f = fixture();
    let (t, writes) = fake(snapshot_script(&f));
    let mut bms = JkBms::open("serial", "fixture", t).await.unwrap();
    let pack = bms.read().await.unwrap().clone();
    assert_eq!(pack.model, f.model);
    assert_live(&pack, true, 84.0, -5.0);
    let writes = writes.lock().unwrap().clone();
    assert_eq!(writes[0], bytes(&f.info_request));
    assert_eq!(writes[1], bytes(&f.cell_request));
}

#[tokio::test]
async fn set_writes_the_documented_frame_after_reading_the_protocol_version() {
    let f = fixture();
    for c in &f.control {
        let (t, writes) = fake(snapshot_script(&f));
        let mut bms = JkBms::open("serial", "fixture", t).await.unwrap();
        bms.set(&c.id, if c.on { "on" } else { "off" }).await.unwrap();
        assert_eq!(writes.lock().unwrap().last().unwrap(), &bytes(&c.frame), "{}", c.name);
    }
}

#[tokio::test]
async fn set_refuses_an_unknown_setting_without_writing_a_frame() {
    let f = fixture();
    let (t, writes) = fake(snapshot_script(&f));
    let mut bms = JkBms::open("serial", "fixture", t).await.unwrap();
    bms.read().await.unwrap();
    let before = writes.lock().unwrap().len();
    assert!(bms.set("no_such_setting", "1").await.is_err());
    assert_eq!(writes.lock().unwrap().len(), before);
}

#[test]
fn every_single_bit_flip_in_a_cell_frame_is_rejected() {
    let f = fixture();
    let good = bytes(&f.cell_charging_on.frame);
    for byte in 0..good.len() {
        for bit in 0..8 {
            let mut bad = good.clone();
            bad[byte] ^= 1 << bit;
            let mut pack = MybmmPack::new("fixture");
            let flags = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| getdata(&mut pack, &bad)))
                .unwrap_or_else(|_| panic!("panic at byte {byte} bit {bit}"));
            if flags.got_volts {
                assert_live(&pack, true, 84.0, -5.0);
            }
        }
    }
}

#[test]
fn every_single_bit_flip_in_the_assembler_is_rejected_or_the_same_frame() {
    let f = fixture();
    let good = bytes(&f.cell_charging_on.frame);
    for byte in 0..good.len() {
        for bit in 0..8 {
            let mut bad = good.clone();
            bad[byte] ^= 1 << bit;
            let mut asm = FrameAssembler::new();
            let mut pack = MybmmPack::new("fixture");
            for chunk in bad.chunks(20) {
                asm.feed_and_decode(&mut pack, chunk);
            }
            if pack.cells > 0 {
                assert_live(&pack, true, 84.0, -5.0);
            }
        }
    }
}

#[test]
fn truncated_frames_never_decode() {
    let f = fixture();
    let good = bytes(&f.cell_charging_on.frame);
    for len in 0..good.len() {
        let mut pack = MybmmPack::new("fixture");
        assert!(!getdata(&mut pack, &good[..len]).got_volts, "truncated to {len}");
        let mut asm = FrameAssembler::new();
        assert!(asm.feed_and_decode(&mut pack, &good[..len]).is_none(), "assembler cut to {len}");
    }
}

#[tokio::test]
async fn silent_device_is_an_error_not_a_reading() {
    let (t, _) = fake(Vec::new());
    let mut bms = JkBms::open("serial", "fixture", t).await.unwrap();
    let err = bms.next_update(std::time::Duration::from_millis(30)).await.unwrap_err();
    assert!(matches!(err, JkError::Timeout));
}
