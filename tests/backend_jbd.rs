use async_trait::async_trait;
use battery_control::backends::JbdBattery;
use battery_control::{Battery, Capabilities, Command, Error, Reading};
use jbd_bms::transport::Transport;
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    basic: Exchange,
    cells: Exchange,
    control: Vec<Control>,
}

#[derive(Deserialize)]
struct Exchange {
    request: String,
    response: String,
}

#[derive(Deserialize)]
struct Control {
    name: String,
    frame: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/jbd_bms/tests/fixtures/pack_exchange.toml");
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
    async fn open(&mut self) -> jbd_bms::Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> jbd_bms::Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> jbd_bms::Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        if data[1] == jbd_bms::protocol::CMD_READ {
            self.pending.extend(self.replies.pop_front());
        }
        Ok(data.len())
    }
    async fn read(&mut self, buf: &mut [u8]) -> jbd_bms::Result<usize> {
        match self.pending.pop_front() {
            Some(chunk) => {
                buf[..chunk.len()].copy_from_slice(&chunk);
                Ok(chunk.len())
            }
            None => Ok(0),
        }
    }
}

async fn pack(f: &Fixture) -> (JbdBattery, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let replies = vec![bytes(&f.basic.response), bytes(&f.cells.response)];
    let t = Fake { replies: replies.into(), pending: VecDeque::new(), writes: writes.clone() };
    (JbdBattery::from_transport(Box::new(t)).await.unwrap(), writes)
}

fn frame(f: &Fixture, name: &str) -> Vec<u8> {
    bytes(&f.control.iter().find(|c| c.name == name).unwrap().frame)
}

#[tokio::test]
async fn battery_status_matches_the_fixture_exchange() {
    let f = fixture();
    let (mut b, writes) = pack(&f).await;
    let st = b.status().await.unwrap();
    assert_eq!(st.get(Reading::Soc), Some(72.0));
    assert!((st.get(Reading::Voltage).unwrap() - 58.88).abs() < 1e-3);
    assert!((st.get(Reading::CapacityFullAh).unwrap() - 10.0).abs() < 1e-3);
    assert_eq!(st.cells.len(), 15);
    assert_eq!(st.switch("charging"), Some(true));
    assert_eq!(st.switch("discharging"), Some(true));
    assert!((st.temperature("temp.t1").unwrap() - 20.3).abs() < 1e-3);
    assert!(st.alarms.is_empty());
    assert_eq!(b.info().model.as_deref(), Some("JBD 15S"));
    assert_eq!(*writes.lock().unwrap(), vec![bytes(&f.basic.request), bytes(&f.cells.request)]);
}

#[tokio::test]
async fn mosfet_toggles_write_exactly_the_documented_frames() {
    let f = fixture();
    let (mut b, writes) = pack(&f).await;
    b.status().await.unwrap();
    b.execute(Command::Toggle { id: "charging".into(), on: false }).await.unwrap();
    assert_eq!(writes.lock().unwrap().last().unwrap(), &frame(&f, "charge_off"));
    b.execute(Command::Toggle { id: "discharging".into(), on: false }).await.unwrap();
    assert_eq!(writes.lock().unwrap().last().unwrap(), &frame(&f, "both_off"));
    b.execute(Command::Toggle { id: "charging".into(), on: true }).await.unwrap();
    b.execute(Command::Toggle { id: "discharging".into(), on: true }).await.unwrap();
    assert_eq!(writes.lock().unwrap().last().unwrap(), &frame(&f, "both_on"));
}

#[tokio::test]
async fn commands_the_capability_list_does_not_offer_are_unsupported() {
    let f = fixture();
    let (mut b, writes) = pack(&f).await;
    assert!(!b.capabilities().contains(Capabilities::TOGGLE_BALANCER));
    assert!(matches!(
        b.execute(Command::Toggle { id: "balancer".into(), on: true }).await,
        Err(Error::Unsupported)
    ));
    assert!(matches!(
        b.execute(Command::Set { id: "charge_limit".into(), value: "80".into() }).await,
        Err(Error::Unsupported)
    ));
    assert!(writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn corrupted_reply_is_an_error_not_a_reading() {
    let f = fixture();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let mut bad = bytes(&f.basic.response);
    bad[8] ^= 0x01;
    let t = Fake { replies: vec![bad].into(), pending: VecDeque::new(), writes };
    let mut b = JbdBattery::from_transport(Box::new(t)).await.unwrap();
    assert!(b.status().await.is_err());
}
