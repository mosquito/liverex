//! The routes on the page, and what the router has to know about the recording.
use super::*;
use crate::bluetooth::PREFIX;
use crate::routes::{AS_PLAYED, Route, State, Wanted};

/// On the page the channels count from 1.
fn route(v: &V) -> Option<Route> {
    let channel = |v: &V| match v.as_u64() {
        Some(n @ 1..=16) => Some(Some(n as u8 - 1)),
        None if v.is_null() => Some(None),
        _ => None,
    };
    Some(Route {
        from: v["from"].as_str()?.into(),
        to: v["to"].as_str()?.into(),
        from_channel: channel(&v["fromChannel"])?,
        channel: channel(&v["channel"])?,
        velocity: match &v["velocity"] {
            V::Null => AS_PLAYED,
            v => v.as_u64().filter(|n| (1..=255).contains(n))? as u16,
        },
    })
}
pub(super) fn is_wireless(id: &&V) -> bool {
    id.as_str().is_some_and(|id| id.starts_with(PREFIX))
}

impl Recorder {
    /// After each change of the routes, the recording or its MIDI ports.
    pub(super) fn update_router(&self) {
        let recorder = self.cap.as_ref().and_then(|cap| cap.stdin.as_ref());
        let recorded = array(&self.s["recording"]["midi"])
            .iter()
            .filter(|id| recorder.is_some() && is_wireless(id))
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
        self.router.set(Wanted {
            routes: array(&self.s["routes"]).iter().filter_map(route).collect(),
            recorded,
            recorder: recorder.map(Arc::downgrade).unwrap_or_default(),
        });
    }
    pub(super) fn set_route(&mut self, method: &str, p: &V) -> Result<()> {
        let wanted = route(p).context("Invalid route")?;
        let mut list = array(&self.s["routes"]).to_vec();
        // One output channel for each input channel. No input channel means all of them.
        let place = list
            .iter()
            .position(|r| ["from", "to", "fromChannel"].iter().all(|k| r[k] == p[k]));
        if method == "route.delete" {
            list.remove(place.context("Unknown route")?);
        } else if let Some(i) = place {
            list[i]["channel"] = p["channel"].clone();
            if !p["velocity"].is_null() {
                list[i]["velocity"] = p["velocity"].clone();
            }
        } else {
            ensure!(list.len() < 64, "Too many routes");
            let name = |ports: &str, key: &str| {
                array(&self.s[ports])
                    .iter()
                    .find(|port| port["key"] == key)
                    .map(|port| port["label"].clone())
                    .context("Unknown MIDI port")
            };
            list.push(json!({
                "from": wanted.from, "to": wanted.to,
                "fromChannel": p["fromChannel"], "channel": p["channel"],
                "velocity": wanted.velocity,
                "fromName": name("midiPorts", &wanted.from)?,
                "toName": name("midiOutputs", &wanted.to)?,
                "state": "Offline",
            }));
        }
        self.save_setting("routes", &json!(list))?;
        self.s["routes"] = json!(list);
        self.update_router();
        Ok(())
    }
    pub(super) fn restore_routes(&mut self, saved: &V) {
        let mut list = array(saved).to_vec();
        list.retain(|r| route(r).is_some());
        for r in &mut list {
            r["state"] = "Offline".into();
            if r["velocity"].is_null() {
                r["velocity"] = AS_PLAYED.into();
            }
        }
        self.s["routes"] = json!(list);
        self.update_router();
    }
    /// A forgotten device will not come back.
    pub(super) fn drop_routes(&mut self, id: &str) -> Result<()> {
        let mut list = array(&self.s["routes"]).to_vec();
        list.retain(|r| r["from"] != id && r["to"] != id);
        self.save_setting("routes", &json!(list))?;
        self.s["routes"] = json!(list);
        self.update_router();
        Ok(())
    }
    /// Returns whether a port came or went.
    pub(super) fn poll_router(&mut self) -> bool {
        let status = self.router.status();
        let mut changed = false;
        for (r, state) in &status.routes {
            let name = match state {
                State::Active => "Active",
                State::Offline => "Offline",
                State::Loop => "Loop",
            };
            for shown in self.s["routes"].as_array_mut().into_iter().flatten() {
                if route(shown).as_ref() == Some(r) && shown["state"] != name {
                    shown["state"] = name.into();
                    changed = true;
                }
            }
        }
        if self.cap.is_some() {
            let midi = &self.s["recording"]["midi"];
            let mut offline = array(&self.s["offline"]).to_vec();
            offline.retain(|id| !is_wireless(&id));
            offline.extend(
                array(midi)
                    .iter()
                    .filter(is_wireless)
                    .filter(|id| !status.ready.iter().any(|r| **id == *r))
                    .cloned(),
            );
            let offline = json!(offline);
            if offline != self.s["offline"] {
                self.s["offline"] = offline;
                changed = true;
            }
        }
        changed
    }
}
