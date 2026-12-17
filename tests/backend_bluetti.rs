use async_trait::async_trait;
use battery_control::backends::BluettiStation;
use battery_control::{Battery, Capabilities, Command, Error, Reading};
use bluetti::transport::Transport;
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

mod common;

#[derive(Deserialize)]
struct Fixture {
    read_core: Exchange,
    read_battery: Exchange,
    control: Vec<Control>,
}

#[derive(Deserialize)]
struct Exchange {
    request: String,
    response: String,
}

#[derive(Deserialize)]
struct Control {
    id: String,
    on: bool,
    request: String,
    response: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("crates/bluetti/tests/fixtures/ac200m_exchange.toml");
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
    async fn open(&mut self) -> bluetti::Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> bluetti::Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> bluetti::Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        let (expected, reply) = self.script.pop_front().expect("write beyond the script");
        assert_eq!(hex::encode(data), hex::encode(expected));
        self.pending.push_back(reply);
        Ok(data.len())
    }
    async fn read_frame(&mut self) -> bluetti::Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
}

async fn station(
    script: Vec<(Vec<u8>, Vec<u8>)>,
) -> (BluettiStation, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake { script: script.into(), pending: VecDeque::new(), writes: writes.clone() };
    (BluettiStation::from_transport(Box::new(t)).await.unwrap(), writes)
}

fn snapshot(f: &Fixture) -> Vec<(Vec<u8>, Vec<u8>)> {
    vec![
        (bytes(&f.read_core.request), bytes(&f.read_core.response)),
        (bytes(&f.read_battery.request), bytes(&f.read_battery.response)),
    ]
}

#[tokio::test]
async fn battery_status_matches_the_fixture_exchange() {
    let f = fixture();
    let (mut s, writes) = station(snapshot(&f)).await;
    let st = s.status().await.unwrap();
    assert_eq!(st.get(Reading::Soc), Some(83.0));
    assert!((st.get(Reading::Voltage).unwrap() - 52.36).abs() < 1e-3);
    assert_eq!(st.get(Reading::PowerIn), Some(120.0));
    assert_eq!(st.get(Reading::PowerOut), Some(390.0));
    assert_eq!(st.cells.len(), 4);
    let ac = st.ports.iter().find(|p| p.id == "ac").unwrap();
    assert_eq!(ac.on, Some(true));
    assert_eq!(ac.watts, Some(350.0));
    let dc = st.ports.iter().find(|p| p.id == "dc").unwrap();
    assert_eq!(dc.on, Some(false));
    assert_eq!(s.info().model.as_deref(), Some("AC200M"));
    assert_eq!(writes.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn toggles_write_exactly_the_documented_frames() {
    let f = fixture();
    for c in &f.control {
        let core = core_with_outputs(&f, c.id == "ac" && c.on, c.id == "dc" && c.on);
        let script = vec![
            (bytes(&c.request), bytes(&c.response)),
            (bytes(&f.read_core.request), core),
        ];
        let (mut s, writes) = station(script).await;
        s.execute(Command::Toggle { id: c.id.clone(), on: c.on }).await.unwrap();
        assert_eq!(writes.lock().unwrap()[0], bytes(&c.request));
    }
}

fn core_with_outputs(f: &Fixture, ac: bool, dc: bool) -> Vec<u8> {
    let mut frame = bytes(&f.read_core.response);
    let at = |reg: usize| 3 + (reg - 10) * 2 + 1;
    frame[at(48)] = ac as u8;
    frame[at(49)] = dc as u8;
    let end = frame.len() - 2;
    let crc = modbus_lite::crc16(&frame[..end]);
    frame[end] = crc as u8;
    frame[end + 1] = (crc >> 8) as u8;
    frame
}

fn dc_on_script(f: &Fixture, after: Vec<u8>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let c = f.control.iter().find(|c| c.id == "dc" && c.on).unwrap();
    vec![(bytes(&c.request), bytes(&c.response)), (bytes(&f.read_core.request), after)]
}

#[tokio::test]
async fn output_switch_confirmed_by_the_reply_takes_its_state_from_the_reply() {
    common::capture_log();
    let f = fixture();
    let (mut s, _) = station(dc_on_script(&f, core_with_outputs(&f, true, true))).await;
    s.execute(Command::Toggle { id: "dc".into(), on: true }).await.unwrap();
    let lines = common::control_lines("toggle dc on");
    assert!(lines.iter().any(|l| l.contains("reply=acknowledged")), "{lines:?}");
}

#[tokio::test]
async fn output_switch_the_device_ignores_is_not_confirmed() {
    common::capture_log();
    let f = fixture();
    let (mut s, _) = station(dc_on_script(&f, bytes(&f.read_core.response))).await;
    let err = s.execute(Command::Toggle { id: "dc".into(), on: true }).await.unwrap_err();
    assert!(matches!(err, Error::NotConfirmed { .. }), "{err:?}");
    let lines = common::control_lines("toggle dc on");
    assert!(lines.iter().any(|l| l.contains("not confirmed")), "{lines:?}");
}

#[tokio::test]
async fn output_switch_with_a_corrupted_reply_is_an_error_never_ok() {
    let f = fixture();
    let mut bad = core_with_outputs(&f, true, true);
    bad[10] ^= 0x01;
    let (mut s, _) = station(dc_on_script(&f, bad)).await;
    let res = s.execute(Command::Toggle { id: "dc".into(), on: true }).await;
    assert!(res.is_err(), "{res:?}");
}

#[tokio::test]
async fn commands_the_capability_list_does_not_offer_are_unsupported() {
    let (mut s, writes) = station(Vec::new()).await;
    assert!(!s.capabilities().contains(Capabilities::TOGGLE_CHARGE));
    assert!(matches!(
        s.execute(Command::Set { id: "charge_limit".into(), value: "80".into() }).await,
        Err(Error::Unsupported)
    ));
    assert!(matches!(
        s.execute(Command::Toggle { id: "usb".into(), on: true }).await,
        Err(Error::InvalidArgument(_))
    ));
    assert!(writes.lock().unwrap().is_empty());
}
