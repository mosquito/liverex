//! The audio routes on the page. The work is done in the patchbay.
use super::*;

const PREFIX: &str = "pipewire:";

#[cfg(target_os = "linux")]
pub(super) type Patchbay = crate::patchbay::Patchbay;
#[cfg(not(target_os = "linux"))]
pub(super) type Patchbay = ();

/// Only PipeWire can share the devices with the recording.
pub(super) fn start() -> Option<Patchbay> {
    #[cfg(target_os = "linux")]
    return crate::backend::shared().then(crate::patchbay::Patchbay::start);
    #[cfg(not(target_os = "linux"))]
    None
}

fn devices(list: &[V]) -> V {
    let ours = |d: &&V| d["id"].as_str().is_some_and(|id| id.starts_with(PREFIX));
    let list = list.iter().filter(ours);
    list.map(|d| json!({"key": d["id"], "label": d["name"], "count": d["count"]}))
        .collect()
}

/// The source of a phone in PipeWire, without the number that changes.
pub(super) fn phone_key(id: &str) -> String {
    let address = id.trim_start_matches(crate::bluetooth::PREFIX);
    format!("{PREFIX}bluez_input.{}", address.replace(':', "_"))
}

/// PipeWire has the source of a phone only while the phone plays. The page shows
/// every known phone all the time, so it can be chosen before.
pub(super) fn with_phones(inputs: &mut Vec<V>, phones: &V) {
    // Only an input that is really there has a rate. The others may be forgotten by now.
    inputs.retain(|d| d["phone"] != true || d["rate"].is_u64());
    for phone in array(phones) {
        let key = phone_key(phone["id"].as_str().unwrap_or_default());
        let same = |d: &V| d["id"].as_str().and_then(cards::phone) == Some(&key);
        let rate = inputs.iter().find(|d| same(d)).map(|d| d["rate"].clone());
        inputs.retain(|d| !same(d));
        inputs.push(
            json!({"id": key, "name": phone["name"], "count": 2, "rate": rate, "phone": true}),
        );
    }
}

fn valid(r: &V) -> bool {
    let channel = |key: &str| r[key].as_u64().is_some_and(|n| (1..=1024).contains(&n));
    let level = r["level"].as_f64();
    r["id"].is_u64()
        && r["from"].is_string()
        && r["to"].is_string()
        && channel("fromChannel")
        && channel("toChannel")
        && r["pair"].is_boolean()
        && level.is_some_and(|x| (-60. ..=20.).contains(&x))
}

#[cfg(target_os = "linux")]
fn route(r: &V) -> Option<crate::patchbay::Route> {
    let node = |key: &str| Some(r[key].as_str()?.strip_prefix(PREFIX)?.to_owned());
    Some(crate::patchbay::Route {
        id: r["id"].as_u64()?,
        from: node("from")?,
        to: node("to")?,
        from_channel: r["fromChannel"].as_u64()? as usize - 1,
        to_channel: r["toChannel"].as_u64()? as usize - 1,
        pair: r["pair"].as_bool()?,
        gain: 10f64.powf(r["level"].as_f64()? / 20.) as f32,
    })
}

/// Puts the changes into the list. Without an ID it is a new route.
fn change(list: &mut Vec<V>, p: &V, inputs: &V, outputs: &V) -> Result<()> {
    let place = match p.get("id") {
        Some(id) => Some(
            list.iter()
                .position(|r| r["id"] == *id)
                .context("Unknown route")?,
        ),
        None => None,
    };
    ensure!(place.is_some() || list.len() < 32, "Too many routes");
    let id = 1 + list.iter().map(|r| num(&r["id"])).max().unwrap_or(0);
    let mut r = place.map_or_else(
        || json!({"id": id, "fromChannel": 1, "toChannel": 1, "level": 0, "state": "Offline"}),
        |i| list[i].clone(),
    );
    for key in ["from", "to", "fromChannel", "toChannel", "pair", "level"] {
        if let Some(v) = p.get(key).filter(|v| !v.is_null()) {
            r[key] = v.clone();
        }
    }
    let known = |key: &str, ports: &V| array(ports).iter().find(|d| d["key"] == r[key]).cloned();
    let (from, to) = (known("from", inputs), known("to", outputs));
    let ends = [
        ("from", "fromName", "fromChannel", from),
        ("to", "toName", "toChannel", to),
    ];
    if r["pair"].is_null() {
        let wide = |(_, _, channel, d): &(_, _, &str, Option<V>)| {
            d.as_ref()
                .is_some_and(|d| num(&r[*channel]) < num(&d["count"]))
        };
        r["pair"] = ends.iter().all(wide).into();
    }
    for (key, name, channel, device) in ends {
        match device {
            Some(d) => {
                let last = num(&r[channel]) + u64::from(r["pair"] == true);
                ensure!(last <= num(&d["count"]), "The device has fewer channels");
                r[name] = d["label"].clone();
            }
            // The volume can change while a device is away.
            None => ensure!(
                place.is_some_and(|i| list[i][key] == r[key]),
                "Unknown device"
            ),
        }
    }
    ensure!(valid(&r), "Invalid route");
    let same = |other: &V| {
        ["from", "to", "fromChannel", "toChannel", "pair"]
            .iter()
            .all(|key| other[*key] == r[*key])
    };
    ensure!(
        !list.iter().any(|o| o["id"] != r["id"] && same(o)),
        "The route is already there"
    );
    match place {
        Some(i) => list[i] = r,
        None => list.push(r),
    }
    Ok(())
}

impl Recorder {
    /// The running project may know a device by an older name, so this has a list of
    /// its own.
    pub(super) fn list_audio_inputs(&mut self) {
        self.s["audioInputs"] = devices(&self.inputs);
    }
    pub(super) fn list_audio_outputs(&mut self) {
        self.s["audioOutputs"] = devices(&self.outputs);
    }
    pub(super) fn set_audio_route(&mut self, method: &str, p: &V) -> Result<()> {
        ensure!(self.patchbay.is_some(), "Audio routes need PipeWire");
        let mut list = array(&self.s["audioRoutes"]).to_vec();
        if method == "audio.route.delete" {
            let place = list.iter().position(|r| r["id"] == p["id"]);
            list.remove(place.context("Unknown route")?);
        } else {
            let (inputs, outputs) = (&self.s["audioInputs"], &self.s["audioOutputs"]);
            change(&mut list, p, inputs, outputs)?;
        }
        self.save_setting("audioRoutes", &json!(list))?;
        self.s["audioRoutes"] = json!(list);
        self.update_patchbay();
        Ok(())
    }
    /// A forgotten phone will not come back. PipeWire names it after its address.
    pub(super) fn drop_phone_routes(&mut self, id: &str) -> Result<()> {
        let node = phone_key(id);
        let mut list = array(&self.s["audioRoutes"]).to_vec();
        let count = list.len();
        list.retain(|r| !r["from"].as_str().is_some_and(|key| key.starts_with(&node)));
        if list.len() < count {
            self.save_setting("audioRoutes", &json!(list))?;
            self.s["audioRoutes"] = json!(list);
            self.update_patchbay();
        }
        Ok(())
    }
    pub(super) fn restore_audio_routes(&mut self, saved: &V) {
        let mut list = array(saved).to_vec();
        list.retain(valid);
        for r in &mut list {
            r["state"] = "Offline".into();
        }
        self.s["audioRoutes"] = json!(list);
        self.update_patchbay();
    }
    fn update_patchbay(&self) {
        #[cfg(target_os = "linux")]
        if let Some(patchbay) = &self.patchbay {
            let list = array(&self.s["audioRoutes"]);
            patchbay.set(list.iter().filter_map(route).collect());
        }
    }
    /// Returns whether a route started or stopped.
    pub(super) fn poll_patchbay(&mut self) -> bool {
        let mut changed = false;
        #[cfg(target_os = "linux")]
        if let Some(patchbay) = &self.patchbay {
            let active = patchbay.active();
            for r in self.s["audioRoutes"].as_array_mut().into_iter().flatten() {
                let works = r["id"].as_u64().is_some_and(|id| active.contains(&id));
                let state = if works { "Active" } else { "Offline" };
                if r["state"] != state {
                    r["state"] = state.into();
                    changed = true;
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_phone_is_always_an_input() {
        let key = "pipewire:bluez_input.AA_11_22_33_44_55";
        let playing = json!({"id": format!("{key}.2"), "name": "iPhone", "count": 2});
        let mixer = json!({"id": "pipewire:mixer", "name": "Mixer", "count": 18});
        let phone = |connected| json!([{"id": "bluetooth:AA:11:22:33:44:55", "name": "Phone", "connected": connected}]);
        // The same entry in silence and with music.
        for inputs in [vec![mixer.clone()], vec![playing, mixer.clone()]] {
            let mut list = inputs;
            with_phones(&mut list, &phone(true));
            assert_eq!(list.len(), 2);
            assert_eq!(list[1]["id"], key);
            assert_eq!(list[1]["name"], "Phone");
            assert_eq!(list[1]["count"], 2);
        }
        let mut list = vec![mixer];
        with_phones(&mut list, &phone(false));
        assert_eq!(list.len(), 2);
        with_phones(&mut list, &json!([]));
        assert_eq!(list.len(), 1, "a forgotten phone");
    }

    #[test]
    fn change_routes() -> Result<()> {
        let inputs = devices(&[
            json!({"id": "pipewire:mixer", "name": "Mixer", "count": 18}),
            json!({"id": "alsa:front:CARD=Old,DEV=0", "name": "Old", "count": 2}),
            json!({"id": "pipewire:voice", "name": "Voice", "count": 1}),
        ]);
        assert_eq!(array(&inputs).len(), 2);
        let outputs =
            devices(&[json!({"id": "pipewire:speakers", "name": "Speakers", "count": 2})]);
        let mut list = vec![];
        let ends = json!({"from": "pipewire:mixer", "to": "pipewire:speakers"});
        change(&mut list, &ends, &inputs, &outputs)?;
        assert_eq!(list[0]["pair"], true);
        assert_eq!(list[0]["level"], 0);
        assert_eq!(list[0]["fromName"], "Mixer");
        let mut set = |p: V| change(&mut list, &p, &inputs, &outputs).map(|_| list.clone());
        assert!(set(ends.clone()).is_err());
        let voice = json!({"from": "pipewire:voice", "to": "pipewire:speakers"});
        assert_eq!(set(voice)?[1]["pair"], false);
        assert_eq!(set(json!({"id": 1, "level": 20}))?[0]["level"], 20);
        // What is not in the request stays.
        set(json!({"id": 1, "level": -12.5}))?;
        let moved = set(json!({"id": 1, "fromChannel": 17}))?;
        assert_eq!(moved[0]["level"], -12.5);
        assert_eq!(moved[0]["pair"], true);
        for bad in [
            json!({"id": 1, "fromChannel": 18}),
            json!({"id": 1, "toChannel": 0}),
            json!({"id": 1, "level": 21}),
            json!({"id": 1, "from": "pipewire:other"}),
            json!({"id": 9, "level": 0}),
            json!({"from": "pipewire:mixer"}),
        ] {
            assert!(set(bad.clone()).is_err(), "{bad}");
        }
        // The volume can change while the devices are away.
        change(
            &mut list,
            &json!({"id": 1, "level": -6}),
            &json!([]),
            &json!([]),
        )?;
        assert_eq!(list[0]["level"], -6);
        assert_eq!(list[0]["fromName"], "Mixer");
        assert!(list.iter().all(valid));
        Ok(())
    }
}
