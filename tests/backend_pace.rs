use async_trait::async_trait;
use battery_control::backends::PaceBattery;
use battery_control::{Battery, Capabilities, Command, Error, Reading};
use pace_bms::transport::Transport;
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    read: Exchange,
}

#[derive(Deserialize)]
struct Exchange {
    request: String,
    response: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/pace_bms/tests/fixtures/rack_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

struct Fake {
    script: VecDeque<(Vec<u8>, Vec<u8>)>,
    pending: VecDeque<Vec<u8>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
}

#[async_trait]
impl Transport for Fake {
    async fn open(&mut self) -> pace_bms::Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> pace_bms::Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> pace_bms::Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        let (expected, reply) = self.script.pop_front().expect("write beyond the script");
        assert_eq!(hex::encode(data), hex::encode(expected));
        self.pending.push_back(reply);
        Ok(data.len())
    }
    async fn read_frame(&mut self) -> pace_bms::Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
}

async fn pack(script: Vec<(Vec<u8>, Vec<u8>)>) -> (PaceBattery, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake { script: script.into(), pending: VecDeque::new(), writes: writes.clone() };
    (PaceBattery::from_transport(Box::new(t), 1).await.unwrap(), writes)
}

#[tokio::test]
async fn battery_status_matches_the_fixture_exchange() {
    let f = fixture();
    let request = hex::decode(&f.read.request).unwrap();
    let (mut b, writes) = pack(vec![(request.clone(), hex::decode(&f.read.response).unwrap())]).await;
    let st = b.status().await.unwrap();
    assert_eq!(st.get(Reading::Soc), Some(87.0));
    assert_eq!(st.get(Reading::Soh), Some(99.0));
    assert!((st.get(Reading::Voltage).unwrap() - 53.0).abs() < 1e-3);
    assert!((st.get(Reading::Current).unwrap() - 1.5).abs() < 1e-3);
    assert!((st.get(Reading::PowerIn).unwrap() - 79.5).abs() < 1e-2);
    assert_eq!(st.get(Reading::PowerOut), None);
    assert_eq!(st.get(Reading::Cycles), Some(42.0));
    assert_eq!(st.cells.len(), 4);
    assert_eq!(st.switch("charging"), Some(true));
    assert_eq!(st.switch("discharging"), Some(false));
    assert!((st.temperature("temp.mosfet").unwrap() - 30.0).abs() < 1e-3);
    assert_eq!(b.info().model.as_deref(), Some("PACE 4S"));
    assert_eq!(*writes.lock().unwrap(), vec![request]);
}

#[tokio::test]
async fn corrupted_reply_is_an_error_not_a_reading() {
    let f = fixture();
    let mut reply = hex::decode(&f.read.response).unwrap();
    reply[10] ^= 0x01;
    let (mut b, _) = pack(vec![(hex::decode(&f.read.request).unwrap(), reply)]).await;
    assert!(b.status().await.is_err());
}

#[tokio::test]
async fn read_only_backend_offers_no_control_and_writes_nothing() {
    let (mut b, writes) = pack(Vec::new()).await;
    assert!(!b.capabilities().is_controllable());
    assert!(!b.capabilities().contains(Capabilities::TOGGLE_CHARGE));
    assert!(matches!(
        b.execute(Command::Toggle { id: "charging".into(), on: false }).await,
        Err(Error::Unsupported)
    ));
    assert!(matches!(
        b.execute(Command::Set { id: "charge_limit".into(), value: "80".into() }).await,
        Err(Error::Unsupported)
    ));
    assert!(writes.lock().unwrap().is_empty());
}
