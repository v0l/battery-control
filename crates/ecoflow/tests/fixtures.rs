use async_trait::async_trait;
use ecoflow::packet::Packet;
use ecoflow::protobuf::decode_hd31;
use ecoflow::session::{Handshake, HandshakeError, Stage};
use ecoflow::transport::Transport;
use ecoflow::{Ecoflow, Error, KeyPair, Result};
use num_bigint::BigUint;
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
struct Fixture {
    serial: String,
    user_id: String,
    client_private: u64,
    step: Vec<Step>,
    telemetry_float: SocFrame,
    telemetry_varint: SocFrame,
    xor_packet: XorPacket,
}

#[derive(Deserialize, Clone)]
struct Step {
    name: String,
    client: String,
    device: String,
}

#[derive(Deserialize)]
struct SocFrame {
    frame: String,
    soc: f64,
}

#[derive(Deserialize)]
struct XorPacket {
    bytes: String,
    plain_payload: String,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hd31_session.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

fn keypair(f: &Fixture) -> KeyPair {
    KeyPair::from_private(BigUint::from(f.client_private))
}

type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

struct Fake {
    script: VecDeque<(Vec<u8>, Vec<u8>)>,
    tail: VecDeque<Vec<u8>>,
    pending: VecDeque<Vec<u8>>,
    writes: Writes,
}

fn fake(
    script: Vec<(Vec<u8>, Vec<u8>)>,
    tail: Vec<Vec<u8>>,
) -> (Box<dyn Transport>, Writes) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let t = Fake { script: script.into(), tail: tail.into(), pending: VecDeque::new(), writes: writes.clone() };
    (Box::new(t), writes)
}

#[async_trait]
impl Transport for Fake {
    async fn open(&mut self) -> Result<()> {
        Ok(())
    }
    async fn close(&mut self) -> Result<()> {
        Ok(())
    }
    async fn write(&mut self, data: &[u8]) -> Result<usize> {
        self.writes.lock().unwrap().push(data.to_vec());
        if let Some((expected, reply)) = self.script.pop_front() {
            assert_eq!(hex::encode(data), hex::encode(expected), "unexpected write");
            let mid = reply.len() / 2;
            self.pending.push_back(reply[..mid].to_vec());
            self.pending.push_back(reply[mid..].to_vec());
            if self.script.is_empty() {
                self.pending.extend(self.tail.drain(..));
            }
        }
        Ok(data.len())
    }
    async fn read_frame(&mut self) -> Result<Vec<u8>> {
        Ok(self.pending.pop_front().unwrap_or_default())
    }
}

fn script(f: &Fixture) -> Vec<(Vec<u8>, Vec<u8>)> {
    f.step.iter().map(|s| (bytes(&s.client), bytes(&s.device))).collect()
}

fn drive(f: &Fixture) -> (Handshake, Vec<Vec<u8>>) {
    let (mut hs, first) = Handshake::start_with(keypair(f), &f.serial, &f.user_id);
    let mut sent = vec![first];
    for s in &f.step {
        if let Some(next) = hs.on_notification(&bytes(&s.device)).unwrap() {
            sent.push(next);
        }
    }
    (hs, sent)
}

#[test]
fn handshake_sends_the_documented_client_frames_and_reaches_ready() {
    let f = fixture();
    let (hs, sent) = drive(&f);
    assert_eq!(hs.stage(), Stage::Ready);
    assert!(hs.is_ready());
    assert_eq!(sent.len(), f.step.len());
    for (frame, step) in sent.iter().zip(&f.step) {
        assert_eq!(hex::encode(frame), step.client, "{}", step.name);
    }
}

#[test]
fn auth_secret_frame_is_the_documented_one_and_decrypts_to_the_md5_secret() {
    let f = fixture();
    let (hs, sent) = drive(&f);
    let auth = hs.decode_packets(sent.last().unwrap());
    assert_eq!(auth.len(), 1);
    assert_eq!((auth[0].cmd_set, auth[0].cmd_id), (0x35, 0x86));
    assert_eq!(auth[0].payload, ecoflow::crypto::auth_secret(&f.user_id, &f.serial));
}

#[test]
fn telemetry_frames_decode_to_the_fixture_soc() {
    let f = fixture();
    let (hs, _) = drive(&f);
    for t in [&f.telemetry_float, &f.telemetry_varint] {
        let packets = hs.decode_packets(&bytes(&t.frame));
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0].cmd_set, 0x0C);
        let telemetry = decode_hd31(&packets[0].payload);
        assert_eq!(telemetry.soc, Some(t.soc));
    }
}

#[test]
fn xor_masked_payload_unmasks_to_the_plain_payload() {
    let f = fixture();
    let masked = Packet::from_bytes(&bytes(&f.xor_packet.bytes), true).unwrap();
    assert_eq!(masked.payload, bytes(&f.xor_packet.plain_payload));
    let unmasked = Packet::from_bytes(&bytes(&f.xor_packet.bytes), false).unwrap();
    assert_ne!(unmasked.payload, bytes(&f.xor_packet.plain_payload));
}

#[tokio::test]
async fn replayed_handshake_through_the_handle_writes_the_documented_frames() {
    let f = fixture();
    let (t, writes) = fake(script(&f), vec![bytes(&f.telemetry_float.frame)]);
    let mut dev = Ecoflow::with_transport_keypair(t, &f.serial, &f.user_id, keypair(&f)).await.unwrap();
    let want: Vec<Vec<u8>> = f.step.iter().map(|s| bytes(&s.client)).collect();
    assert_eq!(*writes.lock().unwrap(), want);
    assert_eq!(dev.model(), "Smart Home Panel 2");
    let soc = dev.read().await.unwrap().soc;
    assert_eq!(soc, Some(f.telemetry_float.soc));
}

#[tokio::test]
async fn every_single_bit_flip_in_the_handshake_replies_is_an_error_or_the_same_session() {
    let f = fixture();
    for index in 0..f.step.len() {
        let good = bytes(&f.step[index].device);
        for byte in 0..good.len() {
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[byte] ^= 1 << bit;
                let mut s = script(&f);
                s[index].1 = bad;
                let (t, writes) = fake(s, Vec::new());
                let outcome = Ecoflow::with_transport_keypair(t, &f.serial, &f.user_id, keypair(&f)).await;
                if outcome.is_ok() {
                    let want: Vec<Vec<u8>> = f.step.iter().map(|s| bytes(&s.client)).collect();
                    assert_eq!(*writes.lock().unwrap(), want, "step {index} byte {byte} bit {bit}");
                }
            }
        }
    }
}

#[tokio::test]
async fn every_single_bit_flip_in_a_telemetry_frame_is_dropped_or_the_same_soc() {
    let f = fixture();
    let (hs, _) = drive(&f);
    let good = bytes(&f.telemetry_float.frame);
    for byte in 0..good.len() {
        for bit in 0..8 {
            let mut bad = good.clone();
            bad[byte] ^= 1 << bit;
            for p in hs.decode_packets(&bad) {
                if p.cmd_set == 0x0C {
                    let soc = decode_hd31(&p.payload).soc;
                    assert!(soc.is_none() || soc == Some(f.telemetry_float.soc), "byte {byte} bit {bit}");
                }
            }
        }
    }
}

#[test]
fn truncated_and_wrong_stage_frames_are_errors() {
    let f = fixture();
    for index in 0..f.step.len() {
        let good = bytes(&f.step[index].device);
        for len in 0..good.len() {
            let (mut hs, _) = Handshake::start_with(keypair(&f), &f.serial, &f.user_id);
            for s in &f.step[..index] {
                hs.on_notification(&bytes(&s.device)).unwrap();
            }
            let result = hs.on_notification(&good[..len]);
            assert!(
                matches!(result, Err(HandshakeError::BadResponse(_))),
                "step {index} cut to {len}"
            );
            assert!(!hs.is_ready());
        }
    }
    let (mut hs, _) = Handshake::start_with(keypair(&f), &f.serial, &f.user_id);
    assert!(hs.on_notification(&bytes(&f.step[1].device)).is_err());
}

#[tokio::test]
async fn handshake_that_never_completes_is_an_error() {
    let f = fixture();
    let (t, _) = fake(script(&f)[..2].to_vec(), Vec::new());
    let outcome = Ecoflow::with_transport_keypair(t, &f.serial, &f.user_id, keypair(&f)).await;
    assert!(matches!(outcome, Err(Error::Timeout) | Err(Error::Protocol(_))));
}
