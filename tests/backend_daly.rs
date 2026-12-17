use async_trait::async_trait;
use battery_control::backends::daly::DalyLink;
use battery_control::backends::DalyBattery;
use battery_control::{Battery, Command, DeviceInfo, Error, Result};
use dalybms_lib::protocol::{MosfetMode, MosfetStatus, Soc};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq)]
enum Behaviour {
    Applies,
    Ignores,
    CorruptedReply,
}

struct State {
    charging: bool,
    discharging: bool,
    soc: f32,
    writes: usize,
}

struct Fake {
    behaviour: Behaviour,
    state: Arc<Mutex<State>>,
}

fn checksum_error() -> Error {
    Error::Transport("CheckSumError".into())
}

#[async_trait]
impl DalyLink for Fake {
    async fn set_charge_mosfet(&mut self, on: bool) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        s.writes += 1;
        if self.behaviour == Behaviour::Applies {
            s.charging = on;
        }
        Ok(())
    }
    async fn set_discharge_mosfet(&mut self, on: bool) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        s.writes += 1;
        if self.behaviour == Behaviour::Applies {
            s.discharging = on;
        }
        Ok(())
    }
    async fn set_soc(&mut self, percent: f32) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        s.writes += 1;
        if self.behaviour == Behaviour::Applies {
            s.soc = percent;
        }
        Ok(())
    }
    async fn soc(&mut self) -> Result<Soc> {
        if self.behaviour == Behaviour::CorruptedReply {
            return Err(checksum_error());
        }
        let s = self.state.lock().unwrap();
        Ok(Soc { total_voltage: 52.0, current: 0.0, soc_percent: s.soc })
    }
    async fn mosfet_status(&mut self) -> Result<MosfetStatus> {
        if self.behaviour == Behaviour::CorruptedReply {
            return Err(checksum_error());
        }
        let s = self.state.lock().unwrap();
        Ok(MosfetStatus {
            mode: MosfetMode::Stationary,
            charging_mosfet: s.charging,
            discharging_mosfet: s.discharging,
            bms_cycles: 3,
            capacity_ah: 50.0,
        })
    }
}

fn battery(behaviour: Behaviour) -> (DalyBattery, Arc<Mutex<State>>) {
    let state = Arc::new(Mutex::new(State { charging: true, discharging: true, soc: 80.0, writes: 0 }));
    let fake = Fake { behaviour, state: state.clone() };
    (DalyBattery::from_link(Box::new(fake), DeviceInfo::default()), state)
}

fn toggle(id: &str, on: bool) -> Command {
    Command::Toggle { id: id.into(), on }
}

fn set_soc(percent: &str) -> Command {
    Command::Set { id: "soc".into(), value: percent.into() }
}

#[tokio::test]
async fn charge_mosfet_off_is_confirmed_when_the_status_read_says_off() {
    let (mut b, state) = battery(Behaviour::Applies);
    b.execute(toggle("charging", false)).await.unwrap();
    assert!(!state.lock().unwrap().charging);
}

#[tokio::test]
async fn charge_mosfet_write_the_device_ignores_is_not_confirmed() {
    let (mut b, state) = battery(Behaviour::Ignores);
    let err = b.execute(toggle("charging", false)).await.unwrap_err();
    assert!(matches!(err, Error::NotConfirmed { .. }), "{err:?}");
    assert_eq!(state.lock().unwrap().writes, 1);
}

#[tokio::test]
async fn charge_mosfet_write_with_a_corrupted_status_reply_is_an_error_never_ok() {
    let (mut b, _) = battery(Behaviour::CorruptedReply);
    let err = b.execute(toggle("charging", false)).await.unwrap_err();
    assert!(matches!(err, Error::Transport(_)), "{err:?}");
}

#[tokio::test]
async fn discharge_mosfet_off_is_confirmed_when_the_status_read_says_off() {
    let (mut b, state) = battery(Behaviour::Applies);
    b.execute(toggle("discharging", false)).await.unwrap();
    assert!(!state.lock().unwrap().discharging);
}

#[tokio::test]
async fn discharge_mosfet_write_the_device_ignores_is_not_confirmed() {
    let (mut b, _) = battery(Behaviour::Ignores);
    let err = b.execute(toggle("discharging", false)).await.unwrap_err();
    assert!(matches!(err, Error::NotConfirmed { .. }), "{err:?}");
}

#[tokio::test]
async fn discharge_mosfet_write_with_a_corrupted_status_reply_is_an_error_never_ok() {
    let (mut b, _) = battery(Behaviour::CorruptedReply);
    let err = b.execute(toggle("discharging", false)).await.unwrap_err();
    assert!(matches!(err, Error::Transport(_)), "{err:?}");
}

#[tokio::test]
async fn soc_write_is_confirmed_when_the_soc_read_matches() {
    let (mut b, state) = battery(Behaviour::Applies);
    b.execute(set_soc("55")).await.unwrap();
    assert_eq!(state.lock().unwrap().soc, 55.0);
}

#[tokio::test]
async fn soc_write_the_device_ignores_is_not_confirmed() {
    let (mut b, _) = battery(Behaviour::Ignores);
    let err = b.execute(set_soc("55")).await.unwrap_err();
    assert!(matches!(err, Error::NotConfirmed { .. }), "{err:?}");
}

#[tokio::test]
async fn soc_write_with_a_corrupted_soc_reply_is_an_error_never_ok() {
    let (mut b, _) = battery(Behaviour::CorruptedReply);
    let err = b.execute(set_soc("55")).await.unwrap_err();
    assert!(matches!(err, Error::Transport(_)), "{err:?}");
}
