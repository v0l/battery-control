use crate::error::Result;
use async_trait::async_trait;
use btleplug::api::{Characteristic, Peripheral as _, WriteType};
use btleplug::platform::Peripheral;
use futures_util::{Stream, StreamExt};
use std::pin::Pin;

#[async_trait]
pub trait Link: Send {
    async fn write(&mut self, bytes: &[u8], acknowledged: bool) -> Result<()>;
    async fn next_notification(&mut self) -> Option<Vec<u8>>;
    async fn disconnect(&mut self) -> Result<()>;
}

type NotifStream = Pin<Box<dyn Stream<Item = btleplug::api::ValueNotification> + Send>>;

pub(crate) struct BleLink {
    pub(crate) peripheral: Peripheral,
    pub(crate) cmd_char: Characteristic,
    pub(crate) notifications: NotifStream,
}

#[async_trait]
impl Link for BleLink {
    async fn write(&mut self, bytes: &[u8], acknowledged: bool) -> Result<()> {
        let kind = if acknowledged { WriteType::WithResponse } else { WriteType::WithoutResponse };
        self.peripheral.write(&self.cmd_char, bytes, kind).await?;
        Ok(())
    }

    async fn next_notification(&mut self) -> Option<Vec<u8>> {
        self.notifications.next().await.map(|n| n.value)
    }

    async fn disconnect(&mut self) -> Result<()> {
        self.peripheral.disconnect().await?;
        Ok(())
    }
}
