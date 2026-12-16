//! Simulated devices for tests and headless verification, behind the
//! `demo` feature: a 16S pack and a power station that answer status reads
//! and control writes like real hardware, so the logging and control paths
//! can be proven without a battery attached.

use crate::auth::{AuthInput, AuthState};
use crate::battery::Battery;
use crate::capabilities::Capabilities;
use crate::error::{Error, Result};
use crate::types::{
    BatteryStatus, CellInfo, Command, DeviceInfo, PortDirection, PortInfo, Reading, Setting,
    SettingKind, SettingValue, Unit,
};
use async_trait::async_trait;
use std::time::Instant;

/// Which simulated device a locator points at.
#[derive(Debug, Clone, Copy)]
pub enum Sim {
    Pack,
    Station,
}

const CELLS: usize = 16;
const OFFSET_MV: [f64; CELLS] =
    [1.0, 11.0, 14.0, -8.0, -4.0, -30.0, 9.0, -4.0, -3.0, -4.0, 15.0, -16.0, 0.0, 9.0, 25.0, 3.0];

/// A simulated 16S LiFePO4 pack: cells, temps, alarms, MOSFETs and settings.
pub struct SimBattery {
    info: DeviceInfo,
    started: Instant,
    charging: bool,
    discharging: bool,
    balancer: bool,
    ac: bool,
    charge_limit: f64,
    beeper: String,
    name: String,
}

impl SimBattery {
    pub fn new() -> Self {
        Self {
            info: DeviceInfo {
                backend: "demo".into(),
                manufacturer: Some("Bench".into()),
                model: Some("Demo 16S LiFePO4".into()),
                serial: Some("DEMO-0001".into()),
                firmware: Some("1.0.0".into()),
                hardware: None,
            },
            started: Instant::now(),
            charging: true,
            discharging: true,
            balancer: true,
            ac: false,
            charge_limit: 90.0,
            beeper: "alarms".into(),
            name: "Rack 1".into(),
        }
    }
}

impl Default for SimBattery {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Battery for SimBattery {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::READ_BASIC
            | Capabilities::READ_CELLS
            | Capabilities::READ_PORTS
            | Capabilities::READ_TEMPERATURE
            | Capabilities::READ_LIMITS
            | Capabilities::READ_ALARMS
            | Capabilities::TOGGLE_CHARGE
            | Capabilities::TOGGLE_DISCHARGE
            | Capabilities::TOGGLE_BALANCER
            | Capabilities::WRITE_SETTINGS
    }

    async fn status(&mut self) -> Result<BatteryStatus> {
        let minute = self.started.elapsed().as_secs_f64() / 60.0 + 40.0;
        let taper = (-minute / 55.0).exp();
        let current = if self.charging { 0.2 + 28.0 * taper } else { 0.0 };
        let climb = 3452.0 - 34.0 * taper;
        let cell_mv: Vec<f64> = OFFSET_MV
            .iter()
            .enumerate()
            .map(|(i, off)| {
                let wobble = ((minute / 7.0) + i as f64).sin() * 1.5;
                (climb + off * (1.0 + 0.6 * (1.0 - taper)) + wobble).round()
            })
            .collect();
        let highest = cell_mv.iter().copied().fold(f64::MIN, f64::max);
        let pack_v = cell_mv.iter().sum::<f64>() / 1000.0;
        let soc = (100.0 - 62.0 * taper).min(100.0);

        let mut s = BatteryStatus::default();
        s.set(Reading::Soc, Some(soc))
            .set(Reading::Soh, Some(98.0))
            .set(Reading::Voltage, Some(pack_v))
            .set(Reading::Current, Some(current))
            .set(Reading::PowerIn, Some(pack_v * current))
            .set(Reading::CapacityRemainingAh, Some(soc * 1.2))
            .set(Reading::CapacityFullAh, Some(120.0))
            .set(Reading::Cycles, Some(212.0))
            .set(Reading::ChargeCurrentLimitA, Some(50.0))
            .set(Reading::DischargeCurrentLimitA, Some(100.0))
            .set(Reading::SocLimitMax, Some(self.charge_limit))
            .set_labeled("temp.mosfet", "MOSFET", 31.0 + 6.0 * taper, Unit::Celsius)
            .set_labeled("temp.cells", "Cells", 24.5 + 3.0 * taper, Unit::Celsius)
            .set_custom_switch("charging", Some("Charging"), Some(self.charging))
            .set_custom_switch("discharging", Some("Discharging"), Some(self.discharging))
            .set_custom_switch("balancer", Some("Balancer"), Some(self.balancer));
        s.cells = cell_mv
            .iter()
            .enumerate()
            .map(|(i, mv)| CellInfo {
                index: i as u8,
                voltage: Some((*mv / 1000.0) as f32),
                resistance: None,
                balancing: Some(self.balancer && *mv >= highest - 18.0),
            })
            .collect();
        s.ports.push(PortInfo {
            id: "ac".into(),
            label: Some("AC inverter".into()),
            direction: Some(PortDirection::Out),
            on: Some(self.ac),
            watts: Some(if self.ac { 640.0 } else { 0.0 }),
            settable: true,
        });
        s.ports.push(PortInfo {
            id: "solar".into(),
            label: Some("Solar input".into()),
            direction: Some(PortDirection::In),
            on: Some(self.charging),
            watts: Some((pack_v * current) as f32),
            settable: false,
        });
        s.add_setting(Setting {
            id: "charge_limit".into(),
            label: Some("Charge limit".into()),
            value: SettingValue::Number(self.charge_limit),
            kind: SettingKind::Number {
                min: Some(50.0),
                max: Some(100.0),
                step: Some(1.0),
                unit: Some(Unit::Percent),
            },
            writable: true,
        })
        .add_setting(Setting {
            id: "beeper".into(),
            label: Some("Beeper".into()),
            value: SettingValue::Text(self.beeper.clone()),
            kind: SettingKind::enum_of([("off", "Off"), ("alarms", "Alarms only"), ("all", "All")]),
            writable: true,
        })
        .add_setting(Setting {
            id: "name".into(),
            label: Some("Name".into()),
            value: SettingValue::Text(self.name.clone()),
            kind: SettingKind::Text,
            writable: true,
        })
        .add_setting(Setting {
            id: "cell_ovp".into(),
            label: Some("Cell over voltage".into()),
            value: SettingValue::Number(3.65),
            kind: SettingKind::Number { min: None, max: None, step: None, unit: Some(Unit::Volt) },
            writable: false,
        });
        if highest >= 3500.0 {
            s.alarms.push("cell high".into());
        }
        Ok(s)
    }

    async fn execute_impl(&mut self, cmd: Command) -> Result<()> {
        match cmd {
            Command::Toggle { id, on } => {
                match id.as_str() {
                    "charging" => self.charging = on,
                    "discharging" => self.discharging = on,
                    "balancer" => self.balancer = on,
                    "ac" => self.ac = on,
                    _ => return Err(Error::Unsupported),
                }
                Ok(())
            }
            Command::Set { id, value } => match id.as_str() {
                "charge_limit" => {
                    self.charge_limit = value
                        .parse::<f64>()
                        .map_err(|_| Error::InvalidArgument(format!("{value} is not a number")))?
                        .clamp(50.0, 100.0);
                    Ok(())
                }
                "beeper" => {
                    self.beeper = value;
                    Ok(())
                }
                "name" => {
                    self.name = value;
                    Ok(())
                }
                _ => Err(Error::Unsupported),
            },
        }
    }
}

/// A simulated power station: SOC, in/out power, ports and a charge limit.
pub struct SimStation {
    info: DeviceInfo,
    started: Instant,
    ac: bool,
    dc: bool,
    usb: bool,
    charge_limit: f64,
}

impl SimStation {
    pub fn new() -> Self {
        Self {
            info: DeviceInfo {
                backend: "demo".into(),
                manufacturer: Some("Bench".into()),
                model: Some("Demo 1 kWh station".into()),
                serial: Some("DEMO-0002".into()),
                firmware: Some("2.1.0".into()),
                hardware: None,
            },
            started: Instant::now(),
            ac: true,
            dc: false,
            usb: true,
            charge_limit: 100.0,
        }
    }
}

impl Default for SimStation {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Battery for SimStation {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::READ_BASIC
            | Capabilities::READ_PORTS
            | Capabilities::READ_TEMPERATURE
            | Capabilities::TOGGLE_CHARGE
            | Capabilities::WRITE_SETTINGS
    }

    async fn status(&mut self) -> Result<BatteryStatus> {
        let minute = self.started.elapsed().as_secs_f64() / 60.0;
        let ac_w = if self.ac { 180.0 + 25.0 * (minute * 3.0).sin() } else { 0.0 };
        let dc_w = if self.dc { 48.0 } else { 0.0 };
        let usb_w = if self.usb { 12.5 } else { 0.0 };
        let solar_w = 220.0 + 30.0 * (minute / 2.0).cos();
        let out_w = ac_w + dc_w + usb_w;
        let soc = (72.0 + (solar_w - out_w) * minute / 600.0).clamp(5.0, self.charge_limit);
        let mut s = BatteryStatus::default();
        s.set(Reading::Soc, Some(soc))
            .set(Reading::Voltage, Some(51.2 + soc / 100.0))
            .set(Reading::PowerIn, Some(solar_w))
            .set(Reading::PowerOut, Some(out_w))
            .set(Reading::TimeRemainingH, Some(10.24 * soc / out_w.max(1.0)))
            .set(Reading::SocLimitMax, Some(self.charge_limit))
            .set_labeled("temp.inverter", "Inverter", 33.0 + ac_w / 40.0, Unit::Celsius);
        let port = |id: &str, label: &str, dir, on: Option<bool>, w: f64, settable| PortInfo {
            id: id.into(),
            label: Some(label.into()),
            direction: Some(dir),
            on,
            watts: Some(w as f32),
            settable,
        };
        s.ports.push(port("ac", "AC outlets", PortDirection::Out, Some(self.ac), ac_w, true));
        s.ports.push(port("dc", "12 V car port", PortDirection::Out, Some(self.dc), dc_w, true));
        s.ports.push(port("usb", "USB C", PortDirection::Out, Some(self.usb), usb_w, true));
        s.ports.push(port("solar", "Solar input", PortDirection::In, None, solar_w, false));
        s.add_setting(Setting {
            id: "charge_limit".into(),
            label: Some("Charge limit".into()),
            value: SettingValue::Number(self.charge_limit),
            kind: SettingKind::Number {
                min: Some(60.0),
                max: Some(100.0),
                step: Some(5.0),
                unit: Some(Unit::Percent),
            },
            writable: true,
        });
        Ok(s)
    }

    async fn execute_impl(&mut self, cmd: Command) -> Result<()> {
        match cmd {
            Command::Toggle { id, on } => {
                match id.as_str() {
                    "ac" => self.ac = on,
                    "dc" => self.dc = on,
                    "usb" => self.usb = on,
                    _ => return Err(Error::Unsupported),
                }
                Ok(())
            }
            Command::Set { id, value } if id == "charge_limit" => {
                self.charge_limit = value
                    .parse::<f64>()
                    .map_err(|_| Error::InvalidArgument(format!("{value} is not a number")))?
                    .clamp(60.0, 100.0);
                Ok(())
            }
            _ => Err(Error::Unsupported),
        }
    }
}

/// The simulated devices discovery finds, in id order.
pub fn simulated() -> Vec<crate::discovery::Discovered> {
    use crate::discovery::{DeviceClass, Discovered};
    vec![
        Discovered {
            id: "demo:pack".into(),
            label: "Demo 16S pack".into(),
            backend: "demo",
            class: DeviceClass::Bms,
            locator: crate::discovery::Locator::Simulated(Sim::Pack),
        },
        Discovered {
            id: "demo:station".into(),
            label: "Demo power station".into(),
            backend: "demo",
            class: DeviceClass::PowerStation,
            locator: crate::discovery::Locator::Simulated(Sim::Station),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sim_pack_answers_status_and_a_toggle() {
        let mut pack = SimBattery::new();
        let s = pack.status().await.unwrap();
        assert_eq!(s.cells.len(), CELLS);
        assert!(s.soc().is_some());
        pack.execute(Command::Toggle { id: "charging".into(), on: false })
            .await
            .unwrap();
        let s = pack.status().await.unwrap();
        assert_eq!(s.switch("charging"), Some(false), "the toggle must be visible in the next status");
    }

    #[tokio::test]
    async fn sim_station_rejects_unknown_ids() {
        let mut station = SimStation::new();
        let err = station
            .execute(Command::Toggle { id: "nope".into(), on: true })
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Unsupported));
    }
}