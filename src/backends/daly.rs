//! Adapter for [`dalybms_lib`] — Daly BMS over serial (async client).
//!
//! Note: Daly reports current as **negative = charging, positive = discharging**,
//! the opposite of this crate's convention, so the sign is flipped on the way in.
//! Per-cell voltages are not exposed here because the upstream `CellVoltages`
//! type has no public accessor; SOC/voltage/current/MOSFET/capacity are.

use crate::battery::{require, Battery};
use crate::types::{BatteryStatus, Command, Reading, SwitchId};
use crate::{Capabilities, DeviceInfo, Error, Result};
use async_trait::async_trait;
use dalybms_lib::protocol::{MosfetStatus, Soc};
use dalybms_lib::tokio_serial_async::DalyBMS;

const SOC_RESOLUTION_PERCENT: f32 = 0.1;

#[async_trait]
pub trait DalyLink: Send {
    async fn set_charge_mosfet(&mut self, on: bool) -> Result<()>;
    async fn set_discharge_mosfet(&mut self, on: bool) -> Result<()>;
    async fn set_soc(&mut self, percent: f32) -> Result<()>;
    async fn soc(&mut self) -> Result<Soc>;
    async fn mosfet_status(&mut self) -> Result<MosfetStatus>;
}

fn transport<E: std::fmt::Debug>(e: E) -> Error {
    Error::Transport(format!("{e:?}"))
}

#[async_trait]
impl DalyLink for DalyBMS {
    async fn set_charge_mosfet(&mut self, on: bool) -> Result<()> {
        DalyBMS::set_charge_mosfet(self, on).await.map_err(transport)
    }
    async fn set_discharge_mosfet(&mut self, on: bool) -> Result<()> {
        DalyBMS::set_discharge_mosfet(self, on).await.map_err(transport)
    }
    async fn set_soc(&mut self, percent: f32) -> Result<()> {
        DalyBMS::set_soc(self, percent).await.map_err(transport)
    }
    async fn soc(&mut self) -> Result<Soc> {
        self.get_soc().await.map_err(transport)
    }
    async fn mosfet_status(&mut self) -> Result<MosfetStatus> {
        self.get_mosfet_status().await.map_err(transport)
    }
}

/// A Daly BMS exposed through the unified [`Battery`] trait.
pub struct DalyBattery {
    bms: Box<dyn DalyLink>,
    info: DeviceInfo,
}

impl DalyBattery {
    pub fn from_link(bms: Box<dyn DalyLink>, info: DeviceInfo) -> Self {
        Self { bms, info }
    }

    async fn confirm_mosfet(&mut self, id: &str, on: bool) -> Result<()> {
        let m = self.bms.mosfet_status().await?;
        let found = if id == "charging" { m.charging_mosfet } else { m.discharging_mosfet };
        if found != on {
            return Err(Error::NotConfirmed {
                wanted: format!("{id}={on}"),
                found: format!("{id}={found}"),
            });
        }
        Ok(())
    }

    async fn confirm_soc(&mut self, wanted: f32) -> Result<()> {
        let found = self.bms.soc().await?.soc_percent;
        if (found - wanted).abs() > SOC_RESOLUTION_PERCENT + f32::EPSILON {
            return Err(Error::NotConfirmed {
                wanted: format!("soc={wanted}"),
                found: format!("soc={found}"),
            });
        }
        Ok(())
    }

    /// Open a Daly BMS on a serial port (e.g. `"/dev/ttyUSB0"`).
    pub fn open_serial(path: &str) -> Result<Self> {
        let bms = DalyBMS::new(path).map_err(transport)?;
        Ok(Self {
            bms: Box::new(bms),
            info: DeviceInfo {
                backend: "daly".into(),
                model: Some(format!("Daly BMS ({path})")),
                ..Default::default()
            },
        })
    }
}

#[async_trait]
impl Battery for DalyBattery {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::READ_BASIC
            | Capabilities::TOGGLE_CHARGE
            | Capabilities::TOGGLE_DISCHARGE
            | Capabilities::SET_CHARGE_LIMIT
    }

    async fn status(&mut self) -> Result<BatteryStatus> {
        let soc = self.bms.soc().await?;
        // Flip Daly's sign so positive = charging (our convention).
        let current = -soc.current;
        let power = soc.total_voltage * current;

        let mut status = BatteryStatus::default();
        status
            .set(Reading::Soc, Some(soc.soc_percent as f64))
            .set(Reading::Voltage, Some(soc.total_voltage as f64))
            .set(Reading::Current, Some(current as f64))
            .set(Reading::PowerIn, (power > 0.0).then_some(power as f64))
            .set(Reading::PowerOut, (power < 0.0).then(|| power.abs() as f64));

        // MOSFET status is optional enrichment; ignore failures.
        if let Ok(m) = self.bms.mosfet_status().await {
            status
                .set_switch(SwitchId::Charging, Some(m.charging_mosfet))
                .set_switch(SwitchId::Discharging, Some(m.discharging_mosfet))
                .set(Reading::Cycles, Some(m.bms_cycles as f64))
                .set(Reading::CapacityRemainingAh, Some(m.capacity_ah as f64));
        }

        Ok(status)
    }

    async fn execute_impl(&mut self, cmd: Command) -> Result<()> {
        match cmd {
            Command::Toggle { id, on } => match id.as_str() {
                "charging" => {
                    require(self.capabilities(), Capabilities::TOGGLE_CHARGE)?;
                    self.bms.set_charge_mosfet(on).await?;
                    self.confirm_mosfet("charging", on).await
                }
                "discharging" => {
                    require(self.capabilities(), Capabilities::TOGGLE_DISCHARGE)?;
                    self.bms.set_discharge_mosfet(on).await?;
                    self.confirm_mosfet("discharging", on).await
                }
                other => Err(Error::InvalidArgument(format!(
                    "'{other}' is not controllable on this device"
                ))),
            },
            Command::Set { id, value } if id == "charge_limit" || id == "soc" => {
                require(self.capabilities(), Capabilities::SET_CHARGE_LIMIT)?;
                let pct: f32 = value
                    .parse()
                    .map_err(|_| Error::InvalidArgument(format!("bad %: {value}")))?;
                if !(0.0..=100.0).contains(&pct) {
                    return Err(Error::InvalidArgument("charge limit out of 0..100".into()));
                }
                // Daly exposes SOC calibration rather than a true charge ceiling.
                self.bms.set_soc(pct).await?;
                self.confirm_soc(pct).await
            }
            Command::Set { .. } => Err(Error::Unsupported),
        }
    }
}
