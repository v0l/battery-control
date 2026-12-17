use async_trait::async_trait;
use battery_control::backends::SokBattery;
use battery_control::{Battery, Command, Error, Reading};
use serde::Deserialize;
use sok_bms::data::Variant;
use sok_bms::transport::Transport;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    abc: Abc,
    ee: Ee,
}

#[derive(Deserialize)]
struct Abc {
    request: String,
    response: String,
}

#[derive(Deserialize)]
struct Ee {
    info_request: String,
    detail_request: String,
    info: String,
    temp: String,
    capacity: String,
    cells: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/sok_bms/tests/fixtures/pack_exchange.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

struct Fake {
    variant: Variant,
    script: VecDeque<(Vec<u8>, Vec<Vec<u8>>)>,
    pending: VecDeque<Vec<u8>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
}

#[async_trait]
impl Transport for Fake {
    async fn open(&mut self) -> sok_bms::Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> sok_bms::Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> sok_bms::Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        let (expected, frames) = self.script.pop_front().expect("write beyond the script");
        assert_eq!(hex::encode(data), hex::encode(expected));
        self.pending.extend(frames);
        Ok(data.len())
    }
    async fn read_frame(&mut self) -> sok_bms::Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
    fn variant(&self) -> Variant {
        self.variant
    }
}

async fn pack(
    variant: Variant,
    script: Vec<(Vec<u8>, Vec<Vec<u8>>)>,
) -> (SokBattery, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake { variant, script: script.into(), pending: VecDeque::new(), writes: writes.clone() };
    (SokBattery::from_transport(Box::new(t)).await.unwrap(), writes)
}

#[tokio::test]
async fn abc_status_matches_the_fixture_exchange() {
    let f = fixture();
    let (mut b, writes) = pack(Variant::Abc, vec![(bytes(&f.abc.request), vec![bytes(&f.abc.response)])]).await;
    let st = b.status().await.unwrap();
    assert_eq!(st.get(Reading::Soc), Some(88.0));
    assert!((st.get(Reading::Voltage).unwrap() - 13.2).abs() < 1e-3);
    assert!((st.get(Reading::Current).unwrap() - 1.5).abs() < 1e-3);
    assert!((st.get(Reading::CapacityRemainingAh).unwrap() - 80.0).abs() < 1e-3);
    assert_eq!(st.cells.len(), 4);
    assert!((st.temperature("temp.t2").unwrap() - 25.1).abs() < 1e-3);
    assert_eq!(b.info().model.as_deref(), Some("SOK-48100"));
    assert_eq!(b.info().serial.as_deref(), Some("SN0123456789"));
    assert_eq!(*writes.lock().unwrap(), vec![bytes(&f.abc.request)]);
}

#[tokio::test]
async fn ee_status_matches_the_fixture_exchange() {
    let f = fixture();
    let script = vec![
        (bytes(&f.ee.info_request), vec![bytes(&f.ee.info), bytes(&f.ee.temp)]),
        (bytes(&f.ee.detail_request), vec![bytes(&f.ee.capacity), bytes(&f.ee.cells)]),
    ];
    let (mut b, writes) = pack(Variant::Ee, script).await;
    let st = b.status().await.unwrap();
    assert_eq!(st.get(Reading::Soc), Some(87.0));
    assert_eq!(st.get(Reading::Cycles), Some(42.0));
    assert!((st.get(Reading::CapacityFullAh).unwrap() - 100.0).abs() < 1e-3);
    assert!((st.temperature("temp.battery").unwrap() - 25.0).abs() < 1e-3);
    assert_eq!(st.cells.len(), 4);
    assert_eq!(*writes.lock().unwrap(), vec![bytes(&f.ee.info_request), bytes(&f.ee.detail_request)]);
}

#[tokio::test]
async fn corrupted_reply_is_an_error_not_a_reading() {
    let f = fixture();
    let mut bad = bytes(&f.abc.response);
    bad[20] ^= 0x01;
    let (mut b, _) = pack(Variant::Abc, vec![(bytes(&f.abc.request), vec![bad])]).await;
    assert!(b.status().await.is_err());
}

#[tokio::test]
async fn read_only_backend_offers_no_control_and_writes_nothing() {
    let (mut b, writes) = pack(Variant::Abc, Vec::new()).await;
    assert!(!b.capabilities().is_controllable());
    assert!(matches!(
        b.execute(Command::Toggle { id: "charging".into(), on: false }).await,
        Err(Error::Unsupported)
    ));
    assert!(writes.lock().unwrap().is_empty());
}
