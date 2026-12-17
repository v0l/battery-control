# battery_control

One async trait — `Battery` — to **monitor and control many different
batteries, BMSes and power stations** through a single normalized data model.

Devices span three loose classes (cell-level BMS, power stations, battery
monitors) so every field is optional and control is **capability-gated**:
unsupported commands return `Error::Unsupported`.

Each device family is a **feature-gated backend adapter** over an existing crate
or a native protocol decoder — you only compile (and pull the deps of) what you
use.

## Backends

| Feature | Backend | Class | Transport | Read | Control | Tested against |
|---------|---------|-------|-----------|------|---------|-----------------|
| `anker` *(default)* | [`anker_solix`] Anker SOLIX | power station | BLE | SOC, ports, temp | AC/DC ports and settings (confirmed by read back) | synthetic |
| `jk` | [`jk_bms`] JK BMS | cell BMS | serial + BLE (async) | cells, temp, alarms | MOSFETs, settings (MOSFET and balancer switches confirmed by read back) | synthetic |
| `jbd` | [`jbd_bms`] JBD / Xiaoxiang / Overkill | cell BMS | serial + BLE | cells, temp, alarms | charge/discharge MOSFETs (confirmed by read back) | documented example (basic info), synthetic (cells, control) |
| `sok` | [`sok_bms`] SOK / ABC-BMS | cell BMS | BLE (EE + Modbus) | cells, temps, SOC, capacity | — (read-only) | synthetic |
| `renogy` | [`renogy_bms`] Renogy smart battery | cell BMS | BLE (BT-1/BT-2) | cells, temps, SOC, capacity | — (read-only) | synthetic |
| `pace` | [`pace_bms`] PACE-BMS (many rack rebrands) | rack BMS | RS485 (Modbus) | cells, temps, SOC/SOH, capacity | — (read-only) | synthetic |
| `seplos` | [`seplos_bms`] Seplos V3 | rack BMS | RS485 (Modbus) | 16 cells, temps, SOC/SOH, capacity | — (read-only) | documented example |
| `bluetti` | [`bluetti`] Bluetti (AC/EB/EP) | power station | BLE (local, Modbus) | SOC, in/out power, ports, cells | AC/DC output (confirmed by read back) | synthetic |
| `jackery` | [`jackery`] Jackery Explorer | power station | BLE (local, RC4) | SOC, in/out power, temp, ports | AC/DC/USB/car (confirmed by read back) | synthetic |
| `ecoflow` | [`ecoflow`] EcoFlow HD31/Y711 | power station | BLE (local, encrypted) | SOC (experimental) | — | synthetic |
| `daly` | [`dalybms`] Daly BMS | cell BMS | serial (async) | SOC, MOSFET, capacity | MOSFETs, SOC (confirmed by read back) | fake link here (external crate) |
| `victron` | [`victron_ble`] Victron | monitor | BLE broadcast | SOC, V/I, temp, alarms | — (read-only) | none here (external crate) |
| `vedirect` | [`vedirect`] Victron VE.Direct | monitor | serial (BMV/SmartShunt) | V/I, SOC, TTG | — (read-only) | none here (external crate) |
| `pylontech-can` *(default)* | native Pylontech CAN | rack (EG4/SOK/…) | CAN frames | SOC, V/I/T, limits, alarms | — (read-only) | synthetic (unit tests only) |
| `pylontech-rs485` | [`pylontech_rs485`] Pylontech console | rack (US2000/US3000) | RS485 (ASCII) | per-cell/module, SOC, temps | — (read-only) | synthetic |
| `can-socket` | Pylontech CAN via SocketCAN | rack | Linux CAN | as above | — | synthetic (unit tests only) |

**Tested against** says where the frames in each backend's tests come from.
`recorded` is a capture from a real device, `documented example` is a frame
printed in the vendor or reference document, `synthetic` is built from the
documented layout with values chosen by the test author. No backend has a
`recorded` fixture yet. Fixtures live in `crates/<name>/tests/fixtures/` and
name their source and licence per file; run them with `cargo test --workspace`
and `cargo test --features full --tests`.

`full` enables every host-buildable backend (everything except the Linux-only
`can-socket`).

[`anker_solix`]: https://crates.io/crates/anker_solix
[`jk_bms`]: https://crates.io/crates/jk_bms
[`jbd_bms`]: ./crates/jbd_bms
[`sok_bms`]: ./crates/sok_bms
[`renogy_bms`]: ./crates/renogy_bms
[`pace_bms`]: ./crates/pace_bms
[`seplos_bms`]: ./crates/seplos_bms
[`bluetti`]: ./crates/bluetti
[`jackery`]: ./crates/jackery
[`ecoflow`]: ./crates/ecoflow
[`pylontech_rs485`]: ./crates/pylontech_rs485
[`dalybms`]: https://crates.io/crates/dalybms
[`victron_ble`]: https://crates.io/crates/victron_ble
[`vedirect`]: https://crates.io/crates/vedirect

## Window

`crates/ui` is a bench-instrument window over the same trait: it scans Bluetooth and serial
ports, then shows charge, every cell, temperatures, ports and alarms with a history plot,
and switches MOSFETs, balancer and outputs, writes settings and runs pairing where the
device allows. Part of the [bench suite](https://github.com/v0l/bench-suite).

```sh
cargo run --release -p battery-control-ui           # real hardware
cargo run --release -p battery-control-ui -- --demo # a made-up 16S pack
```

On Linux it needs `libdbus-1-dev` and `libudev-dev`. A `v*` tag builds archives, a `.dmg` and an `.msi` for every target, plus an Android APK and an AAB for Google Play; the tag has to match the `crates/ui` version and have a `CHANGELOG.md` entry.

### Linux

Serial and RS485 adapters (FTDI, CH340, CP210x and CDC ACM) need no group or root: [`packaging/linux/60-battery-control.rules`](packaging/linux/60-battery-control.rules) tags them `uaccess`, so the logged in user gets the device. The `.deb` installs it to `/usr/lib/udev/rules.d/` and the `.tar.gz` carries it; for the archive copy it there and run `sudo udevadm control --reload && sudo udevadm trigger`. `packaging/linux/test-rules.sh` checks it with `udevadm verify` and against the ids in `crates/ui/src/usb.rs`. Bluetooth needs no rule.

### Android

The same window runs on Android phones and tablets, with Bluetooth LE and USB serial adapters (CDC ACM, FTDI, CH340, CP210x). Build, emulator steps and the signing secrets are in [`crates/ui/packaging/android/README.md`](crates/ui/packaging/android/README.md); the Play listing is in [`crates/ui/packaging/android/play/`](crates/ui/packaging/android/play/).

### iPhone and iPad

The same window runs on iOS over Bluetooth LE (CoreBluetooth); the serial backends are left out there. The `.ipa` is built and signed on the Mac with [`crates/ui/packaging/ios/build.sh`](crates/ui/packaging/ios/README.md), and the App Store listing is in [`crates/ui/packaging/ios/store/`](crates/ui/packaging/ios/store/).

## Example

```rust
use battery_control::{Battery, Command};
use battery_control::backends::AnkerBattery;

#[tokio::main(flavor = "multi_thread")]
async fn main() -> battery_control::Result<()> {
    let mut bat = AnkerBattery::connect("C1000", 6).await?;

    let s = bat.status().await?;
    println!("SOC {:?}%  out {:?} W", s.soc, s.power_out);

    if bat.capabilities().contains(battery_control::Capabilities::TOGGLE_PORTS) {
        bat.execute(Command::SetPort { id: "dc".into(), on: true }).await?;
    }
    Ok(())
}
```

Because every backend implements `Battery`, you can hold heterogeneous devices
as `Box<dyn Battery>` and treat them uniformly:

```rust,ignore
let devices: Vec<Box<dyn battery_control::Battery>> = vec![
    Box::new(AnkerBattery::connect("C1000", 6).await?),
    Box::new(JkBattery::open_serial("/dev/ttyUSB0", 9600).await?),
];
for mut d in devices {
    println!("{}: {:?}%", d.info().backend, d.status().await?.soc);
}
```

The Pylontech decoder is transport-agnostic and pure — you can feed it CAN
frames from any source:

```rust,ignore
use battery_control::backends::PylontechState;
let mut s = PylontechState::new();
s.feed(0x355, &[87, 0, 100, 0, 0, 0, 0, 0]); // SOC/SOH
s.feed(0x356, &voltage_current_temp_frame);
let status = s.to_status();
```

## Logging

Every run keeps a persistent, rotating log: `env_logger` formats records
into a `file-rotate` writer (gzip on rotate) plus a console stream, all
behind the `log` facade the crates already use, so no call site changes.
The library exposes `battery_control::logging` (feature `file-log`, on for
the CLI and the desktop app; mobile keeps its platform loggers).

The log is a safety record for control: every write goes through the
`Battery::execute` default (backends implement `execute_impl`), which logs
the command, the capability that allowed it and the device's confirming
reply or error, keyed by the device's serial (never a raw BLE address or
port path). A startup block records the version, platform, paths and
settings, and panics are logged with their location. Level comes from
`BATTERY_LOG` or `RUST_LOG` (default `info`); the directory from
`BATTERY_LOG_DIR`, then `BATTERY_CONTROL_STATE_DIR/logs`, then the
platform's per-user directory.

Where the numbers come from. Measured on the simulator at the default
level, whole log, not only control lines:

```sh
cargo build --features cli --example poll_measure
target/debug/examples/poll_measure /tmp/bc-measure 30  # the app pattern:
                                                      # 30 polls, a write every
                                                      # 10th poll (its real shape,
                                                      # run without the 2 s wait)
wc -c /tmp/bc-measure/battery-control.log             # bytes of that minute
for i in $(seq 10); do target/debug/battery --demo set demo:pack charging off; done
wc -c ~/.local/share/battery-control/logs/battery-control.log   # one CLI session
```

Results on this host (2026-12-16): the app pattern's minute is 442 bytes,
one CLI session of 10 writes is 1,475 bytes, the heaviest measured minute
of writes (27 in 60 s) is 3,988 bytes. The rotation size is the largest
single burst of one session (the app pattern over a 10 minute session, or
the heaviest write minute, whichever is more) rounded up to the log
directory's file system block size, read from the file system at run time
(`st_blksize`, the same value statvfs reports as `f_bsize`): 8,192 bytes on
a 4 KiB block file system. The kept-file count is derived, not chosen: enough 8 KiB files to hold the retention window. The window is a
setting, `BATTERY_LOG_RETAIN` (default 24 h, accepts `30m`, `12h`, `2d`),
and `BATTERY_LOG_KEEP` overrides the count directly. At the measured rate
24 h needs 78 files.

The tolerance in the derivation test is the measurement's own spread, not a
chosen percentage: `shipped_defaults_match_a_fresh_measurement_within_its_
spread` (in `tests/log_derivation.rs`) runs the measurement four times and
fails if the shipped rate falls outside the smallest to largest of those
runs. Four runs is the budget: each is 30 polls of the simulator, which
completes in milliseconds, so the whole test stays under a tenth of a
second while still catching a constant that has drifted.

```sh
battery log path              # where the log file is
battery log tail --lines 50   # the last lines
battery log export out.txt    # copy it somewhere shareable
battery log level             # the configured level
battery-control log path      # the same for the app binary
```

`--demo` on either binary swaps real hardware for simulated devices
(`battery_control::demo`), so the whole path including the control records
can be proven headless:

```sh
battery --demo set demo:pack charging off
battery --demo log tail
```

## Settings

The window keeps its settings in a store, not in a file it rewrites: the app
reads a config file (`battery-control.conf`, or `settings.toml` once the store
exists) once as a seed when the store is empty, and every later change is
written to the store. The store is the same small `Settings` interface the CLI
uses, over the key value file the repo already writes for credentials: plain
`key = "value"` lines in the state directory (`BATTERY_CONTROL_STATE_DIR`, else
`$XDG_CONFIG_HOME/battery_control`, else `$HOME/.config/battery_control`).
The tree has no database and eframe's own storage cannot be reached from the
CLI, so the file the app already used is the engine, behind one interface.
The config file is a seed only; the CLI and the app read and write the same
keys, and an unknown key is an error naming it.

```sh
battery config get            # every setting and its value
battery config get log_level
battery config set log_level debug
battery config export out.toml
battery config import out.toml
```

The keys are `log_level`, `log_retain`, `log_keep`, `log_dir`, `probe_serial`,
`demo` and `last`. The log ones are applied to the log at startup, so a level
or window changed in the window takes effect on the next start.

## Data model

`BatteryStatus` normalizes across classes (`current` is **+charge / -discharge**):

- basics: `soc`, `soh`, `voltage`, `current`, `power_in/out`, `temperature_c`
- capacity: `capacity_remaining_ah`, `capacity_full_ah`, `cycles`, `time_remaining_h`
- BMS: `cells: Vec<CellInfo>`, `charging`/`discharging`, `charge/discharge_current_limit_a`
- stations: `ports: Vec<PortInfo>` — free-form ports (`id`, optional `label`, `direction` in/out/bidir, `on`, `watts`); no fixed port-type enum
- `alarms: Vec<String>`

`Command`: `SetPort`, `SetCharging`, `SetDischarging`, `SetBalancer`,
`SetChargeLimit`, `SetSetting` — each gated by `Capabilities`.

## Adding a backend

See **[docs/PORTING.md](docs/PORTING.md)** for the full process — it defines the
canonical crate API + CLI shape (matching `jk_bms`/`anker_solix`), the workspace
layout for ported protocol crates (`crates/<name>_bms`), transport/BLE
conventions, the `Battery` wrapper, the field map, and a checklist.

The short version:

1. Pick a reuse tier (A: existing crate · B: Modbus + register map · C: custom
   protocol · D: crypto port) — see the [backend roadmap](https://github.com/v0l/battery-control/issues/11).
2. For B–D, add a `crates/<name>_bms` workspace crate with `protocol.rs` /
   `transport/` / `device.rs` / a `<name>tool` CLI — same surface as `jk_bms`.
3. Add `src/backends/<name>.rs`: a newtype adapter implementing [`Battery`]
   (map telemetry into `BatteryStatus`, advertise `Capabilities`, translate
   `Command`s), re-export from `src/backends/mod.rs`, and wire discovery.

Progress is tracked in the [backend roadmap](https://github.com/v0l/battery-control/issues/11)
(JBD, SOK, Renogy, Seplos, PACE, Pylontech RS485, Victron, EcoFlow, Jackery, Bluetti).

## Home Assistant

[battery-ha-bridge](https://github.com/v0l/battery-ha-bridge) exposes every
connected battery to Home Assistant via MQTT Discovery — sensors,
capability-gated switches and a charge-limit number entity appear
automatically. It also ships as a Home Assistant OS add-on.

## License

GPL-3.0-or-later. Copyright © 2026 Kieran Harkin. You may share and change it under the terms of
the GNU General Public License, version 3 or any later version; see [LICENSE](LICENSE). Releases
before the next release were published under MIT and stay available under it.
