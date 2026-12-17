//! Async BLE session with a SOLIX power station: discovery, the ECDH
//! negotiation handshake, encrypted command transmission and telemetry receive.

use crate::crypto::{
    decrypt, derive_shared_secret, gcm_decrypt_noverify, gcm_decrypt_noverify_nonce, gcm_encrypt, gcm_encrypt_nonce, SECURE_KEY,
};
use crate::error::{AnkerError, Result};
use crate::model::{Model, Telemetry};
use crate::protocol::*;
use crate::link::{BleLink, Link};
use btleplug::api::{Central, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::{Adapter, Manager, Peripheral};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// A discovered SOLIX device advertisement.
#[derive(Debug, Clone)]
pub struct Discovered {
    pub name: String,
    /// The BLE MAC address. **Note:** macOS does not expose the MAC and reports
    /// `00:00:00:00:00:00`; use [`Discovered::id`] for a stable identifier.
    pub address: String,
    /// A stable, per-host hardware identifier: the MAC on Linux, or the
    /// CoreBluetooth peripheral UUID on macOS (where the MAC is unavailable).
    /// Unique per device even when names collide.
    pub id: String,
    pub rssi: Option<i16>,
    pub model: Model,
    peripheral: Peripheral,
}

pub const TELEMETRY_WAIT: Duration = Duration::from_secs(12);

/// A negotiated session with a power station.
pub struct Device {
    link: Box<dyn Link>,
    model: Model,
    name: String,
    shared_secret: [u8; 32],
    /// Reference instant for the replay-protection timestamp (set at stage 3).
    negotiated_at: Instant,
    fragmenter: Fragmenter,
    /// Raw TLV params from the most recent decoded telemetry snapshot.
    last_params: Params,
    /// Session AES-128-GCM key once the *secure* (gen-2 settings) channel is
    /// negotiated. Present only after [`Device::negotiate_secure`].
    secure_key: Option<[u8; 16]>,
    /// Session GCM nonce (derived from the ECDH secret post-handshake).
    secure_nonce: [u8; 12],
}

async fn first_adapter() -> Result<Adapter> {
    let manager = Manager::new().await?;
    let adapters = manager.adapters().await?;
    adapters.into_iter().next().ok_or(AnkerError::NoAdapter)
}

fn uuid(s: &str) -> Uuid {
    Uuid::parse_str(s).expect("static UUID is valid")
}

/// Scan for nearby SOLIX / Prime devices for `secs` seconds.
pub async fn scan(secs: u64) -> Result<Vec<Discovered>> {
    let adapter = first_adapter().await?;
    adapter.start_scan(ScanFilter::default()).await?;
    tokio::time::sleep(Duration::from_secs(secs)).await;

    let identifier = uuid(UUID_IDENTIFIER);
    let mut found = Vec::new();
    for p in adapter.peripherals().await? {
        let props = match p.properties().await? {
            Some(props) => props,
            None => continue,
        };
        let advertises_anker = props.services.contains(&identifier);
        let name = props.local_name.clone().unwrap_or_default();
        // Some stacks don't surface the service UUID; fall back to name hints.
        let looks_anker = advertises_anker
            || name.to_ascii_uppercase().contains("ANKER")
            || name.to_ascii_uppercase().contains("SOLIX");
        if !looks_anker {
            continue;
        }
        let address = p.address().to_string();
        found.push(Discovered {
            model: Model::detect(&name),
            name,
            id: stable_id(&address, &p),
            address,
            rssi: props.rssi,
            peripheral: p,
        });
    }
    let _ = adapter.stop_scan().await;
    Ok(found)
}

/// Compute a stable hardware id: prefer a real MAC, else the platform peripheral
/// id (a UUID on macOS), stripped of btleplug's `PeripheralId(...)` wrapper.
fn stable_id(address: &str, peripheral: &Peripheral) -> String {
    if !address.is_empty() && address != "00:00:00:00:00:00" {
        return address.to_string();
    }
    let dbg = format!("{:?}", btleplug::api::Peripheral::id(peripheral));
    dbg.trim_start_matches("PeripheralId")
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim_matches('"')
        .to_string()
}

impl Discovered {
    /// Connect and run the full encryption handshake, returning a ready session.
    ///
    /// Connects to the exact discovered peripheral, so it works even on macOS
    /// where the MAC address is unavailable.
    pub async fn connect(self) -> Result<Device> {
        Device::connect(self.peripheral, self.name, self.model).await
    }

    /// Connect using the secure (AES-128-GCM) channel for settings writes.
    pub async fn connect_secure(self) -> Result<Device> {
        Device::connect_secure(self.peripheral, self.name, self.model).await
    }
}

impl Device {
    pub fn from_link(
        link: Box<dyn Link>,
        name: impl Into<String>,
        model: Model,
        shared_secret: [u8; 32],
    ) -> Device {
        Device {
            link,
            model,
            name: name.into(),
            shared_secret,
            negotiated_at: Instant::now(),
            fragmenter: Fragmenter::new(),
            last_params: Params::new(),
            secure_key: None,
            secure_nonce: crate::crypto::SECURE_NONCE,
        }
    }

    pub fn with_secure_session(mut self, key: [u8; 16], nonce: [u8; 12]) -> Device {
        self.secure_key = Some(key);
        self.secure_nonce = nonce;
        self
    }

    pub fn model(&self) -> Model {
        self.model
    }
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Find a device by name substring (case-insensitive) or MAC address and connect.
    pub async fn find_and_connect(target: &str, scan_secs: u64) -> Result<Device> {
        let want = target.to_ascii_lowercase();
        let devices = scan(scan_secs).await?;
        let chosen = devices
            .into_iter()
            .find(|d| {
                d.address.to_ascii_lowercase() == want
                    || d.name.to_ascii_lowercase().contains(&want)
            })
            .ok_or_else(|| AnkerError::DeviceNotFound(target.to_string()))?;
        chosen.connect().await
    }

    /// Like [`Device::find_and_connect`] but negotiates the secure GCM channel.
    pub async fn find_and_connect_secure(target: &str, scan_secs: u64) -> Result<Device> {
        let want = target.to_ascii_lowercase();
        let chosen = scan(scan_secs)
            .await?
            .into_iter()
            .find(|d| {
                d.address.to_ascii_lowercase() == want
                    || d.name.to_ascii_lowercase().contains(&want)
            })
            .ok_or_else(|| AnkerError::DeviceNotFound(target.to_string()))?;
        chosen.connect_secure().await
    }

    async fn connect(peripheral: Peripheral, name: String, model: Model) -> Result<Device> {
        let mut dev = Self::setup(peripheral, name, model).await?;
        dev.negotiate().await?;
        if let Some((cmd, payload)) = dev.model.subscribe_command() {
            dev.send_command(cmd, payload).await?;
        }
        Ok(dev)
    }

    /// Connect and negotiate the **secure** (AES-128-GCM) channel instead of the
    /// basic one — required for gen-2 settings writes.
    pub async fn connect_secure(
        peripheral: Peripheral,
        name: String,
        model: Model,
    ) -> Result<Device> {
        let mut dev = Self::setup(peripheral, name, model).await?;
        dev.negotiate_secure().await?;
        if let Some((cmd, payload)) = dev.model.subscribe_command() {
            dev.send_secure(cmd, payload).await?;
        }
        Ok(dev)
    }

    async fn setup(peripheral: Peripheral, name: String, model: Model) -> Result<Device> {
        if !peripheral.is_connected().await? {
            peripheral.connect().await?;
        }
        peripheral.discover_services().await?;

        let chars = peripheral.characteristics();
        let cmd_char = chars
            .iter()
            .find(|c| c.uuid == uuid(UUID_COMMAND))
            .cloned()
            .ok_or(AnkerError::CharacteristicNotFound("command"))?;
        let telemetry_char = chars
            .iter()
            .find(|c| c.uuid == uuid(UUID_TELEMETRY))
            .cloned()
            .ok_or(AnkerError::CharacteristicNotFound("telemetry"))?;

        peripheral.subscribe(&telemetry_char).await?;
        let notifications = peripheral.notifications().await?;

        let dev = Device {
            link: Box::new(BleLink { peripheral, cmd_char, notifications }),
            model,
            name,
            shared_secret: [0u8; 32],
            negotiated_at: Instant::now(),
            fragmenter: Fragmenter::new(),
            last_params: Params::new(),
            secure_key: None,
            secure_nonce: crate::crypto::SECURE_NONCE,
        };

        Ok(dev)
    }

    // Takes `&mut self` (not `&self`) so the returned future captures `&mut
    // Device` rather than `&Device`; the latter would require `Device: Sync`,
    // which fails because the boxed notification stream is `Send` but not `Sync`.
    async fn write_raw(&mut self, bytes: &[u8]) -> Result<()> {
        self.link.write(bytes, true).await
    }

    /// Fire-and-forget write (no ATT response wait). Used for control commands:
    /// some SOLIX firmwares don't send a write-response for output-control
    /// writes, so a with-response write blocks forever. The command's effect is
    /// confirmed out-of-band via the telemetry stream instead.
    async fn write_raw_no_ack(&mut self, bytes: &[u8]) -> Result<()> {
        self.link.write(bytes, false).await
    }

    /// Run the fixed ECDH handshake until an encrypted session is established.
    async fn negotiate(&mut self) -> Result<()> {
        self.write_raw(&hex::decode(NEGOTIATION_COMMAND_0).unwrap())
            .await?;

        let overall = Duration::from_secs(90);
        let start = Instant::now();

        loop {
            if start.elapsed() > overall {
                return Err(AnkerError::NegotiationTimeout);
            }
            let notif = match tokio::time::timeout(
                Duration::from_secs(15),
                self.link.next_notification(),
            )
            .await
            {
                Ok(Some(n)) => n,
                Ok(None) => return Err(AnkerError::NegotiationTimeout),
                Err(_) => return Err(AnkerError::NegotiationTimeout),
            };

            let packet = match split_packet(&notif) {
                Ok(p) => p,
                Err(e) => {
                    log::debug!("ignoring malformed packet during negotiation: {e}");
                    continue;
                }
            };

            if packet.pattern != PATTERN_NEGOTIATION {
                log::debug!("non-negotiation packet {:02x?} ignored", packet.pattern);
                continue;
            }

            if self.handle_negotiation_stage(&packet).await? {
                log::info!("encrypted session negotiated with '{}'", self.name);
                return Ok(());
            }
        }
    }

    /// Handle one negotiation packet. Returns `true` once the session is ready.
    async fn handle_negotiation_stage(&mut self, packet: &Packet) -> Result<bool> {
        match packet.cmd {
            [0x08, 0x01] => {
                self.write_raw(&hex::decode(NEGOTIATION_COMMAND_1).unwrap())
                    .await?;
            }
            [0x08, 0x03] => {
                self.write_raw(&hex::decode(NEGOTIATION_COMMAND_2).unwrap())
                    .await?;
            }
            [0x08, 0x29] => {
                // Timestamp reference for replay protection is set here.
                self.negotiated_at = Instant::now();
                self.write_raw(&hex::decode(NEGOTIATION_COMMAND_3).unwrap())
                    .await?;
            }
            [0x08, 0x05] => {
                self.write_raw(&hex::decode(NEGOTIATION_COMMAND_4).unwrap())
                    .await?;
            }
            [0x08, 0x21] => {
                let params = parse_params(&packet.payload);
                let pubkey = params
                    .get("a1")
                    .ok_or_else(|| AnkerError::Crypto("stage 5 missing device pubkey".into()))?;
                self.shared_secret = derive_shared_secret(pubkey)?;
                self.write_raw(&hex::decode(NEGOTIATION_COMMAND_5).unwrap())
                    .await?;
                return Ok(true);
            }
            other => {
                log::debug!("unexpected negotiation cmd {:02x?}", other);
            }
        }
        Ok(false)
    }

    /// Send an encrypted command. The replay-protection timestamp and trailer
    /// are appended before encryption.
    ///
    /// Takes `&mut self` so that the returned future is `Send` even though the
    /// notification stream is not `Sync`; this lets `Device` be driven from
    /// `Send` async contexts (e.g. trait objects).
    pub async fn send_command(&mut self, cmd: [u8; 2], payload: &[u8]) -> Result<()> {
        let packet = self.build_command_packet(cmd, payload);
        self.write_raw(&packet).await
    }

    /// Like [`send_command`](Self::send_command) but fire-and-forget (no ATT
    /// response wait). For output-control commands the device confirms via
    /// telemetry, and some firmwares never send a write-response.
    pub async fn send_command_no_ack(&mut self, cmd: [u8; 2], payload: &[u8]) -> Result<()> {
        let packet = self.build_command_packet(cmd, payload);
        self.write_raw_no_ack(&packet).await
    }

    fn build_command_packet(&self, cmd: [u8; 2], payload: &[u8]) -> Vec<u8> {
        let elapsed = self.negotiated_at.elapsed().as_secs() as u32;
        crate::protocol::encrypted_command_packet(&self.shared_secret, elapsed, cmd, payload)
    }

    /// Read the next framed packet from the notification stream (any pattern).
    pub async fn recv_packet(&mut self, timeout: Duration) -> Result<Packet> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AnkerError::ResponseTimeout);
            }
            let notif = match tokio::time::timeout(remaining, self.link.next_notification()).await {
                Ok(Some(n)) => n,
                _ => return Err(AnkerError::ResponseTimeout),
            };
            match split_packet(&notif) {
                Ok(p) => return Ok(p),
                Err(e) => {
                    log::debug!("ignoring malformed packet: {e}");
                    continue;
                }
            }
        }
    }

    /// Negotiate the gen-2 **secure** (AES-128-GCM) channel required for
    /// settings writes (charge/discharge limits, etc.).
    ///
    /// The ECDH handshake frames (cmd `40xx`) are GCM-encrypted with the fixed
    /// bootstrap key; after the pubkey exchange the session key = ECDH shared
    /// secret, used for all subsequent `send_secure` commands.
    pub async fn negotiate_secure(&mut self) -> Result<()> {
        // Handshake step plaintexts (guest / no-login).
        let steps: &[(u16, &str)] = &[
            (0x4001, "a1047de5606a"),
            (0x4003, "a1047de5606aa30120a40200f0"),
            (0x4029, "a1047de5606a"),
            (0x4005, "a1047ee5606aa30120a402fd00a50144a60102"),
        ];
        for (cmd, pt_hex) in steps {
            self.send_secure_neg(*cmd, &hex::decode(pt_hex).unwrap()).await?;
            let _resp = self.recv_packet(Duration::from_secs(10)).await?;
            log::debug!("secure handshake {cmd:#06x} -> resp {:02x?}", _resp.cmd);
        }

        // Send our ECDH public key (cmd 4021), read the device's pubkey (4821).
        let pubkey = crate::crypto::client_public_key();
        let mut body = vec![0xa1, 0x40];
        body.extend_from_slice(&pubkey);
        self.send_secure_neg(0x4021, &body).await?;

        let resp = self.recv_packet(Duration::from_secs(10)).await?;
        // Device response tag isn't verifiable; recover the payload via CTR.
        let pt = gcm_decrypt_noverify(&SECURE_KEY, &resp.payload);
        let params = parse_params(pt.strip_prefix(&[0x00]).unwrap_or(&pt));
        let dev_pub = params
            .get("a1")
            .ok_or_else(|| AnkerError::Crypto("secure stage missing device pubkey".into()))?;
        self.shared_secret = derive_shared_secret(dev_pub)?;
        // Session GCM key = low 16 bytes of the ECDH shared secret (same split
        // as the basic CBC channel); nonce + AAD stay the secure constants.
        let key: [u8; 16] = self.shared_secret[..16].try_into().unwrap();
        // Session nonce = next 12 bytes of the ECDH secret (GCM nonce length).
        self.secure_nonce = self.shared_secret[16..28].try_into().unwrap();
        self.secure_key = Some(key);
        self.negotiated_at = Instant::now();
        log::info!("secure GCM session established with '{}'", self.name);
        Ok(())
    }

    /// Build + send a GCM negotiation frame (pattern `030001`) with the
    /// bootstrap key.
    async fn send_secure_neg(&mut self, cmd: u16, plaintext: &[u8]) -> Result<()> {
        let ct = gcm_encrypt(&SECURE_KEY, plaintext);
        let packet = build_packet(PATTERN_NEGOTIATION, cmd.to_be_bytes(), &ct);
        self.write_raw(&packet).await
    }

    /// True once [`Device::negotiate_secure`] has established the session key.
    pub fn is_secure(&self) -> bool {
        self.secure_key.is_some()
    }

    /// Pass the gen-2 **auth gate** (`4022 getAesKey` + `4027 getAuthentication`)
    /// required before the device applies settings writes. Account/timestamp
    /// based; `uid` is the userId (guest terminalId works — pass `b""` or a
    /// stable id that matches the one-time `4023` button bond).
    ///
    /// Call after [`Device::negotiate_secure`]. Returns Ok once both frames are
    /// ACKed `00` (success).
    pub async fn authenticate(&mut self, uid: &[u8]) -> Result<()> {
        let ts = || {
            (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as u32)
                .to_be_bytes()
        };
        // 4022 getAesKey: a1=timestamp a2=userId a3=timeStampDifference(0)
        let t = ts();
        let p4022 = [
            &[0xa1u8, 0x04][..], &t[..],
            &[0xa2, uid.len() as u8][..], uid,
            &[0xa3, 0x04, 0, 0, 0, 0][..],
        ]
        .concat();
        let (_, r1) = self
            .send_secure_neg_session([0x40, 0x22], &p4022, Duration::from_secs(4))
            .await?;
        // 4027 getAuthentication: a1=timestamp a2=userId
        let t = ts();
        let p4027 = [&[0xa1u8, 0x04][..], &t[..], &[0xa2, uid.len() as u8][..], uid].concat();
        let (_, r2) = self
            .send_secure_neg_session([0x40, 0x27], &p4027, Duration::from_secs(4))
            .await?;
        if r1.first() != Some(&0) || r2.first() != Some(&0) {
            return Err(AnkerError::Crypto(format!(
                "auth gate rejected (4022={:02x?} 4027={:02x?}); run the one-time 4023 button bond",
                r1.first(), r2.first()
            )));
        }
        Ok(())
    }

    /// Run the auth gate (`4022 getAesKey` + `4027 getAuthentication`) and return
    /// the raw status bytes `(s4022, s4027)` without failing on rejection. A
    /// value of `0x00` is success; `0x0e` (`needAuthentication`) means the client
    /// isn't bound yet — run [`bind_user_id`](Self::bind_user_id) with the power
    /// button held. Requires a negotiated secure session.
    pub async fn auth_gate(&mut self, uid: &[u8]) -> Result<(u8, u8)> {
        let ts = || {
            (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as u32)
                .to_be_bytes()
        };
        let t = ts();
        let p4022 = [
            &[0xa1u8, 0x04][..], &t[..],
            &[0xa2, uid.len() as u8][..], uid,
            &[0xa3, 0x04, 0, 0, 0, 0][..],
        ]
        .concat();
        let (_, r1) = self
            .send_secure_neg_session([0x40, 0x22], &p4022, Duration::from_secs(4))
            .await?;
        let t = ts();
        let p4027 = [&[0xa1u8, 0x04][..], &t[..], &[0xa2, uid.len() as u8][..], uid].concat();
        let (_, r2) = self
            .send_secure_neg_session([0x40, 0x27], &p4027, Duration::from_secs(4))
            .await?;
        let (s22, s27) = (r1.first().copied().unwrap_or(0xff), r2.first().copied().unwrap_or(0xff));
        log::info!("auth_gate: 4022={s22:#04x} 4027={s27:#04x} (uid={:?})", String::from_utf8_lossy(uid));
        Ok((s22, s27))
    }

    /// Send the one-time `4023 bindUserId` bond for `uid`. The device only
    /// accepts it while the **power button is held** (~180 s window), so send it
    /// a few times. Returns the status byte (`0x00` = success). Requires a
    /// negotiated secure session. After a successful bond, [`auth_gate`](Self::auth_gate)
    /// succeeds on every reconnect (this crate uses a fixed client key).
    pub async fn bind_user_id(&mut self, uid: &[u8]) -> Result<u8> {
        let ts = (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32)
            .to_be_bytes();
        // 4023 bindUserId: a1=timestamp a2=accountId(uid) a3=utf8(userId)(uid)
        let payload = [
            &[0xa1u8, 0x04][..], &ts[..],
            &[0xa2, uid.len() as u8][..], uid,
            &[0xa3, uid.len() as u8][..], uid,
        ]
        .concat();
        let (_, r) = self
            .send_secure_neg_session([0x40, 0x23], &payload, Duration::from_secs(3))
            .await?;
        let s = r.first().copied().unwrap_or(0xff);
        log::info!("bind_user_id: 4023={s:#04x} (uid={:?})", String::from_utf8_lossy(uid));
        Ok(s)
    }

    /// Set the battery charge/discharge SoC limits (max / min %) on a gen-2
    /// station (C1000 Gen 2 verified). Requires a negotiated + authenticated
    /// secure session ([`Device::negotiate_secure`] then
    /// [`Device::authenticate`]).
    ///
    /// Wire: opcode `4103`, `a1 01 21 <field-id> 02 01 <value>` — field-id
    /// `0xaa` = charge/max, `0xab` = discharge/min (recovered by RE).
    pub async fn set_soc_limits(&mut self, max: u8, min: u8) -> Result<()> {
        self.set_setting([0x41, 0x03], 0xaa, max).await?;
        self.set_setting([0x41, 0x03], 0xab, min).await?;
        self.confirm("soc_limit_max", max as i64, |t| t.max_battery_percentage).await?;
        self.confirm("soc_limit_min", min as i64, |t| t.min_battery_percentage).await
    }

    /// Write a single gen-2 setting: `a1 01 21 <field-id> 02 01 <value>` on the
    /// given opcode, over the authenticated secure channel. This is the generic
    /// primitive behind all the named setters below (field-ids recovered by RE;
    /// see `docs/captures/settings_20260724.md`).
    pub async fn set_setting(&mut self, opcode: [u8; 2], field_id: u8, value: u8) -> Result<()> {
        let payload = [0xa1u8, 0x01, 0x21, field_id, 0x02, 0x01, value];
        self.send_secure_recv(opcode, &payload, Duration::from_secs(4)).await?;
        Ok(())
    }

    /// Write a 16-bit-valued setting: `a1 01 21 <field-id> 03 02 <hi> <lo>`
    /// (big-endian). Used for wider settings (timeouts in minutes, AC charge
    /// power in watts). Values <= 255 still use the 1-byte form.
    pub async fn set_setting16(&mut self, opcode: [u8; 2], field_id: u8, value: u16) -> Result<()> {
        // These are genuine u16 fields: always send the 2-byte form. A 1-byte
        // write lands in the high byte (verified), so never downgrade.
        let [hi, lo] = value.to_be_bytes();
        let payload = [0xa1u8, 0x01, 0x21, field_id, 0x03, 0x02, hi, lo];
        self.send_secure_recv(opcode, &payload, Duration::from_secs(4)).await?;
        Ok(())
    }

    /// Device standby / auto-shutdown timeout in minutes (`4103`/`0xa6`).
    pub async fn set_standby_timeout(&mut self, minutes: u16) -> Result<()> {
        self.set_setting16([0x41, 0x03], 0xa6, minutes).await?;
        self.confirm("standby_timeout", minutes as i64, |t| t.standby_timeout_min).await
    }

    /// Screen (LCD) timeout in minutes (`4103`/`0xa4`).
    pub async fn set_screen_timeout(&mut self, minutes: u16) -> Result<()> {
        self.set_setting16([0x41, 0x03], 0xa4, minutes).await?;
        self.confirm("screen_timeout", minutes as i64, |t| t.screen_timeout_min).await
    }

    /// AC charge (recharge) power limit in watts (`4101`/`0xa4`).
    pub async fn set_ac_charge_power(&mut self, watts: u16) -> Result<()> {
        self.set_setting16([0x41, 0x01], 0xa4, watts).await?;
        self.confirm("ac_charge_power", watts as i64, |t| t.ac_charge_power_w).await
    }

    /// LCD backlight brightness level (opcode `4103`, field `0xa3`).
    pub async fn set_brightness(&mut self, level: u8) -> Result<()> {
        self.set_setting([0x41, 0x03], 0xa3, level).await?;
        self.confirm("display_brightness", level as i64, |t| t.display_brightness).await
    }

    /// Output-port memory (remember on/off across power cycles); `4103`/`0xa8`.
    pub async fn set_port_memory(&mut self, on: bool) -> Result<()> {
        self.set_setting([0x41, 0x03], 0xa8, on as u8).await?;
        self.confirm("port_memory", on, |t| t.port_memory).await
    }

    /// AC output frequency in Hz (50 or 60); opcode `4101`, field `0xa5`.
    pub async fn set_ac_frequency(&mut self, hz: u8) -> Result<()> {
        self.set_setting([0x41, 0x01], 0xa5, hz).await?;
        self.confirm("ac_frequency", hz as i64, |t| t.ac_frequency_hz).await
    }

    /// Smart AC output mode on/off; opcode `4101`, field `0xa6`.
    pub async fn set_smart_ac(&mut self, on: bool) -> Result<()> {
        self.set_setting([0x41, 0x01], 0xa6, on as u8).await?;
        self.confirm("smart_ac", on, |t| t.smart_ac).await
    }

    /// Car-charger energy-saving mode on/off; opcode `4102`, field `0xa4`.
    pub async fn set_car_saving(&mut self, on: bool) -> Result<()> {
        self.set_setting([0x41, 0x02], 0xa4, on as u8).await?;
        self.confirm("car_saving", on, |t| t.car_saving).await
    }

    /// Clock screensaver on/off; opcode `4091`, field `0xa2`.
    pub async fn set_screensaver(&mut self, on: bool) -> Result<()> {
        self.set_setting([0x40, 0x91], 0xa2, on as u8).await?;
        self.confirm("screensaver", on, |t| t.screensaver).await
    }

    /// Send a **session-key GCM** frame on the *negotiation* channel (pattern
    /// `030001`) and return the device's decrypted `(cmd, plaintext)` response.
    ///
    /// Distinct from [`Device::send_secure`], which uses the
    /// encrypted-application channel (`03000f`).
    pub async fn send_secure_neg_session(
        &mut self,
        cmd: [u8; 2],
        plaintext: &[u8],
        timeout: Duration,
    ) -> Result<([u8; 2], Vec<u8>)> {
        let key = self
            .secure_key
            .ok_or_else(|| AnkerError::Crypto("secure session not negotiated".into()))?;
        let ct = gcm_encrypt_nonce(&key, &self.secure_nonce, plaintext);
        let packet = build_packet(PATTERN_NEGOTIATION, cmd, &ct);
        self.write_raw(&packet).await?;
        let resp = self.recv_packet(timeout).await?;
        let pt = gcm_decrypt_noverify_nonce(&key, &self.secure_nonce, &resp.payload);
        Ok((resp.cmd, pt))
    }

    /// Send an encrypted command over the **secure** GCM session (call
    /// [`Device::negotiate_secure`] first). Payload is GCM-encrypted with the
    /// session key.
    pub async fn send_secure(&mut self, cmd: [u8; 2], payload: &[u8]) -> Result<()> {
        let key = self
            .secure_key
            .ok_or_else(|| AnkerError::Crypto("secure session not negotiated".into()))?;
        let ct = gcm_encrypt_nonce(&key, &self.secure_nonce, payload);
        let packet = build_packet(PATTERN_ENCRYPTED_TX, cmd, &ct);
        self.write_raw(&packet).await
    }

    /// Send a secure command and return the device's decrypted response
    /// `(cmd, plaintext)` (the ack echoes cmd with the `0x08` response bit).
    pub async fn send_secure_recv(
        &mut self,
        cmd: [u8; 2],
        payload: &[u8],
        timeout: Duration,
    ) -> Result<([u8; 2], Vec<u8>)> {
        let key = self
            .secure_key
            .ok_or_else(|| AnkerError::Crypto("secure session not negotiated".into()))?;
        self.send_secure(cmd, payload).await?;
        // The ack echoes our cmd with the 0x08 response bit set on the high byte.
        let want = [cmd[0] | 0x08, cmd[1]];
        let deadline = Instant::now() + timeout;
        loop {
            let resp = self
                .recv_packet(deadline.saturating_duration_since(Instant::now()))
                .await?;
            if resp.cmd == want {
                return Ok((resp.cmd, gcm_decrypt_noverify_nonce(&key, &self.secure_nonce, &resp.payload)));
            }
            log::debug!("skip non-ack {:02x?} waiting for {:02x?}", resp.cmd, want);
        }
    }

    /// Wait for the next decoded telemetry snapshot (up to `timeout`).
    pub async fn next_telemetry(&mut self, timeout: Duration) -> Result<Telemetry> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AnkerError::ResponseTimeout);
            }
            let notif =
                match tokio::time::timeout(remaining, self.link.next_notification()).await {
                    Ok(Some(n)) => n,
                    _ => return Err(AnkerError::ResponseTimeout),
                };
            if let Some(t) = self.process_session_packet(&notif)? {
                return Ok(t);
            }
        }
    }

    /// Decode a session (telemetry) notification, returning telemetry when a
    /// complete, decrypted snapshot is available.
    fn process_session_packet(&mut self, raw: &[u8]) -> Result<Option<Telemetry>> {
        let packet = match split_packet(raw) {
            Ok(p) => p,
            Err(e) => {
                log::debug!("ignoring malformed telemetry packet: {e}");
                return Ok(None);
            }
        };

        log::debug!(
            "rx pattern={:02x?} cmd={:02x?} len={}",
            packet.pattern,
            packet.cmd,
            packet.payload.len()
        );
        let is_session =
            packet.pattern == PATTERN_SESSION_A || packet.pattern == PATTERN_SESSION_B;
        if !is_session {
            return Ok(None);
        }

        // Plaintext telemetry (older firmware).
        if packet.cmd == [0x03, 0x00] {
            let params = parse_params(&packet.payload);
            return Ok(Some(Telemetry::from_params(self.model, &params)));
        }

        // Encrypted telemetry. On the secure channel the device uses its own
        // (GCM) command codes and cipher; accept any session cmd and GCM-decrypt.
        let secure = self.secure_key.is_some();
        if secure || self.model.telemetry_commands().contains(&packet.cmd) {
            if let Some(body) = self.fragmenter.push(packet.cmd, &packet.payload) {
                let plaintext = match self.secure_key {
                    Some(key) => gcm_decrypt_noverify_nonce(&key, &self.secure_nonce, &body),
                    None => decrypt(&self.shared_secret, &body)?,
                };
                let params = parse_params(&plaintext);
                self.last_params = params.clone();
                if std::env::var("ANKER_DUMP").is_ok() {
                    let mut keys: Vec<_> = params.keys().cloned().collect();
                    keys.sort();
                    for k in keys {
                        eprintln!("RAW {k} = {}", hex::encode(&params[&k]));
                    }
                    eprintln!("---");
                }
                return Ok(Some(Telemetry::from_params(self.model, &params)));
            }
        } else {
            log::debug!("unhandled session cmd {:02x?}", packet.cmd);
        }
        Ok(None)
    }

    /// Wait for the next telemetry snapshot and return its raw TLV param map
    /// (`a5`,`a6`,`d9`,…). Useful for differential setting discovery: diff the
    /// map before/after a write to see which bytes a command moved.
    pub async fn next_params(&mut self, timeout: Duration) -> Result<Params> {
        self.next_telemetry(timeout).await?;
        Ok(self.last_params.clone())
    }

    /// Turn the AC output on or off.
    pub async fn set_ac(&mut self, on: bool) -> Result<()> {
        let cmd = self.model.cmd_ac_output();
        if self.is_secure() {
            self.set_setting(cmd, 0xa2, on as u8).await?;
        } else {
            self.send_command_no_ack(cmd, crate::model::on_off_payload(on)).await?;
        }
        self.confirm("ac", on, |t| t.ac.is_on()).await
    }

    async fn confirm<T: PartialEq + std::fmt::Debug>(
        &mut self,
        name: &str,
        wanted: T,
        read: impl Fn(&Telemetry) -> Option<T>,
    ) -> Result<()> {
        let deadline = Instant::now() + TELEMETRY_WAIT;
        let mut mismatch = None;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let telemetry = match self.next_telemetry(remaining).await {
                Ok(t) => t,
                Err(AnkerError::ResponseTimeout) => {
                    return Err(match mismatch {
                        Some(found) => AnkerError::NotConfirmed {
                            wanted: format!("{name}={wanted:?}"),
                            found: format!("{name}={found:?}"),
                        },
                        None => AnkerError::ResponseTimeout,
                    });
                }
                Err(e) => return Err(e),
            };
            if let Some(found) = read(&telemetry) {
                if found == wanted {
                    return Ok(());
                }
                mismatch = Some(found);
            }
        }
    }

    /// Turn the DC (12 V) output on or off.
    pub async fn set_dc(&mut self, on: bool) -> Result<()> {
        let cmd = self.model.cmd_dc_output();
        if self.is_secure() {
            self.set_setting(cmd, 0xa2, on as u8).await?;
        } else {
            self.send_command_no_ack(cmd, crate::model::on_off_payload(on)).await?;
        }
        self.confirm("dc", on, |t| t.dc.is_on()).await
    }

    /// (Re)send the telemetry subscribe (`4100`). On the secure channel the
    /// device only honours this **after** the auth gate, so call it once
    /// [`auth_gate`](Self::auth_gate) returns success; telemetry then streams.
    pub async fn subscribe(&mut self) -> Result<()> {
        if let Some((cmd, payload)) = self.model.subscribe_command() {
            if self.is_secure() {
                self.send_secure(cmd, payload).await?;
            } else {
                self.send_command(cmd, payload).await?;
            }
            log::debug!("sent telemetry subscribe {cmd:02x?} (secure={})", self.is_secure());
        }
        Ok(())
    }

    /// Set the LED light-bar brightness/mode.
    ///
    /// Supported on gen-1 models; the gen-2 command code is not yet known, so
    /// this returns [`AnkerError::UnsupportedModel`] on gen-2.
    pub async fn set_light(&mut self, brightness: crate::model::Brightness) -> Result<()> {
        let cmd = self.model.cmd_light_mode().ok_or_else(|| {
            AnkerError::UnsupportedModel(format!(
                "light control not known for {:?}",
                self.model
            ))
        })?;
        self.send_command_no_ack(cmd, &crate::model::light_mode_payload(brightness))
            .await
    }

    /// Turn the LCD display on or off.
    ///
    /// Supported on gen-1 models; the gen-2 command code is not yet known, so
    /// this returns [`AnkerError::UnsupportedModel`] on gen-2.
    pub async fn set_display(&mut self, on: bool) -> Result<()> {
        let cmd = self.model.cmd_display_on_off().ok_or_else(|| {
            AnkerError::UnsupportedModel(format!(
                "display control not known for {:?}",
                self.model
            ))
        })?;
        self.send_command_no_ack(cmd, crate::model::on_off_payload(on))
            .await
    }

    /// Disconnect from the device.
    pub async fn disconnect(&mut self) -> Result<()> {
        self.link.disconnect().await
    }
}
