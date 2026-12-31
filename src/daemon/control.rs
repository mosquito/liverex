use super::*;
use crate::cards::{self, Match};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Stdio},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::Instant,
};
mod audio;
mod bluetooth;
mod events;
mod routing;
mod settings;
mod templates;
struct Capture {
    child: Child,
    /// The recording ends when this is dropped, so nobody else keeps it.
    stdin: Option<Arc<Mutex<ChildStdin>>>,
    frames: Arc<AtomicU64>,
    count: Arc<AtomicUsize>,
    replies: mpsc::Receiver<String>,
    events: mpsc::Receiver<String>,
    base: (f64, u64),
}
impl Capture {
    fn start(mut cmd: Command, bus: Events) -> Result<(Self, String)> {
        let mut child = cmd
            .env("LIVEREX_METERS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let output = child.stdout.take().unwrap();
        let stdin = child.stdin.take().map(|v| Arc::new(Mutex::new(v)));
        let (tx, replies) = mpsc::channel();
        let (etx, events) = mpsc::channel();
        let frames = Arc::new(AtomicU64::default());
        let count = Arc::new(AtomicUsize::default());
        let position = frames.clone();
        let size = count.clone();
        thread::spawn(move || {
            let mut levels = vec![];
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let (kind, data) = line.split_once(' ').unwrap_or((&line, ""));
                match kind {
                    "LEVEL" | "AUX" => {
                        let Some((n, bytes)) = data.split_once(' ') else {
                            continue;
                        };
                        let (Ok(n), Ok(bytes)) =
                            (n.parse::<u64>(), serde_json::from_str::<Vec<u8>>(bytes))
                        else {
                            continue;
                        };
                        levels.resize(size.load(Relaxed), 0);
                        let start = if kind == "LEVEL" { 0 } else { n as usize };
                        if let Some(dst) = levels.get_mut(start..start + bytes.len()) {
                            dst.copy_from_slice(&bytes)
                        }
                        if kind == "LEVEL" {
                            position.store(n, Relaxed);
                            let _ = bus.send(Message::Binary(levels.clone().into()));
                        }
                    }
                    "MIDI" => {
                        if let Ok(v) = serde_json::from_str(data) {
                            notify(&bus, "midi.activity", &v)
                        }
                    }
                    "READY" | "REC" | "STOP" | "CONFIG" | "EVENT" | "ERROR" => {
                        let _ = tx.send(line);
                    }
                    _ => {
                        let _ = etx.send(line);
                    }
                }
            }
        });
        let mut cap = Self {
            child,
            stdin,
            frames,
            count,
            replies,
            events,
            base: (0., 0),
        };
        let id = cap.ack("READY")?;
        Ok((cap, id))
    }
    fn ack(&mut self, expected: &str) -> Result<String> {
        let line = self
            .replies
            .recv_timeout(Duration::from_secs(15))
            .context("Recorder did not reply")?;
        let (kind, value) = line.split_once(' ').context("Invalid response")?;
        ensure!(kind != "ERROR", "{value}");
        ensure!(kind == expected, "Unexpected recorder response");
        Ok(value.into())
    }
    fn send(&mut self, line: &str) -> Result<u64> {
        let stdin = self.stdin.as_ref().context("Recorder stopped")?;
        // One call, because MIDI messages use the same way.
        let data = format!("{line}\n");
        stdin.lock().unwrap().write_all(data.as_bytes())?;
        Ok(self.ack(line.split_whitespace().next().unwrap())?.parse()?)
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}
pub struct Recorder {
    root: PathBuf,
    templates: rusqlite::Connection,
    parts: V,
    exports: PathBuf,
    trash: trash::Trash,
    sending: download::Sending,
    s: V,
    inputs: Vec<V>,
    outputs: Vec<V>,
    bus: Events,
    cap: Option<Capture>,
    idle_output: Option<crate::backend::Stream>,
    clicks: crate::click::Samples,
    preview_owner: Option<SocketAddr>,
    idle_start: Instant,
    tick: Instant,
    job: Option<export::Job>,
    router: crate::routes::Router,
    patchbay: Option<audio::Patchbay>,
    bluetooth: Option<mpsc::Receiver<bluetooth::Report>>,
    phones: Option<crate::bluetooth::Phones>,
    /// Every phone that was let in, with its name.
    known: V,
    /// Connected phones that lost their sound, as `bluetooth::Look` has them.
    lost: Vec<(String, bool)>,
    /// Phones that are recorded and do not play now.
    silent: Vec<String>,
    /// Set when the recorder should not be visible to phones any more.
    visible: Arc<std::sync::atomic::AtomicBool>,
    log: events::Log,
}
/// How the recorder process ended.
fn ending(status: std::process::ExitStatus) -> String {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return format!("Recorder killed by signal {signal}");
    }
    match status.code() {
        Some(code) => format!("Recorder exited with code {code}"),
        None => "Recorder ended".into(),
    }
}

fn clock_time(ms: u64) -> String {
    let s = ms / 1000;
    format!(
        "{}:{:02}:{:02}.{:03}",
        s / 3600,
        s / 60 % 60,
        s % 60,
        ms % 1000
    )
}

fn list(kind: &str) -> Result<Vec<V>> {
    let out = command(env::current_exe()?).arg(kind).output()?;
    ensure!(out.status.success(), "Cannot list {kind}");
    let mut list = Vec::<V>::new();
    for line in String::from_utf8(out.stdout)?.lines() {
        let v: V = serde_json::from_str(line)?;
        if v["id"] != "alsa:null" {
            list.push(v)
        }
    }
    Ok(list)
}

/// The name under which the settings of a device are kept.
fn endpoint(id: &str) -> String {
    cards::key(id, &cards::cards())
}

/// Finds a saved device, which may have its name from the other sound system.
fn find(saved: &V, devices: &[V]) -> cards::Match {
    let ids: Vec<_> = devices
        .iter()
        .map(|d| d["id"].as_str().unwrap_or_default())
        .collect();
    let saved = saved.as_str().unwrap_or_default();
    // Reading the cards again and again is of no use for the usual case.
    match ids.iter().position(|id| *id == saved) {
        Some(i) => Match::Found(i),
        None => cards::find(saved, &ids, &cards::cards()),
    }
}

pub(super) fn found<'a>(saved: &V, devices: &'a [V]) -> Option<&'a V> {
    match find(saved, devices) {
        Match::Found(i) => Some(&devices[i]),
        _ => None,
    }
}

fn is_phone(device: &V) -> bool {
    device["id"].as_str().and_then(cards::phone).is_some()
}

/// The first input gives the clock. A phone cannot: the recording would end when the
/// music does.
fn phones_last(banks: &mut Vec<V>) {
    banks.sort_by_key(is_phone);
    if banks.first().is_some_and(is_phone) {
        banks.clear();
    }
}

/// Gives the inputs the names that the running project knows them by.
fn adopt(inputs: &mut [V], banks: &[V]) {
    for bank in banks {
        if let Match::Found(i) = find(&bank["id"], inputs) {
            inputs[i]["id"] = bank["id"].clone();
        }
    }
}

/// Stands for a saved input that could be one of several cards. The user has to
/// choose: LiveRex must not record another one in its place.
fn unclear(id: &V, layout: &V) -> V {
    let key = endpoint(id.as_str().unwrap_or_default());
    let count = array(&layout[&key]).len().max(1);
    let name = key.split(':').next().unwrap_or_default();
    json!({"id": id, "name": name, "count": count, "rate": null, "unclear": true})
}

fn device_choices(inputs: &mut [V], banks: &[V], preferred: Option<&str>) -> Result<Vec<V>> {
    let mut choices: Vec<V> = vec![];
    let mut keys = std::collections::HashMap::new();
    let mut indices = vec![];
    let cards = cards::cards();
    let rank = |d: &V| {
        let id = d["id"].as_str().unwrap_or_default();
        (
            banks.iter().any(|b| b["id"] == id),
            Some(id) == preferred,
            num(&d["count"]),
            id.starts_with("alsa:front:"),
            id.starts_with("alsa:hw:"),
        )
    };
    for d in inputs.iter() {
        // PipeWire lists every device once.
        let id = string(&d["id"])?;
        let key = if id.starts_with("pipewire:") {
            id.into()
        } else {
            cards::key(id, &cards)
        };
        let i = *keys.entry(key).or_insert(choices.len());
        indices.push(i);
        if i == choices.len() {
            choices.push(d.clone());
        } else if rank(d) > rank(&choices[i]) {
            choices[i] = d.clone();
        }
    }
    for i in 0..choices.len() {
        let name = string(&choices[i]["name"])?;
        if choices[..i].iter().any(|d| d["name"] == name) {
            let mut n = 2;
            while choices.iter().any(|d| d["name"] == format!("{name} {n}")) {
                n += 1;
            }
            choices[i]["name"] = format!("{name} {n}").into();
        }
    }
    for (d, i) in inputs.iter_mut().zip(indices) {
        d["name"] = choices[i]["name"].clone();
    }
    Ok(choices)
}

impl Recorder {
    pub fn new(bus: Events) -> Result<Self> {
        let root = PathBuf::from(env::var("RECORDINGS").unwrap_or("recordings".into()));
        fs::create_dir_all(&root)?;
        let root = root.canonicalize()?;
        let exports = PathBuf::from(env::var("EXPORTS").unwrap_or("exports".into()));
        let mut trash = trash::Trash::new(&root);
        trash.start([&root, &exports])?;
        let s = json!({
            "live": true, "archive": [], "channels": [], "devices": [], "banks": [],
            "midiPorts": [], "midiOutputs": [], "routes": [], "audioInputs": [], "audioOutputs": [], "audioRoutes": [], "bluetooth": null, "journal": [], "problems": [],
            "sound": {"system": crate::backend::name(), "fallback": crate::backend::fallback()},
            "stopLocked": false, "fault": "", "projectId": null, "offline": [],
            "periods": [], "takes": [], "markers": [], "resumes": [], "exports": [], "used": 0, "ms": 0, "dropouts": 0,
            "beatOrigin": 0, "bpm": 120, "click": false, "drives": [],
            "recording": {"midi": [], "inputs": [], "bits": 18, "count": 0},
            "clock": {"zone": platform::zone(), "ntp": null}
        });
        let mut r = Self {
            parts: json!({}),
            templates: rusqlite::Connection::open(root.join(".layouts.sqlite3"))?,
            root,
            exports,
            trash,
            sending: Default::default(),
            s,
            inputs: vec![],
            outputs: vec![],
            bus,
            cap: None,
            idle_output: None,
            clicks: Default::default(),
            preview_owner: None,
            idle_start: Instant::now(),
            tick: Instant::now(),
            job: None,
            router: crate::routes::Router::start(),
            patchbay: audio::start(),
            bluetooth: None,
            phones: crate::backend::shared().then(crate::bluetooth::Phones::start),
            known: json!([]),
            lost: vec![],
            silent: vec![],
            visible: Arc::default(),
            log: Default::default(),
        };
        r.load_events()?;
        r.load_templates()?;
        r.templates.execute_batch(
            "CREATE TABLE IF NOT EXISTS settings (
            name TEXT PRIMARY KEY, data TEXT NOT NULL)",
        )?;
        r.load_phones()?;
        r.parts = r.default_layout()?;
        r.refresh()?;
        let out = r
            .outputs
            .iter()
            .find(|d| {
                let card = |id: &V| endpoint(id.as_str().unwrap_or_default());
                card(&d["id"]) == card(&r.s["banks"][0]["id"])
            })
            .or(r.outputs.first());
        let n = out.map(|d| num(&d["count"])).unwrap_or(2);
        r.s["metro"] = json!({"signature":"4/4","division":1,"accents":[0],"level":-18,"accentLevel":0,"beatLevel":-6,"subLevel":-12,"output":out.map(|d|&d["name"]).cloned().unwrap_or(json!("Visual")),"outputId":out.map(|d|&d["id"]),"first":if n==18{17}else{1},"pair":n!=1});
        r.restore_tempo();
        r.restore_settings()?;
        for entry in fs::read_dir(&r.root)? {
            let entry = entry?;
            let id = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_dir()
                && archive::valid(&id)
                && let Err(e) = r.reload(&id)
            {
                eprintln!("{id} {e}")
            }
        }
        download::sweep(&r.exports);
        r.list_exports();
        r.storage()?;
        Ok(r)
    }
    fn refresh_outputs(&mut self) -> Result<()> {
        let mut devices = list("outputs").unwrap_or_default();
        let hardware: Vec<_> = devices
            .iter()
            .filter(|d| {
                d["id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("alsa:hw:"))
            })
            .map(|d| d["name"].clone())
            .collect();
        devices.retain(|d| {
            let id = d["id"].as_str().unwrap_or_default();
            !hardware.contains(&d["name"])
                || !(id.starts_with("alsa:surround")
                    || id.starts_with("alsa:iec958:")
                    || id.starts_with("alsa:hdmi:"))
        });
        let outputs = device_choices(&mut devices, &[], None)?;
        let mut destinations = json!({});
        for d in &outputs {
            destinations[string(&d["name"])?] = d["count"].clone()
        }
        if outputs.is_empty() {
            destinations["Visual"] = 2.into()
        }
        let play = !outputs.is_empty();
        self.outputs = outputs;
        self.list_audio_outputs();
        self.s["outputs"] = destinations;
        self.s["canPlay"] = play.into();
        Ok(())
    }
    fn refresh_midi(&mut self) {
        self.s["midiPorts"] = json!(list("midi").unwrap_or_default());
        self.keep_ports();
        self.s["midiOutputs"] = json!(list("midi-outputs").unwrap_or_default());
    }
    fn refresh(&mut self) -> Result<()> {
        if self.s["click"] != true {
            self.refresh_outputs()?;
        }
        self.inputs = list("inputs")?;
        self.offer_inputs()?;
        self.refresh_midi();
        self.look_for_bluetooth();
        Ok(())
    }
    /// What there is to choose from, and what stays chosen.
    fn offer_inputs(&mut self) -> Result<()> {
        audio::with_phones(&mut self.inputs, &self.known);
        self.list_audio_inputs();
        let preferred = env::var("LIVEREX_INPUT").ok().map(|id| {
            let device = found(&json!(id), &self.inputs).and_then(|d| d["id"].as_str());
            device.map(String::from).unwrap_or(id)
        });
        if self.cap.is_some() {
            adopt(&mut self.inputs, array(&self.s["banks"]));
            for bank in array(&self.s["banks"]) {
                if !self.inputs.iter().any(|d| d["id"] == bank["id"]) {
                    self.inputs.push(bank.clone())
                }
            }
        }
        let devices = device_choices(
            &mut self.inputs,
            array(&self.s["banks"]),
            preferred.as_deref(),
        )?;
        if self.cap.is_none() {
            let previous = array(&self.s["banks"]);
            let mut banks: Vec<_> = previous
                .iter()
                .filter_map(|b| match find(&b["id"], &devices) {
                    Match::Found(i) => Some(devices[i].clone()),
                    Match::Ambiguous => Some(unclear(&b["id"], &self.parts)),
                    Match::Missing => None,
                })
                .collect();
            if previous.is_empty() {
                banks.extend(
                    devices
                        .iter()
                        .filter(|d| {
                            self.parts
                                .get(endpoint(d["id"].as_str().unwrap_or_default()))
                                .is_some()
                        })
                        .cloned(),
                );
                banks.sort_by_key(|d| d["id"].as_str() != preferred.as_deref());
            }
            phones_last(&mut banks);
            if banks.is_empty()
                && let Some(d) = devices
                    .iter()
                    .find(|d| d["id"].as_str() == preferred.as_deref())
                    .or(devices.iter().find(|d| !is_phone(d)))
            {
                banks.push(d.clone());
            }
            self.banks(banks, &[]);
            self.draft()?;
        } else {
            self.name_banks(&devices);
        }
        self.s["devices"] = json!(devices);
        Ok(())
    }
    /// A phone can get another name while it is recorded.
    fn name_banks(&mut self, devices: &[V]) {
        for i in 0..array(&self.s["banks"]).len() {
            let bank = &self.s["banks"][i];
            let Some(name) = found(&bank["id"], devices).map(|d| d["name"].clone()) else {
                continue;
            };
            if !is_phone(bank) || bank["name"] == name {
                continue;
            }
            let old = std::mem::replace(&mut self.s["banks"][i]["name"], name.clone());
            for input in self.s["recording"]["inputs"]
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                if *input == old {
                    *input = name.clone();
                }
            }
        }
    }
    fn banks(&mut self, mut banks: Vec<V>, inactive: &[V]) {
        let mut total = 0;
        let mut inputs = vec![];
        for b in &mut banks {
            b["offset"] = total.into();
            total += num(&b["count"]);
            if !inactive.contains(&b["id"]) {
                inputs.push(b["name"].clone())
            }
        }
        let rec = &mut self.s["recording"];
        rec["inputs"] = json!(inputs);
        rec["count"] = total.into();
        rec["clock"] = banks.first().map(|b| b["name"].clone()).unwrap_or_default();
        rec["rate"] = banks.first().map(|b| b["rate"].clone()).unwrap_or_default();
        if let Some(cap) = &self.cap {
            cap.count.store(total as usize, Relaxed)
        } else {
            let mut offline = array(&self.s["offline"]).to_vec();
            offline.retain(|id| routing::is_wireless(&id));
            let unclear = banks.iter().filter(|b| b["unclear"] == true);
            offline.extend(unclear.map(|b| b["name"].clone()));
            self.s["offline"] = json!(offline);
        }
        self.s["banks"] = json!(banks);
    }
    fn reload(&mut self, id: &str) -> Result<()> {
        let mut p = archive::read(&self.root, id, &self.inputs)?;
        if let Err(e) = archive::publish(&self.root, &mut p) {
            eprintln!("Cannot publish {id} {e}")
        }
        let list = self.s["archive"].as_array_mut().unwrap();
        list.retain(|v| v["id"] != id);
        list.push(p);
        list.sort_by(|a, b| b["id"].as_str().cmp(&a["id"].as_str()));
        Ok(())
    }
    /// The project goes to the trash with everything in its folder.
    fn delete(&mut self, id: &str) -> Result<()> {
        ensure!(self.s["projectId"] != id, "Project is open");
        ensure!(!self.sending.has(id), "Wait for the download");
        self.trash.take("recordings", &self.root, id)?;
        // The copy for the network would keep the space of the files.
        if let Err(e) = archive::revoke(&self.root, id) {
            eprintln!("Cannot take {id} from the share: {e}")
        }
        self.s["archive"]
            .as_array_mut()
            .unwrap()
            .retain(|v| v["id"] != id);
        self.log(format!("{id} moved to the trash"));
        Ok(())
    }
    fn poll_trash(&mut self) -> bool {
        let erased: Vec<_> = self
            .trash
            .erased
            .iter()
            .flat_map(|e| e.try_iter())
            .collect();
        for trash::Erased { names, reason } in &erased {
            let count = names.len();
            let mut list = names[..count.min(5)].join(", ");
            if count > 5 {
                list += &format!(" and {} more", count - 5);
            }
            self.write(
                json!({"message": format!("Erased from the trash: {list}"), "reason": reason, "level": "notice"}),
            );
        }
        !erased.is_empty()
    }
    fn storage(&mut self) -> Result<()> {
        let mut storage = json!({"disk":fs2::available_space(&self.root)? as f64/1e9,"total":fs2::total_space(&self.root)? as f64/1e9});
        if let Some(cap) = &self.cap {
            let dir = self.root.join(string(&self.s["projectId"])?);
            let mut bytes = dir.join("project.sqlite3").metadata()?.len();
            let db = archive::db(&dir)?;
            for path in db
                .prepare("SELECT path FROM segments")?
                .query_map([], |r| r.get::<_, String>(0))?
            {
                bytes += archive::media(&dir, &path?)?
                    .metadata()
                    .map(|m| m.len())
                    .unwrap_or_default()
            }
            // The recorder corrects these when somebody sets the clock.
            for key in ["periods", "resumes"] {
                for period in self.s[key].as_array_mut().unwrap() {
                    let started: Option<String> =
                        rusqlite::OptionalExtension::optional(db.query_row(
                            "SELECT started FROM segments WHERE path=?1",
                            [string(&period["path"])?],
                            |r| r.get(0),
                        ))?;
                    if let Some(started) = started {
                        period["timestamp"] = started.into();
                    }
                }
            }
            let size = bytes as f64 / 1e9;
            self.s["used"] = size.into();
            let elapsed = num(&self.s["ms"]).saturating_sub(cap.base.1);
            if elapsed > 5000 && size > cap.base.0 {
                storage["gbPerHour"] = ((size - cap.base.0) * 3600000. / elapsed as f64).into()
            }
        }
        self.s["storage"] = storage;
        Ok(())
    }
    fn update_time(&mut self) {
        self.s["clock"]["now"] = now().into();
        if let Some(cap) = &self.cap {
            self.s["ms"] = self.ms(cap.frames.load(Relaxed)).into()
        }
        self.s["serverTime"] = if self.cap.is_none() && self.s["click"] == true {
            (self.idle_start.elapsed().as_millis() as u64).into()
        } else {
            self.s["ms"].clone()
        }
    }
    fn ms(&self, f: u64) -> u64 {
        let rate = num(&self.s["recording"]["rate"]).max(1);
        (f * 1000 + rate / 2) / rate
    }
    pub fn recordings(&self) -> &Path {
        &self.root
    }
    pub fn sending(&self) -> download::Sending {
        self.sending.clone()
    }
    pub fn exports(&self) -> &Path {
        &self.exports
    }
    fn list_exports(&mut self) {
        self.s["exports"] = json!(download::list(&self.exports));
    }
    pub fn capturing(&self) -> bool {
        self.cap.is_some()
    }
    pub fn set_clock(&mut self, zone: String, ntp: Option<bool>) {
        let (zone, ntp) = (json!(zone), json!(ntp));
        let clock = &mut self.s["clock"];
        if clock["zone"] != zone || clock["ntp"] != ntp {
            clock["zone"] = zone;
            clock["ntp"] = ntp;
            self.update_time();
            notify(&self.bus, "state.changed", &self.s);
        }
    }
    pub fn poll(&mut self) {
        self.update_time();
        let mut changed = false;
        if self.idle_output.is_some() && self.clicks.failed.swap(false, Relaxed) {
            self.idle_output.take();
            self.s["click"] = false.into();
            self.s["fault"] = "CLICK_ERROR".into();
            changed = true;
        }
        changed |= self.poll_bluetooth();
        changed |= self.poll_phones();
        changed |= self.poll_router();
        changed |= self.poll_patchbay();
        changed |= self.poll_trash();
        if let Some(job) = &mut self.job {
            if let Some(progress) = job.progress(&mut self.s["job"]) {
                notify(&self.bus, "export.progress", &progress)
            }
            if job.finished() {
                self.job.take().unwrap().finish(&mut self.s["job"]);
                let job = &self.s["job"];
                if job["status"] == "Failed" {
                    let entry = json!({"message": "Export failed", "reason": job["error"],
                        "level": "error", "project": job["id"]});
                    self.write(entry);
                }
                self.list_exports();
                changed = true
            }
        }
        if let Some(cap) = &mut self.cap {
            if matches!(cap.child.try_wait(), Ok(Some(_))) {
                let _ = self.finish(false);
                changed = true
            } else {
                let before = self.s["offline"].clone();
                let lines: Vec<String> = cap.events.try_iter().collect();
                for line in lines {
                    if let Some(gap) = line.strip_prefix("GAP ") {
                        changed |= self.log_gap(gap).is_some();
                    } else if let Some(data) = line.strip_prefix("PORTS ") {
                        if let Ok(state) = serde_json::from_str::<V>(data) {
                            let ports = array(&state["active"]);
                            for (id, reason) in state["failed"].as_object().into_iter().flatten() {
                                let reason = reason.as_str().unwrap_or_default();
                                self.log.reasons.insert(id.clone(), reason.into());
                            }
                            // The router knows about these.
                            let wireless = |v: &V| {
                                v.as_str()
                                    .is_some_and(|id| id.starts_with(crate::bluetooth::PREFIX))
                            };
                            let mut offline: Vec<_> = array(&self.s["offline"])
                                .iter()
                                .filter(|v| {
                                    wireless(v) || !array(&self.s["recording"]["midi"]).contains(v)
                                })
                                .cloned()
                                .collect();
                            offline.extend(
                                array(&self.s["recording"]["midi"])
                                    .iter()
                                    .filter(|v| !ports.contains(v) && !wireless(v))
                                    .cloned(),
                            );
                            self.s["offline"] = json!(offline)
                        }
                    } else if let Some((n, state)) =
                        line.strip_prefix("SOURCE ").and_then(|v| v.split_once(' '))
                    {
                        if let Some(b) = array(&self.s["banks"])
                            .iter()
                            .find(|b| b["offset"] == n.parse::<u64>().unwrap_or(u64::MAX))
                        {
                            let name = b["name"].clone();
                            // A phone that is silent for a while is not a broken device.
                            if let Some(phone) = b["id"].as_str().and_then(cards::phone) {
                                self.silent.retain(|id| id != phone);
                                if state.starts_with("false") {
                                    self.silent.push(phone.into());
                                }
                                continue;
                            }
                            let list = self.s["offline"].as_array_mut().unwrap();
                            list.retain(|x| x != &name);
                            if let Some(reason) = state.strip_prefix("false") {
                                if let Some(name) = name.as_str() {
                                    let reason = match reason.trim_start() {
                                        "" => "Not connected",
                                        reason => reason,
                                    };
                                    self.log.reasons.insert(name.into(), reason.into());
                                }
                                list.push(name)
                            }
                        }
                    } else if matches!(line.as_str(), "CLICK_ERROR" | "MIDI_LOSS") {
                        if line == "CLICK_ERROR" {
                            self.s["click"] = false.into();
                        }
                        self.s["fault"] = line.into();
                        changed = true
                    }
                }
                changed |= before != self.s["offline"];
                if self.tick.elapsed().as_secs() >= 2 {
                    self.tick = Instant::now();
                    if let Err(e) = self.storage() {
                        eprintln!("{e}")
                    }
                    let s = &self.s;
                    notify(
                        &self.bus,
                        "storage.changed",
                        &json!({"clock":s["clock"],"storage":s["storage"],"used":s["used"],"ms":s["ms"],"periods":s["periods"],"resumes":s["resumes"]}),
                    );
                }
            }
        }
        changed |= self.watch();
        self.save_events(false);
        if changed {
            notify(&self.bus, "state.changed", &self.s)
        }
    }
    pub fn shutdown(&mut self) {
        // Without this line before the next start, the program or the power failed.
        self.log("LiveRex stopped".into());
        self.save_events(true);
        self.cap.take();
        if let Some(job) = self.job.take() {
            job.cancel();
            job.finish(&mut self.s["job"])
        }
    }
    fn finish(&mut self, requested: bool) -> Result<()> {
        let mut cap = self.cap.take().context("No active project")?;
        drop(cap.stdin.take());
        self.update_router();
        let status = cap.child.wait()?;
        let ok = status.success() && requested;
        let id = string(&self.s["projectId"])?.to_owned();
        // Ends once the reader has seen the end of the pipe.
        for line in cap.events.iter() {
            if let Some(gap) = line.strip_prefix("GAP ") {
                self.log_gap(gap);
            }
        }
        // A recorder that could still close the project has left its reason there.
        // One that was killed could not.
        if !ok && let Err(e) = archive::blame(&self.root, &id, &ending(status)) {
            eprintln!("Cannot save the reason for {id}: {e}");
        }
        let banks = array(&self.s["banks"])
            .iter()
            .filter(|b| array(&self.s["recording"]["inputs"]).contains(&b["name"]))
            .cloned()
            .collect();
        self.banks(banks, &[]);
        for key in [
            "channels", "markers", "resumes", "periods", "takes", "offline",
        ] {
            self.s[key] = json!([])
        }
        for key in ["click", "stopLocked", "resumed"] {
            self.s[key] = false.into()
        }
        for key in ["ms", "used", "beatOrigin", "dropouts"] {
            self.s[key] = 0.into()
        }
        self.clear_preview();
        self.s["projectId"] = V::Null;
        self.parts = self.default_layout()?;
        self.restore_tempo();
        self.draft()?;
        self.reload(&id)?;
        self.storage()?;
        if !ok {
            let reason = array(&self.s["archive"])
                .iter()
                .find(|p| p["id"] == id)
                .and_then(|p| p["reason"].as_str())
                .map_or_else(|| ending(status), str::to_owned);
            self.s["fault"] =
                format!("Capture stopped: {reason}. Recording does not continue by itself.").into();
            bail!("Capture stopped")
        }
        self.log(format!("Finished {id}"));
        Ok(())
    }
    fn start(&mut self, project: Option<&V>) -> Result<()> {
        ensure!(
            self.cap.is_none() && fs2::available_space(&self.root)? > 300000000,
            "Check the active project and disk"
        );
        if project.is_none() {
            self.refresh()?;
            ensure!(!array(&self.s["banks"]).is_empty(), "No audio input");
        }
        let mut cmd = command(env::current_exe()?);
        let mut tempo = json!({"metro":self.s["metro"],"bpm":self.s["bpm"],"click":false});
        let mut extra = json!(
            array(&self.s["banks"])
                .iter()
                .skip(1)
                .map(|d| json!([d["id"], d["count"]]))
                .collect::<Vec<_>>()
        );
        let mut inactive = json!([]);
        let mut midi = self.s["recording"]["midi"].clone();
        if let Some(p) = project {
            ensure!(
                p["available"] == true && p["incomplete"] == false,
                "Cannot resume project"
            );
            let id = string(&p["id"])?;
            archive::revoke(&self.root, id)?;
            cmd.arg("resume").arg(self.root.join(id));
            extra = p["secondary"].clone();
            inactive = p["inactive"].clone();
            midi = p["midi"].clone();
            if p["savedTempo"].is_object() {
                tempo = p["savedTempo"].clone();
                tempo["click"] = false.into()
            }
        } else {
            let parts = self.default_layout()?;
            if parts["$tempo"].is_object() {
                tempo = parts["$tempo"].clone();
            }
            let layout = templates::assemble(array(&self.s["banks"]), &parts, &[])?;
            cmd.env("LIVEREX_LAYOUT", layout.to_string())
                .env("LIVEREX_TEMPLATE", parts.to_string());
            cmd.arg("new")
                .arg(&self.root)
                .arg(string(&self.s["banks"][0]["id"])?)
                .arg(self.s["recording"]["bits"].to_string());
        }
        cmd.env("LIVEREX_METRO", tempo.to_string())
            .env("LIVEREX_INPUTS", extra.to_string())
            .env("LIVEREX_INACTIVE", inactive.to_string())
            .env("LIVEREX_MIDI", midi.to_string());
        let (mut cap, id) = Capture::start(cmd, self.bus.clone())?;
        let p = archive::read(&self.root, &id, &self.inputs)?;
        cap.base = (p["size"].as_f64().unwrap_or_default(), num(&p["duration"]));
        cap.frames
            .store(cap.base.1 * num(&p["rate"]) / 1000, Relaxed);
        self.fit_output(&mut tempo["metro"]);
        let continue_click =
            self.s["click"] == true && tempo["metro"] == self.s["metro"] && project.is_none();
        self.clear_preview();
        self.idle_output.take();
        self.s["click"] = false.into();
        self.cap = Some(cap);
        self.silent.clear();
        self.parts = p["template"].clone();
        let mut banks = array(&p["banks"]).to_vec();
        banks[0]["rate"] = p["rate"].clone();
        if project.is_some() {
            adopt(&mut self.inputs, &banks);
            self.s["devices"] = json!(device_choices(&mut self.inputs, &banks, None)?);
        }
        self.banks(banks, array(&inactive));
        self.s["archive"]
            .as_array_mut()
            .unwrap()
            .retain(|v| v["id"] != id);
        self.s["projectId"] = id.clone().into();
        self.s["recording"]["midi"] = midi;
        self.keep_ports();
        self.update_router();
        self.s["recording"]["bits"] = p["currentBits"].clone();
        self.s["fault"] = "".into();
        self.s["used"] = p["size"].clone();
        for k in ["takes", "markers", "resumes", "channels", "resumed"] {
            self.s[k] = p[k].clone()
        }
        self.s["periods"] = V::Array(
            array(&p["periods"])
                .iter()
                .filter(|v| v["device"] == p["device"])
                .cloned()
                .collect(),
        );
        for k in ["metro", "bpm"] {
            self.s[k] = tempo[k].clone()
        }
        if continue_click && let Err(e) = self.set_tempo("tempo.set", &json!({"click":true})) {
            self.s["fault"] = e.to_string().into();
        }
        self.log(format!(
            "{} {id}",
            if project.is_some() {
                "Resumed"
            } else {
                "Started"
            }
        ));
        Ok(())
    }
    fn clear_preview(&mut self) {
        self.preview_owner = None;
        self.s.as_object_mut().unwrap().remove("preview");
    }
    pub fn disconnect(&mut self, peer: SocketAddr) {
        if self.preview_owner == Some(peer) {
            if let Err(e) = self.cancel_preview(peer) {
                eprintln!("Cannot restore metronome: {e}");
            }
            self.update_time();
            notify(&self.bus, "state.changed", &self.s);
        }
    }
    fn cancel_preview(&mut self, peer: SocketAddr) -> Result<()> {
        if self.preview_owner == Some(peer) {
            let tempo = settings::tempo(&self.s, &self.outputs, "tempo.set", &json!({}))?;
            let result = self.play_tempo(&tempo, true);
            self.clear_preview();
            result?;
        }
        Ok(())
    }
    fn play_tempo(&mut self, tempo: &V, preview: bool) -> Result<()> {
        let current = self.s.get("preview").unwrap_or(&self.s);
        let old_bpm = current["bpm"].as_f64().unwrap_or_default();
        let continuous = self.s["click"] == true
            && tempo["click"] == true
            && ["signature", "division", "output", "first", "pair"]
                .iter()
                .all(|k| current["metro"][k] == tempo["metro"][k]);
        let kind = if preview { "preview" } else { "metro" };

        if continuous {
            let now = if let Some(cap) = &mut self.cap {
                let frame = cap.send(&format!("EVENT {kind}.mix {tempo}"))?;
                frame as f64 * 1000. / num(&self.s["recording"]["rate"]) as f64
            } else {
                let elapsed = self.idle_start.elapsed().as_secs_f64();
                self.clicks.update(tempo, elapsed)?;
                elapsed * 1000.
            };
            let origin = self.s["beatOrigin"].as_f64().unwrap_or_default();
            self.s["beatOrigin"] =
                crate::click::retime(origin, now, old_bpm, num(&tempo["bpm"]) as f64).into();
            return Ok(());
        }
        if let Some(cap) = &mut self.cap {
            let frame = cap.send(&format!("EVENT {kind} {tempo}"))?;
            self.s["beatOrigin"] = self.ms(frame).into();
        } else {
            self.idle_output.take();
            self.idle_output = match crate::click::start(&mut self.clicks, &tempo.to_string(), None)
            {
                Ok(stream) => stream,
                Err(e) => {
                    self.s["click"] = false.into();
                    self.s["fault"] = "CLICK_ERROR".into();
                    notify(&self.bus, "state.changed", &self.s);
                    return Err(e);
                }
            };
            self.idle_start = Instant::now();
            self.s["beatOrigin"] = 0.into();
        }
        Ok(())
    }
    fn set_tempo(&mut self, method: &str, p: &V) -> Result<()> {
        let tempo = settings::tempo(&self.s, &self.outputs, method, p)?;
        self.play_tempo(&tempo, false)?;
        self.clear_preview();
        if self.s["fault"] == "CLICK_ERROR" && tempo["click"] == true {
            self.s["fault"] = "".into();
        }
        for k in ["bpm", "click", "metro"] {
            self.s[k] = tempo[k].clone()
        }
        Ok(())
    }
    fn handle(&mut self, peer: SocketAddr, method: &str, p: &V) -> Result<()> {
        match method {
            "state.get" => {
                self.list_exports();
                return self.storage();
            }
            "metro.preview" => {
                if self.s["click"] == true {
                    let tempo = settings::tempo(&self.s, &self.outputs, "metro.set", p)?;
                    self.play_tempo(&tempo, true)?;
                    self.preview_owner = Some(peer);
                    self.s["preview"] = json!({"bpm":tempo["bpm"],"metro":tempo["metro"]});
                }
                return Ok(());
            }
            "metro.cancel" => return self.cancel_preview(peer),
            "tempo.set" | "metro.set" => return self.set_tempo(method, p),
            "template.gates" => return self.edit_draft(method, p),
            "template.label" => return self.edit_draft("channel.label", p),
            "template.gate" => {
                return self.edit_draft("channel.set", &json!({
                    "index":p["index"], "device":p["device"], "gate":p["gate"], "dynamics":p["dynamics"]
                }));
            }
            "template.link" => {
                return self.edit_draft(
                    "channel.set",
                    &json!({"index":p["index"],"partner":p["partner"],"device":p["device"]}),
                );
            }
            "template.save" | "template.apply" | "template.delete" | "template.default" => {
                return self.template(method, p);
            }
            "devices.list" => return self.refresh(),
            "bluetooth.search" | "bluetooth.connect" | "bluetooth.phone" | "bluetooth.rename"
            | "bluetooth.forget" => {
                return self.start_bluetooth(method, p);
            }
            "route.set" | "route.delete" => return self.set_route(method, p),
            "audio.route.set" | "audio.route.delete" => return self.set_audio_route(method, p),
            "clock.set" => return platform::set_time(string(&p["local"])?),
            "usb.list" | "usb.mkdir" | "usb.mount" | "usb.eject" => {
                return platform::usb(&mut self.s, method, p, &self.root, &self.exports);
            }
            "export.delete" => {
                let deleted = download::delete(&self.trash, &self.exports, string(&p["name"])?);
                self.list_exports();
                return deleted;
            }
            "export.cancel" => {
                ensure!(
                    self.job.is_some() && p["start"] == self.s["job"]["start"],
                    "No matching export"
                );
                self.job.as_ref().unwrap().cancel();
                return Ok(());
            }
            "recording.set" => {
                let bits = num(&p["bits"]);
                ensure!(matches!(bits, 16..=24 | 32), "Invalid precision");
                let devices = array(&self.s["devices"]);
                let device = devices
                    .iter()
                    .find(|d| d["id"] == p["device"])
                    .context("Invalid input")?;
                ensure!(
                    self.cap.is_some() || !is_phone(device),
                    "A phone cannot be the clock source"
                );
                let mut banks = vec![device.clone()];
                for (key, options) in [
                    ("secondary", devices),
                    ("midi", array(&self.s["midiPorts"])),
                ] {
                    if let Some(ids) = p.get(key) {
                        let ids = ids.as_array().context("Invalid selection")?;
                        for (i, id) in ids.iter().enumerate() {
                            ensure!(
                                !ids[..i].contains(id) && options.iter().any(|d| d["id"] == *id),
                                "Invalid device"
                            )
                        }
                    }
                }
                let more = array(&p["secondary"]);
                let ports = array(&p["midi"]);
                ensure!(!more.contains(&device["id"]), "Duplicate device");
                let mut inactive = vec![];
                if self.cap.is_some() {
                    ensure!(
                        self.s["projectId"] == p["projectId"]
                            && self.s["banks"][0]["id"] == device["id"],
                        "Check the project and clock source"
                    );
                    banks = array(&self.s["banks"]).to_vec()
                } else {
                    ensure!(p["projectId"].is_null(), "Capture ended")
                }
                for id in more {
                    if !banks.iter().any(|b| b["id"] == *id) {
                        banks.push(devices.iter().find(|d| d["id"] == *id).unwrap().clone())
                    }
                }
                if let Some(cap) = &mut self.cap {
                    let extra: Vec<_> = banks
                        .iter()
                        .skip(1)
                        .map(|d| json!([d["id"], d["count"]]))
                        .collect();
                    inactive = extra
                        .iter()
                        .filter(|v| !more.contains(&v[0]))
                        .map(|v| v[0].clone())
                        .collect();
                    let channels =
                        templates::assemble(&banks, &self.parts, array(&self.s["channels"]))?;
                    cap.send(&format!(
                        "CONFIG {}",
                        json!([bits, extra, inactive, ports, channels])
                    ))?;
                    self.s["channels"] = channels;
                    self.s["offline"].as_array_mut().unwrap().retain(|v| {
                        ports.contains(v)
                            || banks
                                .iter()
                                .any(|d| d["name"] == *v && !inactive.contains(&d["id"]))
                    });
                }
                self.banks(banks, &inactive);
                if self.cap.is_none() {
                    self.draft()?;
                }
                self.s["recording"]["bits"] = bits.into();
                self.s["recording"]["midi"] = json!(ports);
                self.update_router();
                return Ok(());
            }
            "project.start" => return self.start(None),
            "project.resume" | "project.recover" | "project.delete" | "layout.set"
            | "export.start" => {
                let id = string(&p["id"])?;
                let mut project = array(&self.s["archive"])
                    .iter()
                    .find(|v| v["id"] == id)
                    .context("Unknown project")?
                    .clone();
                ensure!(
                    self.job.is_none() || self.s["job"]["id"] != id,
                    "Wait for export"
                );
                if method == "project.recover" {
                    ensure!(
                        project["incomplete"] == true
                            && command(env::current_exe()?)
                                .arg("recover")
                                .arg(self.root.join(id))
                                .status()?
                                .success(),
                        "Recovery failed"
                    );
                    return self.reload(id);
                }
                ensure!(project["incomplete"] == false, "Project is open");
                if method == "project.resume" {
                    return self.start(Some(&project));
                }
                if method == "project.delete" {
                    return self.delete(id);
                }
                if method == "layout.set" {
                    let ch = settings::channels(&project, method, p)?;
                    archive::save(&self.root, id, "layout", &ch)?;
                    return self.reload(id);
                }
                ensure!(self.job.is_none(), "Export busy");
                let dest = if p["target"] == "usb" {
                    let path = platform::destination(&mut self.s, p)?;
                    project["destinationFs"] = array(&self.s["drives"])
                        .iter()
                        .find(|d| d["id"] == p["drive"])
                        .context("Drive unavailable")?["fs"]
                        .clone();
                    path
                } else {
                    ensure!(p["target"] == "disk", "Invalid target");
                    fs::create_dir_all(&self.exports)?;
                    self.exports.clone()
                };
                project["journal"] = self.s["journal"].clone();
                let (job, info) = export::start(&self.root, &dest, &mut project, p)?;
                self.job = Some(job);
                self.s["job"] = info;
                return self.reload(id);
            }
            _ => (),
        }
        let active = array(&self.s["takes"])
            .last()
            .is_some_and(|t| t["end"].is_null());
        let unlocked = self.s["stopLocked"] == false;
        let cap = self.cap.as_mut().context("No active project")?;
        match method {
            "stop.lock" => {
                ensure!(p["locked"].is_boolean(), "Invalid lock");
                self.s["stopLocked"] = p["locked"].clone()
            }
            "project.finish" => {
                ensure!(
                    p["id"] == self.s["projectId"] && unlocked && !active,
                    "Stop and unlock first"
                );
                return self.finish(true);
            }
            "take.start" => {
                ensure!(!active, "Take already active");
                let frame = cap.send("REC")?;
                let ms = self.ms(frame);
                self.s["takes"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"start":ms,"end":null}))
            }
            "take.stop" => {
                ensure!(active && unlocked, "Stop is locked or no take is active");
                let frame = cap.send("STOP")?;
                let ms = self.ms(frame);
                self.s["takes"].as_array_mut().unwrap().last_mut().unwrap()["end"] = ms.into()
            }
            "marker.add" => {
                let f = cap.send("EVENT marker.add null")?;
                let ms = self.ms(f);
                self.s["markers"].as_array_mut().unwrap().push(ms.into())
            }
            "channel.set" | "channel.label" | "gates.set" => {
                let channels = settings::channels(&self.s, method, p)?;
                let kind = if method == "channel.set" && p["arm"].is_boolean() {
                    "channel.arm"
                } else {
                    method
                };
                cap.send(&format!("EVENT {kind} {channels}"))?;
                self.s["channels"] = channels;
            }
            _ => bail!("Method not found"),
        }
        Ok(())
    }
    pub fn rpc(&mut self, peer: SocketAddr, body: &str) -> Option<V> {
        let error = |id: &V, code: i32, message: &str| {
            Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
        };
        let Ok(req) = serde_json::from_str::<V>(body) else {
            return error(&V::Null, -32700, "Parse error");
        };
        let id = &req["id"];
        if req["jsonrpc"] != "2.0"
            || !req["method"].is_string()
            || !(id.is_null() || id.is_number() || id.is_string())
        {
            return error(&V::Null, -32600, "Invalid request");
        }
        let method = req["method"].as_str().unwrap();
        let empty = json!({});
        let p = req.get("params").unwrap_or(&empty);
        if !p.is_object() {
            return error(id, -32602, "Invalid parameters");
        }
        if let Err(e) = self
            .handle(peer, method, p)
            .and_then(|_| self.remember(method, p))
        {
            if matches!(method, "metro.set" | "metro.preview") {
                self.disconnect(peer);
            }
            eprintln!("{method} {e}");
            return req.get("id").and_then(|id| {
                error(
                    id,
                    if e.to_string() == "Method not found" {
                        -32601
                    } else {
                        -32602
                    },
                    &e.to_string(),
                )
            });
        }
        self.update_time();
        self.watch();
        if method != "state.get" {
            notify(&self.bus, "state.changed", &self.s)
        }
        req.get("id")
            .map(|id| json!({"jsonrpc":"2.0","id":id,"result":self.s}))
    }
}

#[test]
fn alsa_capture_choices() -> Result<()> {
    let mut inputs = [
        ("default:CARD=Mixer", 2),
        ("sysdefault:CARD=Mixer", 2),
        ("front:CARD=Mixer,DEV=0", 18),
        ("hw:CARD=Mixer,DEV=0", 18),
        ("plughw:CARD=Mixer,DEV=0", 2),
        ("hw:CARD=Mixer,DEV=2", 2),
        ("hw:CARD=Other,DEV=0", 2),
    ]
    .map(|(id, count)| json!({"id":format!("alsa:{id}"),"name":"USB","count":count}));
    let choices = device_choices(&mut inputs, &[], None)?;
    assert_eq!(choices.len(), 3);
    assert_eq!(choices[0], inputs[2]);
    assert_eq!(choices[1]["name"], "USB 2");
    assert_eq!(choices[2]["name"], "USB 3");
    let saved = inputs[3].clone();
    assert_eq!(
        device_choices(&mut inputs, std::slice::from_ref(&saved), None)?[0],
        saved
    );
    Ok(())
}
