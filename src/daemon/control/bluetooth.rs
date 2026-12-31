//! Bluetooth MIDI devices and phones on the page. The radio takes seconds, so the work runs on a
//! thread of its own and `poll` takes the result.
use super::*;
use crate::bluetooth::{self, Devices};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub(super) struct Report {
    /// `None` without a Bluetooth adapter.
    devices: Option<Devices>,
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
        if method == "bluetooth.phone" {
            ensure!(state["phones"].is_array(), "Phones need PipeWire");
            if p["on"] == false {
                self.visible.store(true, Relaxed);
                return Ok(());
            }
        }
        ensure!(state["busy"].is_null(), "Bluetooth is busy");
        if method == "bluetooth.search" {
            self.s["bluetooth"]["busy"] = "search".into();
            self.s["bluetooth"]["error"] = "".into();
            self.run_bluetooth(|| report(bluetooth::search(), None));
            return Ok(());
        }
        if method == "bluetooth.phone" {
            self.s["bluetooth"]["busy"] = "phone".into();
            self.s["bluetooth"]["error"] = "".into();
            let stop = Arc::<AtomicBool>::default();
            self.visible = stop.clone();
            self.run_bluetooth(move || {
                report(
                    bluetooth::welcome(&stop).and_then(|()| bluetooth::devices()),
                    None,
                )
            });
            return Ok(());
        }
        let phones = array(&state["phones"])
            .iter()
            .filter(|_| method != "bluetooth.connect");
        let device = array(&state["devices"])
            .iter()
            .chain(phones)
            .find(|d| d["id"] == p["id"])
            .context("Unknown device")?;
        let id = string(&device["id"])?.to_owned();
        let address = id
            .strip_prefix(bluetooth::PREFIX)
            .context("Unknown device")?
            .to_owned();
        if method == "bluetooth.rename" {
            let name = string(&p["name"])?.trim().to_owned();
            ensure!(
                name.chars().count() <= 40 && !name.chars().any(char::is_control),
                "Invalid name"
            );
            self.s["bluetooth"]["busy"] = "rename".into();
            self.s["bluetooth"]["error"] = "".into();
            self.run_bluetooth(move || {
                let done = bluetooth::rename(&address, &name);
                report(done.and_then(|()| bluetooth::devices()), None)
            });
            return Ok(());
        }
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
    /// The phones from the last time, for the moments before the Bluetooth service answers.
    pub(super) fn load_phones(&mut self) -> Result<()> {
        use rusqlite::OptionalExtension;
        let saved: Option<String> = self
            .templates
            .query_row("SELECT data FROM settings WHERE name='phones'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if crate::backend::shared()
            && let Some(saved) = saved
        {
            self.known = serde_json::from_str(&saved)?;
        }
        Ok(())
    }
    /// They are inputs like all others, also while they are away.
    fn know_phones(&mut self, phones: &V) {
        let phones: V = array(phones)
            .iter()
            .map(|p| json!({"id": p["id"], "name": p["name"]}))
            .collect();
        if phones == self.known {
            return;
        }
        let saved = self.save_setting("phones", &phones);
        self.known = phones;
        if let Err(e) = saved.and_then(|()| self.offer_inputs()) {
            eprintln!("{e}");
        }
    }
    /// The routes keep the names of their devices for the time without them.
    fn name_routes(&mut self) {
        let bluetooth = self.s["bluetooth"].clone();
        for (kind, devices) in [("routes", "devices"), ("audioRoutes", "phones")] {
            let mut list = self.s[kind].clone();
            for device in array(&bluetooth[devices]) {
                let id = device["id"].as_str().unwrap_or_default();
                let key = match kind {
                    "routes" => id.to_owned(),
                    _ => audio::phone_key(id),
                };
                name_ends(&mut list, &key, &device["name"]);
            }
            if list == self.s[kind] {
                continue;
            }
            if let Err(e) = self.save_setting(kind, &list) {
                eprintln!("{e}");
            }
            self.s[kind] = list;
        }
    }
    /// A phone comes and goes while nobody touches the page.
    pub(super) fn poll_phones(&mut self) -> bool {
        let Some(look) = self.phones.as_ref().and_then(bluetooth::Phones::news) else {
            return false;
        };
        self.lost = look.lost;
        let Some(phones) = look.phones else {
            return false;
        };
        let phones = show(&phones);
        // The work that runs now brings its own list.
        if self.bluetooth.is_some()
            || !self.s["bluetooth"].is_object()
            || self.s["bluetooth"]["phones"] == phones
        {
            return false;
        }
        self.know_phones(&phones);
        self.s["bluetooth"]["phones"] = phones;
        self.name_routes();
        true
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
                .and_then(|()| self.drop_phone_routes(&id))
            {
                eprintln!("{e}");
            }
        }
        let next = result.devices.map(|devices| {
            let phones = devices.phones.as_deref().map(show);
            let devices: Vec<_> = devices
                .midi
                .iter()
                .map(|d| json!({"id":d.id(),"name":d.name,"known":d.known}))
                .collect();
            json!({"busy":null,"devices":devices,"phones":phones,"error":result.error})
        });
        let next = json!(next);
        if next["phones"].is_array() {
            self.know_phones(&next["phones"]);
        }
        if next == self.s["bluetooth"] {
            return false;
        }
        self.s["bluetooth"] = next;
        self.refresh_midi();
        self.name_routes();
        true
    }
}

fn name_ends(routes: &mut V, key: &str, name: &V) {
    for route in routes.as_array_mut().into_iter().flatten() {
        for (end, shown) in [("from", "fromName"), ("to", "toName")] {
            if route[end] == key {
                route[shown] = name.clone();
            }
        }
    }
}

fn show(phones: &[bluetooth::Phone]) -> V {
    let show = |p: &bluetooth::Phone| json!({"id":p.id(),"name":p.name,"connected":p.connected});
    phones.iter().map(show).collect()
}

/// An error leaves the list of the devices as it is now.
fn report(done: Result<Devices>, forgotten: Option<String>) -> Report {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_name_is_in_the_routes() {
        let mut routes = json!([
            {"from": "keys", "fromName": "iPhone", "to": "synth", "toName": "Synth"},
            {"from": "other", "fromName": "iPhone", "to": "keys", "toName": "iPhone"},
        ]);
        name_ends(&mut routes, "keys", &json!("Anna"));
        assert_eq!(routes[0]["fromName"], "Anna");
        assert_eq!(routes[0]["toName"], "Synth");
        assert_eq!(routes[1]["fromName"], "iPhone");
        assert_eq!(routes[1]["toName"], "Anna");
    }
}
