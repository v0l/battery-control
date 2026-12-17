use async_trait::async_trait;
use battery_control::backends::JackeryStation;
use battery_control::{Battery, Capabilities, Command, Error, Reading};
use jackery::crypto::Rc4Cipher;
use jackery::transport::Transport;
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

mod common;

#[derive(Deserialize)]
struct Fixture {
    key: String,
    model: u16,
    serial: String,
    status: Vec<Status>,
    control: Vec<Control>,
}

#[derive(Deserialize)]
struct Status {
    name: String,
    encrypted: String,
}

#[derive(Deserialize)]
struct Control {
    id: String,
    on: bool,
    plain: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/jackery/tests/fixtures/portable_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

struct Fake {
    replies: VecDeque<Vec<u8>>,
    pending: VecDeque<Vec<u8>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
}

#[async_trait]
impl Transport for Fake {
    async fn open(&mut self) -> jackery::Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> jackery::Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> jackery::Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        if let Some(reply) = self.replies.pop_front() {
            self.pending.push_back(reply);
        }
        Ok(data.len())
    }
    async fn read_frame(&mut self) -> jackery::Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
}

async fn station(f: &Fixture, replies: Vec<Vec<u8>>) -> (JackeryStation, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake { replies: replies.into(), pending: VecDeque::new(), writes: writes.clone() };
    let s = JackeryStation::from_transport(Box::new(t), bytes(&f.key), f.model, f.serial.clone())
        .await
        .unwrap();
    (s, writes)
}

fn decrypted(f: &Fixture, written: &[u8]) -> Vec<u8> {
    let mut out = vec![0xDF, 0xEC];
    out.extend(Rc4Cipher::new(bytes(&f.key)).decrypt(written).unwrap());
    out
}

#[tokio::test]
async fn battery_status_matches_the_fixture_exchange() {
    let f = fixture();
    let ac_on = f.status.iter().find(|s| s.name == "ac_on").unwrap();
    let (mut s, writes) = station(&f, vec![bytes(&ac_on.encrypted)]).await;
    let st = s.status().await.unwrap();
    assert_eq!(st.get(Reading::Soc), Some(83.0));
    assert_eq!(st.get(Reading::PowerOut), Some(350.0));
    assert_eq!(st.get(Reading::PowerIn), Some(0.0));
    assert!((st.temperature("temp.battery").unwrap() - 21.5).abs() < 1e-6);
    assert_eq!(st.ports.iter().find(|p| p.id == "ac").unwrap().on, Some(true));
    assert_eq!(st.ports.iter().find(|p| p.id == "dc").unwrap().on, Some(false));
    assert_eq!(s.info().model.as_deref(), Some("E240"));
    assert_eq!(s.info().serial.as_deref(), Some(f.serial.as_str()));
    assert_eq!(writes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn every_toggle_writes_exactly_the_documented_command() {
    let f = fixture();
    for c in &f.control {
        let status = &f.status[if c.id == "ac" && c.on { 0 } else { 1 }];
        let (mut s, writes) = station(&f, vec![Vec::new(), bytes(&status.encrypted)]).await;
        let _ = s.execute(Command::Toggle { id: c.id.clone(), on: c.on }).await;
        let written = writes.lock().unwrap().clone();
        assert_eq!(written.len(), 2);
        assert_eq!(decrypted(&f, &written[0]), bytes(&c.plain), "{} {}", c.id, c.on);
    }
}

fn control_to<'a>(f: &'a Fixture, id: &str, on: bool) -> &'a Control {
    f.control.iter().find(|c| c.id == id && c.on == on).unwrap()
}

#[tokio::test]
async fn output_switch_confirmed_by_the_reply_takes_its_state_from_the_reply() {
    common::capture_log();
    let f = fixture();
    let (mut s, writes) = station(&f, vec![Vec::new(), bytes(&f.status[1].encrypted)]).await;
    s.execute(Command::Toggle { id: "dc".into(), on: true }).await.unwrap();
    assert_eq!(decrypted(&f, &writes.lock().unwrap()[0]), bytes(&control_to(&f, "dc", true).plain));
    let lines = common::control_lines("toggle dc on");
    assert!(lines.iter().any(|l| l.contains("reply=acknowledged")), "{lines:?}");
}

#[tokio::test]
async fn output_switch_the_device_ignores_is_not_confirmed() {
    common::capture_log();
    let f = fixture();
    let (mut s, _) = station(&f, vec![Vec::new(), bytes(&f.status[0].encrypted)]).await;
    let err = s.execute(Command::Toggle { id: "dc".into(), on: true }).await.unwrap_err();
    assert!(matches!(err, Error::NotConfirmed { .. }), "{err:?}");
    let lines = common::control_lines("toggle dc on");
    assert!(lines.iter().any(|l| l.contains("not confirmed")), "{lines:?}");
}

#[tokio::test]
async fn output_switch_with_a_corrupted_reply_is_an_error_never_ok() {
    let f = fixture();
    let mut bad = bytes(&f.status[1].encrypted);
    bad[7] ^= 0x01;
    let (mut s, _) = station(&f, vec![Vec::new(), bad]).await;
    let res = s.execute(Command::Toggle { id: "dc".into(), on: true }).await;
    assert!(res.is_err(), "{res:?}");
}

#[tokio::test]
async fn commands_the_capability_list_does_not_offer_are_unsupported() {
    let f = fixture();
    let (mut s, writes) = station(&f, Vec::new()).await;
    assert!(!s.capabilities().contains(Capabilities::TOGGLE_CHARGE));
    assert!(matches!(
        s.execute(Command::Set { id: "charge_limit".into(), value: "80".into() }).await,
        Err(Error::Unsupported)
    ));
    assert!(matches!(
        s.execute(Command::Toggle { id: "heater".into(), on: true }).await,
        Err(Error::InvalidArgument(_))
    ));
    assert!(writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn corrupted_reply_is_an_error_not_a_reading() {
    let f = fixture();
    let mut bad = bytes(&f.status[0].encrypted);
    bad[7] ^= 0x01;
    let (mut s, _) = station(&f, vec![bad]).await;
    assert!(s.status().await.is_err());
}
