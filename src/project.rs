use crate::audio::{Format, Segment};
use crate::store::{self, MidiRow, Store};
use anyhow::{Result, ensure};
use chrono::{DateTime, Local};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const SCHEMA: &str = "
PRAGMA user_version=1;
CREATE TABLE project (
    id INTEGER PRIMARY KEY CHECK(id=1), device TEXT NOT NULL, channels INTEGER NOT NULL,
    rate INTEGER NOT NULL, bits INTEGER NOT NULL, frames INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL, error TEXT
);
CREATE TABLE segments (
    id INTEGER PRIMARY KEY, started TEXT NOT NULL, device TEXT NOT NULL,
    path TEXT NOT NULL UNIQUE, start_frame INTEGER NOT NULL, frame_count INTEGER
);
CREATE TABLE takes (
    id INTEGER PRIMARY KEY, segment INTEGER NOT NULL REFERENCES segments(id),
    start_frame INTEGER NOT NULL, end_frame INTEGER CHECK(end_frame>=start_frame)
);";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub device: String,
    pub format: Format,
}

pub(crate) fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path.join("project.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(version == 1, "Unsupported project format");
    Ok(db)
}

pub fn settings(path: &Path) -> Result<Settings> {
    let db = open(path)?;
    let config = db.query_row(
        "SELECT device,channels,rate,bits FROM project WHERE id=1",
        [],
        |r| {
            Ok(Settings {
                device: r.get(0)?,
                format: Format {
                    channels: r.get(1)?,
                    rate: r.get(2)?,
                    bits: r.get(3)?,
                },
            })
        },
    )?;
    config.format.validate()?;
    Ok(config)
}

pub(crate) fn stamp() -> String {
    stamp_at(Local::now())
}

pub(crate) fn stamp_at(time: DateTime<Local>) -> String {
    time.format("%Y-%m-%d_%H-%M-%S").to_string()
}

pub fn folder_name(name: &str) -> String {
    let mut folder: String = name
        .trim()
        .chars()
        .take(48)
        .map(|c| match c {
            '/' | '\\' => '-',
            '-' | '_' => c,
            _ if c.is_alphanumeric() => c,
            _ => '_',
        })
        .collect();
    if folder.is_empty() {
        return "Device".into();
    }
    let upper = folder.to_uppercase();
    if matches!(upper.as_str(), "AUX" | "NUL" | "CON" | "PRN")
        || (upper.starts_with("COM") || upper.starts_with("LPT")) && upper.chars().count() == 4
    {
        folder.push('_');
    }
    folder
}

/// The folder each known device already records to.
pub(crate) fn folders(db: &Connection) -> Result<Vec<(String, String)>> {
    let mut query =
        db.prepare("SELECT device, min(path) FROM segments GROUP BY device ORDER BY min(id)")?;
    let mut rows = query.query([])?;
    let mut used = Vec::new();
    while let Some(row) = rows.next()? {
        let path: String = row.get(1)?;
        let folder = path.split('/').nth(1).unwrap_or_default();
        ensure!(
            !folder.is_empty()
                && folder
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')),
            "Invalid device folder"
        );
        used.push((row.get(0)?, folder.to_owned()));
    }
    Ok(used)
}

pub(crate) fn assign_folder(used: &mut Vec<(String, String)>, device: &str, name: &str) -> String {
    if let Some((_, folder)) = used.iter().find(|(d, _)| d == device) {
        return folder.clone();
    }
    let base = folder_name(name);
    let mut folder = base.clone();
    let mut n = 1;
    while used
        .iter()
        .any(|(_, f)| f.to_lowercase() == folder.to_lowercase())
    {
        n += 1;
        folder = format!("{base}_{n}");
    }
    used.push((device.to_owned(), folder.clone()));
    folder
}

pub(crate) fn create_segment(
    path: &Path,
    now: &str,
    folder: &str,
    format: Format,
) -> Result<(Segment, String)> {
    fs::create_dir_all(path.join("media").join(folder))?;
    let mut suffix = String::new();
    let mut index = 0;
    let (segment, relative) = loop {
        let relative = format!("media/{folder}/multitrack-{now}{suffix}.wv");
        match Segment::create(&path.join(&relative), format) {
            Ok(s) => break (s, relative),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == ErrorKind::AlreadyExists) =>
            {
                index += 1;
                suffix = format!("_{index}");
            }
            Err(e) => return Err(e),
        }
    };
    Ok((segment, relative))
}

pub struct Project {
    store: Store,
    // Ends the database thread before the lock below is released.
    owner: store::Owner,
    path: PathBuf,
    device: String,
    format: Format,
    layout: Option<String>,
    segment: Segment,
    gates: crate::gate::Bank,
    id: i64,
    /// First frame of the current media file.
    start: u64,
    /// First frame of this capture session. MIDI offsets count from here, no
    /// matter how many files the session has gone through since.
    session: u64,
    /// Media files of this session, by first frame.
    files: Vec<(u64, i64)>,
    take: Option<i64>,
    _lock: fs::File,
}

impl Project {
    pub fn create(root: &Path, config: &Settings) -> Result<Self> {
        Self::create_named(root, config, &config.device)
    }

    pub fn create_named(root: &Path, config: &Settings, name: &str) -> Result<Self> {
        let now = stamp();
        config.format.validate()?;
        ensure!(!config.device.is_empty(), "Missing device ID");
        fs::create_dir_all(root)?;
        let path = root.join(&now);
        fs::create_dir(&path)?;
        let db = Connection::open(path.join("project.sqlite3"))?;
        db.execute_batch(SCHEMA)?;
        let f = config.format;
        db.execute(
            "INSERT INTO project (id,device,channels,rate,bits,status) VALUES(1,?1,?2,?3,?4,'new')",
            params![config.device, f.channels, f.rate, f.bits],
        )?;
        Self::begin(path, db, config, "new", name)
    }

    pub fn resume(path: &Path) -> Result<Self> {
        let config = settings(path)?;
        Self::begin(
            path.to_owned(),
            open(path)?,
            &config,
            "finished",
            &config.device,
        )
    }

    fn begin(
        path: PathBuf,
        mut db: Connection,
        config: &Settings,
        status: &str,
        name: &str,
    ) -> Result<Self> {
        let lock = crate::recovery::lock(&path)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            tx.execute(
                "UPDATE project SET status='active' WHERE id=1 AND status=?1",
                [status]
            )? == 1,
            "The project is open or incomplete"
        );
        tx.execute_batch(include_str!("events.sql"))?;
        let mut gates = crate::gate::Bank::new(config.format);
        let layout = tx.query_row("SELECT data FROM events WHERE kind IN ('channel.label','channel.set','channel.arm','gates.set','layout') ORDER BY id DESC LIMIT 1",[],|r|r.get::<_,String>(0)).optional()?;
        if let Some(data) = &layout {
            gates.configure(data)?;
        }
        let start: i64 = tx.query_row("SELECT frames FROM project WHERE id=1", [], |r| r.get(0))?;
        let start = u64::try_from(start)?;
        tx.commit()?;
        let (store, owner) = store::start(db, &path, start)?;
        let (id, segment) = store.open(name, &config.device, config.format, start)?;
        if status == "finished" {
            // Its time is that of the segment, which follows the clock.
            store.event(Some(id), start, "marker.add", r#"{"resume":true}"#)?;
        }
        store.check()?;
        Ok(Self {
            store,
            owner,
            path,
            device: config.device.clone(),
            format: config.format,
            layout,
            segment,
            gates,
            id,
            start,
            session: start,
            files: vec![(start, id)],
            take: None,
            _lock: lock,
        })
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn frame(&self) -> u64 {
        self.start + self.segment.frames() + self.gates.buffered()
    }
    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        self.gates.write(&mut self.segment, samples, false)?;
        self.store.position(self.frame());
        Ok(())
    }

    pub fn event(&mut self, kind: &str, data: &str) -> Result<()> {
        self.event_at(self.frame(), kind, data)
    }

    /// An event anywhere on the timeline. New gates still apply from the frame
    /// being written.
    pub fn event_at(&mut self, frame: u64, kind: &str, data: &str) -> Result<()> {
        if matches!(kind, "channel.set" | "gates.set") {
            self.gates.write(&mut self.segment, &[], true)?;
            self.gates.configure(data)?;
        }
        self.store.event(Some(self.id), frame, kind, data)?;
        Ok(())
    }

    /// Stores MIDI by its offset from the start of the session.
    pub fn midi(&mut self, events: impl Iterator<Item = (u64, String, Vec<u8>)>) -> Result<()> {
        let rows = events
            .map(|(offset, port, message)| {
                let frame = self.session + offset;
                // A message can wait in its queue while the media file changes.
                let file = self.files.iter().rev().find(|(start, _)| *start <= frame);
                MidiRow {
                    segment: file.map_or(self.id, |f| f.1),
                    frame,
                    port,
                    message,
                }
            })
            .collect();
        self.store.midi(rows)
    }

    /// Frames recorded in this session.
    pub fn elapsed(&self) -> u64 {
        self.frame() - self.session
    }

    /// Waits until everything recorded so far is durable. Capture itself never
    /// calls this: the store syncs on its own.
    pub fn checkpoint(&mut self) -> Result<u64> {
        self.store.check()?;
        Ok(self.store.space())
    }

    pub fn change_precision(&mut self, bits: u8) -> Result<()> {
        if bits == self.format.bits {
            return Ok(());
        }
        let format = Format {
            bits,
            ..self.format
        };
        format.validate()?;
        self.gates.write(&mut self.segment, &[], true)?;
        let end = self.frame();
        let (id, next) = self.store.open(&self.device, &self.device, format, end)?;
        let count = std::mem::replace(&mut self.segment, next).close();
        let old = std::mem::replace(&mut self.id, id);
        self.format = format;
        self.start = end;
        self.files.push((end, id));
        self.store.close(old, count.as_ref().ok().copied())?;
        self.store.precision(bits)?;
        self.store
            .event(Some(id), end, "precision", &bits.to_string())?;
        count.map(|_| ())
    }

    pub fn add_input(
        &self,
        name: &str,
        device: &str,
        format: Format,
        start: u64,
    ) -> Result<(i64, Segment)> {
        self.store.open(name, device, format, start)
    }
    pub fn close_input(&self, id: i64, frames: u64) -> Result<()> {
        self.store.close(id, Some(frames))
    }
    /// The channel layout the project was opened with.
    pub fn layout(&self) -> Option<String> {
        self.layout.clone()
    }

    pub fn rec(&mut self) -> Result<()> {
        self.rec_at(self.frame())
    }

    pub fn rec_at(&mut self, frame: u64) -> Result<()> {
        ensure!(self.take.is_none(), "A take is already open");
        self.take = Some(self.store.take_start(self.id, frame)?);
        Ok(())
    }

    pub fn stop(&mut self) -> Result<()> {
        self.stop_at(self.frame())
    }

    pub fn stop_at(&mut self, frame: u64) -> Result<()> {
        let take = self.take.ok_or_else(|| anyhow::anyhow!("No open take"))?;
        self.store.take_end(take, frame)?;
        self.take = None;
        Ok(())
    }

    /// Closes the project whatever state it is in, so that a failure still
    /// leaves every complete block on record.
    pub fn finish(mut self, failure: Option<&str>) -> Result<()> {
        let mut closing = self.gates.write(&mut self.segment, &[], true);
        let end = self.frame();
        if let Some(take) = self.take.take() {
            closing = closing.and(self.store.take_end(take, end));
        }
        let count = self.segment.close();
        closing = closing
            .and(self.store.close(self.id, count.as_ref().ok().copied()))
            .and(count.map(|_| ()));
        let reason = failure
            .map(str::to_owned)
            .or_else(|| closing.as_ref().err().map(|e| e.to_string()));
        self.owner.finish(end, reason)?;
        if failure.is_none() { closing } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavpack::WavpackReader;
    fn config() -> Settings {
        Settings {
            device: "usb:test/../../name".into(),
            format: Format {
                channels: 2,
                rate: 48000,
                bits: 32,
            },
        }
    }
    #[test]
    fn continuous_takes_and_resume() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut p = Project::create(dir.path(), &config())?;
        let path = p.path().to_owned();
        assert!(Project::resume(&path).is_err());
        assert!(p.stop().is_err());
        let samples: Vec<_> = (1..=14).map(|i| i as f32 / 16.).collect();
        p.write(&samples[..2])?;
        p.rec()?;
        assert!(p.rec().is_err());
        p.midi(
            ["A", "B"]
                .into_iter()
                .map(|port| (1, port.into(), vec![0xb0, 0, 0])),
        )?;
        p.event("marker.add", "null")?;
        p.event("channel.set", r#"[{"arm":false},{}]"#)?;
        p.event("marker.add", "null")?;
        p.write(&samples[2..6])?;
        p.stop()?;
        p.write(&samples[6..8])?;
        p.rec()?;
        p.write(&samples[8..12])?;
        p.stop()?;
        p.write(&samples[12..])?;
        p.finish(None)?;
        assert_eq!(settings(&path)?, config());
        let db = open(&path)?;
        let file: String = db.query_row("SELECT path FROM segments", [], |r| r.get(0))?;
        let mut p = Project::begin(path.clone(), open(&path)?, &config(), "finished", "test")?;
        assert_eq!(p.frame(), 7);
        p.rec()?;
        p.write(&samples[..4])?;
        p.stop()?;
        p.finish(None)?;
        let events = db
            .prepare("SELECT frame,kind FROM events ORDER BY id")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(
            events,
            [
                (1, "marker.add".into()),
                (1, "channel.set".into()),
                (1, "marker.add".into()),
                (7, "marker.add".into())
            ]
        );
        assert_eq!(db.query_row("SELECT group_concat(port) FROM midi WHERE frame=1 AND segment=1 AND message=x'b00000'",[],|r|r.get::<_,String>(0))?,"A,B");
        let takes = db
            .prepare("SELECT start_frame,end_frame FROM takes ORDER BY id")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(takes, [(1, 3), (4, 6), (7, 9)]);
        let second: String = db.query_row(
            "SELECT path FROM segments WHERE start_frame=7 AND frame_count=2",
            [],
            |r| r.get(0),
        )?;
        assert_ne!(second, file);
        for (f, n) in [(file, 7), (second, 2)] {
            let mut reader = WavpackReader::open(path.join(f))?.build()?;
            let mut buf = [0; 14];
            assert_eq!(reader.unpack_samples(&mut buf)?, n);
            for (s, v) in samples.iter().zip(buf).take(n as usize * 2) {
                assert_eq!(s.to_bits(), v as u32);
            }
        }
        Ok(())
    }
    #[test]
    fn reconnect_secondary_without_splitting_master() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut settings = config();
        settings.format.channels = 18;
        settings.device = "XR18".into();
        let mut project = Project::create_named(dir.path(), &settings, "X18/XR18")?;
        let path = project.path().to_owned();
        let other = Format {
            channels: 8,
            ..settings.format
        };
        project.rec()?;
        for start in [0, 20, 40] {
            let (id, mut file) = project.add_input("Zoom R16", "R16", other, start)?;
            file.write(&[0.125; 80])?;
            project.close_input(id, file.finish()?)?;
            project.write(&[0.25; 360])?;
        }
        project.finish(None)?;
        let db = open(&path)?;
        let rows = db
            .prepare("SELECT device,start_frame,frame_count,path FROM segments ORDER BY id")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(rows.len(), 4);
        assert!(rows[0].3.starts_with("media/X18-XR18/"));
        assert!(rows[1..].iter().all(|r| r.3.starts_with("media/Zoom_R16/")));
        let mut used = folders(&db)?;
        assert_eq!(assign_folder(&mut used, "R16", "Renamed"), "Zoom_R16");
        assert_eq!(assign_folder(&mut used, "other", "zoom R16"), "zoom_R16_2");
        assert_eq!(folder_name("AUX"), "AUX_");
        for (i, (device, start, count, file)) in rows.into_iter().enumerate() {
            let expected = if i == 0 {
                ("XR18", 0, 60)
            } else {
                ("R16", (i as i64 - 1) * 20, 10)
            };
            assert_eq!((device.as_str(), start, count), expected);
            let mut reader = WavpackReader::open(path.join(file))?.build()?;
            assert_eq!(i64::from(reader.unpack_samples(&mut vec![0; 1440])?), count);
        }
        Ok(())
    }

    #[test]
    fn failed_capture_is_not_resumable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut p = Project::create(dir.path(), &config())?;
        let path = p.path().to_owned();
        p.write(&[0.1, 0.2])?;
        p.finish(Some("Input lost"))?;
        assert!(Project::resume(&path).is_err());
        Ok(())
    }

    #[test]
    fn midi_keeps_its_frame_through_precision_changes_and_resume() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut p = Project::create(dir.path(), &config())?;
        let path = p.path().to_owned();
        let n = usize::from(config().format.channels);
        let note = |offset: u64| (offset, "keys".to_owned(), vec![0x90, 60, 100]);
        p.write(&vec![0.1; n * 48_000])?;
        p.change_precision(20)?;
        p.write(&vec![0.1; n * 4096])?;
        p.change_precision(16)?;
        p.write(&vec![0.1; n * 904])?;
        // The queue still holds messages from every file so far.
        p.midi([note(47_999), note(48_000), note(52_095), note(52_096)].into_iter())?;
        p.finish(None)?;
        let mut p = Project::resume(&path)?;
        p.write(&vec![0.1; n * 1000])?;
        p.change_precision(24)?;
        p.write(&vec![0.1; n * 1000])?;
        p.midi([note(10), note(1500)].into_iter())?;
        p.finish(None)?;
        let db = open(&path)?;
        let rows: Vec<(i64, i64)> = db
            .prepare("SELECT frame,segment FROM midi ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        assert_eq!(
            rows,
            [
                (47_999, 1),
                (48_000, 2),
                (52_095, 2),
                (52_096, 3),
                (53_010, 4),
                (54_500, 5)
            ]
        );
        Ok(())
    }
}
