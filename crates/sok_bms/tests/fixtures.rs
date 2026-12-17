use async_trait::async_trait;
use serde::Deserialize;
use sok_bms::data::{SokData, Variant};
use sok_bms::transport::Transport;
use sok_bms::{abc, ee, Result, SokBms};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    abc: Abc,
    ee: Ee,
}

#[derive(Deserialize)]
struct Abc {
    request: String,
    response: String,
    expect: AbcExpect,
}

#[derive(Deserialize)]
struct AbcExpect {
    voltage: f32,
    current: f32,
    soc: u16,
    capacity: f32,
    remaining: f32,
    cells: Vec<f32>,
    temps: Vec<f32>,
    model: String,
    serial: String,
}

#[derive(Deserialize)]
struct Ee {
    info_request: String,
    detail_request: String,
    info: String,
    temp: String,
    capacity: String,
    cells: String,
    expect: EeExpect,
}

#[derive(Deserialize)]
struct EeExpect {
    current: f32,
    cycles: u16,
    soc: u16,
    temperature: f32,
    capacity: f32,
    cells: Vec<f32>,
    voltage: f32,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pack_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

type ScriptStep = (Vec<u8>, Vec<Vec<u8>>);
type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

struct Fake {
    variant: Variant,
    script: VecDeque<ScriptStep>,
    pending: VecDeque<Vec<u8>>,
    writes: Writes,
}

fn fake(variant: Variant, script: Vec<ScriptStep>) -> (Box<dyn Transport>, Writes) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake { variant, script: script.into(), pending: VecDeque::new(), writes: writes.clone() };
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
        if let Some((expected, frames)) = self.script.pop_front() {
            assert_eq!(hex::encode(data), hex::encode(expected), "unexpected write");
            self.pending.extend(frames);
        }
        Ok(data.len())
    }
    async fn read_frame(&mut self) -> Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
    fn variant(&self) -> Variant {
        self.variant
    }
}

fn split(frame: &[u8]) -> Vec<Vec<u8>> {
    let mid = frame.len() / 2;
    vec![frame[..mid].to_vec(), frame[mid..].to_vec()]
}

fn abc_script(f: &Fixture) -> Vec<(Vec<u8>, Vec<Vec<u8>>)> {
    vec![(bytes(&f.abc.request), split(&bytes(&f.abc.response)))]
}

fn ee_script(f: &Fixture) -> Vec<(Vec<u8>, Vec<Vec<u8>>)> {
    vec![
        (bytes(&f.ee.info_request), vec![bytes(&f.ee.info), bytes(&f.ee.temp)]),
        (bytes(&f.ee.detail_request), vec![bytes(&f.ee.capacity), bytes(&f.ee.cells)]),
    ]
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn all_close(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| close(*x, *y))
}

fn assert_abc(d: &SokData, e: &AbcExpect) {
    assert!(close(d.voltage, e.voltage));
    assert!(close(d.current, e.current));
    assert_eq!(d.soc, e.soc);
    assert!(close(d.capacity, e.capacity));
    assert!(close(d.remaining.unwrap(), e.remaining));
    assert!(all_close(&d.cells, &e.cells));
    assert!(all_close(&d.temps, &e.temps));
    assert_eq!(d.model.as_deref(), Some(e.model.as_str()));
    assert_eq!(d.serial.as_deref(), Some(e.serial.as_str()));
}

fn assert_ee(d: &SokData, e: &EeExpect) {
    assert!(close(d.current, e.current));
    assert_eq!(d.cycles, Some(e.cycles));
    assert_eq!(d.soc, e.soc);
    assert!(close(d.temperature, e.temperature));
    assert!(close(d.capacity, e.capacity));
    assert!(all_close(&d.cells, &e.cells));
    assert!((d.voltage - e.voltage).abs() < 1e-2);
}

#[test]
fn fixture_requests_are_the_documented_frames() {
    let f = fixture();
    assert_eq!(abc::build_read(abc::TELEMETRY_START, abc::TELEMETRY_COUNT).to_vec(), bytes(&f.abc.request));
    assert_eq!(ee::command(ee::CMD_INFO).to_vec(), bytes(&f.ee.info_request));
    assert_eq!(ee::command(ee::CMD_DETAIL).to_vec(), bytes(&f.ee.detail_request));
}

#[test]
fn fixture_frames_decode_to_the_expected_fields() {
    let f = fixture();
    let regs = abc::parse_response(&bytes(&f.abc.response), abc::TELEMETRY_START).unwrap();
    assert_abc(&abc::decode_telemetry(&regs), &f.abc.expect);
    let d = ee::from_frames(&bytes(&f.ee.info), &bytes(&f.ee.temp), &bytes(&f.ee.capacity), &bytes(&f.ee.cells)).unwrap();
    assert_ee(&d, &f.ee.expect);
}

#[tokio::test]
async fn replayed_abc_exchange_issues_the_documented_read() {
    let f = fixture();
    let (t, writes) = fake(Variant::Abc, abc_script(&f));
    let mut bms = SokBms::with_transport(t).await.unwrap();
    assert_abc(&bms.read().await.unwrap().clone(), &f.abc.expect);
    assert_eq!(*writes.lock().unwrap(), vec![bytes(&f.abc.request)]);
}

#[tokio::test]
async fn replayed_ee_exchange_issues_the_documented_commands() {
    let f = fixture();
    let (t, writes) = fake(Variant::Ee, ee_script(&f));
    let mut bms = SokBms::with_transport(t).await.unwrap();
    assert_ee(&bms.read().await.unwrap().clone(), &f.ee.expect);
    assert_eq!(*writes.lock().unwrap(), vec![bytes(&f.ee.info_request), bytes(&f.ee.detail_request)]);
}

#[tokio::test]
async fn every_single_bit_flip_in_the_abc_response_is_an_error_or_the_same_reading() {
    let f = fixture();
    let good = bytes(&f.abc.response);
    for byte in 0..good.len() {
        for bit in 0..8 {
            let mut bad = good.clone();
            bad[byte] ^= 1 << bit;
            let (t, _) = fake(Variant::Abc, vec![(bytes(&f.abc.request), split(&bad))]);
            let mut bms = SokBms::with_transport(t).await.unwrap();
            if let Ok(d) = bms.read().await {
                assert_abc(d, &f.abc.expect);
            }
        }
    }
}

#[tokio::test]
async fn abc_truncated_frames_are_errors_at_every_length() {
    let f = fixture();
    let good = bytes(&f.abc.response);
    for len in 0..good.len() {
        let (t, _) = fake(Variant::Abc, vec![(bytes(&f.abc.request), vec![good[..len].to_vec()])]);
        let mut bms = SokBms::with_transport(t).await.unwrap();
        assert!(bms.read().await.is_err(), "truncated to {len}");
    }
}

#[tokio::test]
async fn abc_exception_reply_is_an_error() {
    let f = fixture();
    let mut exception = vec![abc::UNIT, 0x83, 0x02];
    let crc = abc::crc16(&exception);
    exception.extend([crc as u8, (crc >> 8) as u8]);
    let (t, _) = fake(Variant::Abc, vec![(bytes(&f.abc.request), vec![exception])]);
    let mut bms = SokBms::with_transport(t).await.unwrap();
    assert!(bms.read().await.is_err());
}

#[tokio::test]
async fn ee_missing_or_short_frames_are_errors_and_never_panic() {
    let f = fixture();
    for dropped in 0..4 {
        let mut s = ee_script(&f);
        let (group, index) = (dropped / 2, dropped % 2);
        s[group].1.remove(index);
        let (t, _) = fake(Variant::Ee, s);
        let mut bms = SokBms::with_transport(t).await.unwrap();
        assert!(bms.read().await.is_err(), "frame {dropped} dropped");
    }
    for len in 2..20 {
        let mut s = ee_script(&f);
        s[0].1[0].truncate(len);
        let (t, _) = fake(Variant::Ee, s);
        let mut bms = SokBms::with_transport(t).await.unwrap();
        assert!(bms.read().await.is_err(), "info frame cut to {len}");
    }
}
