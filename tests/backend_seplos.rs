use async_trait::async_trait;
use battery_control::backends::SeplosBattery;
use battery_control::{Battery, Command, Error, Reading};
use seplos_bms::transport::Transport;
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    pia: Exchange,
    pib: Exchange,
}

#[derive(Deserialize)]
struct Exchange {
    request: String,
    response: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/seplos_bms/tests/fixtures/pack_exchange.toml");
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

#[async_trait]
impl Transport for Fake {
    async fn open(&mut self) -> seplos_bms::Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> seplos_bms::Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> seplos_bms::Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        let (expected, reply) = self.script.pop_front().expect("write beyond the script");
        assert_eq!(hex::encode(data), hex::encode(expected));
        self.pending.push_back(reply);
        Ok(data.len())
    }
    async fn read_frame(&mut self) -> seplos_bms::Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
}

async fn pack(script: Vec<(Vec<u8>, Vec<u8>)>) -> (SeplosBattery, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake { script: script.into(), pending: VecDeque::new(), writes: writes.clone() };
    (SeplosBattery::from_transport(Box::new(t), 0).await.unwrap(), writes)
}

fn script(f: &Fixture) -> Vec<(Vec<u8>, Vec<u8>)> {
    vec![
        (bytes(&f.pia.request), bytes(&f.pia.response)),
        (bytes(&f.pib.request), bytes(&f.pib.response)),
    ]
}

#[tokio::test]
async fn battery_status_matches_the_fixture_exchange() {
    let f = fixture();
    let (mut b, writes) = pack(script(&f)).await;
    let st = b.status().await.unwrap();
    assert!((st.get(Reading::Soc).unwrap() - 12.5).abs() < 1e-3);
    assert!((st.get(Reading::Soh).unwrap() - 100.0).abs() < 1e-3);
    assert!((st.get(Reading::Voltage).unwrap() - 52.36).abs() < 1e-3);
    assert!((st.get(Reading::Current).unwrap() - 13.01).abs() < 1e-3);
    assert!((st.get(Reading::CapacityFullAh).unwrap() - 304.0).abs() < 1e-3);
    assert_eq!(st.get(Reading::Cycles), Some(2.0));
    assert_eq!(st.cells.len(), 16);
    assert!((st.temperature("temp.t1").unwrap() - 11.05).abs() < 1e-2);
    assert!((st.temperature("temp.power").unwrap() - 9.75).abs() < 1e-2);
    assert_eq!(b.info().model.as_deref(), Some("Seplos V3 16S"));
    assert_eq!(*writes.lock().unwrap(), vec![bytes(&f.pia.request), bytes(&f.pib.request)]);
}

#[tokio::test]
async fn corrupted_reply_is_an_error_not_a_reading() {
    let f = fixture();
    let mut s = script(&f);
    s[1].1[20] ^= 0x01;
    let (mut b, _) = pack(s).await;
    assert!(b.status().await.is_err());
}

#[tokio::test]
async fn read_only_backend_offers_no_control_and_writes_nothing() {
    let (mut b, writes) = pack(Vec::new()).await;
    assert!(!b.capabilities().is_controllable());
    assert!(matches!(
        b.execute(Command::Toggle { id: "charging".into(), on: false }).await,
        Err(Error::Unsupported)
    ));
    assert!(writes.lock().unwrap().is_empty());
}
