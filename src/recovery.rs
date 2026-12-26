use crate::store::{Claim, claim_path};
use anyhow::{Result, ensure};
use rusqlite::{TransactionBehavior, params};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub(crate) fn lock(dir: &Path) -> Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".capture.lock"))?;
    file.try_lock()?;
    Ok(file)
}

#[derive(Default)]
pub(crate) struct Prefix {
    pub frames: u64,
    pub bytes: u64,
}

/// Checks the contents of a block. After a power cut the header can be on the
/// disk while the audio behind it is not.
fn intact(block: &mut [u8]) -> bool {
    // SAFETY: the buffer holds the complete block its header describes, and the
    // library only reads within that length.
    unsafe { wavpack_sys::WavpackVerifySingleBlock(block.as_mut_ptr(), 1) != 0 }
}

impl Prefix {
    pub fn scan(&mut self, file: &mut File) -> Result<()> {
        self.scan_from(file, u64::MAX)
    }

    /// Reads headers only up to `trusted` frames, and whole blocks past them.
    fn scan_from(&mut self, file: &mut File, trusted: u64) -> Result<()> {
        file.seek(SeekFrom::Start(self.bytes))?;
        let size = file.metadata()?.len();
        let mut group = 0;
        let mut pos = self.bytes;
        while pos + 32 <= size {
            let mut h = [0; 32];
            file.read_exact(&mut h)?;
            let word = |i: usize| u32::from_le_bytes(h[i..i + 4].try_into().unwrap()) as u64;
            let block = word(4) + 8;
            let start = word(16) + (u64::from(h[10]) << 32);
            let count = word(20);
            let flags = word(24);
            if &h[..4] != b"wvpk" || block < 32 || pos + block > size {
                break;
            }
            if count != 0 {
                if start != self.frames
                    || (flags & 0x800 != 0) != (group == 0)
                    || (group != 0 && count != group)
                {
                    break;
                }
                group = count;
            }
            if self.frames + count > trusted {
                let mut data = vec![0; block as usize];
                file.seek(SeekFrom::Start(pos))?;
                file.read_exact(&mut data)?;
                if !intact(&mut data) {
                    break;
                }
            }
            pos += block;
            // A frame is complete only after the last channel block.
            if count != 0 && flags & 0x1000 != 0 {
                self.frames += count;
                self.bytes = pos;
                group = 0;
            }
            file.seek(SeekFrom::Start(pos))?;
        }
        Ok(())
    }
}

pub fn recover(dir: &Path) -> Result<()> {
    let _lock = lock(dir)?;
    let mut db = crate::project::open(dir)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (status, known, cause): (String, i64, Option<String>) =
        tx.query_row("SELECT status,frames,error FROM project", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    if status == "finished" {
        return Ok(());
    }
    ensure!(
        status == "active" || status == "incomplete",
        "Cannot recover this project"
    );
    tx.execute_batch(include_str!("events.sql"))?;
    // Files whose row the recorder did not get to commit.
    let claims = claims(dir)?;
    for claim in &claims {
        let known: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM segments WHERE path=?1)",
            [&claim.path],
            |r| r.get(0),
        )?;
        if !known && dir.join(&claim.path).is_file() {
            tx.execute(
                "INSERT INTO segments(id,started,device,path,start_frame) VALUES((SELECT CASE WHEN EXISTS(SELECT 1 FROM segments WHERE id=?1) THEN NULL ELSE ?1 END),?2,?3,?4,?5)",
                params![claim.id, claim.started, claim.device, claim.path, i64::try_from(claim.start)?],
            )?;
        }
    }
    let (id, relative, start): (i64, String, i64) = tx.query_row(
        "SELECT id,path,start_frame FROM segments WHERE device=(SELECT device FROM project) ORDER BY id DESC LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    // Every file is checked, not only the ones left open: checkpoints give open
    // files a frame count too. A file that is intact comes out unchanged.
    let mut files = tx
        .prepare("SELECT id,path,start_frame,frame_count FROM segments ORDER BY id")?
        .query_map([], |r| {
            Ok(Found {
                id: r.get(0)?,
                path: r.get(1)?,
                start: r.get(2)?,
                known: r.get(3)?,
                prefix: Prefix::default(),
                size: 0,
                keep: false,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut remarks = String::new();
    for file in &mut files {
        match file.examine(dir) {
            Ok(()) => (),
            // Nothing to read, and nothing a second attempt would change.
            Err(e) if file.id != id && missing(&e) => {
                file.keep = true;
                remarks.push_str(&format!(" Missing file: {}.", file.path));
            }
            // A disk that cannot be read now may be readable later. Stop before
            // anything is written, so that recovery can be repeated.
            Err(e) => return Err(e.context(format!("Cannot read {}", file.path))),
        }
        // More was synced than can be read back. This is no interrupted write, and
        // a decoder may still get past the damage, so the file stays as it was.
        let frames = i64::try_from(file.prefix.frames)?;
        if file.id != id && !file.keep && file.known.is_some_and(|n| n > frames) {
            file.keep = true;
            remarks.push_str(&format!(" Damaged at frame {frames}: {}.", file.path));
        }
    }
    let main = files.iter().find(|f| f.id == id).unwrap();
    let frames = i64::try_from(main.prefix.frames)?;
    ensure!(frames > 0 || start > 0, "No complete channel blocks");
    let end = start + frames;
    let needed: u64 = files
        .iter()
        .filter(|f| f.damaged())
        .map(|f| f.prefix.bytes)
        .sum();
    ensure!(
        needed == 0 || fs2::available_space(dir)? > needed + 1048576,
        "Recovery needs {} MB of free space for copies",
        needed / 1_000_000 + 2
    );
    let mut copies = Copies::default();
    for file in files.iter().filter(|f| !f.keep) {
        let path = if file.damaged() {
            file.copy(dir, &mut copies)?
        } else {
            file.path.clone()
        };
        let mut count = i64::try_from(file.prefix.frames)?;
        if file.id != id {
            count = count.min((end - file.start).max(0));
        }
        tx.execute(
            "UPDATE segments SET path=?1,frame_count=?2 WHERE id=?3",
            params![path, count, file.id],
        )?;
    }
    tx.execute(
        "UPDATE takes SET start_frame=min(start_frame,?1),end_frame=min(coalesce(end_frame,?1),?1)",
        [end],
    )?;
    for table in ["events", "midi"] {
        tx.execute(
            &format!("UPDATE {table} SET frame=?1 WHERE frame>?1"),
            [end],
        )?;
    }
    let mut note = format!(
        "Recovered through frame {end}. Last known frame {}. Original file: {relative}",
        known.max(end)
    );
    if known > end {
        note.push_str(&format!(
            ". Missing frames {end} to {} inclusive.",
            known - 1
        ));
    }
    if let Some(cause) = cause {
        note.push_str(&format!(" Cause: {cause}."));
    }
    note.push_str(&remarks);
    tx.execute(
        "UPDATE project SET status='finished',frames=?1,error=?2",
        params![end, note],
    )?;
    tx.commit()?;
    copies.keep = true;
    for claim in &claims {
        let _ = std::fs::remove_file(claim_path(dir, &claim.path));
    }
    Ok(())
}

fn missing(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Claims left behind by a recorder that died, oldest first.
fn claims(dir: &Path) -> Result<Vec<Claim>> {
    let mut found = Vec::new();
    let Ok(folders) = std::fs::read_dir(dir.join("media")) else {
        return Ok(found);
    };
    for folder in folders {
        let folder = folder?;
        if !folder.file_type()?.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(folder.path())? {
            let file = file?;
            let name = file.file_name().to_string_lossy().into_owned();
            let Some(name) = name.strip_suffix(Claim::SUFFIX) else {
                continue;
            };
            // One cut short by the crash belongs to a file just as empty.
            if let Ok(claim) = Claim::read(&file.path())
                && claim.path == format!("media/{}/{name}", folder.file_name().to_string_lossy())
            {
                found.push(claim);
            }
        }
    }
    found.sort_by_key(|c| c.id);
    Ok(found)
}

struct Found {
    id: i64,
    path: String,
    start: i64,
    known: Option<i64>,
    prefix: Prefix,
    size: u64,
    /// Leave the row and the file as they are.
    keep: bool,
}

/// Copies made by a recovery that did not go through. Originals are never here.
#[derive(Default)]
struct Copies {
    paths: Vec<PathBuf>,
    keep: bool,
}

impl Drop for Copies {
    fn drop(&mut self) {
        if !self.keep {
            for path in &self.paths {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

impl Found {
    fn examine(&mut self, dir: &Path) -> Result<()> {
        let path = dir.join(&self.path);
        ensure!(
            path.canonicalize()?.starts_with(dir.canonicalize()?) && self.path.ends_with(".wv"),
            "Invalid file path"
        );
        let mut file = File::open(&path)?;
        self.size = file.metadata()?.len();
        // Frames up to the last checkpoint were synced before it was recorded.
        let trusted = u64::try_from(self.known.unwrap_or(0))?;
        self.prefix.scan_from(&mut file, trusted)
    }

    fn damaged(&self) -> bool {
        !self.keep && self.prefix.frames > 0 && self.prefix.bytes < self.size
    }

    fn copy(&self, dir: &Path, copies: &mut Copies) -> Result<String> {
        // media/<folder>/multitrack-<time>, without a number it may already have.
        let (folder, name) = self.path.rsplit_once('/').unwrap_or(("", &self.path));
        let stem = name.trim_end_matches(".wv");
        let stem = stem.get(.."multitrack-".len() + 19).unwrap_or(stem);
        let mut suffix = 1;
        loop {
            let saved = format!("{folder}/{stem}_{suffix}.wv");
            match File::create_new(dir.join(&saved)) {
                Ok(mut out) => {
                    copies.paths.push(dir.join(&saved));
                    let file = File::open(dir.join(&self.path))?;
                    ensure!(
                        std::io::copy(&mut file.take(self.prefix.bytes), &mut out)?
                            == self.prefix.bytes,
                        "Incomplete recovery copy"
                    );
                    out.sync_all()?;
                    return Ok(saved);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => suffix += 1,
                Err(e) => return Err(e.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio::Format,
        project::{Project, Settings},
    };
    #[test]
    fn recover_interrupted_multichannel_file_once() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut project = Project::create(
            dir.path(),
            &Settings {
                device: "test".into(),
                format: Format {
                    channels: 8,
                    rate: 48000,
                    bits: 24,
                },
            },
        )?;
        let path = project.path().to_owned();
        assert!(recover(&path).is_err());
        project.rec()?;
        project.write(&vec![0.125; 8 * 144000])?;
        let format = Format {
            channels: 2,
            rate: 48000,
            bits: 24,
        };
        let (aux, mut file) = project.add_input("secondary", "secondary", format, 20)?;
        file.write(&vec![0.125; 2 * 144000])?;
        file.finish()?;
        let (short, file) = project.add_input("short", "short", format, 100)?;
        drop(file);
        project.checkpoint()?;
        drop(project);
        let db = crate::project::open(&path)?;
        let file: String =
            db.query_row("SELECT path FROM segments WHERE device='test'", [], |r| {
                r.get(0)
            })?;
        let file = path.join(file);
        let damaged = file.metadata()?.len() - 1;
        File::options().write(true).open(&file)?.set_len(damaged)?;
        recover(&path)?;
        recover(&path)?;
        let (saved, frames, end): (String, i64, i64) = db.query_row(
            "SELECT path,frame_count,end_frame FROM segments,takes WHERE device='test'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(frames, end);
        for (id, count) in [(aux, end - 20), (short, 0)] {
            assert_eq!(
                db.query_row("SELECT frame_count FROM segments WHERE id=?1", [id], |r| {
                    r.get::<_, i64>(0)
                })?,
                count
            );
        }
        assert!(frames > 0 && frames < 144000);
        assert_ne!(file, path.join(&saved));
        assert_eq!(file.metadata()?.len(), damaged);
        let mut decoder = wavpack::WavpackReader::open(path.join(saved))?.build()?;
        assert_eq!(
            i64::from(decoder.unpack_samples(&mut vec![0; 8 * 144000])?),
            frames
        );
        let mut resumed = Project::resume(&path)?;
        assert_eq!(resumed.frame(), frames as u64);
        resumed.write(&[0.; 8])?;
        resumed.finish(None)?;
        Ok(())
    }

    fn project(dir: &Path) -> Result<Project> {
        let format = Format {
            channels: 1,
            rate: 48000,
            bits: 24,
        };
        let device = "main".into();
        Project::create(dir, &Settings { device, format })
    }

    /// The state on disk at this moment, which is what a crash leaves.
    fn snapshot(from: &Path, to: &Path) -> Result<()> {
        std::fs::create_dir_all(to)?;
        for file in std::fs::read_dir(from)? {
            let file = file?;
            if file.file_type()?.is_dir() {
                snapshot(&file.path(), &to.join(file.file_name()))?;
            } else {
                std::fs::copy(file.path(), to.join(file.file_name()))?;
            }
        }
        Ok(())
    }

    fn rows(db: &rusqlite::Connection) -> Result<Vec<(String, i64, i64)>> {
        Ok(db
            .prepare("SELECT device,start_frame,frame_count FROM segments ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    #[test]
    fn a_file_is_found_even_if_its_row_was_never_committed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut project = project(dir.path())?;
        project.rec()?;
        project.write(&[0.25; 96000])?;
        project.checkpoint()?;
        let other = crate::project::open(project.path())?;
        other.execute_batch("BEGIN IMMEDIATE")?;
        project.change_precision(32)?;
        project.write(&vec![0.25; 480_000])?;
        let format = Format {
            channels: 1,
            rate: 48000,
            bits: 32,
        };
        let (_, mut late) = project.add_input("late", "late", format, 100_000)?;
        late.write(&vec![0.5; 240_000])?;
        let copy = dir.path().join("crashed");
        snapshot(project.path(), &copy)?;
        let db = crate::project::open(&copy)?;
        assert_eq!(rows_known(&db)?, 1);
        recover(&copy)?;
        let found = rows(&db)?;
        assert_eq!(found.len(), 3);
        assert_eq!((found[0].1, found[0].2), (0, 96000));
        assert_eq!((found[1].0.as_str(), found[1].1), ("main", 96000));
        assert!(found[1].2 > 384_000, "{found:?}");
        assert_eq!((found[2].0.as_str(), found[2].1), ("late", 100_000));
        assert!(found[2].2 > 144_000, "{found:?}");
        assert!(claims(&copy)?.is_empty());
        drop(late);
        other.execute_batch("COMMIT")?;
        project.finish(None)
    }

    fn rows_known(db: &rusqlite::Connection) -> Result<i64> {
        Ok(db.query_row("SELECT count(*) FROM segments", [], |r| r.get(0))?)
    }

    #[test]
    fn an_unreadable_old_period_stops_recovery_without_a_trace() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut first = project(dir.path())?;
        let path = first.path().to_owned();
        first.write(&[0.25; 96000])?;
        first.finish(None)?;
        let mut second = Project::resume(&path)?;
        second.write(&[0.25; 96000])?;
        second.checkpoint()?;
        drop(second);
        let db = crate::project::open(&path)?;
        let before = rows(&db)?;
        let old: String = db.query_row("SELECT path FROM segments WHERE id=1", [], |r| r.get(0))?;
        let (old, aside) = (path.join(old), path.join("aside"));
        // A directory opens and has a size, but reading it fails with an I/O error.
        std::fs::rename(&old, &aside)?;
        std::fs::create_dir(&old)?;
        assert!(recover(&path).is_err());
        assert_eq!(rows(&db)?, before);
        let status: String = db.query_row("SELECT status FROM project", [], |r| r.get(0))?;
        assert_eq!(status, "active");
        // Once the disk answers again, so does recovery.
        std::fs::remove_dir(&old)?;
        std::fs::rename(&aside, &old)?;
        recover(&path)?;
        assert_eq!(rows(&db)?[0], before[0]);
        Ok(())
    }

    #[test]
    fn a_missing_or_damaged_old_period_keeps_its_length() -> Result<()> {
        for damage in [false, true] {
            let dir = tempfile::tempdir()?;
            let mut first = project(dir.path())?;
            let path = first.path().to_owned();
            first.write(&vec![0.25; 480_000])?;
            first.finish(None)?;
            let mut second = Project::resume(&path)?;
            second.write(&[0.25; 96000])?;
            second.checkpoint()?;
            drop(second);
            let db = crate::project::open(&path)?;
            let old: String =
                db.query_row("SELECT path FROM segments WHERE id=1", [], |r| r.get(0))?;
            if damage {
                let size = path.join(&old).metadata()?.len();
                File::options()
                    .write(true)
                    .open(path.join(&old))?
                    .set_len(size / 2)?;
            } else {
                std::fs::remove_file(path.join(&old))?;
            }
            recover(&path)?;
            assert_eq!(rows(&db)?[0], ("main".into(), 0, 480_000));
            let note: String = db.query_row("SELECT error FROM project", [], |r| r.get(0))?;
            assert!(note.contains(&old), "{note}");
        }
        Ok(())
    }

    #[test]
    fn a_block_with_a_good_header_and_bad_audio_is_not_trusted() -> Result<()> {
        use std::io::Write;
        let dir = tempfile::tempdir()?;
        let mut project = project(dir.path())?;
        let path = project.path().to_owned();
        let noise: Vec<f32> = (0..480_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 16) as f32 / 131_072.)
            .collect();
        project.write(&noise)?;
        project.checkpoint()?;
        drop(project);
        let db = crate::project::open(&path)?;
        let file: String = db.query_row("SELECT path FROM segments", [], |r| r.get(0))?;
        let mut file = File::options()
            .read(true)
            .write(true)
            .open(path.join(file))?;
        // The last checkpoint was before this block reached the disk.
        file.seek(SeekFrom::End(-512))?;
        file.write_all(&[0; 64])?;
        file.rewind()?;
        db.execute("UPDATE segments SET frame_count=1", [])?;
        let mut prefix = Prefix::default();
        prefix.scan(&mut file)?;
        recover(&path)?;
        let frames = rows(&db)?[0].2;
        assert!(frames > 0 && (frames as u64) < prefix.frames, "{frames}");
        Ok(())
    }

    /// Repeats itself under a file size limit, so that the copy runs out of room.
    /// Windows has no such limit.
    #[cfg(unix)]
    #[test]
    fn a_copy_that_does_not_fit_leaves_everything_as_it_was() -> Result<()> {
        const CHILD: &str = "LIVEREX_TEST_LIMITED";
        let Some(path) = std::env::var_os(CHILD).map(PathBuf::from) else {
            let dir = tempfile::tempdir()?;
            let mut project = project(dir.path())?;
            let path = project.path().to_owned();
            let noise: Vec<f32> = (0..960_000u32)
                .map(|i| (i.wrapping_mul(2_654_435_761) >> 16) as f32 / 131_072.)
                .collect();
            project.write(&noise)?;
            project.checkpoint()?;
            drop(project);
            let db = crate::project::open(&path)?;
            let name: String = db.query_row("SELECT path FROM segments", [], |r| r.get(0))?;
            let file = File::options().write(true).open(path.join(&name))?;
            let size = file.metadata()?.len() - 100;
            file.set_len(size)?;
            let before = rows(&db)?;
            let output = std::process::Command::new("sh")
                .args([
                    "-c",
                    "trap '' XFSZ; ulimit -f 1000; exec \"$0\" --exact \"$1\"",
                ])
                .arg(std::env::current_exe()?)
                .arg("recovery::tests::a_copy_that_does_not_fit_leaves_everything_as_it_was")
                .env(CHILD, &path)
                .output()?;
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && log.contains("1 passed"), "{log}");
            assert_eq!(rows(&db)?, before);
            let folder = path.join(&name).parent().unwrap().to_owned();
            assert_eq!(std::fs::read_dir(folder)?.count(), 1);
            assert_eq!(path.join(&name).metadata()?.len(), size);
            recover(&path)?;
            assert!(rows(&db)?[0].2 > 0);
            return Ok(());
        };
        assert!(recover(&path).is_err());
        Ok(())
    }
}
