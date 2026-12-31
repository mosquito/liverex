//! Elsewhere the system itself makes a normal MIDI port of a Bluetooth device.
use anyhow::{Result, bail};

pub const PREFIX: &str = "bluetooth:";
pub struct Device {
    pub address: String,
    pub name: String,
    pub known: bool,
}
impl Device {
    pub fn id(&self) -> String {
        format!("{PREFIX}{}", self.address)
    }
}
pub fn devices() -> Result<Vec<Device>> {
    bail!("Connect Bluetooth devices in the settings of the system")
}
pub fn search() -> Result<Vec<Device>> {
    devices()
}
pub fn pair(_address: &str) -> Result<()> {
    devices().map(drop)
}
pub fn forget(_address: &str) -> Result<()> {
    devices().map(drop)
}
pub fn now() -> i64 {
    0
}
#[derive(Clone)]
pub struct Writer;
impl Writer {
    pub fn send(&self, _message: &[u8]) {}
}
pub struct Link;
impl Link {
    pub fn start(_address: String, _receive: impl FnMut(i64, &[u8]) + Send + 'static) -> Self {
        Self
    }
    pub fn ready(&self) -> bool {
        false
    }
    pub fn writer(&self) -> Writer {
        Writer
    }
}
