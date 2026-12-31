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
pub struct Phone {
    pub address: String,
    pub name: String,
    pub connected: bool,
}
impl Phone {
    pub fn id(&self) -> String {
        format!("{PREFIX}{}", self.address)
    }
}
pub struct Devices {
    pub midi: Vec<Device>,
    pub phones: Option<Vec<Phone>>,
}
pub fn devices() -> Result<Devices> {
    bail!("Connect Bluetooth devices in the settings of the system")
}
pub fn search() -> Result<Devices> {
    devices()
}
pub fn pair(_address: &str) -> Result<()> {
    devices().map(drop)
}
pub fn rename(_address: &str, _name: &str) -> Result<()> {
    devices().map(drop)
}
pub fn forget(_address: &str) -> Result<()> {
    devices().map(drop)
}
pub fn welcome(_stop: &std::sync::atomic::AtomicBool) -> Result<()> {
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

pub struct Look {
    pub phones: Option<Vec<Phone>>,
    pub lost: Vec<(String, bool)>,
}
pub struct Phones;
impl Phones {
    pub fn start() -> Self {
        Self
    }
    pub fn news(&self) -> Option<Look> {
        None
    }
}
