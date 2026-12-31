use crate::{bluetooth, capture::Shared, output};
use liverex::project::Project;
use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

/// A port of the system.
pub struct Found {
    /// Its number, which may be another one after the next connection.
    pub id: String,
    /// The number and the name as the system gives them.
    name: String,
    /// The name without the number. It stays the same.
    pub key: String,
}
impl Found {
    /// Many systems put the name of the device before a port that has it anyway.
    fn label(&self) -> &str {
        match self.key.split_once(':') {
            Some((device, port)) if port.starts_with(device) => port,
            _ => &self.key,
        }
    }
}

fn found(ports: impl Iterator<Item = (String, String)>) -> Vec<Found> {
    let mut list: Vec<Found> = vec![];
    for (id, name) in ports {
        // LiveRex itself, while it listens or plays.
        if name.starts_with("LiveRex:") {
            continue;
        }
        let bare = name.strip_suffix(&format!(" {id}")).unwrap_or(&name);
        let mut key = bare.to_owned();
        let mut n = 2;
        while list.iter().any(|p| p.key == key) {
            key = format!("{bare} {n}");
            n += 1;
        }
        list.push(Found { id, name, key });
    }
    list
}
pub fn inputs() -> Vec<Found> {
    let Ok(input) = MidiInput::new("LiveRex") else {
        return vec![];
    };
    let ports = input.ports();
    found(
        ports
            .iter()
            .filter_map(|p| Some((p.id(), input.port_name(p).ok()?))),
    )
}
pub fn outputs() -> Vec<Found> {
    let Ok(output) = MidiOutput::new("LiveRex") else {
        return vec![];
    };
    let ports = output.ports();
    let mut list = found(
        ports
            .iter()
            .filter_map(|p| Some((p.id(), output.port_name(p).ok()?))),
    );
    // It plays nothing and only sends everything back.
    list.retain(|p| !p.key.starts_with("Midi Through:"));
    list
}
pub fn open_input(
    id: &str,
    mut receive: impl FnMut(&[u8]) + Send + 'static,
) -> Option<MidiInputConnection<()>> {
    let input = MidiInput::new("LiveRex").ok()?;
    let port = input.find_port_by_id(id)?;
    input
        .connect(&port, "LiveRex", move |_, data, _| receive(data), ())
        .ok()
}
pub fn open_output(id: &str) -> Option<MidiOutputConnection> {
    let output = MidiOutput::new("LiveRex").ok()?;
    let port = output.find_port_by_id(id)?;
    output.connect(&port, "LiveRex").ok()
}

/// Some systems make a port of their own for a Bluetooth device.
fn wireless() -> (Vec<bluetooth::Device>, impl Fn(&Found) -> bool) {
    let mut devices = bluetooth::devices().map_or(vec![], |d| d.midi);
    devices.retain(|d| d.known);
    let doubles: Vec<_> = devices
        .iter()
        .map(|d| format!("{0}:{0} Bluetooth", d.name))
        .collect();
    (devices, move |p| {
        doubles.iter().any(|d| p.key.starts_with(d))
    })
}
pub fn list() {
    let (devices, double) = wireless();
    for p in inputs().iter().filter(|p| !double(p)) {
        report!(
            "{}",
            serde_json::json!({"id":p.id,"name":p.name,"type":"MIDI","key":p.key,"label":p.label()})
        );
    }
    for d in devices {
        report!(
            "{}",
            serde_json::json!({"id":d.id(),"name":d.name,"type":"Bluetooth","key":d.id(),"label":d.name})
        );
    }
}
pub fn list_outputs() {
    let (devices, double) = wireless();
    for p in outputs().iter().filter(|p| !double(p)) {
        report!("{}", serde_json::json!({"key":p.key,"label":p.label()}));
    }
    for d in devices {
        report!("{}", serde_json::json!({"key":d.id(),"label":d.name}));
    }
}

/// A message of a Bluetooth device on its way to the recorder process.
pub fn pack(id: &str, time: i64, data: &[u8]) -> String {
    serde_json::json!([id, time, hex::encode(data)]).to_string()
}

/// Takes the messages that another process received.
pub struct Remote {
    clock: Arc<Shared>,
    tx: mpsc::SyncSender<(u64, String, Vec<u8>)>,
    lost: Arc<AtomicBool>,
    ports: std::collections::HashMap<String, Port>,
}
impl Remote {
    pub fn receive(&mut self, line: &str) {
        let Ok((id, played, data)) = serde_json::from_str::<(String, i64, String)>(line) else {
            return;
        };
        let Ok(data) = hex::decode(data) else {
            return;
        };
        let (clock, tx, lost) = (&self.clock, &self.tx, &self.lost);
        let port = self
            .ports
            .entry(id.clone())
            .or_insert_with(|| Port::new(id, clock.clone(), tx.clone(), lost.clone()));
        // The processes start their own clocks, but both can ask the one of the system.
        let ago = (bluetooth::now() - played).max(0);
        port.receive(self.clock.since() - ago, &data);
    }
}

/// One connected port, on the thread that delivers its messages.
pub struct Port {
    id: String,
    clock: Arc<Shared>,
    tx: mpsc::SyncSender<(u64, String, Vec<u8>)>,
    lost: Arc<AtomicBool>,
    last: u64,
}

impl Port {
    pub fn new(
        id: String,
        clock: Arc<Shared>,
        tx: mpsc::SyncSender<(u64, String, Vec<u8>)>,
        lost: Arc<AtomicBool>,
    ) -> Self {
        Self {
            id,
            clock,
            tx,
            lost,
            last: 0,
        }
    }

    /// Takes a message delivered at `time`. A late delivery is a late message:
    /// nothing here knows when the key was pressed. Only Bluetooth tells the time.
    pub fn receive(&mut self, time: i64, data: &[u8]) {
        // The estimate of time may step back a little, a port may not.
        self.last = self.clock.playing_at(time).max(self.last);
        let message = (self.last, self.id.clone(), data.to_vec());
        if self.tx.try_send(message).is_err() {
            self.lost.store(true, Relaxed);
        }
    }
}

pub struct Inputs {
    rx: mpsc::Receiver<(u64, String, Vec<u8>)>,
    selection: mpsc::Sender<Vec<String>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    last: Instant,
    overflow: Arc<AtomicBool>,
    remote: Option<Remote>,
}

impl Inputs {
    pub fn start(ids: Vec<String>, clock: Arc<Shared>) -> Self {
        let (tx, rx) = mpsc::sync_channel(8192);
        let remote = Remote {
            clock: clock.clone(),
            tx: tx.clone(),
            lost: Arc::default(),
            ports: Default::default(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let overflow = remote.lost.clone();
        let lost = overflow.clone();
        let (selection, updates) = mpsc::channel::<Vec<String>>();
        let worker = thread::spawn(move || {
            let mut ids = ids;
            let mut active = std::collections::HashMap::new();
            while !done.load(Relaxed) {
                if let Some(next) = updates.try_iter().last() {
                    ids = next;
                    active.retain(|id, _| ids.contains(id));
                }
                if ids.is_empty() {
                    thread::park();
                    continue;
                }
                let mut failed = std::collections::BTreeMap::new();
                for id in &ids {
                    // The daemon connects these and sends their messages here.
                    if id.starts_with(bluetooth::PREFIX) {
                        continue;
                    }
                    let input = match MidiInput::new("LiveRex") {
                        Ok(input) => input,
                        Err(e) => {
                            failed.insert(id, e.to_string());
                            continue;
                        }
                    };
                    if let Some(port) = input.find_port_by_id(id) {
                        if active.contains_key(id) {
                            continue;
                        }
                        let mut port_in =
                            Port::new(id.clone(), clock.clone(), tx.clone(), lost.clone());
                        match input.connect(
                            &port,
                            "LiveRex",
                            move |_, data, _| {
                                let time = port_in.clock.since();
                                port_in.receive(time, data);
                            },
                            (),
                        ) {
                            Ok(conn) => {
                                active.insert(id.clone(), conn);
                            }
                            Err(e) => {
                                failed.insert(id, e.to_string());
                            }
                        }
                    } else {
                        failed.insert(id, format!("The system has no MIDI port {id} now"));
                        active.remove(id);
                    }
                }
                output::state(
                    "PORTS",
                    serde_json::json!({
                        "active": active.keys().collect::<Vec<_>>(), "failed": failed
                    })
                    .to_string(),
                );
                thread::park_timeout(Duration::from_secs(1));
            }
        });
        Self {
            rx,
            stop,
            selection,
            worker: Some(worker),
            last: Instant::now(),
            overflow,
            remote: Some(remote),
        }
    }

    #[cfg(test)]
    pub fn manual() -> (Self, mpsc::SyncSender<(u64, String, Vec<u8>)>) {
        let (tx, rx) = mpsc::sync_channel(8192);
        let inputs = Self {
            rx,
            selection: mpsc::channel().0,
            stop: Arc::default(),
            worker: None,
            last: Instant::now(),
            overflow: Arc::default(),
            remote: None,
        };
        (inputs, tx)
    }

    /// The way in for the messages from the daemon.
    pub fn remote(&mut self) -> Option<Remote> {
        self.remote.take()
    }

    #[cfg(test)]
    pub fn next(&self, wait: Duration) -> anyhow::Result<(u64, String, Vec<u8>)> {
        Ok(self.rx.recv_timeout(wait)?)
    }

    pub fn select(&self, ids: Vec<String>) {
        if let Some(worker) = &self.worker
            && self.selection.send(ids).is_ok()
        {
            worker.thread().unpark();
        }
    }

    pub fn flush(&mut self, project: &mut Project, finish: bool) -> anyhow::Result<()> {
        if finish {
            self.close();
        }
        if !finish && self.last.elapsed() < Duration::from_millis(40) {
            return Ok(());
        }
        self.last = Instant::now();
        if self.overflow.swap(false, Relaxed) {
            output::event("MIDI_LOSS");
        }
        // Audio still in the driver when the stream closed is not in the project.
        let end = if finish { project.elapsed() } else { u64::MAX };
        let mut events = self
            .rx
            .try_iter()
            .take(8192)
            .map(|(offset, port, data)| (offset.min(end), port, data))
            .peekable();
        if events.peek().is_some() {
            let mut activity = std::collections::BTreeMap::<String, u16>::new();
            project.midi(events.inspect(|(_, id, data)| {
                if let Some(status @ 0x80..=0xef) = data.first() {
                    *activity.entry(id.clone()).or_default() |= 1 << (status & 15);
                }
            }))?;
            output::state("MIDI", serde_json::json!(activity).to_string());
        }
        Ok(())
    }

    fn close(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}
impl Drop for Inputs {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_has_no_number_and_is_unique() {
        let ports = [
            ("24:0", "Keys:Keys MIDI 1 24:0"),
            ("128:0", "LiveRex:LiveRex 128:0"),
            ("28:0", "Keys:Keys MIDI 1 28:0"),
            ("32:0", "UM-ONE:Port 32:0"),
        ];
        let list = found(
            ports
                .iter()
                .map(|(id, name)| (id.to_string(), name.to_string())),
        );
        let keys: Vec<_> = list.iter().map(|p| (p.key.as_str(), p.label())).collect();
        assert_eq!(
            keys,
            [
                ("Keys:Keys MIDI 1", "Keys MIDI 1"),
                ("Keys:Keys MIDI 1 2", "Keys MIDI 1 2"),
                ("UM-ONE:Port", "UM-ONE:Port"),
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn messages_from_the_daemon_keep_their_time() -> anyhow::Result<()> {
        let clock = Shared::new(Instant::now(), 48000);
        clock.rounds.store(1, Relaxed);
        thread::sleep(Duration::from_millis(300));
        let mut inputs = Inputs::start(vec![], clock.clone());
        let mut remote = inputs.remote().unwrap();
        for bad in ["", "[]", "[\"a\",1,\"9\"]", "[\"a\",1,\"zz\"]"] {
            remote.receive(bad);
        }
        let expected = clock.playing_at(clock.since()) as i64 - 4800;
        let played = bluetooth::now() - 100_000_000;
        remote.receive(&pack("bluetooth:A", played, &[0x90, 60, 100]));
        // An earlier message that comes later does not step back.
        remote.receive(&pack("bluetooth:A", played - 50_000_000, &[0x80, 60, 0]));
        let (on, id, data) = inputs.next(Duration::from_secs(1))?;
        assert_eq!(
            (id.as_str(), &data[..]),
            ("bluetooth:A", &[0x90, 60, 100][..])
        );
        assert!((on as i64 - expected).abs() < 480, "{on} {expected}");
        assert_eq!(inputs.next(Duration::from_secs(1))?.0, on);
        assert!(inputs.next(Duration::from_millis(1)).is_err());
        Ok(())
    }
}
