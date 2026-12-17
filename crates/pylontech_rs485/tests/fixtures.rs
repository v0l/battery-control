use async_trait::async_trait;
use pylontech_rs485::protocol::{self, CID2_ANALOG};
use pylontech_rs485::transport::Transport;
use pylontech_rs485::{PylontechRs485, Result};
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    read: Exchange,
}

#[derive(Deserialize)]
struct Exchange {
    address: u8,
    request: String,
    response: String,
    expect: Expect,
}

#[derive(Deserialize)]
struct Expect {
    modules: usize,
    cells_per_module: usize,
    first_cells: Vec<f32>,
    module_currents: Vec<f32>,
    module_voltages: Vec<f32>,
    module_temps: Vec<Vec<f32>>,
    cycles: u16,
    remaining_ah: f32,
    total_ah: f32,
    soc: f32,
    current: f32,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/chain_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

type ScriptStep = (Vec<u8>, Vec<Vec<u8>>);

struct Fake {
    script: VecDeque<ScriptStep>,
    pending: VecDeque<Vec<u8>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
}

type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

fn fake(script: Vec<ScriptStep>) -> (Box<dyn Transport>, Writes) {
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
        if let Some((expected, lines)) = self.script.pop_front() {
            assert_eq!(String::from_utf8_lossy(data), String::from_utf8_lossy(&expected));
            self.pending.extend(lines);
        }
        Ok(data.len())
    }
    async fn read_line(&mut self) -> Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn assert_expected(d: &protocol::PylontechData, e: &Expect) {
    assert_eq!(d.modules.len(), e.modules);
    for (i, m) in d.modules.iter().enumerate() {
        assert_eq!(m.cells.len(), e.cells_per_module);
        assert!(close(m.cells[0], e.first_cells[i]));
        assert!(close(m.current, e.module_currents[i]));
        assert!(close(m.voltage, e.module_voltages[i]));
        assert_eq!(m.temps.len(), e.module_temps[i].len());
        assert!(m.temps.iter().zip(&e.module_temps[i]).all(|(a, b)| close(*a, *b)));
        assert_eq!(m.cycles, e.cycles);
    }
    assert!((d.remaining_ah() - e.remaining_ah).abs() < 1e-2);
    assert!((d.total_ah() - e.total_ah).abs() < 1e-2);
    assert!((d.soc() - e.soc).abs() < 1e-2);
    assert!((d.current() - e.current).abs() < 1e-2);
}

#[test]
fn fixture_request_is_the_documented_analog_frame() {
    let f = fixture();
    assert_eq!(
        protocol::encode(f.read.address, CID2_ANALOG, b"FF"),
        f.read.request.as_bytes()
    );
}

#[test]
fn fixture_response_decodes_to_the_expected_fields() {
    let f = fixture();
    let resp = protocol::decode(f.read.response.as_bytes()).unwrap();
    assert_eq!(resp.cid2, 0x00);
    assert_expected(&protocol::parse_analog(&resp.info).unwrap(), &f.read.expect);
}

#[tokio::test]
async fn replayed_exchange_issues_the_documented_request() {
    let f = fixture();
    let (t, writes) = fake(vec![(f.read.request.clone().into_bytes(), vec![f.read.response.clone().into_bytes()])]);
    let mut bms = PylontechRs485::with_transport(t, f.read.address).await.unwrap();
    let d = bms.read().await.unwrap().clone();
    assert_expected(&d, &f.read.expect);
    assert_eq!(*writes.lock().unwrap(), vec![f.read.request.clone().into_bytes()]);
}

#[test]
fn every_single_bit_flip_is_an_error_or_the_same_reading() {
    let f = fixture();
    let good = f.read.response.as_bytes();
    let reference = protocol::parse_analog(&protocol::decode(good).unwrap().info).unwrap();
    for byte in 0..good.len() {
        for bit in 0..8 {
            let mut bad = good.to_vec();
            bad[byte] ^= 1 << bit;
            let outcome = std::panic::catch_unwind(|| {
                protocol::decode(&bad).ok().and_then(|r| protocol::parse_analog(&r.info).ok())
            });
            let parsed = outcome.unwrap_or_else(|_| panic!("panic at byte {byte} bit {bit}"));
            if let Some(d) = parsed {
                assert_eq!(d.modules.len(), reference.modules.len(), "byte {byte} bit {bit}");
                assert!(close(d.soc(), reference.soc()), "byte {byte} bit {bit} gave a plausible wrong reading");
            }
        }
    }
}

#[test]
fn truncated_frames_never_decode_to_a_reading() {
    let f = fixture();
    let good = f.read.response.as_bytes();
    for len in 0..good.len() - 1 {
        let parsed = protocol::decode(&good[..len]).ok().and_then(|r| protocol::parse_analog(&r.info).ok());
        assert!(parsed.is_none(), "truncated to {len}");
    }
}

#[tokio::test]
async fn corrupted_reply_is_an_error_not_a_reading() {
    let f = fixture();
    let mut bad = f.read.response.clone().into_bytes();
    bad[20] ^= 0x01;
    let (t, _) = fake(vec![(f.read.request.clone().into_bytes(), vec![bad])]);
    let mut bms = PylontechRs485::with_transport(t, f.read.address).await.unwrap();
    assert!(bms.read().await.is_err());
}
