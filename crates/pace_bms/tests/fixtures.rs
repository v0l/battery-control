use async_trait::async_trait;
use pace_bms::protocol::{self, PaceData, READ_COUNT, READ_START};
use pace_bms::transport::Transport;
use pace_bms::{PaceBms, Result};
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const ADDRESS: u8 = 1;

#[derive(Deserialize)]
struct Fixture {
    read: Exchange,
}

#[derive(Deserialize)]
struct Exchange {
    request: String,
    response: String,
    expect: Expect,
}

#[derive(Deserialize)]
struct Expect {
    voltage: f32,
    current: f32,
    soc: u16,
    soh: u16,
    remaining_ah: f32,
    full_ah: f32,
    design_ah: f32,
    cycles: u16,
    cells: Vec<f32>,
    temps: Vec<f32>,
    mosfet_temp: f32,
    charging: bool,
    discharging: bool,
    balancing: bool,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rack_exchange.toml");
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

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn assert_expected(d: &PaceData, e: &Expect) {
    assert!(close(d.voltage, e.voltage));
    assert!(close(d.current, e.current));
    assert_eq!(d.soc, e.soc);
    assert_eq!(d.soh, e.soh);
    assert!(close(d.remaining_ah, e.remaining_ah));
    assert!(close(d.full_ah, e.full_ah));
    assert!(close(d.design_ah, e.design_ah));
    assert_eq!(d.cycles, e.cycles);
    assert_eq!(d.cells.len(), e.cells.len());
    assert!(d.cells.iter().zip(&e.cells).all(|(a, b)| close(*a, *b)));
    assert_eq!(d.temps.len(), e.temps.len());
    assert!(d.temps.iter().zip(&e.temps).all(|(a, b)| close(*a, *b)));
    assert!(close(d.mosfet_temp.unwrap(), e.mosfet_temp));
    assert_eq!(d.environment_temp, None);
    assert_eq!(d.charging, e.charging);
    assert_eq!(d.discharging, e.discharging);
    assert_eq!(d.balancing, e.balancing);
}

#[test]
fn fixture_request_is_the_documented_read_frame() {
    let f = fixture();
    assert_eq!(
        modbus_lite::build_read(ADDRESS, READ_START, READ_COUNT).to_vec(),
        bytes(&f.read.request)
    );
}

#[test]
fn fixture_response_decodes_to_the_expected_fields() {
    let f = fixture();
    let frame = bytes(&f.read.response);
    let d = protocol::decode(modbus_lite::verify(&frame).unwrap());
    assert_expected(&d, &f.read.expect);
}

#[tokio::test]
async fn replayed_exchange_issues_the_documented_read() {
    let f = fixture();
    let (t, writes) = fake(vec![(bytes(&f.read.request), bytes(&f.read.response))]);
    let mut bms = PaceBms::with_transport(t, ADDRESS).await.unwrap();
    let d = bms.read().await.unwrap().clone();
    assert_expected(&d, &f.read.expect);
    assert_eq!(*writes.lock().unwrap(), vec![bytes(&f.read.request)]);
}

#[tokio::test]
async fn every_single_bit_flip_is_an_error() {
    let f = fixture();
    let good = bytes(&f.read.response);
    for byte in 0..good.len() {
        for bit in 0..8 {
            let mut bad = good.clone();
            bad[byte] ^= 1 << bit;
            let (t, _) = fake(vec![(bytes(&f.read.request), bad)]);
            let mut bms = PaceBms::with_transport(t, ADDRESS).await.unwrap();
            assert!(bms.read().await.is_err(), "byte {byte} bit {bit} gave a reading");
        }
    }
}

#[tokio::test]
async fn truncated_frames_are_errors_at_every_length() {
    let f = fixture();
    let good = bytes(&f.read.response);
    for len in 0..good.len() {
        let (t, _) = fake(vec![(bytes(&f.read.request), good[..len].to_vec())]);
        let mut bms = PaceBms::with_transport(t, ADDRESS).await.unwrap();
        assert!(bms.read().await.is_err(), "truncated to {len}");
    }
}

#[tokio::test]
async fn modbus_exception_reply_is_an_error() {
    let f = fixture();
    let mut exception = vec![ADDRESS, 0x83, 0x02];
    let crc = modbus_lite::crc16(&exception);
    exception.extend([crc as u8, (crc >> 8) as u8]);
    let (t, _) = fake(vec![(bytes(&f.read.request), exception)]);
    let mut bms = PaceBms::with_transport(t, ADDRESS).await.unwrap();
    assert!(bms.read().await.is_err());
}
