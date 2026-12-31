//! Bluetooth MIDI devices on the page. The radio takes seconds, so the work runs on a
//! thread of its own and `poll` takes the result.
use super::*;
use crate::bluetooth::{self, Device};

pub(super) struct Report {
    /// `None` without a Bluetooth adapter.
    devices: Option<Vec<Device>>,
    error: String,
    forgotten: Option<String>,
}

impl Recorder {
    /// Finds out what is there, without using the radio.
    pub(super) fn look_for_bluetooth(&mut self) {
        if self.bluetooth.is_none() {
            self.run_bluetooth(|| Report {
                devices: bluetooth::devices().ok(),
                error: String::new(),
                forgotten: None,
            });
        }
    }
    fn run_bluetooth(&mut self, work: impl FnOnce() -> Report + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.bluetooth = Some(rx);
        thread::spawn(move || {
            give_way();
            let _ = tx.send(work());
        });
    }
    pub(super) fn start_bluetooth(&mut self, method: &str, p: &V) -> Result<()> {
        let state = &self.s["bluetooth"];
        ensure!(state.is_object(), "Bluetooth is not available");
        ensure!(state["busy"].is_null(), "Bluetooth is busy");
        if method == "bluetooth.search" {
            self.s["bluetooth"]["busy"] = "search".into();
            self.s["bluetooth"]["error"] = "".into();
            self.run_bluetooth(|| report(bluetooth::search(), None));
            return Ok(());
        }
        let device = array(&state["devices"])
            .iter()
            .find(|d| d["id"] == p["id"])
            .context("Unknown device")?;
        let id = string(&device["id"])?.to_owned();
        let address = id
            .strip_prefix(bluetooth::PREFIX)
            .context("Unknown device")?
            .to_owned();
        let forget = method == "bluetooth.forget";
        if forget && self.cap.is_some() {
            ensure!(
                !array(&self.s["recording"]["midi"]).contains(&device["id"]),
                "Switch the MIDI port off first"
            );
        }
        self.s["bluetooth"]["busy"] = id.clone().into();
        self.s["bluetooth"]["error"] = "".into();
        self.run_bluetooth(move || {
            if forget {
                let done = bluetooth::forget(&address);
                let forgotten = done.is_ok().then_some(id);
                report(done.and_then(|()| bluetooth::devices()), forgotten)
            } else {
                let done = bluetooth::pair(&address);
                report(done.and_then(|()| bluetooth::devices()), None)
            }
        });
        Ok(())
    }
    /// Returns whether the page has something new to show.
    pub(super) fn poll_bluetooth(&mut self) -> bool {
        let result = match self.bluetooth.as_ref().map(|rx| rx.try_recv()) {
            None | Some(Err(mpsc::TryRecvError::Empty)) => return false,
            Some(Ok(result)) => result,
            Some(Err(mpsc::TryRecvError::Disconnected)) => Report {
                devices: None,
                error: String::new(),
                forgotten: None,
            },
        };
        self.bluetooth = None;
        if let Some(id) = result.forgotten {
            let kept = |v: &V| v.as_str() != Some(&id);
            if let Some(midi) = self.s["recording"]["midi"].as_array_mut() {
                midi.retain(kept);
            }
            if let Err(e) = self
                .remember("recording.set", &V::Null)
                .and_then(|()| self.drop_routes(&id))
            {
                eprintln!("{e}");
            }
        }
        let next = result.devices.map(|devices| {
            let devices: Vec<_> = devices
                .iter()
                .map(|d| json!({"id":d.id(),"name":d.name,"known":d.known}))
                .collect();
            json!({"busy":null,"devices":devices,"error":result.error})
        });
        let next = json!(next);
        if next == self.s["bluetooth"] {
            return false;
        }
        self.s["bluetooth"] = next;
        self.refresh_midi();
        true
    }
}

/// An error leaves the list of the devices as it is now.
fn report(done: Result<Vec<Device>>, forgotten: Option<String>) -> Report {
    match done {
        Ok(devices) => Report {
            devices: Some(devices),
            error: String::new(),
            forgotten,
        },
        Err(e) => {
            eprintln!("bluetooth {e:#}");
            Report {
                devices: bluetooth::devices().ok(),
                error: e.to_string(),
                forgotten,
            }
        }
    }
}
