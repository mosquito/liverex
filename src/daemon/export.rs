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
mod log;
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
        let mut media = None;
        if self.options["format"] == "STEMS" {
            stems::write(
                self,
                &plan,
                "",
                string(&self.options["codec"])?,
                self.options["raw"] == true,
            )?;
        } else if self.options["format"] == "RPP"
            && let Some(codec) = self.options["media"].as_str().filter(|c| *c != ORIGINAL)
        {
            // The whole session, so that an item can be pulled open in REAPER.
            media = Some(stems::write(self, &plan, "media/", codec, true)?);
        } else {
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
        }
        if self.options["events"] != false {
            plan.dropouts(self)?;
            if self.options["format"] == "STEMS" {
                let text = log::lines(self, &log::entries(self, &plan)?)?.join("\n") + "\n";
                self.write("events.txt", text.as_bytes())?
            }
        }
        let midi = midi::write(self, &plan, &db)?;
        if self.options["format"] == "RPP" {
            rpp::write(self, &plan, midi, media)?
        }
        self.check()
    }
}
/// The files of the recording as they are, in a REAPER project.
const ORIGINAL: &str = "WavPack";
/// What a lossy file may take for each of its channels, in kbit/s.
const BITRATES: [u64; 5] = [64, 96, 128, 192, 256];

/// Checks an audio format that was asked for and says whether it is lossy.
fn check_codec(codec: &V, float: bool, bitrate: &V) -> Result<bool> {
    let codec = codec.as_str().unwrap_or_default();
    let lossy = matches!(codec, "Opus" | "Vorbis" | "AAC");
    ensure!(
        codec == "WAV" || lossy || !float && matches!(codec, "FLAC" | "ALAC"),
        "Invalid audio format"
    );
    // Vorbis has no more than 240 for one channel.
    ensure!(
        !lossy
            || bitrate
                .as_u64()
                .is_some_and(|b| BITRATES.contains(&b) && (codec != "Vorbis" || b < 256)),
        "Invalid bitrate"
    );
    Ok(lossy)
}

pub fn start(root: &Path, dest: &Path, project: &mut V, p: &V) -> Result<(Job, V)> {
    let id = string(&project["id"])?;
    let format = string(&p["format"])?;
    let mut options = json!({"format":format});
    let mut duration = num(&project["duration"]);
    let mut bytes = project["size"].as_f64().unwrap_or_default() * 1e9;
    let mut max = num(&project["maxFile"]);
    let encoded = match format {
        "STEMS" => Some(&p["codec"]),
        "RPP" => Some(&p["media"]).filter(|m| !m.is_null() && **m != ORIGINAL),
        _ => None,
    };
    if format == "RPP" {
        options["media"] = encoded.cloned().unwrap_or(ORIGINAL.into());
    }
    if let Some(codec) = encoded {
        let float = project["bits"] == 32;
        let lossy = check_codec(codec, float, &p["bitrate"])?;
        if lossy {
            options["bitrate"] = p["bitrate"].clone();
        }
        if format == "RPP" {
            ensure!(*codec != "WAV" && *codec != "AAC", "Invalid audio format");
        } else {
            ensure!(p["raw"].is_boolean(), "Invalid STEMS format");
            options["raw"] = p["raw"].clone();
            options["codec"] = codec.clone();
            options["metronome"] = p.get("metronome").cloned().unwrap_or(json!(false));
            ensure!(options["metronome"].is_boolean(), "Invalid MIDI option")
        }
        if options["raw"] == false {
            duration = array(&project["takes"])
                .iter()
                .map(|t| num(&t["end"]).saturating_sub(num(&t["start"])))
                .sum()
        }
        let unit = if lossy {
            // The bitrate is an average, and loud music takes more.
            duration * num(&p["bitrate"]) * 3 / 20
        } else {
            duration * num(&project["rate"]) * (if float { 4 } else { 3 }) / 1000
        };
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
    }
    if format != "STEMS" {
        ensure!(
            (format == "RPP" || format == "Copy" && p["target"] == "usb") && p["metronome"] != true,
            "Invalid export format"
        )
    }
    if format != "Copy" {
        for key in ["events", "markers"] {
            options[key] = p.get(key).cloned().unwrap_or(json!(true));
            ensure!(options[key].is_boolean(), "Invalid export option")
        }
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
        // The dot goes when the export is complete.
        .prefix(&format!(".{id}-{format}-"))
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
        give_way();
        work.run()?;
        let hidden = staging.path().to_owned();
        let name = hidden.file_name().unwrap().to_string_lossy();
        let done = hidden.with_file_name(name.trim_start_matches('.'));
        fs::rename(&hidden, &done)?;
        let _ = staging.keep();
        Ok(done)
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
    started: String,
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
            .prepare(
                "SELECT id,device,path,start_frame,frame_count,started FROM segments ORDER BY id",
            )?
            .query_map([], |r| {
                let start: i64 = r.get(3)?;
                let count: i64 = r.get(4)?;
                Ok(Segment {
                    id: r.get(0)?,
                    device: r.get(1)?,
                    path: r.get(2)?,
                    target: r.get(2)?,
                    started: r.get(5)?,
                    start,
                    end: start.saturating_add(count),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut events = vec![];
        let mut rotations = vec![];
        if db.table_exists(None, "events")? {
            for item in db
                .prepare("SELECT frame,kind,data,segment,(SELECT started FROM segments WHERE id=segment) FROM events ORDER BY frame,id")?
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                })?
            {
                let (frame, kind, data, segment, started) = item?;
                if kind == "precision" {
                    rotations.push(segment.context("Missing segment")?)
                }
                let mut data = serde_json::from_str(&data)?;
                let mut kind = kind;
                if let Some(mut gap) = archive::gap(&kind, &data) {
                    if let Some(bank) = array(&w.project["banks"])
                        .iter()
                        .find(|b| b["id"] == gap["source"])
                    {
                        gap["source"] = bank["name"].clone()
                    }
                    kind = "gap".into();
                    data = gap;
                } else if kind == "marker.add" && archive::resume(&data) {
                    kind = "resume".into();
                    data = started.into();
                }
                events.push(Event { frame, kind, data })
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
    fn gaps(&self) -> impl Iterator<Item = &Event> {
        self.events.iter().filter(|e| e.kind == "gap")
    }

    /// Markers of the recorder itself: dropouts, and where the project was resumed.
    fn notes(&self) -> impl Iterator<Item = (&Event, String)> {
        let resumed = |e: &Event| {
            let (date, time) = e.data.as_str().and_then(|s| s.split_once('_'))?;
            Some(format!("Resumed {date} {}", time.replace('-', ":")))
        };
        self.events
            .iter()
            .filter_map(move |e| match e.kind.as_str() {
                "gap" => Some((e, self.gap_label(e))),
                "resume" => Some((e, resumed(e).unwrap_or("Resumed".into()))),
                _ => None,
            })
    }

    /// The notes that this export shows as markers.
    fn marked(&self, w: &Work) -> impl Iterator<Item = (&Event, String)> {
        let events = w.options["events"] != false;
        self.notes().filter(move |_| events)
    }

    /// Where a place of the project is in the exported files, in seconds. One that
    /// began before a take still sounds in it.
    fn position(&self, frame: i64, length: i64) -> Option<f64> {
        let mut offset = 0;
        for &(a, b) in &self.spans {
            if frame < b && frame + length.max(1) > a {
                return Some((offset + (frame - a).max(0)) as f64 / self.rate as f64);
            }
            offset += b - a;
        }
        None
    }

    /// Name of a gap for a marker, so that it cannot pass for one of the user's.
    fn gap_label(&self, e: &Event) -> String {
        let source = e.data["source"].as_str().unwrap_or("input");
        let cause = e.data["cause"].as_str().unwrap_or("unknown");
        match e.data["frames"].as_i64() {
            Some(n) => format!(
                "Dropout {source} {cause} {:.1} ms",
                n as f64 * 1000. / self.rate as f64
            ),
            None => format!("Dropout {source} {cause}"),
        }
    }

    /// Every gap in full. `position` is where it is in the exported files, empty
    /// if it lies outside the takes that were exported.
    fn dropouts(&self, w: &Work) -> Result<()> {
        if self.gaps().next().is_none() {
            return Ok(());
        }
        let mut out = String::from(
            "position,project_frame,frames,estimated,uncertainty,source,cause,count\n",
        );
        for e in self.gaps() {
            let length = e.data["frames"].as_i64();
            let position = self
                .position(e.frame, length.unwrap_or(0))
                .map(|s| format!("{s:.6}"))
                .unwrap_or_default();
            let source = e.data["source"].as_str().unwrap_or("").replace('"', "\"\"");
            out.push_str(&format!(
                "{position},{},{},{},{},\"{source}\",{},{}\n",
                e.frame,
                length.map(|n| n.to_string()).unwrap_or_default(),
                e.data["estimated"] == true,
                num(&e.data["spread"]),
                e.data["cause"].as_str().unwrap_or("unknown"),
                num(&e.data["count"]).max(1),
            ));
        }
        w.write("dropouts.csv", out.as_bytes())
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
                started: String::new(),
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

    #[test]
    fn stems_open_a_recording_with_any_number_of_channels() -> Result<()> {
        use liverex::project::{Project, Settings};
        let root = tempfile::tempdir()?;
        let root = root.path().canonicalize()?;
        for channels in 1..=9_u16 {
            let format = liverex::audio::Format {
                channels,
                rate: 48000,
                bits: 24,
            };
            let device = "main".to_owned();
            let root = root.join(channels.to_string());
            let mut p = Project::create_named(&root, &Settings { device, format }, "Desk")?;
            let n = usize::from(channels);
            let layout = vec![include_str!("../channel.json"); n].join(",");
            p.event("gates.set", &format!("[{layout}]"))?;
            let value = |i: usize| (i % 60_000) as i32 * 100 - 3_000_000;
            let audio: Vec<_> = (0..5000 * n).map(|i| value(i) as f32 / 8388608.).collect();
            p.write(&audio)?;
            let dir = p.path().to_owned();
            p.finish(None)?;
            let id = dir.file_name().unwrap().to_str().unwrap();
            let devices = [json!({"id":"main","name":"Desk","rate":48000,"count":channels})];
            let out = tempfile::tempdir()?;
            Work {
                project: archive::read(&root, id, &devices)?,
                dir,
                out: out.path().to_owned(),
                options: json!({"format":"STEMS","codec":"WAV","raw":true,"events":false}),
                cancel: Default::default(),
                millionths: Default::default(),
            }
            .run()?;
            let mut files: Vec<_> = fs::read_dir(out.path())?
                .map(|f| Ok(f?.path()))
                .collect::<Result<_>>()?;
            files.sort();
            assert_eq!(files.len(), n);
            for (c, file) in files.iter().enumerate() {
                let sound: Vec<i32> = hound::WavReader::open(file)?
                    .into_samples()
                    .collect::<hound::Result<_>>()?;
                let expected: Vec<_> = (0..5000).map(|i| value(i * n + c)).collect();
                assert_eq!(sound.len(), 5000);
                // The gate opens during the first two milliseconds.
                assert!(sound[96..] == expected[96..], "channel {c} of {channels}");
            }
        }
        Ok(())
    }

    #[test]
    fn lossy_stems_keep_the_length_and_the_start() -> Result<()> {
        use liverex::project::{Project, Settings};
        let root = tempfile::tempdir()?;
        let root = root.path().canonicalize()?;
        for (rate, bits) in [(48000, 24), (44100, 32)] {
            let format = liverex::audio::Format {
                channels: 9,
                rate,
                bits,
            };
            let device = "main".to_owned();
            let mut p = Project::create_named(
                &root.join(rate.to_string()),
                &Settings { device, format },
                "Desk",
            )?;
            let layout = format!("[{}]", [include_str!("../channel.json"); 9].join(","));
            let mut layout: V = serde_json::from_str(&layout)?;
            layout[0]["pairLabel"] = layout[0]["label"].clone();
            layout[0]["partner"] = 1.into();
            layout[1]["partner"] = 0.into();
            for i in 0..9 {
                layout[i]["arm"] = true.into();
                layout[i]["gate"] = (-100).into();
            }
            p.event("gates.set", &layout.to_string())?;
            // A decaying hit at a known place, in a length no codec has frames for.
            let (frames, hit) = (rate as usize * 2 + 1234, rate as usize / 2);
            let mut audio = vec![0.; frames * 9];
            for (i, frame) in audio
                .as_chunks_mut::<9>()
                .0
                .iter_mut()
                .enumerate()
                .skip(hit)
            {
                let t = (i - hit) as f32 / rate as f32;
                frame.fill((-t * 20.).exp() * (t * 440. * std::f32::consts::TAU).cos() * 0.5);
            }
            for chunk in audio.chunks(480 * 9) {
                p.write(chunk)?;
            }
            let dir = p.path().to_owned();
            p.finish(None)?;
            let id = dir.file_name().unwrap().to_str().unwrap();
            let devices = [json!({"id":"main","name":"Desk","rate":rate,"count":9})];
            let project = archive::read(dir.parent().unwrap(), id, &devices)?;
            for (codec, ext) in [("Opus", "opus"), ("Vorbis", "ogg"), ("AAC", "m4a")] {
                if !stems::can_write(codec)? {
                    continue;
                }
                let out = tempfile::tempdir()?;
                Work {
                    dir: dir.clone(),
                    out: out.path().to_owned(),
                    project: project.clone(),
                    options: json!({"format":"STEMS","codec":codec,"bitrate":128,"raw":true,"events":false}),
                    cancel: Default::default(),
                    millionths: Default::default(),
                }
                .run()?;
                let files: Vec<_> = fs::read_dir(out.path())?
                    .map(|f| Ok(f?.path()))
                    .collect::<Result<_>>()?;
                assert_eq!(files.len(), 8);
                for file in files {
                    assert_eq!(file.extension().unwrap(), ext);
                    let sound = Command::new("ffmpeg")
                        .args(["-v", "error", "-i"])
                        .arg(&file)
                        .args(["-ac", "1", "-ar", &rate.to_string(), "-f", "f32le", "-"])
                        .output()?
                        .stdout;
                    let sound: Vec<_> = sound
                        .as_chunks()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes(*b))
                        .collect();
                    // Older versions of FFmpeg return the last AAC block in full.
                    let tail = if codec == "AAC" { 1023 } else { 1 };
                    assert!(
                        (frames - 1..=frames + tail).contains(&sound.len()),
                        "{codec} {rate} {}",
                        sound.len()
                    );
                    let match_at = |shift: usize| -> f32 {
                        (hit..hit + 4000)
                            .map(|i| audio[i * 9] * sound[i + shift - 50])
                            .sum()
                    };
                    let best = (0..=100).max_by(|a, b| match_at(*a).total_cmp(&match_at(*b)));
                    let shift = best.unwrap() as i64 - 50;
                    assert!(shift.abs() <= 1, "{codec} {rate} moved by {shift}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn rpp_can_use_a_file_for_each_track() -> Result<()> {
        use liverex::project::{Project, Settings};
        let root = tempfile::tempdir()?;
        let root = root.path().canonicalize()?;
        let format = liverex::audio::Format {
            channels: 9,
            rate: 48000,
            bits: 24,
        };
        let device = "main".to_owned();
        let mut p = Project::create_named(&root, &Settings { device, format }, "Desk")?;
        let mut layout: V = serde_json::from_str(&format!(
            "[{}]",
            [include_str!("../channel.json"); 9].join(",")
        ))?;
        layout[2]["pairLabel"] = json!({"preset":"Audio","suffix":"","custom":"Keys"});
        layout[2]["partner"] = 3.into();
        layout[3]["partner"] = 2.into();
        p.event("gates.set", &layout.to_string())?;
        // Each channel has its own tone, and it gets louder all the time.
        let audio: Vec<_> = (0..96_000 * 9)
            .map(|i| {
                let t = (i / 9) as f32 / 48000.;
                (t * 200. * (1 + i % 9) as f32 * std::f32::consts::TAU).sin() * 0.2 * (1. + t)
            })
            .collect();
        p.write(&audio)?;
        p.rec_at(24_000)?;
        layout[3]["arm"] = false.into();
        p.event_at(48_000, "channel.arm", &layout.to_string())?;
        layout[2]["arm"] = false.into();
        layout[3]["arm"] = true.into();
        p.event_at(60_000, "channel.arm", &layout.to_string())?;
        p.stop_at(72_000)?;
        let dir = p.path().to_owned();
        p.finish(None)?;
        let id = dir.file_name().unwrap().to_str().unwrap();
        let devices = [json!({"id":"main","name":"Desk","rate":48000,"count":9})];
        let mut project = archive::read(&root, id, &devices)?;
        for (media, ext, kind) in [
            ("FLAC", "flac", "FLAC"),
            ("ALAC", "m4a", "VIDEO"),
            ("Opus", "opus", "OPUS"),
            ("Vorbis", "ogg", "VORBIS"),
        ] {
            let out = tempfile::tempdir()?;
            let options =
                json!({"id":id,"format":"RPP","target":"disk","media":media,"bitrate":128});
            let (job, _) = start(&root, out.path(), &mut project, &options)?;
            let done = job.worker.join().unwrap();
            if !stems::can_write(media)? {
                let message = done.unwrap_err().to_string();
                assert!(message.contains("cannot write"), "{message}");
                assert_eq!(fs::read_dir(out.path())?.count(), 0);
                continue;
            }
            let path = done?;
            let rpp = fs::read_to_string(path.join("session.rpp"))?;
            assert_eq!(fs::read_dir(path.join("media"))?.count(), 8);
            // Seven mono tracks, and a pair with both sides, the left, the right.
            assert_eq!(rpp.matches(&format!("<SOURCE {kind}\n")).count(), 7 * 3 + 3);
            let pair = format!("FILE \"media/03 Keys.{ext}\"");
            let modes: Vec<_> = rpp
                .split("<ITEM")
                .filter(|item| item.contains(&pair))
                .map(|item| {
                    let line = |key| {
                        let mut lines = item.lines().map(str::trim);
                        lines.find(|l| l.starts_with(key)).unwrap().to_owned()
                    };
                    [line("SOFFS"), line("VOLPAN"), line("CHANMODE")]
                })
                .collect();
            assert_eq!(
                modes,
                [
                    ["SOFFS 0.5000000000", "VOLPAN 1 0 1 -1", "CHANMODE 0"],
                    ["SOFFS 1.0000000000", "VOLPAN 1 -1 1 -1", "CHANMODE 3"],
                    ["SOFFS 1.2500000000", "VOLPAN 1 1 1 -1", "CHANMODE 4"]
                ]
            );
        }
        for bad in [
            json!({"media":"MP3"}),
            json!({"media":"WAV"}),
            json!({"media":"Opus"}),
            json!({"media":"Vorbis","bitrate":256}),
        ] {
            let mut options = json!({"id":id,"format":"RPP","target":"disk"});
            options
                .as_object_mut()
                .unwrap()
                .extend(bad.as_object().unwrap().clone());
            assert!(start(&root, &root, &mut project, &options).is_err());
        }
        Ok(())
    }

    #[test]
    fn exports_name_every_dropout_apart_from_user_markers() -> Result<()> {
        use liverex::project::{Project, Settings};
        let root = tempfile::tempdir()?;
        // The server resolves its folder too. On macOS the temporary one is a link.
        let root = root.path().canonicalize()?;
        let format = liverex::audio::Format {
            channels: 1,
            rate: 48000,
            bits: 24,
        };
        let device = "main".to_owned();
        let mut p = Project::create(&root, &Settings { device, format })?;
        let layout = format!("[{}]", include_str!("../channel.json"));
        p.event("gates.set", &layout)?;
        p.write(&vec![0.25; 96_000])?;
        p.rec_at(48_000)?;
        p.stop_at(96_000)?;
        let long = "x".repeat(150);
        let gap = |source: &str, cause: &str, frames: Option<u64>, estimated: bool| {
            json!({"source":source,"cause":cause,"frames":frames,"estimated":estimated,"spread":7,"count":2})
                .to_string()
        };
        p.event_at(1000, "gap", &gap("main", "xrun", Some(4096), true))?;
        p.event_at(47_000, "gap", &gap(&long, "overflow", Some(4800), false))?;
        p.event_at(60_000, "marker.add", "null")?;
        p.event_at(70_000, "gap", &gap("main", "xrun", None, true))?;
        p.event_at(80_000, "marker.add", r#"{"dropout":3}"#)?;
        p.event_at(72_000, "marker.add", r#"{"resume":true}"#)?;
        p.event_at(
            48_000,
            "metro",
            r#"{"bpm":67,"click":true,"metro":{"signature":"7/8"}}"#,
        )?;
        let dir = p.path().to_owned();
        p.finish(None)?;
        let id = dir.file_name().unwrap().to_str().unwrap();
        let devices = [json!({"id":"main","name":"Desk","rate":48000,"count":1})];
        let project = archive::read(&root, id, &devices)?;
        assert_eq!(project["markers"], json!([1250]));
        assert_eq!(array(&project["gaps"]).len(), 4);
        assert_eq!(project["resumes"][0]["at"], 1500);
        let started = string(&project["periods"][0]["timestamp"])?;
        assert_eq!(project["resumes"][0]["timestamp"], started);
        let (date, time) = started.split_once('_').unwrap();
        let resumed = format!("Resumed {date} {}", time.replace('-', ":"));
        assert_eq!(
            project["gaps"][0],
            json!({"source":"Desk","cause":"xrun","start":21,"length":85,"estimated":true,"count":2})
        );
        let mut project = project;
        let at = now();
        project["journal"] = json!([
            {"message":format!("Finished {id}"),"project":null,"at":at + 2000},
            {"message":"Dropout Desk","gap":["x"],"project":id,"at":at},
            {"message":"No sound","reason":"Кабель \"A\"\n>\r\n|<TRACK","project":id,"at":at + 1000,"until":at + 1500},
            {"message":"Elsewhere","project":"2020-01-01_00-00-00","at":at},
            {"message":format!("Started {id}"),"project":id,"at":at},
        ]);
        let export = |format: &str, events: bool, markers: bool| -> Result<_> {
            let out = tempfile::tempdir()?;
            Work {
                dir: dir.clone(),
                out: out.path().to_owned(),
                project: project.clone(),
                options: json!({"format":format,"codec":"WAV","raw":false,"events":events,"markers":markers,"metronome":format == "STEMS"}),
                cancel: Default::default(),
                millionths: Default::default(),
            }
            .run()?;
            Ok(out)
        };
        for (events, markers) in [(false, false), (false, true), (true, false), (true, true)] {
            let out = export("RPP", events, markers)?;
            let file = |name: &str| out.path().join(name);
            let rpp = fs::read_to_string(file("session.rpp"))?;
            assert_eq!(rpp.contains("<NOTES"), events);
            assert_eq!(rpp.contains("\"Marker 1\""), markers);
            assert_eq!(rpp.contains("\"Dropout Desk xrun"), events && markers);
            assert_eq!(file("dropouts.csv").exists(), events);
            assert_eq!(rpp.contains("NAME \"Events\""), events);
            assert_eq!(
                rpp.matches("Dropout Desk xrun 85.3 ms\n").count(),
                2 * usize::from(events)
            );
            assert!(rpp.contains("Take 1") && rpp.contains("<TEMPOENVEX"));
            assert!(!file("events.txt").exists() && !file("markers.mid").exists());
            let out = export("STEMS", events, markers)?;
            let file = |name: &str| out.path().join(name);
            assert_eq!(file("events.txt").exists(), events);
            assert_eq!(file("dropouts.csv").exists(), events);
            assert_eq!(file("markers.mid").exists(), markers);
            assert!(file("metronome.mid").exists());
            if markers {
                let midi = fs::read(file("markers.mid"))?;
                let has = |s: &str| midi.windows(s.len()).any(|w| w == s.as_bytes());
                assert!(has("Marker 1") && has("Dropout") == events);
            }
            if events {
                let text = fs::read_to_string(file("events.txt"))?;
                let rows: Vec<_> = text.lines().skip(3).collect();
                assert_eq!(rows.len(), 8, "{text}");
                assert_eq!(rows.iter().filter(|r| r.contains("Dropout")).count(), 4);
                assert!(rows[7].ends_with("  Finished"));
                assert!(text.contains("  No sound. Кабель \"A\" > |<TRACK (until "));
                assert!(text.contains("0:00:00.458  Dropout Desk xrun\n"));
                assert!(!text.contains("Elsewhere"));
            }
        }
        for format in ["RPP", "STEMS"] {
            let out = export(format, true, true)?;
            let csv = fs::read_to_string(out.path().join("dropouts.csv"))?;
            let rows: Vec<_> = csv.lines().skip(1).collect();
            assert_eq!(rows.len(), 4);
            if format == "RPP" {
                assert_eq!(rows[0], "0.020833,1000,4096,true,7,\"Desk\",xrun,2");
                let rpp = fs::read_to_string(out.path().join("session.rpp"))?;
                assert!(rpp.contains("MARKER 2 1.2500000000 \"Marker 1\""));
                assert!(rpp.contains("MARKER 3 0.0208333333 \"Dropout Desk xrun 85.3 ms\""));
                assert!(!rpp.contains("Marker 2"));
                assert!(rpp.contains(&format!("1.5000000000 \"{resumed}\"")));
                assert!(
                    rpp.contains(
                        "    PT 0 120 1 262148 0 1\n    PT 1.0000000000 67 1 524295 0 1\n"
                    )
                );
            } else {
                // Before the take, and one that reaches into it.
                assert_eq!(rows[0], ",1000,4096,true,7,\"Desk\",xrun,2");
                assert!(rows[1].starts_with("0.000000,47000,4800,false"));
                assert_eq!(rows[2], "0.458333,70000,,true,7,\"Desk\",xrun,2");
                let midi = fs::read(out.path().join("markers.mid"))?;
                let has = |s: &str| midi.windows(s.len()).any(|w| w == s.as_bytes());
                assert!(has("Marker 1") && has("Dropout Desk xrun") && has(&resumed));
                let midi = fs::read(out.path().join("metronome.mid"))?;
                assert!(midi.windows(5).any(|w| w == [255, 88, 4, 7, 3]));
            }
        }
        Ok(())
    }
}
