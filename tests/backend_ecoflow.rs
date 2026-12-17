use async_trait::async_trait;
use battery_control::backends::EcoflowStation;
use battery_control::{Battery, Command, Error, Reading};
use ecoflow::transport::Transport;
use ecoflow::{Ecoflow, KeyPair};
use num_bigint::BigUint;
use serde::Deserialize;
use std::collections::VecDeque;

#[derive(Deserialize)]
struct Fixture {
    serial: String,
    user_id: String,
    client_private: u64,
    step: Vec<Step>,
    telemetry_float: SocFrame,
}

#[derive(Deserialize)]
struct Step {
    client: String,
    device: String,
}

#[derive(Deserialize)]
struct SocFrame {
    frame: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/ecoflow/tests/fixtures/hd31_session.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

struct Fake {
    script: VecDeque<(Vec<u8>, Vec<u8>)>,
    tail: VecDeque<Vec<u8>>,
    pending: VecDeque<Vec<u8>>,
}

#[async_trait]
impl Transport for Fake {
    async fn open(&mut self) -> ecoflow::Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> ecoflow::Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> ecoflow::Result<usize> {
        let (expected, reply) = self.script.pop_front().expect("write beyond the script");
        assert_eq!(hex::encode(data), hex::encode(expected));
        self.pending.push_back(reply);
        if self.script.is_empty() {
            self.pending.extend(self.tail.drain(..));
        }
        Ok(data.len())
    }
    async fn read_frame(&mut self) -> ecoflow::Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
}

async fn station(f: &Fixture) -> EcoflowStation {
    let script = f.step.iter().map(|s| (bytes(&s.client), bytes(&s.device))).collect();
    let t = Fake {
        script,
        tail: vec![bytes(&f.telemetry_float.frame)].into(),
        pending: VecDeque::new(),
    };
    let keypair = KeyPair::from_private(BigUint::from(f.client_private));
    let dev = Ecoflow::with_transport_keypair(Box::new(t), &f.serial, &f.user_id, keypair).await.unwrap();
    EcoflowStation::from_device(dev)
}

#[tokio::test]
async fn battery_status_matches_the_fixture_exchange() {
    let f = fixture();
    let mut s = station(&f).await;
    let st = s.status().await.unwrap();
    assert_eq!(st.get(Reading::Soc), Some(46.5));
    assert_eq!(s.info().model.as_deref(), Some("Smart Home Panel 2"));
    assert_eq!(s.info().serial.as_deref(), Some(f.serial.as_str()));
}

#[tokio::test]
async fn read_only_backend_offers_no_control() {
    let f = fixture();
    let mut s = station(&f).await;
    assert!(!s.capabilities().is_controllable());
    assert!(matches!(
        s.execute(Command::Toggle { id: "ac".into(), on: true }).await,
        Err(Error::Unsupported)
    ));
    assert!(matches!(
        s.execute(Command::Set { id: "charge_limit".into(), value: "80".into() }).await,
        Err(Error::Unsupported)
    ));
}
