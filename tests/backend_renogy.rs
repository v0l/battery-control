use async_trait::async_trait;
use battery_control::backends::RenogyBattery;
use battery_control::{Battery, Command, Error, Reading};
use renogy_bms::transport::Transport;
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    unit: u8,
    section: Vec<Section>,
}

#[derive(Deserialize)]
struct Section {
    request: String,
    response: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/renogy_bms/tests/fixtures/rbt100_exchange.toml");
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
    async fn open(&mut self) -> renogy_bms::Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> renogy_bms::Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> renogy_bms::Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        let (expected, reply) = self.script.pop_front().expect("write beyond the script");
        assert_eq!(hex::encode(data), hex::encode(expected));
        self.pending.push_back(reply);
        Ok(data.len())
    }
    async fn read_frame(&mut self) -> renogy_bms::Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
}

async fn pack(f: &Fixture, flip: Option<(usize, usize)>) -> (RenogyBattery, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let script = f
        .section
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut reply = bytes(&s.response);
            if let Some((section, byte)) = flip {
                if section == i {
                    reply[byte] ^= 1;
                }
            }
            (bytes(&s.request), reply)
        })
        .collect::<Vec<_>>();
    let t = Fake { script: script.into(), pending: VecDeque::new(), writes: writes.clone() };
    (RenogyBattery::from_transport(Box::new(t), f.unit).await.unwrap(), writes)
}

#[tokio::test]
async fn battery_status_matches_the_fixture_exchange() {
    let f = fixture();
    let (mut b, writes) = pack(&f, None).await;
    let st = b.status().await.unwrap();
    assert!((st.get(Reading::Soc).unwrap() - 80.0).abs() < 1e-2);
    assert!((st.get(Reading::Voltage).unwrap() - 14.5).abs() < 1e-3);
    assert!((st.get(Reading::Current).unwrap() - 1.4).abs() < 1e-3);
    assert!((st.get(Reading::CapacityFullAh).unwrap() - 100.0).abs() < 1e-3);
    assert!((st.get(Reading::PowerIn).unwrap() - 20.3).abs() < 1e-2);
    assert_eq!(st.cells.len(), 4);
    assert!((st.temperature("temp.t2").unwrap() - 25.2).abs() < 1e-3);
    assert_eq!(b.info().model.as_deref(), Some("RBT100LFP12S-G"));
    assert_eq!(writes.lock().unwrap().len(), f.section.len());
}

#[tokio::test]
async fn corrupted_reply_is_an_error_not_a_reading() {
    let f = fixture();
    let (mut b, _) = pack(&f, Some((2, 4))).await;
    assert!(b.status().await.is_err());
}

#[tokio::test]
async fn read_only_backend_offers_no_control_and_writes_nothing() {
    let f = fixture();
    let (mut b, writes) = pack(&f, None).await;
    assert!(!b.capabilities().is_controllable());
    assert!(matches!(
        b.execute(Command::Toggle { id: "charging".into(), on: false }).await,
        Err(Error::Unsupported)
    ));
    assert!(writes.lock().unwrap().is_empty());
}
