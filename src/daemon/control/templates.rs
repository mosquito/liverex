use super::*;
use rusqlite::params;

fn shape(project: &V) -> String {
    array(&project["banks"])
        .iter()
        .map(|b| num(&b["count"]).to_string())
        .collect::<Vec<_>>()
        .join("+")
}

fn parts(banks: &[V], channels: &[V], include_gate: bool) -> Result<V> {
    ensure!(!channels.is_empty(), "No channels");
    let mut result = json!({});
    for bank in banks {
        let start = num(&bank["offset"]) as usize;
        let count = num(&bank["count"]) as usize;
        let mut local = vec![];
        for ch in channels
            .get(start..start + count)
            .context("Invalid layout")?
        {
            let mut item = json!({"label":ch["label"], "partner":null});
            if let Some(i) = ch["partner"].as_u64() {
                ensure!(
                    (start..start + count).contains(&(i as usize)),
                    "Invalid link"
                );
                item["partner"] = (i as usize - start).into();
                if let Some(label) = ch.get("pairLabel") {
                    item["pairLabel"] = label.clone();
                }
            }
            if include_gate {
                // A pair formed after capture can have two different gate settings.
                let left = item["partner"]
                    .as_u64()
                    .map_or(local.len(), |i| local.len().min(i as usize));
                let source = &channels[start + left];
                item["gate"] = source["gate"].clone();
                item["dynamics"] = source["dynamics"].clone();
            }
            local.push(item);
        }
        result[endpoint(string(&bank["id"])?)] = V::Array(local);
    }
    Ok(result)
}

// Existing inputs keep their live settings when a device is added.
pub(super) fn assemble(banks: &[V], layout: &V, existing: &[V]) -> Result<V> {
    let blank: V = serde_json::from_str(include_str!("../../channel.json"))?;
    let mut channels = existing.to_vec();
    let mut offset = 0;
    for bank in banks {
        let count = num(&bank["count"]) as usize;
        if offset >= existing.len() {
            let local = array(&layout[endpoint(string(&bank["id"])?)]);
            for i in 0..count {
                let mut ch = blank.clone();
                if local.len() == count {
                    let item = &local[i];
                    ch["label"] = item["label"].clone();
                    if let Some(gate) = item.get("gate") {
                        ch["gate"] = gate.clone();
                        ch["dynamics"] = item["dynamics"].clone();
                    }
                    if let Some(j) = item["partner"].as_u64() {
                        ensure!(
                            i.abs_diff(j as usize) == 1
                                && local
                                    .get(j as usize)
                                    .is_some_and(|other| other["partner"] == i),
                            "Invalid link"
                        );
                        ch["partner"] = (offset + j as usize).into();
                        if let Some(label) = item.get("pairLabel") {
                            ch["pairLabel"] = label.clone();
                        }
                    }
                }
                channels.push(ch);
            }
            // Without a saved layout. Somebody can have split the pair on purpose.
            if local.len() != count && count == 2 && cards::stereo(string(&bank["id"])?) {
                channels[offset]["partner"] = (offset + 1).into();
                channels[offset + 1]["partner"] = offset.into();
                channels[offset]["pairLabel"] = blank["label"].clone();
            }
        }
        offset += count;
    }
    ensure!(channels.len() == offset, "Invalid layout size");
    Ok(V::Array(channels))
}

impl Recorder {
    pub(super) fn restore_tempo(&mut self) {
        if self.parts["$tempo"].is_object() {
            self.clear_preview();
            let saved = &self.parts["$tempo"];
            self.idle_output.take();
            self.s["click"] = false.into();
            let (bpm, mut metro) = (saved["bpm"].clone(), saved["metro"].clone());
            self.fit_output(&mut metro);
            self.s["bpm"] = bpm;
            self.s["metro"] = metro;
        }
    }

    pub(super) fn load_templates(&mut self) -> Result<()> {
        self.templates.execute_batch(
            "CREATE TABLE IF NOT EXISTS layouts (
            shape TEXT, name TEXT, channels TEXT NOT NULL, selected INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(shape, name))",
        )?;
        let mut stmt = self
            .templates
            .prepare("SELECT shape,name,selected FROM layouts ORDER BY name COLLATE NOCASE")?;
        let rows = stmt.query_map([], |row| Ok(json!({
            "shape":row.get::<_,String>(0)?, "name":row.get::<_,String>(1)?, "selected":row.get::<_,bool>(2)?
        })))?;
        self.s["templates"] = V::Array(rows.collect::<rusqlite::Result<_>>()?);
        Ok(())
    }

    pub(super) fn default_layout(&self) -> Result<V> {
        use rusqlite::OptionalExtension;
        let data: Option<String> = self
            .templates
            .query_row(
                "SELECT channels FROM layouts WHERE shape=? AND selected=1",
                ["devices"],
                |r| r.get(0),
            )
            .optional()?;
        Ok(serde_json::from_str(data.as_deref().unwrap_or("{}"))?)
    }

    pub(super) fn draft(&mut self) -> Result<()> {
        self.s["channels"] = assemble(array(&self.s["banks"]), &self.parts, &[])?;
        Ok(())
    }

    pub(super) fn edit_draft(&mut self, method: &str, p: &V) -> Result<()> {
        ensure!(self.cap.is_none(), "Capture started");
        let banks = array(&self.s["banks"]);
        let channels = if method == "template.gates" {
            ensure!(
                p["devices"] == json!(banks.iter().map(|b| &b["id"]).collect::<Vec<_>>()),
                "Check the audio inputs"
            );
            settings::all_gates(&self.s, p)?
        } else {
            let i = num(&p["index"]);
            ensure!(
                banks.iter().any(|b| p["device"] == b["id"]
                    && i >= num(&b["offset"])
                    && i < num(&b["offset"]) + num(&b["count"])),
                "Check the audio inputs"
            );
            settings::channels(&self.s, method, p)?
        };
        let changes = parts(array(&self.s["banks"]), array(&channels), true)?;
        self.parts
            .as_object_mut()
            .context("Invalid template")?
            .extend(changes.as_object().unwrap().clone());
        self.s["channels"] = channels;
        Ok(())
    }

    pub(super) fn template(&mut self, method: &str, p: &V) -> Result<()> {
        let name = string(&p["name"])?.trim();
        ensure!(
            (!name.is_empty() || method == "template.default")
                && name.chars().count() <= 40
                && !name.chars().any(char::is_control),
            "Invalid template name"
        );
        let project = if let Some(id) = p["id"].as_str() {
            if self.s["projectId"] == id {
                &self.s
            } else {
                array(&self.s["archive"])
                    .iter()
                    .find(|v| v["id"] == id && v["incomplete"] == false)
                    .context("Project unavailable")?
            }
        } else {
            ensure!(
                method == "template.default" || self.cap.is_none(),
                "Check the active project"
            );
            &self.s
        };
        let counts = shape(project);
        ensure!(
            !counts.is_empty() && p["shape"] == counts,
            "Check the audio inputs"
        );
        let banks = array(&project["banks"]);
        let legacy = p["legacy"] == true;
        let key = if legacy { counts.as_str() } else { "devices" };
        ensure!(
            !legacy || matches!(method, "template.apply" | "template.delete"),
            "Save a new device template"
        );
        match method {
            "template.save" => {
                let mut data = parts(banks, array(&project["channels"]), true)?;
                let source = if project["savedTempo"].is_object() {
                    &project["savedTempo"]
                } else {
                    project
                };
                if source["metro"].is_object() {
                    data["$tempo"] =
                        json!({"metro":source["metro"], "bpm":source["bpm"],"click":false});
                }
                let data = data.to_string();
                let tx = self.templates.transaction()?;
                let changed = if p["replace"] == true {
                    tx.execute(
                        "UPDATE layouts SET channels=json_patch(channels,?3) WHERE shape=?1 AND name=?2",
                        params![key, name, data],
                    )?
                } else {
                    tx.execute(
                        "INSERT OR IGNORE INTO layouts(shape,name,channels) VALUES(?,?,?)",
                        params![key, name, data],
                    )?
                };
                ensure!(changed == 1, "Check the template name");
                if p["selected"] == true {
                    tx.execute(
                        "UPDATE layouts SET selected=(name=?) WHERE shape=?",
                        params![name, key],
                    )?;
                }
                tx.commit()?;
            }
            "template.default" => {
                let tx = self.templates.transaction()?;
                tx.execute("UPDATE layouts SET selected=0 WHERE shape=?", [&key])?;
                if !name.is_empty() {
                    ensure!(
                        tx.execute(
                            "UPDATE layouts SET selected=1 WHERE shape=? AND name=?",
                            params![key, name]
                        )? == 1,
                        "Unknown template"
                    );
                }
                tx.commit()?;
            }
            "template.delete" => {
                ensure!(
                    self.templates.execute(
                        "DELETE FROM layouts WHERE shape=? AND name=?",
                        params![key, name]
                    )? == 1,
                    "Unknown template"
                );
            }
            "template.apply" => {
                let data: String = self
                    .templates
                    .query_row(
                        "SELECT channels FROM layouts WHERE shape=? AND name=?",
                        params![key, name],
                        |r| r.get(0),
                    )
                    .context("Unknown template")?;
                let saved: V = serde_json::from_str(&data)?;
                let layout = if legacy {
                    parts(banks, array(&saved), false)?
                } else {
                    saved
                };
                if p["id"].is_null() {
                    self.parts = layout;
                    self.restore_tempo();
                    return self.draft();
                }
                let mut value = assemble(banks, &layout, &[])?;
                let channels = value.as_array_mut().unwrap();
                let current = array(&project["channels"]);
                ensure!(channels.len() == current.len(), "Check the audio inputs");
                for bank in banks {
                    let start = num(&bank["offset"]) as usize;
                    let count = num(&bank["count"]) as usize;
                    let local = array(&layout[endpoint(string(&bank["id"])?)]);
                    for i in 0..count {
                        let ch = &mut channels[start + i];
                        let old = &current[start + i];
                        if local.len() != count {
                            *ch = old.clone();
                            continue;
                        }
                        ch["arm"] = old["arm"].clone();
                        if local[i].get("gate").is_none() {
                            ch["gate"] = old["gate"].clone();
                            ch["dynamics"] = old["dynamics"].clone();
                        }
                    }
                }
                let id = string(&p["id"])?;
                if self.s["projectId"] == id {
                    let changed = channels.iter().zip(current).any(|(a, b)| {
                        ["partner", "gate", "dynamics"]
                            .iter()
                            .any(|k| a[*k] != b[*k])
                    });
                    let kind = if changed {
                        "channel.set"
                    } else {
                        "channel.label"
                    };
                    if layout["$tempo"].is_object() {
                        let mut metro = layout["$tempo"]["metro"].clone();
                        self.fit_output(&mut metro);
                        metro["bpm"] = layout["$tempo"]["bpm"].clone();
                        self.set_tempo("metro.set", &metro)?;
                    }
                    let cap = self.cap.as_mut().context("No active project")?;
                    cap.send(&format!("EVENT template {layout}"))?;
                    self.parts = layout;
                    cap.send(&format!("EVENT {kind} {value}"))?;
                    self.s["channels"] = value;
                    return Ok(());
                }
                ensure!(
                    self.job.is_none() || self.s["job"]["id"] != id,
                    "Wait for export"
                );
                archive::save(&self.root, id, "template", &layout)?;
                if layout["$tempo"].is_object() {
                    archive::save(&self.root, id, "template.tempo", &layout["$tempo"])?;
                }
                archive::save(&self.root, id, "layout", &value)?;
                return self.reload(id);
            }
            _ => bail!("Method not found"),
        }
        if self.cap.is_none() && method == "template.default" {
            self.parts = self.default_layout()?;
            self.restore_tempo();
            self.draft()?;
        }
        self.load_templates()
    }
}

#[test]
fn links_follow_the_device() -> Result<()> {
    let a = json!({"id":"a","count":2,"offset":0});
    let b = json!({"id":"b","count":2,"offset":2});
    let banks = [a.clone(), b.clone()];
    let mut channels = assemble(&banks, &json!({}), &[])?;
    channels[2]["partner"] = json!(3);
    channels[3]["partner"] = json!(2);
    channels[2]["pairLabel"] = json!({"custom":"Keys"});
    let layout = parts(&banks, array(&channels), true)?;
    let swapped = assemble(&[b.clone(), a.clone()], &layout, &[])?;
    assert_eq!(swapped[0]["pairLabel"]["custom"], "Keys");
    assert_eq!(swapped[1]["partner"], 0);
    assert!(swapped[2]["partner"].is_null());
    let mut live = assemble(&[a], &layout, &[])?;
    live[0]["gate"] = json!(-50);
    let joined = assemble(&banks, &layout, array(&live))?;
    assert_eq!(joined[0]["gate"], -50);
    assert_eq!(joined[2]["partner"], 3);
    assert_eq!(joined[3]["partner"], 2);
    Ok(())
}

#[test]
fn stereo_inputs_begin_as_a_pair() -> Result<()> {
    let banks = [
        json!({"id":"alsa:hw:CARD=Two","count":2,"offset":0}),
        json!({"id":"pipewire:airplay","count":2,"offset":2}),
        json!({"id":"pipewire:bluez_input.28_49_E9_E2_38_09","count":2,"offset":4}),
    ];
    let mut channels = assemble(&banks, &json!({}), &[])?;
    let partners = |channels: &V| -> Vec<_> {
        array(channels)
            .iter()
            .map(|c| c["partner"].as_u64())
            .collect()
    };
    let paired = [None, None, Some(3), Some(2), Some(5), Some(4)];
    assert_eq!(partners(&channels), paired);
    for channel in &mut channels.as_array_mut().unwrap()[2..4] {
        channel["partner"] = V::Null;
    }
    let layout = parts(&banks, array(&channels), true)?;
    let split = assemble(&banks, &layout, &[])?;
    assert_eq!(partners(&split), [None, None, None, None, Some(5), Some(4)]);
    // An input that joins a running project is paired too. The others stay as they are.
    let joined = assemble(&banks, &json!({}), &array(&split)[..4])?;
    assert_eq!(
        partners(&joined),
        [None, None, None, None, Some(5), Some(4)]
    );
    Ok(())
}
