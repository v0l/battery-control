use async_trait::async_trait;
use jbd_bms::protocol::{self, BasicInfo, REG_BASIC, REG_CELLS};
use jbd_bms::transport::Transport;
use jbd_bms::{Error, JbdBms, Result};
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    basic: Exchange<Basic>,
    cells: Exchange<Cells>,
    control: Vec<Control>,
}

#[derive(Deserialize)]
struct Exchange<E> {
    request: String,
    response: String,
    expect: E,
}

#[derive(Deserialize)]
struct Basic {
    voltage: f32,
    current: f32,
    remaining_ah: f32,
    full_ah: f32,
    cycles: u16,
    soc: u8,
    charging: bool,
    discharging: bool,
    balancing: u32,
    protection: u16,
    sw_version: u8,
    cell_count: u8,
    temps: Vec<f32>,
}

#[derive(Deserialize)]
struct Cells {
    volts: Vec<f32>,
}

#[derive(Deserialize)]
struct Control {
    name: String,
    charge: bool,
    discharge: bool,
    frame: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pack_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

struct Fake {
    replies: VecDeque<Vec<u8>>,
    writes: Writes,
    pending: VecDeque<Vec<u8>>,
}

fn fake(replies: Vec<Vec<u8>>) -> (Box<dyn Transport>, Writes) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake { replies: replies.into(), writes: writes.clone(), pending: VecDeque::new() };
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
        if data[1] == protocol::CMD_READ {
            if let Some(reply) = self.replies.pop_front() {
                let mid = reply.len() / 2;
                self.pending.push_back(reply[..mid].to_vec());
                self.pending.push_back(reply[mid..].to_vec());
            }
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

fn snapshot(f: &Fixture) -> Vec<Vec<u8>> {
    vec![bytes(&f.basic.response), bytes(&f.cells.response)]
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn assert_basic(b: &BasicInfo, e: &Basic) {
    assert!(close(b.voltage, e.voltage));
    assert!(close(b.current, e.current));
    assert!(close(b.remaining_ah, e.remaining_ah));
    assert!(close(b.full_ah, e.full_ah));
    assert_eq!(b.cycles, e.cycles);
    assert_eq!(b.soc, e.soc);
    assert_eq!(b.charging, e.charging);
    assert_eq!(b.discharging, e.discharging);
    assert_eq!(b.balancing, e.balancing);
    assert_eq!(b.protection, e.protection);
    assert_eq!(b.sw_version, e.sw_version);
    assert_eq!(b.cell_count, e.cell_count);
    assert_eq!(b.temps.len(), e.temps.len());
    assert!(b.temps.iter().zip(&e.temps).all(|(a, b)| close(*a, *b)));
}

fn assert_cells(cells: &[f32], e: &Cells) {
    assert_eq!(cells.len(), e.volts.len());
    assert!(cells.iter().zip(&e.volts).all(|(a, b)| close(*a, *b)));
}

#[test]
fn fixture_requests_are_the_documented_read_frames() {
    let f = fixture();
    assert_eq!(protocol::read_reg(REG_BASIC).to_vec(), bytes(&f.basic.request));
    assert_eq!(protocol::read_reg(REG_CELLS).to_vec(), bytes(&f.cells.request));
}

#[test]
fn fixture_responses_decode_to_the_expected_fields() {
    let f = fixture();
    let basic = protocol::decode(&bytes(&f.basic.response)).unwrap();
    assert!(basic.ok);
    assert_eq!(basic.register, REG_BASIC);
    assert_basic(&protocol::parse_basic(&basic.data).unwrap(), &f.basic.expect);
    let cells = protocol::decode(&bytes(&f.cells.response)).unwrap();
    assert_cells(&protocol::parse_cells(&cells.data), &f.cells.expect);
}

#[test]
fn mosfet_commands_encode_to_the_documented_frames() {
    let f = fixture();
    assert_eq!(f.control.len(), 4);
    for c in &f.control {
        assert_eq!(protocol::set_mosfet(c.charge, c.discharge), bytes(&c.frame), "{}", c.name);
    }
}

#[tokio::test]
async fn replayed_exchange_issues_the_documented_reads() {
    let f = fixture();
    let (t, writes) = fake(snapshot(&f));
    let mut bms = JbdBms::with_transport(t).await.unwrap();
    let d = bms.read().await.unwrap().clone();
    assert_basic(&d.basic, &f.basic.expect);
    assert_cells(&d.cells, &f.cells.expect);
    assert_eq!(*writes.lock().unwrap(), vec![bytes(&f.basic.request), bytes(&f.cells.request)]);
}

#[tokio::test]
async fn toggling_a_fet_writes_the_documented_frame_combined_with_the_other_fet() {
    let f = fixture();
    let by_name = |n: &str| bytes(&f.control.iter().find(|c| c.name == n).unwrap().frame);
    let cases = [
        ("charging", false, "charge_off"),
        ("discharging", false, "discharge_off"),
    ];
    for (id, on, name) in cases {
        let mut replies = snapshot(&f);
        replies.push(basic_with_fets(&f, id != "charging", id != "discharging"));
        let (t, writes) = fake(replies);
        let mut bms = JbdBms::with_transport(t).await.unwrap();
        bms.read().await.unwrap();
        bms.set(id, on).await.unwrap();
        assert_eq!(writes.lock().unwrap().iter().rev().nth(1).unwrap(), &by_name(name), "{id}");
    }
    let mut replies = snapshot(&f);
    replies.push(basic_with_fets(&f, false, false));
    replies.push(basic_with_fets(&f, true, true));
    let (t, writes) = fake(replies);
    let mut bms = JbdBms::with_transport(t).await.unwrap();
    bms.read().await.unwrap();
    bms.set_mosfet(false, false).await.unwrap();
    assert_eq!(writes.lock().unwrap().iter().rev().nth(1).unwrap(), &by_name("both_off"));
    bms.set_mosfet(true, true).await.unwrap();
    assert_eq!(writes.lock().unwrap().iter().rev().nth(1).unwrap(), &by_name("both_on"));
}

fn basic_with_fets(f: &Fixture, charge: bool, discharge: bool) -> Vec<u8> {
    let mut frame = bytes(&f.basic.response);
    let len = frame[3] as usize;
    frame[4 + 20] = charge as u8 | (discharge as u8) << 1;
    let [hi, lo] = protocol::checksum(&frame[2..4 + len]);
    frame[4 + len] = hi;
    frame[5 + len] = lo;
    frame
}

#[tokio::test]
async fn unknown_control_is_unsupported_and_writes_nothing() {
    let f = fixture();
    let (t, writes) = fake(snapshot(&f));
    let mut bms = JbdBms::with_transport(t).await.unwrap();
    assert!(matches!(bms.set("balancer", true).await, Err(Error::Unsupported(_))));
    assert!(writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn every_single_bit_flip_is_an_error_or_the_same_reading() {
    let f = fixture();
    let reference = {
        let (t, _) = fake(snapshot(&f));
        JbdBms::with_transport(t).await.unwrap().read().await.unwrap().clone()
    };
    for frame in 0..2 {
        let good = snapshot(&f)[frame].clone();
        for byte in 0..good.len() {
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[byte] ^= 1 << bit;
                let mut replies = snapshot(&f);
                replies[frame] = bad;
                let (t, _) = fake(replies);
                let mut bms = JbdBms::with_transport(t).await.unwrap();
                if let Ok(d) = bms.read().await {
                    assert_basic(&d.basic, &f.basic.expect);
                    assert_eq!(d.cells, reference.cells, "frame {frame} byte {byte} bit {bit}");
                }
            }
        }
    }
}

#[tokio::test]
async fn truncated_frames_are_errors_at_every_length() {
    let f = fixture();
    for frame in 0..2 {
        let good = snapshot(&f)[frame].clone();
        for len in 0..good.len() {
            let mut replies = snapshot(&f);
            replies[frame] = good[..len].to_vec();
            let (t, _) = fake(replies);
            let mut bms = JbdBms::with_transport(t).await.unwrap();
            assert!(bms.read().await.is_err(), "frame {frame} truncated to {len}");
        }
    }
}

#[tokio::test]
async fn device_error_status_is_an_error() {
    let f = fixture();
    let mut reply = bytes(&f.basic.response);
    reply[2] = 0x80;
    let payload = &reply[2..reply.len() - 3];
    let sum: u16 = payload.iter().fold(0u16, |a, &b| a.wrapping_add(b as u16));
    let n = reply.len();
    let c = sum.wrapping_neg();
    reply[n - 3] = (c >> 8) as u8;
    reply[n - 2] = c as u8;
    let (t, _) = fake(vec![reply]);
    let mut bms = JbdBms::with_transport(t).await.unwrap();
    assert!(bms.read().await.is_err());
}
