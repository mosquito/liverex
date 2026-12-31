//! What went wrong and what the recorder did, kept across restarts. A problem that
//! lasts is one entry with an end, everything else has only a time.
use super::*;
use std::collections::{BTreeSet, HashMap};

/// All of them are in every copy of the state.
const KEPT: usize = 100;
/// A device that has just been selected needs a moment to connect.
const GRACE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Log {
    /// The newest is first.
    list: Vec<V>,
    next: i64,
    unsaved: BTreeSet<i64>,
    saved: Option<Instant>,
    /// Problems that are too young to be written down.
    young: HashMap<String, (Instant, i64)>,
    /// Why the capture process has no connection to a device.
    pub(super) reasons: HashMap<String, String>,
    /// Every MIDI port that was seen, because the system forgets a missing one.
    ports: HashMap<String, V>,
}

/// Only the last two ask for attention.
const NOTICE: &str = "notice";
const WARNING: &str = "warning";
const ERROR: &str = "error";

struct Problem {
    key: String,
    level: &'static str,
    message: String,
    reason: String,
    wait: bool,
}

fn explain(cause: &str) -> &'static str {
    match cause {
        "offline" | "disconnect" => "The device was disconnected",
        "overflow" => "The recorder was too busy or the disk was too slow",
        "xrun" => "The computer did not collect the sound in time",
        "error" => "The device stopped working",
        _ => "The driver did not say why",
    }
}

impl Log {
    fn read(db: &rusqlite::Connection) -> Result<Self> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS events (id INTEGER PRIMARY KEY, data TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS ports (id TEXT PRIMARY KEY, data TEXT NOT NULL);",
        )?;
        let mut log = Self::default();
        let mut stmt = db.prepare("SELECT id,data FROM events ORDER BY id DESC")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let mut entry: V = serde_json::from_str(&row.get::<_, String>(1)?)?;
            entry["id"] = id.into();
            // Nobody saw the end.
            if entry.get("until").is_some_and(V::is_null) {
                entry["until"] = 0.into();
                log.unsaved.insert(id);
            }
            log.list.push(entry);
        }
        log.next = log.list.first().and_then(|e| e["id"].as_i64()).unwrap_or(0) + 1;
        let mut stmt = db.prepare("SELECT id,data FROM ports")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let port = serde_json::from_str(&row.get::<_, String>(1)?)?;
            log.ports.insert(row.get(0)?, port);
        }
        Ok(log)
    }
    fn add(&mut self, mut entry: V) {
        entry["id"] = self.next.into();
        self.unsaved.insert(self.next);
        self.next += 1;
        self.list.insert(0, entry);
        for old in self.list.drain(KEPT.min(self.list.len())..) {
            self.unsaved.extend(old["id"].as_i64());
        }
    }
    fn remove(&mut self, place: usize) -> V {
        let entry = self.list.remove(place);
        self.unsaved.extend(entry["id"].as_i64());
        entry
    }
    fn save(&mut self, db: &mut rusqlite::Connection) -> Result<()> {
        let tx = db.transaction()?;
        for id in &self.unsaved {
            match self.list.iter().find(|e| e["id"] == *id) {
                Some(entry) => tx.execute(
                    "INSERT OR REPLACE INTO events VALUES(?1,?2)",
                    (id, entry.to_string()),
                )?,
                None => tx.execute("DELETE FROM events WHERE id=?1", [id])?,
            };
        }
        tx.commit()?;
        self.unsaved.clear();
        Ok(())
    }
    /// Compares the problems with the ones from the last time. Returns whether the
    /// list is different now.
    fn follow(&mut self, problems: Vec<Problem>, project: &V) -> bool {
        let mut changed = false;
        self.young
            .retain(|key, _| problems.iter().any(|p| p.key == *key));
        for entry in &mut self.list {
            if entry.get("until").is_some_and(V::is_null)
                && !problems.iter().any(|p| entry["key"] == p.key)
            {
                entry["until"] = now().into();
                self.unsaved.extend(entry["id"].as_i64());
                changed = true;
            }
        }
        for p in problems {
            let open = self
                .list
                .iter_mut()
                .find(|e| e["key"] == p.key && e["until"].is_null());
            if let Some(entry) = open {
                if entry["reason"] != p.reason || entry["level"] != p.level {
                    entry["reason"] = p.reason.into();
                    entry["level"] = p.level.into();
                    self.unsaved.extend(entry["id"].as_i64());
                    changed = true;
                }
                continue;
            }
            let (seen, at) = *self
                .young
                .entry(p.key.clone())
                .or_insert_with(|| (Instant::now(), now()));
            if p.wait && seen.elapsed() < GRACE {
                continue;
            }
            self.young.remove(&p.key);
            // A phone that stops after each song must not push everything else out.
            if p.level == NOTICE && self.list.first().is_some_and(|e| e["key"] == p.key) {
                self.remove(0);
            }
            self.add(json!({
                "at": at, "until": null, "key": p.key, "message": p.message,
                "reason": p.reason, "level": p.level, "project": project
            }));
            changed = true;
        }
        changed
    }
}

impl Recorder {
    pub(super) fn load_events(&mut self) -> Result<()> {
        self.log = Log::read(&self.templates)?;
        self.log("LiveRex started".into());
        Ok(())
    }
    pub(super) fn log(&mut self, message: String) {
        self.write(json!({"message": message, "level": NOTICE}));
    }
    pub(super) fn write(&mut self, mut entry: V) {
        entry["at"] = now().into();
        if entry["project"].is_null() {
            entry["project"] = self.s["projectId"].clone();
        }
        self.log.add(entry);
        self.show_events();
    }
    fn show_events(&mut self) {
        let list = &self.log.list;
        self.s["journal"] = json!(list);
        let open = |e: &&V| e.get("until").is_some_and(V::is_null) && e["level"] != NOTICE;
        let mut open: Vec<_> = list.iter().filter(open).collect();
        // The page and the panel have place for one.
        open.sort_by_key(|e| e["level"] != ERROR);
        self.s["problems"] = json!(open);
    }
    /// Puts a dropout into the journal. A series from one input stays one line,
    /// otherwise a bad cable would push everything else out.
    pub(super) fn log_gap(&mut self, data: &str) -> Option<()> {
        let (frame, data) = data.split_once(' ')?;
        let frame: u64 = frame.parse().ok()?;
        let gap: V = serde_json::from_str(data).ok()?;
        let source = array(&self.s["banks"])
            .iter()
            .find(|b| b["id"] == gap["source"])
            .map(|b| &b["name"])
            .unwrap_or(&gap["source"])
            .as_str()?
            .to_owned();
        let cause = gap["cause"].as_str()?;
        // It stopped to play, or the radio lost something. That is its nature.
        let phone = gap["source"].as_str().and_then(cards::phone).is_some();
        if phone && matches!(cause, "offline" | "disconnect") {
            return None;
        }
        let at = clock_time(self.ms(frame));
        let key = json!([self.s["projectId"], source, cause]);
        // The same gap is reported again once its length is known.
        let list = &self.log.list;
        let same = list
            .iter()
            .position(|e| e["gap"] == key && e["frame"] == frame);
        let place = same.or_else(|| {
            // A problem that began or ended does not break a series.
            let last = list.iter().position(|e| e.get("until").is_none())?;
            (list[last]["gap"] == key).then_some(last)
        });
        let last = place.map(|i| self.log.remove(i));
        let count = last.map_or(0, |e| num(&e["count"])) + u64::from(same.is_none());
        let mut message = match gap["frames"].as_u64() {
            Some(n) if n < 1000 => format!("Dropout {source} {cause} {n} frames at {at}"),
            Some(n) => format!("Dropout {source} {cause} {} ms at {at}", self.ms(n)),
            None => format!("Dropout {source} {cause} since {at}"),
        };
        if count > 1 {
            message.push_str(&format!(", {count} in a row"));
        }
        if same.is_none() && !phone {
            self.s["dropouts"] = (num(&self.s["dropouts"]) + 1).into();
        }
        self.write(json!({
            "message": message, "reason": if phone { "The phone sent nothing for a moment" } else { explain(cause) },
            "level": if phone { NOTICE } else { WARNING },
            "gap": key, "frame": frame, "count": count
        }));
        Some(())
    }
    /// Everything that is wrong at this moment.
    fn problems(&self) -> Vec<Problem> {
        let mut list = vec![];
        let fault = self.s["fault"].as_str().unwrap_or_default();
        if !fault.is_empty() {
            let (message, reason) = match fault {
                "CLICK_ERROR" => (
                    "The metronome stopped",
                    format!(
                        "The output {} does not play",
                        self.s["metro"]["output"].as_str().unwrap_or_default()
                    ),
                ),
                "MIDI_LOSS" => (
                    "MIDI messages lost",
                    "More messages arrived than LiveRex could save".into(),
                ),
                _ => match fault.split_once(": ") {
                    Some((message, reason)) => (message, reason.into()),
                    None => (fault, String::new()),
                },
            };
            list.push(Problem {
                key: format!("fault {fault}"),
                level: ERROR,
                message: message.into(),
                reason,
                wait: false,
            });
        }
        for id in array(&self.s["offline"]).iter().filter_map(V::as_str) {
            let port = array(&self.s["midiPorts"]).iter().find(|p| p["id"] == id);
            let name = port.and_then(|p| p["label"].as_str()).unwrap_or(id);
            // The system numbers MIDI ports anew each time.
            let again = port.and_then(|port| {
                array(&self.s["midiPorts"])
                    .iter()
                    .find(|p| p["id"] != id && p["key"] == port["key"])
            });
            let reason = match (
                again.and_then(|p| p["id"].as_str()),
                self.log.reasons.get(id),
            ) {
                (Some(now), _) => format!("It came back as {now}. Select that one in Settings"),
                (None, Some(reason)) => reason.clone(),
                _ if id.starts_with(crate::bluetooth::PREFIX) => {
                    "No Bluetooth connection. The device is off, asleep or too far away".into()
                }
                _ => "Not connected".into(),
            };
            list.push(Problem {
                key: format!("offline {id}"),
                level: WARNING,
                message: format!("{name} is offline"),
                reason,
                wait: true,
            });
        }
        for phone in array(&self.s["bluetooth"]["phones"]) {
            let id = phone["id"].as_str().unwrap_or_default();
            let lost = self
                .lost
                .iter()
                .find(|(address, _)| id.strip_prefix(crate::bluetooth::PREFIX) == Some(address));
            let key = audio::phone_key(id);
            let recorded = self.cap.is_some()
                && self.silent.contains(&key)
                && array(&self.s["banks"]).iter().any(|b| {
                    b["id"].as_str().and_then(cards::phone) == Some(&key)
                        && array(&self.s["recording"]["inputs"]).contains(&b["name"])
                });
            let (level, reason) = match lost {
                Some((_, true)) => (
                    NOTICE,
                    "Its sound has no way here. LiveRex asks for it again",
                ),
                Some((_, false)) => (
                    WARNING,
                    "Its sound has no way here. Disconnect the phone and connect it again",
                ),
                None if !recorded => continue,
                None if phone["connected"] == true => (NOTICE, "The phone plays nothing now"),
                None => (NOTICE, "The phone is not connected"),
            };
            list.push(Problem {
                key: format!("silent {id}"),
                level,
                message: format!("{} is silent", phone["name"].as_str().unwrap_or(id)),
                reason: reason.into(),
                wait: true,
            });
        }
        if let Some(disk) = self.s["storage"]["disk"].as_f64() {
            let key = "disk";
            let open = array(&self.s["problems"]).iter().any(|p| p["key"] == key);
            // The end needs a little more space, or the entry would repeat.
            if disk < if open { 5.5 } else { 5. } {
                list.push(Problem {
                    key: key.into(),
                    level: WARNING,
                    message: "Low disk space".into(),
                    reason: "Less than 5 GB is free".into(),
                    wait: false,
                });
            }
        }
        list
    }
    /// Returns whether a problem came or went.
    pub(super) fn watch(&mut self) -> bool {
        let problems = self.problems();
        let changed = self.log.follow(problems, &self.s["projectId"]);
        if changed {
            self.show_events();
        }
        changed
    }
    /// Not more than once in a second, whatever a bad cable does.
    pub(super) fn save_events(&mut self, now: bool) {
        let wait = |t: Instant| t.elapsed() < Duration::from_secs(1);
        if self.log.unsaved.is_empty() || (!now && self.log.saved.is_some_and(wait)) {
            return;
        }
        self.log.saved = Some(Instant::now());
        if let Err(e) = self.log.save(&mut self.templates) {
            eprintln!("Cannot save the events: {e}");
            self.log.saved = Some(Instant::now() + Duration::from_secs(60));
        }
    }
    /// Remembers the names of the ports that are here, and adds the selected ones
    /// that are not, so that the page can name them and switch them off.
    pub(super) fn keep_ports(&mut self) {
        for port in array(&self.s["midiPorts"]) {
            let Some(id) = port["id"].as_str() else {
                continue;
            };
            if self.log.ports.get(id) == Some(port) {
                continue;
            }
            self.log.ports.insert(id.into(), port.clone());
            if let Err(e) = self.templates.execute(
                "INSERT OR REPLACE INTO ports VALUES(?1,?2)",
                (id, port.to_string()),
            ) {
                eprintln!("Cannot save the name of {id}: {e}");
            }
        }
        for id in array(&self.s["recording"]["midi"]).to_vec() {
            if !array(&self.s["midiPorts"]).iter().any(|p| p["id"] == id) {
                let port = self.missing_port(id.as_str().unwrap_or_default());
                self.s["midiPorts"].as_array_mut().unwrap().push(port);
            }
        }
    }
    pub(super) fn missing_port(&self, id: &str) -> V {
        if let Some(port) = self.log.ports.get(id) {
            return port.clone();
        }
        let (name, kind) = match id.strip_prefix(crate::bluetooth::PREFIX) {
            Some(address) => (address.to_owned(), "Bluetooth"),
            None => (format!("MIDI port {id}"), "MIDI"),
        };
        json!({"id": id, "name": name, "type": kind, "key": id, "label": name})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offline(reason: &str) -> Vec<Problem> {
        vec![Problem {
            key: "offline 20:0".into(),
            level: WARNING,
            message: "Keys is offline".into(),
            reason: reason.into(),
            wait: false,
        }]
    }

    #[test]
    fn a_problem_is_one_entry_with_an_end() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let mut log = Log::read(&db)?;
        assert!(log.follow(offline("Not connected"), &V::Null));
        assert!(!log.follow(offline("Not connected"), &V::Null));
        assert!(log.follow(offline("Busy"), &V::Null));
        assert_eq!(log.list.len(), 1);
        assert_eq!(log.list[0]["reason"], "Busy");
        assert!(log.list[0]["until"].is_null());
        assert!(log.follow(vec![], &V::Null));
        assert!(num(&log.list[0]["until"]) > 0);
        assert!(!log.follow(vec![], &V::Null));
        assert!(log.follow(offline("Busy"), &V::Null));
        assert_eq!(log.list.len(), 2);

        // The power went off during the second one.
        log.save(&mut db)?;
        let mut log = Log::read(&db)?;
        assert_eq!(log.list.len(), 2);
        assert_eq!(log.list[0]["until"], 0);
        assert!(num(&log.list[1]["until"]) > 0);
        log.add(json!({}));
        assert_eq!(log.list[0]["id"], 3);
        Ok(())
    }

    #[test]
    fn a_silent_phone_stays_one_quiet_line() -> Result<()> {
        let silent = |level| {
            vec![Problem {
                key: "silent AA".into(),
                level,
                message: "Anna is silent".into(),
                reason: "The phone plays nothing now".into(),
                wait: false,
            }]
        };
        let mut log = Log::read(&rusqlite::Connection::open_in_memory()?)?;
        for _ in 0..3 {
            assert!(log.follow(silent(NOTICE), &V::Null));
            assert!(log.follow(vec![], &V::Null));
        }
        assert_eq!(log.list.len(), 1);
        // It got worse while it lasted.
        assert!(log.follow(silent(NOTICE), &V::Null));
        assert!(log.follow(silent(WARNING), &V::Null));
        assert_eq!(log.list.len(), 1);
        assert_eq!(log.list[0]["level"], WARNING);
        Ok(())
    }

    #[test]
    fn a_new_device_gets_time_to_connect() -> Result<()> {
        let mut log = Log::read(&rusqlite::Connection::open_in_memory()?)?;
        let slow = || {
            let mut list = offline("Not connected");
            list[0].wait = true;
            list
        };
        assert!(!log.follow(slow(), &V::Null));
        assert!(!log.follow(vec![], &V::Null));
        assert!(log.young.is_empty());
        assert!(!log.follow(slow(), &V::Null));
        log.young.get_mut("offline 20:0").unwrap().0 -= GRACE;
        assert!(log.follow(slow(), &V::Null));
        Ok(())
    }

    #[test]
    fn only_the_newest_entries_stay() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let mut log = Log::read(&db)?;
        for n in 0..KEPT + 20 {
            log.add(json!({"message": n}));
            if n % 50 == 0 {
                log.save(&mut db)?;
            }
        }
        log.remove(1);
        log.save(&mut db)?;
        let again = Log::read(&db)?;
        assert_eq!(again.list, log.list);
        assert_eq!(again.list.len(), KEPT - 1);
        Ok(())
    }
}
