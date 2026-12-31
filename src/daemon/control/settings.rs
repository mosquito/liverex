use super::*;

const DYNAMICS: [(&str, u64); 5] = [
    ("attack", 50),
    ("hold", 1000),
    ("release", 2000),
    ("hysteresis", 24),
    ("preRoll", 500),
];

pub fn all_gates(s: &V, p: &V) -> Result<V> {
    let mut channels = s["channels"].clone();
    let mut changed = false;
    if let Some(gate) = p.get("gate") {
        ensure!(matches!(gate.as_i64(), Some(-100..=0)), "Invalid gate");
        for ch in channels.as_array_mut().context("No channels")? {
            ch["gate"] = gate.clone();
        }
        changed = true;
    }
    for (key, max) in DYNAMICS {
        if let Some(value) = p.get(key) {
            ensure!(
                value.as_u64().is_some_and(|x| x <= max),
                "Invalid gate setting"
            );
            for ch in channels.as_array_mut().context("No channels")? {
                ch["dynamics"][key] = value.clone();
            }
            changed = true;
        }
    }
    ensure!(changed, "Select a gate setting");
    Ok(channels)
}

pub fn channels(s: &V, method: &str, p: &V) -> Result<V> {
    let mut c = s["channels"].clone();
    let n = array(&c).len();
    let index = |v: &V| {
        v.as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| *i < n)
            .context("Invalid channel")
    };
    if method == "gates.set" {
        let g = array(&p["gates"]);
        ensure!(g.len() == n, "Invalid gate count");
        for i in 0..n {
            ensure!(
                matches!(g[i].as_i64(), Some(-100..=0))
                    && g[i] == g[index(&c[i]["partner"]).unwrap_or(i)],
                "Invalid gate"
            );
            c[i]["gate"] = g[i].clone()
        }
        return Ok(c);
    }
    let i = index(&p["index"])?;
    let j = index(&c[i]["partner"]).unwrap_or(i);
    if method == "channel.label" {
        let name = string(&p["custom"])?;
        ensure!(
            p.get("partner").is_some()
                && p["partner"] == c[i]["partner"]
                && j >= i
                && name.chars().count() <= 40
                && !name.chars().any(char::is_control)
                && matches!(string(&p["suffix"])?, "$NUM" | "L" | "R" | "M" | "S"),
            "Invalid label"
        );
        let preset = string(&p["preset"])?;
        let color = icons()[preset][1].as_str().context("Invalid icon")?;
        c[i][if j == i { "label" } else { "pairLabel" }] =
            json!({"preset":preset,"color":color,"suffix":p["suffix"],"custom":name.trim()});
    } else if method == "channel.set" && p["arm"].is_boolean() {
        for k in [i, j] {
            c[k]["arm"] = p["arm"].clone()
        }
    } else if method == "channel.set" && matches!(p["gate"].as_i64(), Some(-100..=0)) {
        for k in [i, j] {
            c[k]["gate"] = p["gate"].clone()
        }
    } else if method == "channel.set" && p["dynamics"].is_object() {
        let d = &p["dynamics"];
        ensure!(d["enabled"] == true, "Keep the gate on");
        let mut settings = json!({"enabled":true});
        for (key, max) in DYNAMICS {
            ensure!(
                d[key].as_u64().is_some_and(|v| v <= max),
                "Invalid gate setting"
            );
            settings[key] = d[key].clone()
        }
        for k in [i, j] {
            c[k]["dynamics"] = settings.clone()
        }
    } else if p.get("partner") == Some(&V::Null) {
        for k in [i, j] {
            c[k]["partner"] = V::Null;
            c[k].as_object_mut().unwrap().remove("pairLabel");
        }
    } else {
        let k = index(&p["partner"])?;
        let left = i.min(k);
        ensure!(
            i.abs_diff(k) == 1
                && j == i
                && c[k]["partner"].is_null()
                && array(&s["banks"]).iter().any(|b| {
                    let a = num(&b["offset"]);
                    a <= left as u64 && left as u64 + 1 < a + num(&b["count"])
                }),
            "Invalid pair"
        );
        c[i]["partner"] = k.into();
        c[k]["partner"] = i.into();
        let preset = string(&c[left]["label"]["preset"])?;
        c[left]["pairLabel"] =
            json!({"preset":preset,"suffix":"$NUM","custom":"","color":icons()[preset][1]});
        if method != "layout.set" {
            for key in ["arm", "gate", "dynamics"] {
                c[k][key] = c[i][key].clone()
            }
        }
    }
    Ok(c)
}
pub fn tempo(s: &V, outputs: &[V], method: &str, p: &V) -> Result<V> {
    let bpm = p.get("bpm").unwrap_or(&s["bpm"]);
    let click = if method == "tempo.set" {
        p.get("click").unwrap_or(&s["click"])
    } else {
        &s["click"]
    };
    ensure!(
        (40..=240).contains(&num(bpm)) && click.is_boolean(),
        "Invalid tempo"
    );
    let mut m = s["metro"].clone();
    if method == "metro.set" {
        let (n, d) = signature(string(&p["signature"])?)?;
        let first = num(&p["first"]);
        let count = num(&s["outputs"][string(&p["output"])?]);
        ensure!(
            (1..=32).contains(&n)
                && matches!(d, 1 | 2 | 4 | 8 | 16 | 32)
                && p["accents"].is_array()
                && array(&p["accents"])
                    .iter()
                    .all(|v| v.as_u64().is_some_and(|i| i < n))
                && (1..=4).contains(&num(&p["division"]))
                && (1..=count).contains(&first)
                && p["pair"].is_boolean()
                && (p["pair"] == false || first < count && first % 2 == 1),
            "Invalid rhythm or output"
        );
        for k in ["level", "accentLevel", "beatLevel", "subLevel"] {
            ensure!(
                p[k].as_i64()
                    .is_some_and(|x| ((if k == "level" { -60 } else { -40 })..=0).contains(&x)),
                "Invalid click level"
            )
        }
        for (k, v) in m.as_object_mut().unwrap() {
            *v = p[k].clone()
        }
    }
    let device = outputs
        .iter()
        .find(|d| s["canPlay"] == true && d["name"] == m["output"])
        .map(|d| &d["id"]);
    // The name changes with the sound system. The ID leads to the card.
    m["outputId"] = json!(device);
    ensure!(
        click != true || s["canPlay"] != true || device.is_some(),
        "Select a click output"
    );
    Ok(json!({"bpm":bpm,"click":click,"metro":m,"device":device}))
}

impl Recorder {
    /// Finds the output again that the metronome had with the other sound system.
    pub(super) fn fit_output(&self, metro: &mut V) {
        if !metro.is_object() || self.outputs.iter().any(|d| d["name"] == metro["output"]) {
            return;
        }
        let ids: Vec<_> = self
            .outputs
            .iter()
            .map(|d| d["id"].as_str().unwrap_or_default())
            .collect();
        let output = found(&metro["outputId"], &self.outputs).or_else(|| {
            let name = metro["output"].as_str().unwrap_or_default();
            crate::cards::find_named(name, &ids, &crate::cards::cards()).map(|i| &self.outputs[i])
        });
        let last = num(&metro["first"]) + u64::from(metro["pair"] == true);
        if let Some(d) = output.filter(|d| last <= num(&d["count"])) {
            metro["output"] = d["name"].clone();
            metro["outputId"] = d["id"].clone();
        }
    }

    pub(super) fn save_setting(&self, key: &str, data: &V) -> Result<()> {
        self.templates.execute(
            "INSERT OR REPLACE INTO settings(name,data) VALUES (?1,?2)",
            [key, &data.to_string()],
        )?;
        Ok(())
    }

    pub(super) fn remember(&self, method: &str, p: &V) -> Result<()> {
        match method {
            "recording.set" => {
                let inputs: Vec<_> = array(&self.s["banks"])
                    .iter()
                    .filter(|b| array(&self.s["recording"]["inputs"]).contains(&b["name"]))
                    .map(|b| &b["id"])
                    .collect();
                return self.save_setting(
                    "recording",
                    &json!({"inputs": inputs,
                    "bits":self.s["recording"]["bits"],"midi":self.s["recording"]["midi"]}),
                );
            }
            "template.label" | "template.gates" | "template.gate" | "template.link" => {
                return self.save_setting("draft", &self.parts);
            }
            "template.default" | "template.apply" if p["id"] == self.s["projectId"] => {
                if self.cap.is_none() {
                    self.save_setting("draft", &self.parts)?;
                }
            }
            "metro.set" | "tempo.set" => (),
            _ => return Ok(()),
        }
        self.save_setting(
            "metronome",
            &json!({"bpm":self.s["bpm"],"metro":self.s["metro"]}),
        )
    }

    pub(super) fn restore_settings(&mut self) -> Result<()> {
        self.templates.execute_batch(
            "CREATE TABLE IF NOT EXISTS settings (
            name TEXT PRIMARY KEY, data TEXT NOT NULL)",
        )?;
        let mut saved = json!({});
        {
            let mut stmt = self.templates.prepare("SELECT name,data FROM settings")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                saved[row.get::<_, String>(0)?] = serde_json::from_str(&row.get::<_, String>(1)?)?;
            }
        }
        self.restore_routes(&saved["routes"]);
        let rec = &saved["recording"];
        if let Some(bits @ (16..=24 | 32)) = rec["bits"].as_u64() {
            self.s["recording"]["bits"] = bits.into();
            // The Bluetooth service may start later than LiveRex.
            for id in array(&rec["midi"]) {
                let ports = self.s["midiPorts"].as_array_mut().unwrap();
                if let Some(address) = id
                    .as_str()
                    .and_then(|id| id.strip_prefix(crate::bluetooth::PREFIX))
                    && !ports.iter().any(|d| d["id"] == *id)
                {
                    ports.push(json!({
                        "id": id, "name": address, "type": "Bluetooth", "key": id, "label": address
                    }));
                }
            }
            self.s["recording"]["midi"] = json!(
                array(&rec["midi"])
                    .iter()
                    .filter(|id| array(&self.s["midiPorts"]).iter().any(|d| d["id"] == **id))
                    .collect::<Vec<_>>()
            );
            let banks: Vec<_> = array(&rec["inputs"])
                .iter()
                .filter_map(|id| {
                    let devices = array(&self.s["devices"]);
                    match find(id, devices) {
                        Match::Found(i) => Some(devices[i].clone()),
                        Match::Ambiguous => Some(unclear(id, &saved["draft"])),
                        Match::Missing => None,
                    }
                })
                .collect();
            if !banks.is_empty() {
                self.banks(banks, &[]);
            }
        }
        if saved["draft"].is_object() {
            self.parts = saved["draft"].take();
        }
        self.draft()?;
        let tempo = &saved["metronome"];
        if tempo["metro"].is_object() {
            let mut metro = tempo["metro"].clone();
            self.fit_output(&mut metro);
            self.s["metro"] = metro;
            self.s["bpm"] = tempo["bpm"].clone();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_pairs_inside_one_device() -> Result<()> {
        let template: V = serde_json::from_str(include_str!("../../channel.json"))?;
        assert!(icons()[string(&template["label"]["preset"])?][0].is_string());
        let mut s = json!({"channels":[template,template,template],"banks":[{"offset":0,"count":2},{"offset":2,"count":1}]});
        assert!(channels(&s, "channel.set", &json!({"index":1,"partner":2})).is_err());
        s["channels"] = channels(&s, "channel.set", &json!({"index":0,"partner":1}))?;
        assert!(channels(&s, "gates.set", &json!({"gates":[-70,-50,-100]})).is_err());
        let next = channels(&s, "channel.set", &json!({"index":1,"gate":-67}))?;
        assert_eq!(next[0]["gate"], -67);
        assert_eq!(next[2]["gate"], -100);
        Ok(())
    }
}
