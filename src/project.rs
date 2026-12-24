use crate::audio::{Format, Segment};
use anyhow::{Result, ensure};
use chrono::Local;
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

fn stamp() -> String {
    Local::now().format("%Y-%m-%d_%H-%M-%S").to_string()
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

fn media_folder(db: &Connection, device: &str, name: &str) -> Result<String> {
    let mut query = db.prepare("SELECT device, min(path) FROM segments GROUP BY device")?;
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
        if row.get::<_, String>(0)? == device {
            return Ok(folder.to_owned());
        }
        used.push(folder.to_lowercase());
    }
    let base = folder_name(name);
    let mut folder = base.clone();
    let mut n = 1;
    while used.contains(&folder.to_lowercase()) {
        n += 1;
        folder = format!("{base}_{n}");
    }
    Ok(folder)
}

fn create_segment(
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
    db: Connection,
    path: PathBuf,
    folder: String,
    segment: Segment,
    gates: crate::gate::Bank,
    id: i64,
    start: u64,
    take: Option<i64>,
    _lock: fs::File,
    prefix: crate::recovery::Prefix,
    reader: fs::File,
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
        Self::begin(path, db, config, &now, "new", name)
    }

    pub fn resume(path: &Path) -> Result<Self> {
        let config = settings(path)?;
        Self::begin(
            path.to_owned(),
            open(path)?,
            &config,
            &stamp(),
            "finished",
            &config.device,
        )
    }

    fn begin(
        path: PathBuf,
        mut db: Connection,
        config: &Settings,
        now: &str,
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
        if let Some(data)=tx.query_row("SELECT data FROM events WHERE kind IN ('channel.label','channel.set','channel.arm','gates.set','layout') ORDER BY id DESC LIMIT 1",[],|r|r.get::<_,String>(0)).optional()?{
            gates.configure(&data)?;
        }
        let start: i64 = tx.query_row("SELECT frames FROM project WHERE id=1", [], |r| r.get(0))?;
        let start = u64::try_from(start)?;
        let folder = media_folder(&tx, &config.device, name)?;
        let (segment, relative) = create_segment(&path, now, &folder, config.format)?;
        tx.execute(
            "INSERT INTO segments(started,device,path,start_frame) VALUES(?1,?2,?3,?4)",
            params![now, config.device, relative, i64::try_from(start)?],
        )?;
        let reader = fs::File::open(path.join(&relative))?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Self {
            db,
            path,
            folder,
            segment,
            gates,
            id,
            start,
            take: None,
            _lock: lock,
            prefix: Default::default(),
            reader,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn frame(&self) -> u64 {
        self.start + self.segment.frames() + self.gates.buffered()
    }
    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        self.gates.write(&mut self.segment, samples, false)
    }

    pub fn event(&mut self, kind: &str, data: &str) -> Result<()> {
        if matches!(kind, "channel.set" | "gates.set") {
            self.gates.write(&mut self.segment, &[], true)?;
            self.gates.configure(data)?;
        }
        self.db.execute(
            "INSERT INTO events(segment,frame,kind,data) VALUES(?1,?2,?3,?4)",
            params![self.id, i64::try_from(self.frame())?, kind, data],
        )?;
        Ok(())
    }

    pub fn midi(&mut self, events: impl Iterator<Item = (u64, String, Vec<u8>)>) -> Result<()> {
        let tx = self.db.transaction()?;
        {
            let mut insert =
                tx.prepare("INSERT INTO midi(segment,frame,port,message) VALUES(?1,?2,?3,?4)")?;
            for (offset, port, data) in events {
                insert.execute(params![
                    self.id,
                    i64::try_from(self.start + offset)?,
                    port,
                    data
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn checkpoint(&mut self) -> Result<u64> {
        self.prefix.scan(&mut self.reader)?;
        let frame = i64::try_from(self.frame())?;
        let tx = self.db.transaction()?;
        tx.execute("UPDATE project SET frames=?1", [frame])?;
        tx.execute(
            "UPDATE segments SET frame_count=?1 WHERE id=?2",
            params![i64::try_from(self.prefix.frames)?, self.id],
        )?;
        tx.commit()?;
        Ok(fs2::available_space(&self.path)?)
    }

    pub fn change_precision(&mut self, bits: u8) -> Result<()> {
        let mut cfg = settings(&self.path)?;
        if bits == cfg.format.bits {
            return Ok(());
        }
        cfg.format.bits = bits;
        cfg.format.validate()?;
        self.gates.write(&mut self.segment, &[], true)?;
        let end = i64::try_from(self.frame())?;
        let now = stamp();
        let (next, path) = create_segment(&self.path, &now, &self.folder, cfg.format)?;
        let reader = fs::File::open(self.path.join(&path))?;
        let count = std::mem::replace(&mut self.segment, next).finish()?;
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE segments SET frame_count=?1 WHERE id=?2",
            params![i64::try_from(count)?, self.id],
        )?;
        tx.execute("UPDATE project SET bits=?1,frames=?2", params![bits, end])?;
        tx.execute(
            "INSERT INTO segments(started,device,path,start_frame) VALUES(?1,?2,?3,?4)",
            params![now, cfg.device, path, end],
        )?;
        self.id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO events(segment,frame,kind,data) VALUES(?1,?2,'precision',?3)",
            params![self.id, end, bits.to_string()],
        )?;
        tx.commit()?;
        self.reader = reader;
        self.prefix = Default::default();
        self.start = end as u64;
        Ok(())
    }

    pub fn add_input(
        &self,
        name: &str,
        device: &str,
        format: Format,
        start: u64,
    ) -> Result<(i64, Segment)> {
        let now = stamp();
        let folder = media_folder(&self.db, device, name)?;
        let (segment, path) = create_segment(&self.path, &now, &folder, format)?;
        self.db.execute(
            "INSERT INTO segments(started,device,path,start_frame) VALUES(?1,?2,?3,?4)",
            params![now, device, path, i64::try_from(start)?],
        )?;
        Ok((self.db.last_insert_rowid(), segment))
    }
    pub fn close_input(&self, id: i64, frames: u64) -> Result<()> {
        self.db.execute(
            "UPDATE segments SET frame_count=?1 WHERE id=?2",
            params![i64::try_from(frames)?, id],
        )?;
        Ok(())
    }
    pub fn layout(&self) -> Result<Option<String>> {
        Ok(self.db.query_row("SELECT data FROM events WHERE kind IN ('channel.label','channel.set','channel.arm','gates.set','layout') ORDER BY id DESC LIMIT 1",[],|r|r.get(0)).optional()?)
    }

    pub fn rec(&mut self) -> Result<()> {
        ensure!(self.take.is_none(), "A take is already open");
        self.db.execute(
            "INSERT INTO takes(segment,start_frame) VALUES(?1,?2)",
            params![self.id, i64::try_from(self.frame())?],
        )?;
        self.take = Some(self.db.last_insert_rowid());
        Ok(())
    }

    pub fn stop(&mut self) -> Result<()> {
        let take = self.take.ok_or_else(|| anyhow::anyhow!("No open take"))?;
        self.db.execute(
            "UPDATE takes SET end_frame=?1 WHERE id=?2",
            params![i64::try_from(self.frame())?, take],
        )?;
        self.take = None;
        Ok(())
    }

    pub fn finish(mut self, failure: Option<&str>) -> Result<()> {
        if self.take.is_some() {
            self.stop()?;
        }
        self.gates.write(&mut self.segment, &[], true)?;
        let frames = self.segment.finish()?;
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE segments SET frame_count=?1 WHERE id=?2",
            params![i64::try_from(frames)?, self.id],
        )?;
        let status = if failure.is_some() {
            "incomplete"
        } else {
            "finished"
        };
        tx.execute(
            "UPDATE project SET frames=?1,status=?2,error=?3 WHERE id=1",
            params![i64::try_from(self.start + frames)?, status, failure],
        )?;
        tx.commit()?;
        Ok(())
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
        let (now, file): (String, String) =
            db.query_row("SELECT started,path FROM segments", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let mut p = Project::begin(
            path.clone(),
            open(&path)?,
            &config(),
            &now,
            "finished",
            "test",
        )?;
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
                (1, "marker.add".into())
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
        assert!(second.ends_with("_1.wv"));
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
        assert_eq!(media_folder(&db, "R16", "Renamed")?, "Zoom_R16");
        assert_eq!(media_folder(&db, "other", "zoom R16")?, "zoom_R16_2");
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
}
