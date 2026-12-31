//! Bluetooth MIDI on Linux, and the way in for phones that play music.
//!
//! The Bluetooth service of the system keeps the radio and the keys of paired devices.
//! Everything else happens here: LiveRex looks for the devices, pairs them, connects
//! them again after a break and reads their packets. The sound of a phone goes to
//! PipeWire. Here LiveRex only lets the phone in.
mod packet;

use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;
use std::future::Future;
use std::io::ErrorKind;
use std::os::unix::net::UnixDatagram;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout};
use zbus::zvariant::DynamicType;
use zbus::{Connection, OwnedFd, OwnedObjectPath, OwnedVariant, Variant};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const TRANSPORT: &str = "org.bluez.MediaTransport1";
const CHARACTERISTIC: &str = "org.bluez.GattCharacteristic1";
const SERVICE: &str = "03b80e5a-ede8-4b33-a751-6ce34ec4c700";
const DATA: &str = "7772e5db-3868-4112-a1a9-f2669d106bf3";
/// What the name of a port starts with. The address of the device follows.
pub const PREFIX: &str = "bluetooth:";
const SEARCH: Duration = Duration::from_secs(8);
/// What a phone offers that plays music, and what the recorder offers it when PipeWire
/// takes the sound.
const PLAYS: &str = "0000110a-0000-1000-8000-00805f9b34fb";
const HEARS: &str = "0000110b-0000-1000-8000-00805f9b34fb";
/// How often the phones are looked at, and how often in a row a phone without its sound
/// is asked for it.
const LOOK: Duration = Duration::from_secs(10);
const ASK: u32 = 3;
/// How long a new phone can find the recorder.
const VISIBLE: Duration = Duration::from_secs(120);

type Properties = HashMap<String, OwnedVariant>;

#[derive(Debug, PartialEq)]
pub struct Device {
    pub address: String,
    pub name: String,
    /// Connected here before, so that it may be recorded.
    pub known: bool,
}
impl Device {
    pub fn id(&self) -> String {
        format!("{PREFIX}{}", self.address)
    }
}

#[derive(Debug, PartialEq)]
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
#[derive(Debug, Default, PartialEq)]
pub struct Devices {
    /// MIDI devices.
    pub midi: Vec<Device>,
    /// Phones that were let in. `None` if nothing here takes their sound.
    pub phones: Option<Vec<Phone>>,
}

fn offers(from: &Properties, service: &str) -> bool {
    let ids = from.get("UUIDs").and_then(|v| v.try_clone().ok());
    ids.and_then(|v| Vec::<String>::try_from(v).ok())
        .is_some_and(|ids| ids.iter().any(|id| id == service))
}
fn text(from: &Properties, key: &str) -> String {
    let value = from.get(key).and_then(|v| <&str>::try_from(v).ok());
    value.unwrap_or_default().to_owned()
}
fn yes(from: &Properties, key: &str) -> bool {
    from.get(key).is_some_and(|v| bool::try_from(v) == Ok(true))
}

/// Everything the Bluetooth service knows at one moment.
struct Objects(HashMap<OwnedObjectPath, HashMap<String, Properties>>);
impl Objects {
    fn all<'a>(
        &'a self,
        interface: &'a str,
    ) -> impl Iterator<Item = (&'a OwnedObjectPath, &'a Properties)> {
        self.0
            .iter()
            .filter_map(move |(path, all)| Some((path, all.get(interface)?)))
    }
    fn adapter(&self) -> Result<(&OwnedObjectPath, &Properties)> {
        self.all(ADAPTER)
            .min_by_key(|(path, a)| (!yes(a, "Powered"), path.as_str()))
            .context("No Bluetooth adapter")
    }
    fn device(&self, address: &str) -> Option<(&OwnedObjectPath, &Properties)> {
        self.all(DEVICE)
            .find(|(_, d)| text(d, "Address") == address)
    }
    fn devices(&self) -> Devices {
        let hears = self.adapter().is_ok_and(|(_, a)| offers(a, HEARS));
        Devices {
            midi: self.midi(),
            phones: hears.then(|| self.phones()),
        }
    }
    fn phones(&self) -> Vec<Phone> {
        let mut list: Vec<_> = self
            .all(DEVICE)
            .filter(|(_, d)| yes(d, "Paired") && offers(d, PLAYS))
            .map(|(_, d)| Phone {
                address: text(d, "Address"),
                name: text(d, "Alias"),
                connected: yes(d, "Connected"),
            })
            .collect();
        list.sort_by(|a, b| (&a.name, &a.address).cmp(&(&b.name, &b.address)));
        list
    }
    /// Connected phones whose sound has no way to the recorder.
    fn silent(&self) -> Vec<(String, &OwnedObjectPath)> {
        let hears = |path: &OwnedObjectPath| {
            let below = format!("{path}/");
            self.all(TRANSPORT)
                .any(|(t, _)| t.as_str().starts_with(&below))
        };
        self.phones()
            .into_iter()
            .filter(|p| p.connected)
            .filter_map(|p| Some((self.device(&p.address)?.0, p.address)))
            .filter(|(path, _)| !hears(path))
            .map(|(path, address)| (address, path))
            .collect()
    }
    fn midi(&self) -> Vec<Device> {
        let mut list: Vec<_> = self
            .all(DEVICE)
            .filter(|(_, d)| offers(d, SERVICE))
            .map(|(_, d)| Device {
                address: text(d, "Address"),
                name: text(d, "Alias"),
                known: yes(d, "Paired") || yes(d, "Trusted"),
            })
            .collect();
        list.sort_by(|a, b| (!a.known, &a.name, &a.address).cmp(&(!b.known, &b.name, &b.address)));
        list
    }
    /// Where the MIDI messages of a device come from. It exists after connecting.
    fn source(&self, device: &OwnedObjectPath) -> Option<OwnedObjectPath> {
        let inside = format!("{}/", device.as_str());
        self.all(CHARACTERISTIC)
            .find(|(path, c)| path.as_str().starts_with(&inside) && text(c, "UUID") == DATA)
            .map(|(path, _)| path.clone())
    }
}

/// Accepts the pairing that somebody asked for on the page. These devices have
/// neither a keypad nor a display, so there is nothing to compare.
struct Agent;
#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}
    fn cancel(&self) {}
    fn request_confirmation(&self, _device: OwnedObjectPath, _passkey: u32) {}
    fn request_authorization(&self, _device: OwnedObjectPath) {}
    fn authorize_service(&self, _device: OwnedObjectPath, _service: String) {}
}

struct Bus(Connection);
impl Bus {
    async fn open() -> Result<Self> {
        #[cfg(not(test))]
        let builder = zbus::connection::Builder::system();
        #[cfg(test)]
        let builder = zbus::connection::Builder::address(tests::bus());
        let bus = builder
            .method_timeout(Duration::from_secs(45))
            .build()
            .await?;
        // A call would start the service, where somebody has switched it off.
        let running: bool = bus
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &BLUEZ,
            )
            .await?
            .body()
            .deserialize()?;
        ensure!(running, "Bluetooth is not running");
        Ok(Self(bus))
    }
    async fn call(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        body: &(impl serde::Serialize + DynamicType),
    ) -> zbus::Result<zbus::Message> {
        self.0
            .call_method(Some(BLUEZ), path, Some(interface), method, body)
            .await
    }
    async fn set(
        &self,
        path: &str,
        interface: &str,
        name: &str,
        value: impl Into<Variant<'_>>,
    ) -> zbus::Result<()> {
        let body = (interface, name, value.into());
        self.call(path, "org.freedesktop.DBus.Properties", "Set", &body)
            .await
            .map(drop)
    }
    async fn objects(&self) -> Result<Objects> {
        let reply = self
            .call(
                "/",
                "org.freedesktop.DBus.ObjectManager",
                "GetManagedObjects",
                &(),
            )
            .await?;
        Ok(Objects(reply.body().deserialize()?))
    }
    /// Searches until the device is there, or as long as a search takes.
    async fn search(&self, address: Option<&str>) -> Result<Objects> {
        let objects = self.objects().await?;
        let (adapter, state) = objects.adapter()?;
        if !yes(state, "Powered") {
            self.set(adapter.as_str(), ADAPTER, "Powered", true)
                .await
                .context("Cannot switch Bluetooth on")?;
        }
        let filter = HashMap::from([
            ("UUIDs", Variant::from(vec![SERVICE])),
            ("Transport", Variant::from("le")),
        ]);
        self.call(adapter.as_str(), ADAPTER, "SetDiscoveryFilter", &(filter,))
            .await?;
        self.call(adapter.as_str(), ADAPTER, "StartDiscovery", &())
            .await
            .context("Cannot search for Bluetooth devices")?;
        let end = Instant::now() + SEARCH;
        let mut found = self.objects().await?;
        while Instant::now() < end && !address.is_some_and(|a| found.device(a).is_some()) {
            sleep(Duration::from_millis(250)).await;
            found = self.objects().await?;
        }
        let _ = self
            .call(adapter.as_str(), ADAPTER, "StopDiscovery", &())
            .await;
        Ok(found)
    }
    /// Connects a device that the service knows and waits for its MIDI messages.
    async fn connect(&self, address: &str) -> Result<OwnedObjectPath> {
        let objects = self.objects().await?;
        let (path, state) = objects.device(address).context("Device not found")?;
        if !yes(state, "Connected") {
            self.call(path.as_str(), DEVICE, "Connect", &())
                .await
                .context("Cannot connect the device")?;
        }
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let objects = self.objects().await?;
            if let Some(source) = objects.source(path) {
                return Ok(source);
            }
            let (_, state) = objects.device(address).context("Device not found")?;
            ensure!(yes(state, "Connected"), "The device disconnected");
            if Instant::now() > end {
                bail!("The device has no MIDI");
            }
            sleep(Duration::from_millis(100)).await;
        }
    }
    async fn acquire(&self, source: &OwnedObjectPath, method: &str) -> Result<(UnixDatagram, u16)> {
        let options = HashMap::<&str, Variant>::new();
        let reply = self
            .call(source.as_str(), CHARACTERISTIC, method, &(options,))
            .await?;
        let (socket, size): (OwnedFd, u16) = reply.body().deserialize()?;
        Ok((UnixDatagram::from(std::os::fd::OwnedFd::from(socket)), size))
    }
    /// Lets LiveRex answer for the pairings while this connection lasts.
    async fn answer(&self) -> Result<()> {
        self.0.object_server().at("/liverex/agent", Agent).await?;
        let agent = OwnedObjectPath::try_from("/liverex/agent")?;
        self.call(
            "/org/bluez",
            "org.bluez.AgentManager1",
            "RegisterAgent",
            &(agent, "NoInputNoOutput"),
        )
        .await?;
        Ok(())
    }
    /// Shows the recorder to phones until one of them pairs, the time is over or
    /// nobody waits any more.
    async fn welcome(&self, stop: &AtomicBool) -> Result<()> {
        let objects = self.objects().await?;
        let (adapter, state) = objects.adapter()?;
        let adapter = adapter.as_str();
        if !yes(state, "Powered") {
            self.set(adapter, ADAPTER, "Powered", true)
                .await
                .context("Cannot switch Bluetooth on")?;
        }
        self.answer().await?;
        let agent = OwnedObjectPath::try_from("/liverex/agent")?;
        let manager = "org.bluez.AgentManager1";
        self.call("/org/bluez", manager, "RequestDefaultAgent", &(agent,))
            .await?;
        // Bluetooth closes the door by itself, also if LiveRex does not get to it.
        let time = VISIBLE.as_secs() as u32;
        for name in ["PairableTimeout", "DiscoverableTimeout"] {
            self.set(adapter, ADAPTER, name, time).await?;
        }
        let shown = async {
            for name in ["Pairable", "Discoverable"] {
                self.set(adapter, ADAPTER, name, true).await?;
            }
            self.guest(&objects, stop).await
        }
        .await;
        for name in ["Discoverable", "Pairable"] {
            let _ = self.set(adapter, ADAPTER, name, false).await;
        }
        shown
    }
    /// Waits for a phone that was not there `before`, and trusts it. Then it can come
    /// back without the page.
    async fn guest(&self, before: &Objects, stop: &AtomicBool) -> Result<()> {
        let before = before.phones();
        let end = Instant::now() + VISIBLE;
        while Instant::now() < end && !stop.load(Relaxed) {
            let objects = self.objects().await?;
            let phones = objects.phones();
            let new = |p: &&Phone| !before.iter().any(|b| b.address == p.address);
            if let Some((path, _)) =
                (phones.iter().find(new)).and_then(|p| objects.device(&p.address))
            {
                self.set(path.as_str(), DEVICE, "Trusted", true).await?;
                // The phone asks for its sound right after the pairing, and the answer
                // comes from here.
                sleep(Duration::from_secs(3)).await;
                return Ok(());
            }
            sleep(Duration::from_millis(250)).await;
        }
        Ok(())
    }
    async fn pair(&self, address: &str) -> Result<()> {
        if self.objects().await?.device(address).is_none() {
            self.search(Some(address)).await?;
        }
        self.answer().await?;
        self.connect(address).await?;
        let objects = self.objects().await?;
        let (path, state) = objects.device(address).context("Device not found")?;
        if !yes(state, "Paired")
            && let Err(e) = self.call(path.as_str(), DEVICE, "Pair", &()).await
        {
            // Many devices work without a pairing and refuse one.
            eprintln!("bluetooth {address} {e}");
            self.connect(address).await?;
        }
        self.set(path.as_str(), DEVICE, "Trusted", true).await?;
        Ok(())
    }
    /// Phones that were let in. When PipeWire starts again, the Bluetooth service closes
    /// the sound of a phone but keeps the phone, which then plays to nobody. `missing`
    /// counts how often that was seen. The first time the phone may still be busy
    /// with it.
    async fn look(&self, missing: &mut HashMap<String, u32>) -> Result<Look> {
        let objects = self.objects().await?;
        let phones = objects.devices().phones;
        let silent = match phones {
            Some(_) => objects.silent(),
            None => vec![],
        };
        let mut lost = vec![];
        missing.retain(|address, _| silent.iter().any(|(a, _)| a == address));
        for (address, path) in silent {
            let count = missing.entry(address.clone()).or_default();
            *count += 1;
            if *count > 1 {
                lost.push((address.clone(), *count < 2 + ASK));
            }
            if (2..2 + ASK).contains(count)
                && let Err(e) = self
                    .call(path.as_str(), DEVICE, "ConnectProfile", &(PLAYS,))
                    .await
            {
                eprintln!("bluetooth {address} no sound: {e}");
            }
        }
        Ok(Look { phones, lost })
    }
    /// The Bluetooth service keeps the name, and everybody on this computer sees it.
    /// Without a name the device gets its own one back.
    async fn rename(&self, address: &str, name: &str) -> Result<()> {
        let objects = self.objects().await?;
        let (path, _) = objects.device(address).context("Device not found")?;
        self.set(path.as_str(), DEVICE, "Alias", name).await?;
        Ok(())
    }
    async fn forget(&self, address: &str) -> Result<()> {
        let objects = self.objects().await?;
        if let Some((path, state)) = objects.device(address) {
            let adapter = state.get("Adapter").context("No Bluetooth adapter")?;
            let adapter = OwnedObjectPath::try_from(adapter.try_clone()?)?;
            self.call(adapter.as_str(), ADAPTER, "RemoveDevice", &(path,))
                .await?;
        }
        Ok(())
    }
}

fn run<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(work)
}

/// The devices known now, without a search. Fails without a Bluetooth adapter.
pub fn devices() -> Result<Devices> {
    run(async {
        timeout(Duration::from_secs(1), async {
            let objects = Bus::open().await?.objects().await?;
            objects.adapter()?;
            Ok(objects.devices())
        })
        .await?
    })
}
pub fn search() -> Result<Devices> {
    run(async { Ok(Bus::open().await?.search(None).await?.devices()) })
}
pub fn pair(address: &str) -> Result<()> {
    run(async { Bus::open().await?.pair(address).await })
}
pub fn welcome(stop: &AtomicBool) -> Result<()> {
    run(async { Bus::open().await?.welcome(stop).await })
}
pub fn rename(address: &str, name: &str) -> Result<()> {
    run(async { Bus::open().await?.rename(address, name).await })
}
pub fn forget(address: &str) -> Result<()> {
    run(async { Bus::open().await?.forget(address).await })
}

/// What one look at the phones found.
#[derive(Default)]
pub struct Look {
    /// `None` if nothing here takes their sound.
    pub phones: Option<Vec<Phone>>,
    /// Addresses of connected phones without sound, and whether they are still asked for it.
    pub lost: Vec<(String, bool)>,
}

/// Keeps an eye on the phones as long as it lives.
pub struct Phones(Arc<Mutex<Option<Look>>>);
impl Phones {
    pub fn start() -> Self {
        let list = Arc::<Mutex<_>>::default();
        let weak = Arc::downgrade(&list);
        thread::spawn(move || {
            let mut missing = HashMap::new();
            while let Some(list) = weak.upgrade() {
                let look = run(async {
                    let look = async { Bus::open().await?.look(&mut missing).await };
                    timeout(LOOK, look).await?
                });
                *list.lock().unwrap() = Some(look.unwrap_or_default());
                drop(list);
                thread::sleep(LOOK);
            }
        });
        Self(list)
    }
    /// Each look is given out once.
    pub fn news(&self) -> Option<Look> {
        self.0.lock().unwrap().take()
    }
}

/// Nanoseconds on the clock that all processes share.
pub fn now() -> i64 {
    let time = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    time.tv_sec * 1_000_000_000 + time.tv_nsec
}

/// Sends to a device while it is connected, and nowhere otherwise.
#[derive(Clone, Default)]
pub struct Writer(Arc<Mutex<Option<(UnixDatagram, usize)>>>);
impl Writer {
    pub fn send(&self, message: &[u8]) {
        if let Some((socket, size)) = &*self.0.lock().unwrap() {
            for packet in packet::write(message, now() / 1_000_000, *size) {
                // It does not wait. A full radio loses the message, not the time.
                if socket.send(&packet).is_err() {
                    break;
                }
            }
        }
    }
}

/// The connection to one device. It comes back by itself until it is dropped.
pub struct Link {
    ready: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    writer: Writer,
}
impl Link {
    /// `receive` gets each message with the time at which it was played.
    pub fn start(address: String, mut receive: impl FnMut(i64, &[u8]) + Send + 'static) -> Self {
        let link = Self {
            ready: Arc::default(),
            done: Arc::default(),
            writer: Writer::default(),
        };
        let (ready, done, writer) = (link.ready.clone(), link.done.clone(), link.writer.clone());
        thread::spawn(move || {
            let mut reason = String::new();
            while !done.load(Relaxed) {
                if let Err(e) = hold(&address, &mut receive, &writer, &ready, &done) {
                    // A device that is away fails the same way again and again.
                    let e = format!("{e:#}");
                    if e != reason {
                        eprintln!("bluetooth {address} {e}");
                        reason = e;
                    }
                } else {
                    reason.clear();
                }
                ready.store(false, Relaxed);
                *writer.0.lock().unwrap() = None;
                for _ in 0..10 {
                    if !done.load(Relaxed) {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        });
        link
    }
    pub fn ready(&self) -> bool {
        self.ready.load(Relaxed)
    }
    pub fn writer(&self) -> Writer {
        self.writer.clone()
    }
}
impl Drop for Link {
    /// Does not wait, because connecting may take long.
    fn drop(&mut self) {
        self.done.store(true, Relaxed);
    }
}

/// Returns when the device disconnects.
fn hold(
    address: &str,
    receive: &mut impl FnMut(i64, &[u8]),
    writer: &Writer,
    ready: &AtomicBool,
    done: &AtomicBool,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    // The service closes both sockets with the bus, so it stays open.
    let (_bus, socket, output) = runtime.block_on(async {
        let bus = Bus::open().await?;
        let source = bus.connect(address).await?;
        ensure!(!done.load(Relaxed), "Not needed any more");
        let options = HashMap::<&str, Variant>::new();
        // The standard asks for one read. Some devices demand their key only then, and
        // others send nothing before it.
        let _ = bus
            .call(source.as_str(), CHARACTERISTIC, "ReadValue", &(&options,))
            .await;
        let input = bus
            .acquire(&source, "AcquireNotify")
            .await
            .context("Cannot receive from the device")?;
        // Some devices only send.
        let output = match bus.acquire(&source, "AcquireWrite").await {
            Ok(output) => Some(output),
            Err(e) => {
                eprintln!("bluetooth {address} does not receive: {e:#}");
                None
            }
        };
        anyhow::Ok((bus, input.0, output))
    })?;
    if let Some((output, size)) = output {
        output.set_nonblocking(true)?;
        // The size includes three bytes that are not ours.
        let size = usize::from(size).saturating_sub(3).max(20);
        *writer.0.lock().unwrap() = Some((output, size));
    }
    // One read is one packet, and nothing means that the device is gone.
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    ready.store(true, Relaxed);
    let mut parser = packet::Parser::default();
    let mut clock = packet::Clock::default();
    let mut data = [0; 1024];
    while !done.load(Relaxed) {
        let n = match socket.recv(&mut data) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let arrival = now();
        parser.read(&data[..n], |stamp, message| {
            let time = stamp.map_or(arrival, |stamp| clock.played(arrival, stamp));
            receive(time, message);
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::process::{Child, Command, Stdio};
    use std::sync::{OnceLock, mpsc};

    const ADDRESS: &str = "C0:11:22:33:44:55";
    static BUS: OnceLock<String> = OnceLock::new();
    pub fn bus() -> &'static str {
        BUS.get().map_or("unix:path=/nonexistent", String::as_str)
    }

    /// What the pretended Bluetooth service has at the moment.
    #[derive(Default)]
    struct Radio {
        powered: bool,
        searching: bool,
        found: bool,
        connected: bool,
        paired: bool,
        trusted: bool,
        connects: u32,
        hears: bool,
        /// Whether the recorder is discoverable and pairable, and for how long.
        open: [bool; 2],
        time: [u32; 2],
        phone: bool,
        phone_trusted: u32,
        phone_name: Option<String>,
        /// Whether the sound of the phone comes through, and how often it was asked for.
        sound: bool,
        asked: u32,
        peer: Option<std::os::fd::OwnedFd>,
        written: Option<std::os::fd::OwnedFd>,
    }
    type State = Arc<Mutex<Radio>>;
    type All = HashMap<OwnedObjectPath, HashMap<String, Properties>>;
    const HCI: &str = "/org/bluez/hci0";
    const KEYS: &str = "/org/bluez/hci0/dev_C0_11_22_33_44_55";
    const PHONE: &str = "/org/bluez/hci0/dev_AA_11_22_33_44_55";
    const CHAR: &str = "/org/bluez/hci0/dev_C0_11_22_33_44_55/service0010/char0011";

    fn path(p: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(p).unwrap()
    }
    fn value(v: impl Into<Variant<'static>>) -> OwnedVariant {
        OwnedVariant::try_from(v.into()).unwrap()
    }
    struct Root(State);
    #[zbus::interface(name = "org.freedesktop.DBus.ObjectManager")]
    impl Root {
        fn get_managed_objects(&self) -> All {
            let radio = self.0.lock().unwrap();
            let one = |name: &str, p: Properties| HashMap::from([(name.to_owned(), p)]);
            let mut all = All::from([(
                path(HCI),
                one(
                    ADAPTER,
                    HashMap::from([
                        ("Powered".into(), value(radio.powered)),
                        (
                            "UUIDs".into(),
                            value(match radio.hears {
                                true => vec![HEARS.to_owned()],
                                false => vec![],
                            }),
                        ),
                    ]),
                ),
            )]);
            if radio.phone {
                let phone = HashMap::from([
                    ("Address".into(), value("AA:11:22:33:44:55")),
                    (
                        "Alias".into(),
                        value(radio.phone_name.clone().unwrap_or("Phone".into())),
                    ),
                    ("UUIDs".into(), value(vec![PLAYS.to_owned()])),
                    ("Connected".into(), value(true)),
                    ("Paired".into(), value(true)),
                ]);
                all.insert(path(PHONE), one(DEVICE, phone));
                if radio.sound {
                    let sound = path(&format!("{PHONE}/sep3/fd0"));
                    all.insert(sound, one(TRANSPORT, HashMap::new()));
                }
            }
            if radio.found {
                let device = HashMap::from([
                    ("Address".into(), value(ADDRESS)),
                    ("Alias".into(), value("Keys")),
                    (
                        "Adapter".into(),
                        value(zbus::ObjectPath::try_from(HCI).unwrap()),
                    ),
                    ("UUIDs".into(), value(vec![SERVICE.to_owned()])),
                    ("Connected".into(), value(radio.connected)),
                    ("Paired".into(), value(radio.paired)),
                    ("Trusted".into(), value(radio.trusted)),
                ]);
                all.insert(path(KEYS), one(DEVICE, device));
            }
            if radio.connected {
                let source = HashMap::from([("UUID".into(), value(DATA))]);
                all.insert(path(CHAR), one(CHARACTERISTIC, source));
            }
            all
        }
    }
    struct Manager;
    #[zbus::interface(name = "org.bluez.AgentManager1")]
    impl Manager {
        fn register_agent(&self, _agent: OwnedObjectPath, capability: String) {
            assert_eq!(capability, "NoInputNoOutput");
        }
        fn request_default_agent(&self, _agent: OwnedObjectPath) {}
    }
    struct Adapter(State);
    #[zbus::interface(name = "org.bluez.Adapter1")]
    impl Adapter {
        fn set_discovery_filter(&self, filter: Properties) {
            assert_eq!(text(&filter, "Transport"), "le");
        }
        fn start_discovery(&self) {
            let mut radio = self.0.lock().unwrap();
            assert!(radio.powered);
            radio.searching = true;
            radio.found = true;
        }
        fn stop_discovery(&self) {
            self.0.lock().unwrap().searching = false;
        }
        fn remove_device(&self, device: OwnedObjectPath) {
            assert_eq!(device, path(KEYS));
            *self.0.lock().unwrap() = Radio {
                powered: true,
                ..Radio::default()
            };
        }
        #[zbus(property)]
        fn discoverable(&self) -> bool {
            self.0.lock().unwrap().open[0]
        }
        #[zbus(property)]
        fn set_discoverable(&mut self, on: bool) {
            self.0.lock().unwrap().open[0] = on;
        }
        #[zbus(property)]
        fn pairable(&self) -> bool {
            self.0.lock().unwrap().open[1]
        }
        #[zbus(property)]
        fn set_pairable(&mut self, on: bool) {
            self.0.lock().unwrap().open[1] = on;
        }
        #[zbus(property)]
        fn discoverable_timeout(&self) -> u32 {
            self.0.lock().unwrap().time[0]
        }
        #[zbus(property)]
        fn set_discoverable_timeout(&mut self, time: u32) {
            self.0.lock().unwrap().time[0] = time;
        }
        #[zbus(property)]
        fn pairable_timeout(&self) -> u32 {
            self.0.lock().unwrap().time[1]
        }
        #[zbus(property)]
        fn set_pairable_timeout(&mut self, time: u32) {
            self.0.lock().unwrap().time[1] = time;
        }
        #[zbus(property)]
        fn powered(&self) -> bool {
            self.0.lock().unwrap().powered
        }
        #[zbus(property)]
        fn set_powered(&mut self, on: bool) {
            self.0.lock().unwrap().powered = on;
        }
    }
    struct Keys(State);
    #[zbus::interface(name = "org.bluez.Device1")]
    impl Keys {
        fn connect(&self) {
            let mut radio = self.0.lock().unwrap();
            radio.connected = true;
            radio.connects += 1;
        }
        fn pair(&self) {
            self.0.lock().unwrap().paired = true;
        }
        #[zbus(property)]
        fn trusted(&self) -> bool {
            self.0.lock().unwrap().trusted
        }
        #[zbus(property)]
        fn set_trusted(&mut self, on: bool) {
            self.0.lock().unwrap().trusted = on;
        }
    }
    struct Mobile(State);
    #[zbus::interface(name = "org.bluez.Device1")]
    impl Mobile {
        #[zbus(property)]
        fn alias(&self) -> String {
            self.0
                .lock()
                .unwrap()
                .phone_name
                .clone()
                .unwrap_or_default()
        }
        #[zbus(property)]
        fn set_alias(&mut self, name: String) {
            self.0.lock().unwrap().phone_name = (!name.is_empty()).then_some(name);
        }
        fn connect_profile(&self, profile: String) {
            assert_eq!(profile, PLAYS);
            let mut radio = self.0.lock().unwrap();
            radio.asked += 1;
            // The first time is not enough.
            radio.sound = radio.asked == 2;
        }
        #[zbus(property)]
        fn trusted(&self) -> bool {
            self.0.lock().unwrap().phone_trusted > 0
        }
        #[zbus(property)]
        fn set_trusted(&mut self, on: bool) {
            self.0.lock().unwrap().phone_trusted += u32::from(on);
        }
    }
    struct Notes(State);
    #[zbus::interface(name = "org.bluez.GattCharacteristic1")]
    impl Notes {
        fn read_value(&self, _options: Properties) -> Vec<u8> {
            vec![]
        }
        fn acquire_notify(&self, _options: Properties) -> (OwnedFd, u16) {
            let (ours, theirs) = sockets();
            self.0.lock().unwrap().peer = Some(ours);
            (theirs.into(), 64)
        }
        fn acquire_write(&self, _options: Properties) -> (OwnedFd, u16) {
            let (ours, theirs) = sockets();
            self.0.lock().unwrap().written = Some(ours);
            (theirs.into(), 23)
        }
    }
    fn sockets() -> (std::os::fd::OwnedFd, std::os::fd::OwnedFd) {
        use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};
        let (family, kind) = (AddressFamily::UNIX, SocketType::SEQPACKET);
        socketpair(family, kind, SocketFlags::NONBLOCK, None).unwrap()
    }

    struct Daemon(Child);
    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn a_device_is_found_paired_received_and_forgotten() -> Result<()> {
        let started = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn();
        let Ok(started) = started else {
            eprintln!("dbus-daemon is not installed");
            return Ok(());
        };
        let mut daemon = Daemon(started);
        let mut address = String::new();
        std::io::BufReader::new(daemon.0.stdout.take().unwrap()).read_line(&mut address)?;
        BUS.set(address.trim().to_owned()).unwrap();
        assert!(devices().is_err(), "no service yet");

        let state = State::default();
        let service = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        let _service = service.block_on(async {
            zbus::connection::Builder::address(bus())
                .serve_at("/", Root(state.clone()))
                .serve_at("/org/bluez", Manager)
                .serve_at(HCI, Adapter(state.clone()))
                .serve_at(KEYS, Keys(state.clone()))
                .serve_at(PHONE, Mobile(state.clone()))
                .serve_at(CHAR, Notes(state.clone()))
                .name(BLUEZ)
                .build()
                .await
        })?;
        assert_eq!(devices()?, Devices::default());

        // Pairing searches by itself when the service has lost the device again.
        pair(ADDRESS)?;
        {
            let radio = state.lock().unwrap();
            assert!(radio.powered && radio.paired && radio.trusted && !radio.searching);
        }
        let keys = Device {
            address: ADDRESS.into(),
            name: "Keys".into(),
            known: true,
        };
        assert_eq!(devices()?.midi, [keys]);

        let (tx, rx) = mpsc::channel();
        let link = Link::start(ADDRESS.into(), move |time, data: &[u8]| {
            let _ = tx.send((time, data.to_vec()));
        });
        let wait = Duration::from_secs(8);
        for key in [60, 61] {
            // The device disconnects after the first round and comes back.
            let end = std::time::Instant::now() + wait;
            while !link.ready() {
                assert!(std::time::Instant::now() < end, "not connected");
                thread::sleep(Duration::from_millis(10));
            }
            let (peer, written) = {
                let mut radio = state.lock().unwrap();
                (radio.peer.take().unwrap(), radio.written.take().unwrap())
            };
            let peer = UnixDatagram::from(peer);
            let start = now();
            peer.send(&[0x80, 0x80, 0x90, key, 100, 0x8a, 0x80, key, 0])?;
            let (on, data) = rx.recv_timeout(wait)?;
            assert_eq!(data, [0x90, key, 100]);
            let (off, data) = rx.recv_timeout(wait)?;
            assert_eq!(data, [0x80, key, 0]);
            assert!(start <= on && on <= off && off <= now());

            let written = UnixDatagram::from(written);
            link.writer().send(&[0x91, key, 7]);
            let mut packet = [0; 64];
            assert_eq!(written.recv(&mut packet)?, 5);
            assert_eq!(packet[2..5], [0x91, key, 7]);
            let long = [vec![0xf0], vec![1; 50], vec![0xf7]].concat();
            link.writer().send(&long);
            let mut parser = packet::Parser::default();
            let mut found = vec![];
            while found.is_empty() {
                let n = written.recv(&mut packet)?;
                assert!(n <= 20);
                parser.read(&packet[..n], |_, data| found = data.to_vec());
            }
            assert_eq!(found, long);
            state.lock().unwrap().connected = false;
            drop(peer);
            while link.ready() {
                assert!(std::time::Instant::now() < end, "still connected");
                thread::sleep(Duration::from_millis(5));
            }
            // Goes nowhere and does no harm.
            link.writer().send(&long);
        }
        assert!(state.lock().unwrap().connects >= 2);
        drop(link);

        forget(ADDRESS)?;
        assert_eq!(devices()?, Devices::default());

        // Nobody waits any more: the recorder is not visible afterwards.
        welcome(&AtomicBool::new(true))?;
        assert_eq!(state.lock().unwrap().open, [false; 2]);
        // A phone comes while the recorder is visible.
        state.lock().unwrap().hears = true;
        let radio = state.clone();
        let phone = thread::spawn(move || {
            while radio.lock().unwrap().open != [true; 2] {
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(radio.lock().unwrap().time, [120; 2]);
            assert_eq!(devices().unwrap().phones, Some(vec![]));
            radio.lock().unwrap().phone = true;
        });
        welcome(&AtomicBool::new(false))?;
        phone.join().unwrap();
        assert_eq!(state.lock().unwrap().phone_trusted, 1);
        assert_eq!(state.lock().unwrap().open, [false; 2]);
        let phones = devices()?.phones.unwrap();
        assert!(matches!(&phones[..], [p] if p.name == "Phone" && p.connected));
        assert_eq!(search()?.midi.iter().filter(|d| !d.known).count(), 1);

        for (name, shown) in [("Anna's phone", "Anna's phone"), ("", "Phone")] {
            rename("AA:11:22:33:44:55", name)?;
            assert_eq!(devices()?.phones.unwrap()[0].name, shown);
        }

        // The phone is connected and its sound is not.
        let mut missing = HashMap::new();
        let mut look = || run(async { Bus::open().await?.look(&mut missing).await });
        let phone = |asking| vec![("AA:11:22:33:44:55".to_owned(), asking)];
        for (asked, lost) in [(0, vec![]), (1, phone(true)), (2, phone(true)), (2, vec![])] {
            let look = look()?;
            assert_eq!(look.phones.unwrap().len(), 1);
            assert_eq!(look.lost, lost);
            assert_eq!(state.lock().unwrap().asked, asked);
        }
        // It is lost once more, and now the phone never gives it back.
        state.lock().unwrap().sound = false;
        for asked in [2, 3, 4, 5, 5, 5] {
            look()?;
            assert_eq!(state.lock().unwrap().asked, asked);
        }
        assert_eq!(look()?.lost, phone(false));
        Ok(())
    }
}
