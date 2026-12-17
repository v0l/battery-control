use async_trait::async_trait;
use battery_control::backends::PylontechConsole;
use battery_control::{Battery, Command, Error, Reading};
use pylontech_rs485::transport::Transport;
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
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/pylontech_rs485/tests/fixtures/chain_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

struct Fake {
    expected: Vec<u8>,
    reply: Vec<u8>,
    pending: VecDeque<Vec<u8>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
}

#[async_trait]
impl Transport for Fake {
    async fn open(&mut self) -> pylontech_rs485::Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> pylontech_rs485::Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> pylontech_rs485::Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        assert_eq!(String::from_utf8_lossy(data), String::from_utf8_lossy(&self.expected));
        self.pending.push_back(self.reply.clone());
        Ok(data.len())
    }
    async fn read_line(&mut self) -> pylontech_rs485::Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
}

async fn chain(f: &Fixture, reply: Vec<u8>) -> (PylontechConsole, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake {
        expected: f.read.request.clone().into_bytes(),
        reply,
        pending: VecDeque::new(),
        writes: writes.clone(),
    };
    (PylontechConsole::from_transport(Box::new(t), f.read.address).await.unwrap(), writes)
}

#[tokio::test]
async fn battery_status_matches_the_fixture_exchange() {
    let f = fixture();
    let (mut b, writes) = chain(&f, f.read.response.clone().into_bytes()).await;
    let st = b.status().await.unwrap();
    assert!((st.get(Reading::Soc).unwrap() - 67.0).abs() < 1e-2);
    assert!((st.get(Reading::Current).unwrap() + 7.8).abs() < 1e-2);
    assert!((st.get(Reading::CapacityFullAh).unwrap() - 150.0).abs() < 1e-2);
    assert_eq!(st.cells.len(), 45);
    assert_eq!(st.get(Reading::PowerIn), None);
    assert!(st.get(Reading::PowerOut).unwrap() > 0.0);
    assert!((st.temperature("temp.m1_0").unwrap() - 23.0).abs() < 1e-2);
    assert_eq!(b.info().model.as_deref(), Some("Pylontech (3 modules)"));
    assert_eq!(*writes.lock().unwrap(), vec![f.read.request.clone().into_bytes()]);
}

#[tokio::test]
async fn corrupted_reply_is_an_error_not_a_reading() {
    let f = fixture();
    let mut bad = f.read.response.clone().into_bytes();
    bad[40] ^= 0x01;
    let (mut b, _) = chain(&f, bad).await;
    assert!(b.status().await.is_err());
}

#[tokio::test]
async fn read_only_backend_offers_no_control_and_writes_nothing() {
    let f = fixture();
    let (mut b, writes) = chain(&f, Vec::new()).await;
    assert!(!b.capabilities().is_controllable());
    assert!(matches!(
        b.execute(Command::Toggle { id: "charging".into(), on: false }).await,
        Err(Error::Unsupported)
    ));
    assert!(writes.lock().unwrap().is_empty());
}
