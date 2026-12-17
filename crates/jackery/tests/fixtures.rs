use async_trait::async_trait;
use jackery::crypto::Rc4Cipher;
use jackery::transport::Transport;
use jackery::{command, data, Error, Jackery, JackeryData, Result};
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    key: String,
    model: u16,
    serial: String,
    query: Query,
    status: Vec<Status>,
    control: Vec<Control>,
}

#[derive(Deserialize)]
struct Query {
    plain: String,
}

#[derive(Deserialize)]
struct Status {
    plain: String,
    encrypted: String,
    expect: Expect,
}

#[derive(Deserialize)]
struct Expect {
    rb: i64,
    ip: i64,
    op: i64,
    bt: i64,
    oac: i64,
    odc: i64,
}

#[derive(Deserialize)]
struct Control {
    id: String,
    on: bool,
    plain: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/portable_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

struct Fake {
    replies: VecDeque<Vec<u8>>,
    pending: VecDeque<Vec<u8>>,
    writes: Writes,
}

fn fake(replies: Vec<Vec<u8>>) -> (Box<dyn Transport>, Writes) {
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
        if let Some(reply) = self.replies.pop_front() {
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

fn plaintext_of(f: &Fixture, written: &[u8]) -> Vec<u8> {
    let payload = Rc4Cipher::new(bytes(&f.key)).decrypt(written).expect("written frame decrypts with a valid CRC");
    let mut out = vec![0xDF, 0xEC];
    out.extend(payload);
    out
}

fn assert_expected(d: &JackeryData, e: &Expect) {
    assert_eq!((d.rb, d.ip, d.op, d.bt, d.oac, d.odc), (e.rb, e.ip, e.op, e.bt, e.oac, e.odc));
}

async fn device(f: &Fixture, t: Box<dyn Transport>) -> Jackery {
    Jackery::with_transport(t, bytes(&f.key), f.model, f.serial.clone()).await.unwrap()
}

#[test]
fn query_and_control_builders_match_the_documented_frames() {
    let f = fixture();
    assert_eq!(command::query_device_property(), bytes(&f.query.plain));
    for c in &f.control {
        let built = match c.id.as_str() {
            "ac" => command::set_ac_output(c.on),
            "dc" => command::set_dc_output(c.on),
            "usb" => command::set_dc_usb_output(c.on),
            "car" => command::set_dc_car_output(c.on),
            other => panic!("fixture names an unknown control {other}"),
        };
        assert_eq!(built, bytes(&c.plain), "{} {}", c.id, c.on);
    }
}

#[test]
fn fixture_responses_decrypt_and_decode_to_the_expected_fields() {
    let f = fixture();
    let cipher = Rc4Cipher::new(bytes(&f.key));
    for s in &f.status {
        let payload = cipher.decrypt(&bytes(&s.encrypted)).unwrap();
        assert_eq!(payload, bytes(&s.plain)[2..]);
        assert_expected(&data::parse(&payload).unwrap(), &s.expect);
    }
}

#[tokio::test]
async fn replayed_status_exchange_sends_the_query_and_returns_the_fixture_values() {
    let f = fixture();
    for s in &f.status {
        let (t, writes) = fake(vec![bytes(&s.encrypted)]);
        let mut j = device(&f, t).await;
        let d = j.read().await.unwrap().clone();
        assert_expected(&d, &s.expect);
        let written = writes.lock().unwrap().clone();
        assert_eq!(written.len(), 1);
        assert_eq!(plaintext_of(&f, &written[0]), bytes(&f.query.plain));
    }
}

#[tokio::test]
async fn every_control_writes_exactly_the_documented_command() {
    let f = fixture();
    assert_eq!(f.control.len(), 8);
    for c in &f.control {
        let status = &f.status[if c.id == "ac" && c.on { 0 } else { 1 }];
        let (t, writes) = fake(vec![Vec::new(), bytes(&status.encrypted)]);
        let mut j = device(&f, t).await;
        let _ = j.set(&c.id, c.on).await;
        let written = writes.lock().unwrap().clone();
        assert_eq!(written.len(), 2);
        assert_eq!(plaintext_of(&f, &written[0]), bytes(&c.plain), "{} {}", c.id, c.on);
        assert_eq!(plaintext_of(&f, &written[1]), bytes(&f.query.plain));
    }
}

#[tokio::test]
async fn unknown_control_is_refused_without_writing() {
    let f = fixture();
    let (t, writes) = fake(Vec::new());
    let mut j = device(&f, t).await;
    assert!(matches!(j.set("heater", true).await, Err(Error::Protocol(_))));
    assert!(writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn every_single_bit_flip_is_an_error_or_the_same_reading() {
    let f = fixture();
    let s = &f.status[0];
    let good = bytes(&s.encrypted);
    for byte in 0..good.len() {
        for bit in 0..8 {
            let mut bad = good.clone();
            bad[byte] ^= 1 << bit;
            let (t, _) = fake(vec![bad]);
            let mut j = device(&f, t).await;
            if let Ok(d) = j.read().await {
                assert_expected(d, &s.expect);
            }
        }
    }
}

#[tokio::test]
async fn truncated_frames_are_errors_at_every_length() {
    let f = fixture();
    let good = bytes(&f.status[0].encrypted);
    for len in 0..good.len() {
        let (t, _) = fake(vec![good[..len].to_vec()]);
        let mut j = device(&f, t).await;
        assert!(j.read().await.is_err(), "truncated to {len}");
    }
}

#[tokio::test]
async fn reply_encrypted_with_another_key_is_an_error() {
    let f = fixture();
    let (t, _) = fake(vec![bytes(&f.status[0].encrypted)]);
    let mut other = fixture();
    other.key = "00112233445566778899".into();
    let mut j = Jackery::with_transport(t, bytes(&other.key), f.model, f.serial.clone()).await.unwrap();
    assert!(j.read().await.is_err());
}
