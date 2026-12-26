use crate::{capture::Shared, output};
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
    if let Ok(input) = MidiInput::new("LiveRex") {
        for p in input.ports() {
            if let Ok(name) = input.port_name(&p) {
                report!(
                    "{}",
                    serde_json::json!({"id":p.id(),"name":name,"type":"MIDI"})
                );
            }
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
                    let Ok(input) = MidiInput::new("LiveRex") else {
                        continue;
                    };
                    if let Some(port) = input.find_port_by_id(id) {
                        if active.contains_key(id) {
                            continue;
                        }
                        let (clock, tx, key, lost) =
                            (clock.clone(), tx.clone(), id.clone(), lost.clone());
                        // The estimate of time may step back a little, a port may not.
                        let mut last = 0;
                        if let Ok(conn) = input.connect(
                            &port,
                            "LiveRex",
                            move |_, data, _| {
                                last = clock.now().max(last);
                                if tx.try_send((last, key.clone(), data.to_vec())).is_err() {
                                    lost.store(true, Relaxed);
                                }
                            },
                            (),
                        ) {
                            active.insert(id.clone(), conn);
                        }
                    } else {
                        active.remove(id);
                    }
                }
                output::state(
                    "PORTS",
                    serde_json::json!(active.keys().collect::<Vec<_>>()).to_string(),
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
