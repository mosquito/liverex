use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
const SCALE: u64 = 1_000_000;

fn estimate(done: u64, elapsed: f64) -> Option<u64> {
    if done >= SCALE {
        return Some(0);
    }
    if done == 0 || elapsed < 2.0 {
        return None;
    }
    Some((elapsed * (SCALE - done) as f64 / done as f64).ceil() as u64)
}

#[test]
fn transfer_time() {
    assert_eq!(estimate(0, 3.0), None);
    assert_eq!(estimate(100, 1.0), None);
    assert_eq!(estimate(250_000, 10.0), Some(30));
    assert_eq!(estimate(999_999, 10.0), Some(1));
    assert_eq!(estimate(SCALE, 1.0), Some(0));
}

pub struct Job {
    started: Instant,
    last_update: Option<u64>,
    cancel: Arc<AtomicBool>,
    millionths: Arc<AtomicU64>,
    worker: std::thread::JoinHandle<Result<PathBuf>>,
}
impl Job {
    pub fn progress(&mut self, info: &mut V) -> Option<V> {
        let elapsed = self.started.elapsed();
        let done = self.millionths.load(Relaxed);
        let percent = (done * 100 / SCALE).min(99);
        if self.last_update == Some(elapsed.as_secs())
            && info["progress"] == percent
            && done < SCALE
        {
            return None;
        }
        self.last_update = Some(elapsed.as_secs());
        let eta = json!(estimate(done, elapsed.as_secs_f64()));
        if info["progress"] == percent && info["eta"] == eta {
            return None;
        }
        info["progress"] = percent.into();
        info["eta"] = eta;
        Some(json!({"progress":percent,"eta":info["eta"],"start":info["start"]}))
    }
    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed)
    }
    pub fn finish(self, info: &mut V) {
        info["eta"] = V::Null;
        match self
            .worker
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Export failed")))
        {
            Ok(path) => {
                info["status"] = "Completed".into();
                info["progress"] = 100.into();
                info["path"] = json!(path)
            }
            Err(e) => {
                info["status"] = if self.cancel.load(Relaxed) {
                    "Canceled"
                } else {
                    "Failed"
                }
                .into();
                info["error"] = e.to_string().into()
            }
        }
    }
}
mod midi;
mod rpp;
mod stems;
struct Work {
    dir: PathBuf,
    out: PathBuf,
    project: V,
    options: V,
    cancel: Arc<AtomicBool>,
    millionths: Arc<AtomicU64>,
}
impl Work {
    fn advance(&self, done: u64, total: u64) {
        let fraction = u128::from(done) * u128::from(SCALE) / u128::from(total.max(1));
        self.millionths
            .store(fraction.min(SCALE.into()) as u64, Relaxed);
    }
    fn check(&self) -> Result<()> {
        ensure!(!self.cancel.load(Relaxed), "Canceled");
        Ok(())
    }
    fn write(&self, file: &str, bytes: &[u8]) -> Result<()> {
        use std::io::Write;
        let mut f = fs::File::create_new(self.out.join(file))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    }
    fn run(&self) -> Result<()> {
        use std::io::{Read, Write};
        let db = archive::db(&self.dir)?;
        let plan = Plan::new(&db, self)?;
        if self.options["format"] != "STEMS" {
            let mut files = plan
                .segments
                .iter()
                .map(|s| (&s.path, &s.target))
                .collect::<Vec<_>>();
            let name = "project.sqlite3".to_string();
            if self.options["format"] == "Copy" {
                files.push((&name, &name))
            }
            let mut buf = vec![0; 262144];
            let mut bytes = 0u64;
            let mut total = 0;
            for (source, _) in &files {
                total += self.dir.join(source).metadata()?.len();
            }
            for (source, target) in files {
                let dest = self.out.join(target);
                fs::create_dir_all(dest.parent().unwrap())?;
                let mut input = fs::File::open(self.dir.join(source))?;
                let mut output = fs::File::create_new(dest)?;
                loop {
                    self.check()?;
                    let n = input.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    output.write_all(&buf[..n])?;
                    bytes += n as u64;
                    self.advance(bytes, total)
                }
                output.sync_all()?;
            }
            if self.options["format"] == "Copy" {
                return Ok(());
            }
        } else {
            stems::write(self, &plan)?
        }
        let midi = midi::write(self, &plan, &db)?;
        if self.options["format"] == "RPP" {
            rpp::write(self, &plan, midi)?
        }
        self.check()
    }
}
pub fn start(root: &Path, dest: &Path, project: &mut V, p: &V) -> Result<(Job, V)> {
    let id = string(&project["id"])?;
    let format = string(&p["format"])?;
    let mut options = json!({"format":format});
    let mut duration = num(&project["duration"]);
    let mut bytes = project["size"].as_f64().unwrap_or_default() * 1e9;
    let mut max = num(&project["maxFile"]);
    if format == "STEMS" {
        let float = project["bits"] == 32;
        ensure!(
            p["raw"].is_boolean() && (p["codec"] == "WAV" || !float && p["codec"] == "FLAC"),
            "Invalid STEMS format"
        );
        if p["raw"] == false {
            duration = array(&project["takes"])
                .iter()
                .map(|t| num(&t["end"]).saturating_sub(num(&t["start"])))
                .sum()
        }
        options["raw"] = p["raw"].clone();
        options["codec"] = p["codec"].clone();
        for key in ["markers", "metronome"] {
            options[key] = p.get(key).cloned().unwrap_or(json!(false));
            ensure!(options[key].is_boolean(), "Invalid MIDI option")
        }
        let unit = duration * num(&project["rate"]) * (if float { 4 } else { 3 }) / 1000;
        bytes = (unit * array(&project["channels"]).len() as u64) as f64;
        max =
            unit * (if array(&project["channels"])
                .iter()
                .any(|c| !c["partner"].is_null())
            {
                2
            } else {
                1
            }) + 4096;
    } else {
        ensure!(
            (format == "RPP" || format == "Copy" && p["target"] == "usb")
                && p["markers"] != true
                && p["metronome"] != true,
            "Invalid export format"
        )
    }
    ensure!(
        duration > 0 && fs2::available_space(dest)? > bytes as u64 + 1048576,
        "Check the duration and disk space"
    );
    ensure!(
        p["target"] != "usb" || project["destinationFs"] != "FAT32" || max < u32::MAX as u64,
        "A file exceeds the FAT32 limit"
    );
    if format != "Copy" {
        let mut saved = project["exportOptions"].clone();
        saved
            .as_object_mut()
            .context("Invalid options")?
            .extend(options.as_object().unwrap().clone());
        if saved != project["exportOptions"] {
            archive::save(root, id, "export.options", &saved)?
        }
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let millionths = Arc::new(AtomicU64::default());
    let mut info = options.clone();
    info.as_object_mut().unwrap().extend(json!({"start":now(),"status":"Running","progress":0,"id":id,"duration":duration,"size":bytes/1e9,"target":p["target"],"drive":p["drive"],"folder":p["folder"]}).as_object().unwrap().clone());
    let staging = tempfile::Builder::new()
        .prefix(&format!("{id}-{format}-"))
        .tempdir_in(dest)?;
    let work = Work {
        dir: root.join(id),
        out: staging.path().to_owned(),
        project: project.clone(),
        options,
        cancel: cancel.clone(),
        millionths: millionths.clone(),
    };
    let started = Instant::now();
    let worker = std::thread::spawn(move || {
        work.run()?;
        Ok(staging.keep())
    });
    Ok((
        Job {
            started,
            last_update: None,
            cancel,
            millionths,
            worker,
        },
        info,
    ))
}
struct Segment {
    id: i64,
    device: String,
    path: String,
    target: String,
    start: i64,
    end: i64,
}
struct Event {
    frame: i64,
    kind: String,
    data: V,
}
struct Plan {
    frames: i64,
    rate: i64,
    segments: Vec<Segment>,
    events: Vec<Event>,
    takes: Vec<(i64, i64)>,
    spans: Vec<(i64, i64)>,
}
struct Track {
    left: usize,
    right: Option<usize>,
    name: String,
    preset: String,
}
impl Plan {
    fn new(db: &rusqlite::Connection, w: &Work) -> Result<Self> {
        let (frames, rate): (i64, i64) = db.query_row(
            "SELECT frames,rate FROM project WHERE status='finished'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut segments = db
            .prepare("SELECT id,device,path,start_frame,frame_count FROM segments ORDER BY id")?
            .query_map([], |r| {
                let start: i64 = r.get(3)?;
                let count: i64 = r.get(4)?;
                Ok(Segment {
                    id: r.get(0)?,
                    device: r.get(1)?,
                    path: r.get(2)?,
                    target: r.get(2)?,
                    start,
                    end: start.saturating_add(count),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut events = vec![];
        let mut rotations = vec![];
        if db.table_exists(None, "events")? {
            for item in db
                .prepare("SELECT frame,kind,data,segment FROM events ORDER BY frame,id")?
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                    ))
                })?
            {
                let (frame, kind, data, segment) = item?;
                if kind == "precision" {
                    rotations.push(segment.context("Missing segment")?)
                }
                events.push(Event {
                    frame,
                    kind,
                    data: serde_json::from_str(&data)?,
                })
            }
        }
        let mut end = frames;
        for s in segments.iter_mut().rev() {
            archive::media(&w.dir, &s.path)?;
            if s.device == w.project["device"] {
                if !rotations.contains(&s.id) {
                    end = s.start
                }
            } else {
                s.end = s.end.min(end)
            }
        }
        if w.options["format"] == "RPP" {
            let mut used: Vec<_> = segments
                .iter()
                .map(|s| s.path.split('/').nth(1).unwrap().to_lowercase())
                .collect();
            for bank in array(&w.project["banks"]) {
                let name = string(&bank["name"])?;
                if name == bank["id"] {
                    continue;
                }
                let base = liverex::project::folder_name(name);
                let mut folder = base.clone();
                let mut i = 2;
                while used.contains(&folder.to_lowercase()) {
                    folder = format!("{base}_{i}");
                    i += 1
                }
                used.push(folder.to_lowercase());
                for s in segments.iter_mut().filter(|s| s.device == bank["id"]) {
                    if s.path
                        .strip_prefix("media/input-")
                        .and_then(|v| v.split_once('/'))
                        .is_some_and(|(n, _)| n.parse::<u16>().is_ok())
                    {
                        s.target = format!("media/{folder}/{}", s.path.rsplit('/').next().unwrap())
                    }
                }
            }
        }
        let takes = db
            .prepare("SELECT start_frame,end_frame FROM takes ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(i64, i64)>>>()?;
        let mut last = 0;
        for &(a, b) in &takes {
            ensure!(a >= last && b >= a && b <= frames, "Invalid take");
            last = b
        }
        let spans = if w.options["raw"] == true || w.options["format"] != "STEMS" {
            vec![(0, frames)]
        } else {
            takes.clone()
        };
        Ok(Self {
            frames,
            rate,
            segments,
            events,
            takes,
            spans,
        })
    }
    fn blocks(
        &self,
        bank: &V,
        raw: bool,
        mut write: impl FnMut(i64, i64, Option<&Segment>, &[bool]) -> Result<()>,
    ) -> Result<()> {
        let mut armed = vec![true; num(&bank["count"]) as usize];
        let offset = num(&bank["offset"]) as usize;
        let mut changes = self
            .events
            .iter()
            .filter(|e| !raw && matches!(e.kind.as_str(), "channel.set" | "channel.arm"))
            .peekable();
        let mut files = self
            .segments
            .iter()
            .filter(|s| s.device == bank["id"])
            .peekable();
        for &(mut pos, end) in if raw { &self.spans } else { &self.takes } {
            while pos < end {
                while let Some(e) = changes.next_if(|e| e.frame <= pos) {
                    for (i, a) in armed.iter_mut().enumerate() {
                        *a = e.data[offset + i]["arm"] != false
                    }
                }
                while files.next_if(|s| s.end <= pos).is_some() {}
                let mut next = end.min(changes.peek().map_or(end, |e| e.frame));
                let file = files.peek().copied().filter(|s| {
                    if s.start > pos {
                        next = next.min(s.start);
                        false
                    } else {
                        next = next.min(s.end);
                        true
                    }
                });
                write(pos, next - pos, file, &armed)?;
                pos = next;
            }
        }
        Ok(())
    }
}
fn tracks(project: &V, bank: &V) -> Result<Vec<Track>> {
    let offset = num(&bank["offset"]) as usize;
    let mut result = vec![];
    for i in 0..num(&bank["count"]) as usize {
        let c = &project["channels"][offset + i];
        if c["partner"]
            .as_u64()
            .is_some_and(|j| j < (offset + i) as u64)
        {
            continue;
        }
        let right = if c["partner"].is_null() {
            None
        } else {
            ensure!(
                c["partner"] == offset + i + 1 && i + 1 < (num(&bank["count"]) as usize),
                "Invalid channel pair"
            );
            Some(i + 1)
        };
        let label = if right.is_some() {
            &c["pairLabel"]
        } else {
            &c["label"]
        };
        let preset = string(&label["preset"])?.to_owned();
        let mut name = string(&label["custom"])?.to_owned();
        if name.is_empty() {
            let suffix = match string(&label["suffix"])? {
                "$NUM" if right.is_some() => format!("{}–{}", i + 1, i + 2),
                "$NUM" => (i + 1).to_string(),
                s => s.into(),
            };
            name = format!("{preset} {suffix}")
        }
        result.push(Track {
            left: i,
            right,
            name,
            preset,
        })
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn join_takes_and_keep_gaps_and_arm_changes() -> Result<()> {
        let plan = Plan {
            frames: 14,
            rate: 48000,
            segments: vec![Segment {
                id: 1,
                device: "aux".into(),
                path: "a".into(),
                target: "a".into(),
                start: 3,
                end: 12,
            }],
            events: vec![Event {
                frame: 5,
                kind: "channel.arm".into(),
                data: json!([{"arm":true},{"arm":false}]),
            }],
            takes: vec![(1, 6), (10, 14)],
            spans: vec![(0, 14)],
        };
        let bank = json!({"id":"aux","offset":1,"count":1});
        let mut blocks = vec![];
        plan.blocks(&bank, false, |pos, count, file, armed| {
            blocks.push((pos, count, file.is_some(), armed[0]));
            Ok(())
        })?;
        assert_eq!(
            blocks,
            [
                (1, 2, false, true),
                (3, 2, true, true),
                (5, 1, true, false),
                (10, 2, true, false),
                (12, 2, false, false)
            ]
        );
        let mut frames = 0;
        plan.blocks(&bank, true, |_, count, _, armed| {
            assert!(armed[0]);
            frames += count;
            Ok(())
        })?;
        assert_eq!(frames, 14);
        Ok(())
    }
}
