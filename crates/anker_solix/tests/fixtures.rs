use anker_solix::crypto::{decrypt, encrypt};
use anker_solix::model::{on_off_payload, CMD_STATUS_REQUEST};
use anker_solix::protocol::{
    encrypted_command_packet, parse_params, split_packet, Fragmenter, PATTERN_ENCRYPTED_TX,
    PATTERN_SESSION_A, PATTERN_SESSION_B,
};
use anker_solix::{Model, PortStatus, Telemetry};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    secret: String,
    elapsed_secs: u32,
    control: Vec<Control>,
    telemetry: Vec<Frames>,
}

#[derive(Deserialize)]
struct Control {
    name: String,
    model: String,
    cmd: String,
    on: bool,
    frame: String,
}

#[derive(Deserialize)]
struct Frames {
    name: String,
    model: String,
    frames: Vec<String>,
    expect: Expect,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Expect {
    temperature_c: Option<i64>,
    battery_percentage: Option<i64>,
    battery_health: Option<i64>,
    max_battery_percentage: Option<i64>,
    min_battery_percentage: Option<i64>,
    power_in: Option<i64>,
    power_out: Option<i64>,
    ac_power_in: Option<i64>,
    ac_status: Option<String>,
    ac_watts: Option<i64>,
    solar_status: Option<String>,
    solar_watts: Option<i64>,
    serial_number: Option<String>,
    part_number: Option<String>,
}

fn fixture() -> Fixture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/frames.toml");
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn secret(f: &Fixture) -> [u8; 32] {
    hex::decode(&f.secret).unwrap().try_into().unwrap()
}

fn model(name: &str) -> Model {
    match name {
        "c1000_gen2" => Model::C1000Gen2,
        "gen1" => Model::Gen1,
        other => panic!("fixture names an unknown model {other}"),
    }
}

fn status(name: &str) -> PortStatus {
    match name {
        "off" => PortStatus::Off,
        "output" => PortStatus::Output,
        "input" => PortStatus::Input,
        other => panic!("fixture names an unknown port status {other}"),
    }
}

fn cmd_bytes(s: &str) -> [u8; 2] {
    hex::decode(s).unwrap().try_into().unwrap()
}

fn decode_frames(f: &Fixture, t: &Frames) -> Option<Telemetry> {
    let model = model(&t.model);
    let secret = secret(f);
    let mut fragmenter = Fragmenter::new();
    let mut out = None;
    for frame in &t.frames {
        let packet = split_packet(&hex::decode(frame).unwrap()).ok()?;
        assert!(packet.pattern == PATTERN_SESSION_A || packet.pattern == PATTERN_SESSION_B);
        assert!(model.telemetry_commands().contains(&packet.cmd));
        if let Some(body) = fragmenter.push(packet.cmd, &packet.payload) {
            let plaintext = decrypt(&secret, &body).ok()?;
            out = Some(Telemetry::from_params(model, &parse_params(&plaintext)));
        }
    }
    out
}

fn assert_expected(t: &Telemetry, e: &Expect) {
    assert_eq!(t.temperature_c, e.temperature_c);
    assert_eq!(t.battery_percentage, e.battery_percentage);
    assert_eq!(t.battery_health, e.battery_health);
    if e.max_battery_percentage.is_some() {
        assert_eq!(t.max_battery_percentage, e.max_battery_percentage);
        assert_eq!(t.min_battery_percentage, e.min_battery_percentage);
    }
    assert_eq!(t.power_in, e.power_in);
    assert_eq!(t.power_out, e.power_out);
    assert_eq!(t.ac_power_in, e.ac_power_in);
    assert_eq!(t.ac.status, status(e.ac_status.as_deref().unwrap()));
    assert_eq!(t.ac.watts, e.ac_watts);
    if let Some(s) = &e.solar_status {
        assert_eq!(t.solar.status, status(s));
        assert_eq!(t.solar.watts, e.solar_watts);
    }
    assert_eq!(t.serial_number, e.serial_number);
    assert_eq!(t.part_number, e.part_number);
}

#[test]
fn control_commands_encode_to_the_documented_frames() {
    let f = fixture();
    assert_eq!(f.control.len(), 8);
    let secret = secret(&f);
    for c in &f.control {
        let m = model(&c.model);
        let cmd = cmd_bytes(&c.cmd);
        let expected_cmd = if c.name.contains("_ac_") { m.cmd_ac_output() } else { m.cmd_dc_output() };
        assert_eq!(cmd, expected_cmd, "{}", c.name);
        let frame = encrypted_command_packet(&secret, f.elapsed_secs, cmd, on_off_payload(c.on));
        assert_eq!(hex::encode(&frame), c.frame, "{}", c.name);
        let packet = split_packet(&frame).unwrap();
        assert_eq!(packet.pattern, PATTERN_ENCRYPTED_TX);
        assert_eq!(packet.cmd, cmd);
        let plain = decrypt(&secret, &packet.payload).unwrap();
        assert_eq!(&plain[..7], on_off_payload(c.on));
        assert_eq!(&plain[7..10], &[0xfe, 0x05, 0x03]);
    }
}

#[test]
fn command_codes_match_the_documented_table() {
    assert_eq!(Model::C1000Gen2.cmd_display_on_off(), Some([0x41, 0x03]));
    assert_eq!(Model::Gen1.cmd_display_on_off(), Some([0x40, 0x52]));
    assert_eq!(Model::Gen1.cmd_light_mode(), Some([0x40, 0x4f]));
    assert_eq!(Model::C1000Gen2.cmd_light_mode(), None);
    assert_eq!(CMD_STATUS_REQUEST, [0x40, 0x40]);
}

#[test]
fn telemetry_frames_decode_to_the_expected_fields() {
    let f = fixture();
    for t in &f.telemetry {
        let decoded = decode_frames(&f, t).unwrap_or_else(|| panic!("{} did not decode", t.name));
        assert_expected(&decoded, &t.expect);
    }
}

#[test]
fn every_single_bit_flip_is_an_error_or_the_same_reading() {
    let f = fixture();
    for t in &f.telemetry {
        let reference = decode_frames(&f, t).unwrap();
        for (index, frame) in t.frames.iter().enumerate() {
            let good = hex::decode(frame).unwrap();
            for byte in 0..good.len() {
                for bit in 0..8 {
                    let mut bad = good.clone();
                    bad[byte] ^= 1 << bit;
                    let mut frames = t.frames.clone();
                    frames[index] = hex::encode(&bad);
                    let mutated = Frames {
                        name: t.name.clone(),
                        model: t.model.clone(),
                        frames,
                        expect: Expect::default(),
                    };
                    let outcome = std::panic::catch_unwind(|| decode_frames(&f, &mutated));
                    let decoded = outcome.unwrap_or_else(|_| panic!("{} panicked at {index}:{byte}:{bit}", t.name));
                    if let Some(d) = decoded {
                        assert_eq!(
                            serde_json::to_string(&d).unwrap(),
                            serde_json::to_string(&reference).unwrap(),
                            "{} frame {index} byte {byte} bit {bit} gave a plausible wrong reading",
                            t.name
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn truncated_frames_never_decode_to_a_reading() {
    let f = fixture();
    for t in &f.telemetry {
        for (index, frame) in t.frames.iter().enumerate() {
            let good = hex::decode(frame).unwrap();
            for len in 0..good.len() {
                let mut frames = t.frames.clone();
                frames[index] = hex::encode(&good[..len]);
                let mutated = Frames {
                    name: t.name.clone(),
                    model: t.model.clone(),
                    frames,
                    expect: Expect::default(),
                };
                assert!(decode_frames(&f, &mutated).is_none(), "{} frame {index} cut to {len}", t.name);
            }
        }
    }
}

#[test]
fn ciphertext_not_a_multiple_of_the_block_size_is_an_error() {
    let f = fixture();
    let secret = secret(&f);
    let good = encrypt(&secret, b"abcdef");
    for len in 0..good.len() {
        if len % 16 != 0 {
            assert!(decrypt(&secret, &good[..len]).is_err(), "cut to {len}");
        }
    }
}
