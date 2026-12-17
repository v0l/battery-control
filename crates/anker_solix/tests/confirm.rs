use anker_solix::crypto::{encrypt, gcm_encrypt_nonce, SECURE_NONCE};
use anker_solix::protocol::{build_packet, PATTERN_SESSION_A};
use anker_solix::{AnkerError, Device, Link, Model};
use async_trait::async_trait;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const SECRET: [u8; 32] = [7; 32];
const KEY: [u8; 16] = [9; 16];

struct Fake {
    replies: VecDeque<Vec<u8>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
}

#[async_trait]
impl Link for Fake {
    async fn write(&mut self, bytes: &[u8], _acknowledged: bool) -> anker_solix::Result<()> {
        self.writes.lock().unwrap().push(bytes.to_vec());
        Ok(())
    }
    async fn next_notification(&mut self) -> Option<Vec<u8>> {
        self.replies.pop_front()
    }
    async fn disconnect(&mut self) -> anker_solix::Result<()> {
        Ok(())
    }
}

fn tlv(id: u8, value: &[u8]) -> Vec<u8> {
    let mut out = vec![id, value.len() as u8];
    out.extend_from_slice(value);
    out
}

fn cbc_frame(model: Model, params: &[u8]) -> Vec<u8> {
    let cmd = model.telemetry_commands()[0];
    let mut payload = vec![0x11];
    payload.extend(encrypt(&SECRET, params));
    build_packet(PATTERN_SESSION_A, cmd, &payload)
}

fn gcm_frame(cmd: [u8; 2], params: &[u8]) -> Vec<u8> {
    let mut payload = vec![0x11];
    payload.extend(gcm_encrypt_nonce(&KEY, &SECURE_NONCE, params));
    build_packet(PATTERN_SESSION_A, cmd, &payload)
}

fn ac_frame(on: bool) -> Vec<u8> {
    cbc_frame(Model::Gen1, &[tlv(0xbb, &[0, on as u8]), tlv(0xc1, &[0, 80])].concat())
}

fn dc_frame(on: bool) -> Vec<u8> {
    cbc_frame(Model::Gen1, &[tlv(0xb2, &[0, on as u8, 5]), tlv(0xc1, &[0, 80])].concat())
}

fn settings_vector(standby_minutes: u16) -> Vec<u8> {
    let mut a4 = vec![0u8; 24];
    a4[14..16].copy_from_slice(&standby_minutes.to_be_bytes());
    a4
}

fn standby_frame(minutes: u16) -> Vec<u8> {
    gcm_frame([0xc9, 0x00], &tlv(0xa4, &settings_vector(minutes)))
}

fn standby_ack() -> Vec<u8> {
    build_packet(PATTERN_SESSION_A, [0x49, 0x03], &[0u8; 20])
}

fn corrupt(mut frame: Vec<u8>) -> Vec<u8> {
    let last = frame.len() / 2;
    frame[last] ^= 0x01;
    frame
}

fn plain_device(replies: Vec<Vec<u8>>) -> (Device, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let link = Fake { replies: replies.into(), writes: writes.clone() };
    (Device::from_link(Box::new(link), "fake", Model::Gen1, SECRET), writes)
}

fn secure_device(replies: Vec<Vec<u8>>) -> (Device, Arc<Mutex<Vec<Vec<u8>>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let link = Fake { replies: replies.into(), writes: writes.clone() };
    let device = Device::from_link(Box::new(link), "fake", Model::C1000Gen2, SECRET)
        .with_secure_session(KEY, SECURE_NONCE);
    (device, writes)
}

#[tokio::test]
async fn ac_off_write_confirmed_when_telemetry_reports_off() {
    let (mut d, writes) = plain_device(vec![ac_frame(false)]);
    d.set_ac(false).await.unwrap();
    assert_eq!(writes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn ac_write_ignored_by_the_device_is_not_confirmed() {
    let (mut d, _) = plain_device(vec![ac_frame(true)]);
    let err = d.set_ac(false).await.unwrap_err();
    assert!(matches!(err, AnkerError::NotConfirmed { .. }), "{err:?}");
}

#[tokio::test]
async fn ac_write_with_a_corrupted_reply_is_an_error_never_ok() {
    let (mut d, _) = plain_device(vec![corrupt(ac_frame(false))]);
    let err = d.set_ac(false).await.unwrap_err();
    assert!(matches!(err, AnkerError::ResponseTimeout), "{err:?}");
}

#[tokio::test]
async fn dc_off_write_confirmed_when_telemetry_reports_off() {
    let (mut d, _) = plain_device(vec![dc_frame(false)]);
    d.set_dc(false).await.unwrap();
}

#[tokio::test]
async fn dc_write_ignored_by_the_device_is_not_confirmed() {
    let (mut d, _) = plain_device(vec![dc_frame(true)]);
    let err = d.set_dc(false).await.unwrap_err();
    assert!(matches!(err, AnkerError::NotConfirmed { .. }), "{err:?}");
}

#[tokio::test]
async fn dc_write_with_a_corrupted_reply_is_an_error_never_ok() {
    let (mut d, _) = plain_device(vec![corrupt(dc_frame(false))]);
    let err = d.set_dc(false).await.unwrap_err();
    assert!(matches!(err, AnkerError::ResponseTimeout), "{err:?}");
}

#[tokio::test]
async fn standby_timeout_write_confirmed_when_telemetry_reports_it() {
    let (mut d, writes) = secure_device(vec![standby_ack(), standby_frame(30)]);
    d.set_standby_timeout(30).await.unwrap();
    assert_eq!(writes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn standby_timeout_write_ignored_by_the_device_is_not_confirmed() {
    let (mut d, _) = secure_device(vec![standby_ack(), standby_frame(10)]);
    let err = d.set_standby_timeout(30).await.unwrap_err();
    assert!(matches!(err, AnkerError::NotConfirmed { .. }), "{err:?}");
}

#[tokio::test]
async fn standby_timeout_write_with_a_corrupted_reply_is_an_error_never_ok() {
    let (mut d, _) = secure_device(vec![standby_ack(), corrupt(standby_frame(30))]);
    let err = d.set_standby_timeout(30).await.unwrap_err();
    assert!(matches!(err, AnkerError::ResponseTimeout), "{err:?}");
}
