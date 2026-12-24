use super::*;
use rusqlite::params;

fn shape(project: &V) -> String {
    array(&project["banks"])
        .iter()
        .map(|b| num(&b["count"]).to_string())
        .collect::<Vec<_>>()
        .join("+")
}

fn layout(project: &V) -> Result<V> {
    let blank: V = serde_json::from_str(include_str!("../../channel.json"))?;
    let mut channels = project["channels"].clone();
    ensure!(!array(&channels).is_empty(), "No channels");
    for channel in channels.as_array_mut().unwrap() {
        let mut clean = blank.clone();
        for key in ["label", "partner", "pairLabel"] {
            if let Some(value) = channel.get(key) {
                clean[key] = value.clone();
            }
        }
        *channel = clean;
    }
    Ok(channels)
}

impl Recorder {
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

    pub(super) fn default_layout(&self) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .templates
            .query_row(
                "SELECT channels FROM layouts WHERE shape=? AND selected=1",
                [shape(&self.s)],
                |r| r.get(0),
            )
            .optional()?)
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
            ensure!(method == "template.default", "Select a project");
            &self.s
        };
        let key = shape(project);
        ensure!(
            !key.is_empty() && p["shape"] == key,
            "Check the audio inputs"
        );
        match method {
            "template.save" => {
                let data = layout(project)?.to_string();
                let tx = self.templates.transaction()?;
                let changed = if p["replace"] == true {
                    tx.execute(
                        "UPDATE layouts SET channels=?3 WHERE shape=?1 AND name=?2",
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
                let mut channels: Vec<V> = serde_json::from_str(&data)?;
                let current = array(&project["channels"]);
                ensure!(channels.len() == current.len(), "Check the audio inputs");
                for (ch, old) in channels.iter_mut().zip(current) {
                    for key in ["arm", "gate", "dynamics"] {
                        ch[key] = old[key].clone();
                    }
                }
                let id = string(&p["id"])?;
                if self.s["projectId"] == id {
                    let changed = channels
                        .iter()
                        .zip(current)
                        .any(|(a, b)| a["partner"] != b["partner"]);
                    let kind = if changed {
                        "channel.set"
                    } else {
                        "channel.label"
                    };
                    let value = V::Array(channels);
                    self.cap
                        .as_mut()
                        .context("No active project")?
                        .send(&format!("EVENT {kind} {value}"))?;
                    self.s["channels"] = value;
                    return Ok(());
                }
                ensure!(
                    self.job.is_none() || self.s["job"]["id"] != id,
                    "Wait for export"
                );
                archive::save(&self.root, id, "layout", &V::Array(channels))?;
                return self.reload(id);
            }
            _ => bail!("Method not found"),
        }
        self.load_templates()
    }
}
