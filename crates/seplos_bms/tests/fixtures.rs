use async_trait::async_trait;
use seplos_bms::protocol::{self, SeplosData, PIA_COUNT, PIA_START, PIB_COUNT, PIB_START};
use seplos_bms::transport::Transport;
use seplos_bms::{Result, SeplosBms};
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const ADDRESS: u8 = 0;
const INPUT_REGISTERS: u8 = 0x04;

#[derive(Deserialize)]
struct Fixture {
    pia: Exchange<Pia>,
    pib: Exchange<Pib>,
}

#[derive(Deserialize)]
struct Exchange<E> {
    request: String,
    response: String,
    expect: E,
}

#[derive(Deserialize)]
struct Pia {
    voltage: f32,
    current: f32,
    remaining_ah: f32,
    total_ah: f32,
    soc: f32,
    soh: f32,
    cycles: u16,
}

#[derive(Deserialize)]
struct Pib {
    cells: Vec<f32>,
    cell_temps: Vec<f32>,
    ambient_temp: f32,
    power_temp: f32,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pack_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

struct Fake {
    script: VecDeque<(Vec<u8>, Vec<u8>)>,
    pending: VecDeque<Vec<u8>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
}

type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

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
    vec![
        (bytes(&f.pia.request), bytes(&f.pia.response)),
        (bytes(&f.pib.request), bytes(&f.pib.response)),
    ]
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn all_close(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| close(*x, *y))
}

fn assert_expected(d: &SeplosData, f: &Fixture) {
    let (a, b) = (&f.pia.expect, &f.pib.expect);
    assert!(close(d.voltage, a.voltage));
    assert!(close(d.current, a.current));
    assert!(close(d.remaining_ah, a.remaining_ah));
    assert!(close(d.total_ah, a.total_ah));
    assert!(close(d.soc, a.soc));
    assert!(close(d.soh, a.soh));
    assert_eq!(d.cycles, a.cycles);
    assert!(all_close(&d.cells, &b.cells));
    assert!(all_close(&d.cell_temps, &b.cell_temps));
    assert!(close(d.ambient_temp, b.ambient_temp));
    assert!(close(d.power_temp, b.power_temp));
}

#[test]
fn fixture_requests_are_the_documented_read_frames() {
    let f = fixture();
    assert_eq!(
        modbus_lite::build_read_input(ADDRESS, PIA_START, PIA_COUNT).to_vec(),
        bytes(&f.pia.request)
    );
    assert_eq!(
        modbus_lite::build_read_input(ADDRESS, PIB_START, PIB_COUNT).to_vec(),
        bytes(&f.pib.request)
    );
    assert_eq!(bytes(&f.pia.request)[1], INPUT_REGISTERS);
}

#[test]
fn fixture_blocks_decode_to_the_expected_fields() {
    let f = fixture();
    let mut d = SeplosData::default();
    protocol::decode_pia(modbus_lite::verify(&bytes(&f.pia.response)).unwrap(), &mut d);
    protocol::decode_pib(modbus_lite::verify(&bytes(&f.pib.response)).unwrap(), &mut d);
    assert_expected(&d, &f);
}

#[tokio::test]
async fn replayed_exchange_issues_the_documented_reads() {
    let f = fixture();
    let (t, writes) = fake(script(&f));
    let mut bms = SeplosBms::with_transport(t, ADDRESS).await.unwrap();
    let d = bms.read().await.unwrap().clone();
    assert_expected(&d, &f);
    assert_eq!(*writes.lock().unwrap(), vec![bytes(&f.pia.request), bytes(&f.pib.request)]);
}

#[tokio::test]
async fn every_single_bit_flip_is_an_error() {
    let f = fixture();
    for block in 0..2 {
        let good = bytes(if block == 0 { &f.pia.response } else { &f.pib.response });
        for byte in 0..good.len() {
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[byte] ^= 1 << bit;
                let mut s = script(&f);
                s[block].1 = bad;
                let (t, _) = fake(s);
                let mut bms = SeplosBms::with_transport(t, ADDRESS).await.unwrap();
                assert!(bms.read().await.is_err(), "block {block} byte {byte} bit {bit} gave a reading");
            }
        }
    }
}

#[tokio::test]
async fn truncated_frames_are_errors_at_every_length() {
    let f = fixture();
    for block in 0..2 {
        let good = bytes(if block == 0 { &f.pia.response } else { &f.pib.response });
        for len in 0..good.len() {
            let mut s = script(&f);
            s[block].1 = good[..len].to_vec();
            let (t, _) = fake(s);
            let mut bms = SeplosBms::with_transport(t, ADDRESS).await.unwrap();
            assert!(bms.read().await.is_err(), "block {block} truncated to {len}");
        }
    }
}

#[tokio::test]
async fn modbus_exception_reply_is_an_error() {
    let f = fixture();
    let mut exception = vec![ADDRESS, 0x84, 0x02];
    let crc = modbus_lite::crc16(&exception);
    exception.extend([crc as u8, (crc >> 8) as u8]);
    let mut s = script(&f);
    s[0].1 = exception;
    let (t, _) = fake(s);
    let mut bms = SeplosBms::with_transport(t, ADDRESS).await.unwrap();
    assert!(bms.read().await.is_err());
}
