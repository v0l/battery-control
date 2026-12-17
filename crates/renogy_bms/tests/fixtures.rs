use async_trait::async_trait;
use renogy_bms::protocol::{self, RenogyData, DEFAULT_UNIT, SECTIONS};
use renogy_bms::transport::Transport;
use renogy_bms::{RenogyBms, Result};
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    unit: u8,
    section: Vec<Section>,
    expect: Expect,
}

#[derive(Deserialize, Clone)]
struct Section {
    request: String,
    response: String,
}

#[derive(Deserialize)]
struct Expect {
    cells: Vec<f32>,
    temps: Vec<f32>,
    current: f32,
    voltage: f32,
    remaining_ah: f32,
    capacity_ah: f32,
    soc: f32,
    model: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rbt100_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

struct Fake {
    script: VecDeque<(Vec<u8>, Vec<u8>)>,
    pending: VecDeque<Vec<u8>>,
    writes: Writes,
}

fn fake(script: Vec<(Vec<u8>, Vec<u8>)>) -> (Box<dyn Transport>, Writes) {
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

fn script(f: &Fixture) -> Vec<(Vec<u8>, Vec<u8>)> {
    f.section.iter().map(|s| (bytes(&s.request), bytes(&s.response))).collect()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn all_close(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| close(*x, *y))
}

fn assert_expected(d: &RenogyData, e: &Expect) {
    assert!(all_close(&d.cells, &e.cells));
    assert!(all_close(&d.temps, &e.temps));
    assert!(close(d.current, e.current));
    assert!(close(d.voltage, e.voltage));
    assert!(close(d.remaining_ah, e.remaining_ah));
    assert!(close(d.capacity_ah, e.capacity_ah));
    assert!((d.soc - e.soc).abs() < 1e-2);
    assert_eq!(d.model.as_deref(), Some(e.model.as_str()));
}

#[test]
fn fixture_requests_are_the_documented_read_frames() {
    let f = fixture();
    assert_eq!(f.unit, DEFAULT_UNIT);
    assert_eq!(f.section.len(), SECTIONS.len());
    for (s, &(reg, words)) in f.section.iter().zip(SECTIONS.iter()) {
        assert_eq!(modbus_lite::build_read(f.unit, reg, words).to_vec(), bytes(&s.request));
    }
}

#[test]
fn fixture_sections_decode_to_the_expected_fields() {
    let f = fixture();
    let body = |i: usize| bytes(&f.section[i].response);
    let (current, voltage, remaining, capacity) = protocol::parse_info(modbus_lite::verify(&body(2)).unwrap());
    let mut d = RenogyData {
        cells: protocol::parse_cells(modbus_lite::verify(&body(0)).unwrap()),
        temps: protocol::parse_temps(modbus_lite::verify(&body(1)).unwrap()),
        ..Default::default()
    };
    d.current = current;
    d.voltage = voltage;
    d.remaining_ah = remaining;
    d.capacity_ah = capacity;
    d.model = protocol::parse_model(modbus_lite::verify(&body(3)).unwrap());
    d.recompute();
    assert_expected(&d, &f.expect);
}

#[tokio::test]
async fn replayed_exchange_issues_the_documented_reads() {
    let f = fixture();
    let (t, writes) = fake(script(&f));
    let mut bms = RenogyBms::with_transport(t, f.unit).await.unwrap();
    let d = bms.read().await.unwrap().clone();
    assert_expected(&d, &f.expect);
    let want: Vec<Vec<u8>> = f.section.iter().map(|s| bytes(&s.request)).collect();
    assert_eq!(*writes.lock().unwrap(), want);
}

#[tokio::test]
async fn every_single_bit_flip_is_an_error_or_the_same_reading() {
    let f = fixture();
    let baseline = {
        let (t, _) = fake(script(&f));
        RenogyBms::with_transport(t, f.unit).await.unwrap().read().await.unwrap().clone()
    };
    for section in 0..f.section.len() {
        let good = bytes(&f.section[section].response);
        for byte in 0..good.len() {
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[byte] ^= 1 << bit;
                let mut s = script(&f);
                s[section].1 = bad;
                let (t, _) = fake(s);
                let mut bms = RenogyBms::with_transport(t, f.unit).await.unwrap();
                if let Ok(d) = bms.read().await {
                    assert!(all_close(&d.cells, &baseline.cells), "section {section} byte {byte} bit {bit}");
                    assert!(all_close(&d.temps, &baseline.temps), "section {section} byte {byte} bit {bit}");
                    assert!(close(d.voltage, baseline.voltage), "section {section} byte {byte} bit {bit}");
                    assert_eq!(d.model, baseline.model, "section {section} byte {byte} bit {bit}");
                }
            }
        }
    }
}

#[tokio::test]
async fn truncated_frames_are_errors_at_every_length() {
    let f = fixture();
    for section in 0..f.section.len() {
        let good = bytes(&f.section[section].response);
        for len in 0..good.len() {
            let mut s = script(&f);
            s[section].1 = good[..len].to_vec();
            let (t, _) = fake(s);
            let mut bms = RenogyBms::with_transport(t, f.unit).await.unwrap();
            assert!(bms.read().await.is_err(), "section {section} truncated to {len}");
        }
    }
}

#[tokio::test]
async fn modbus_exception_reply_is_an_error() {
    let f = fixture();
    let mut exception = vec![f.unit, 0x83, 0x02];
    let crc = modbus_lite::crc16(&exception);
    exception.extend([crc as u8, (crc >> 8) as u8]);
    let mut s = script(&f);
    s[0].1 = exception;
    let (t, _) = fake(s);
    let mut bms = RenogyBms::with_transport(t, f.unit).await.unwrap();
    assert!(bms.read().await.is_err());
}
