use crate::{bluetooth, capture::Shared, output};
use liverex::project::Project;
use midir::MidiInput;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

pub fn list() {
    let mut wireless = bluetooth::devices().unwrap_or_default();
    wireless.retain(|d| d.known);
    if let Ok(input) = MidiInput::new("LiveRex") {
        for p in input.ports() {
            if let Ok(name) = input.port_name(&p)
                // Some systems make a port of their own for the same device.
                && !wireless
                    .iter()
                    .any(|d| name.starts_with(&format!("{0}:{0} Bluetooth", d.name)))
            {
                report!(
                    "{}",
                    serde_json::json!({"id":p.id(),"name":name,"type":"MIDI"})
                );
            }
        }
    }
    for d in wireless {
        report!(
            "{}",
            serde_json::json!({"id":d.id(),"name":d.name,"type":"Bluetooth"})
        );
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

    pub fn now(&self) -> i64 {
        self.clock.since()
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

enum Connection {
    /// Receives as long as it exists.
    System(#[expect(dead_code)] midir::MidiInputConnection<()>),
    Bluetooth(bluetooth::Input),
}
impl Connection {
    fn ready(&self) -> bool {
        match self {
            Self::System(_) => true,
            Self::Bluetooth(input) => input.ready(),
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
}

impl Inputs {
    pub fn start(ids: Vec<String>, clock: Arc<Shared>) -> Self {
        let (tx, rx) = mpsc::sync_channel(8192);
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let overflow = Arc::new(AtomicBool::new(false));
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
                for id in &ids {
                    if let Some(address) = id.strip_prefix(bluetooth::PREFIX) {
                        active.entry(id.clone()).or_insert_with(|| {
                            let port =
                                Port::new(id.clone(), clock.clone(), tx.clone(), lost.clone());
                            Connection::Bluetooth(bluetooth::Input::start(address.into(), port))
                        });
                        continue;
                    }
                    let Ok(input) = MidiInput::new("LiveRex") else {
                        continue;
                    };
                    if let Some(port) = input.find_port_by_id(id) {
                        if active.contains_key(id) {
                            continue;
                        }
                        let mut port_in =
                            Port::new(id.clone(), clock.clone(), tx.clone(), lost.clone());
                        if let Ok(conn) = input.connect(
                            &port,
                            "LiveRex",
                            move |_, data, _| {
                                let time = port_in.now();
                                port_in.receive(time, data);
                            },
                            (),
                        ) {
                            active.insert(id.clone(), Connection::System(conn));
                        }
                    } else {
                        active.remove(id);
                    }
                }
                let ready: Vec<_> = active.iter().filter(|(_, c)| c.ready()).collect();
                let ready: Vec<_> = ready.into_iter().map(|(id, _)| id).collect();
                output::state("PORTS", serde_json::json!(ready).to_string());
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
        };
        (inputs, tx)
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
