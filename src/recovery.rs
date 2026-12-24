use anyhow::{Result, ensure};
use rusqlite::{TransactionBehavior, params};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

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

impl Prefix {
    pub fn scan(&mut self, file: &mut File) -> Result<()> {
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
    let (status, known): (String, i64) =
        tx.query_row("SELECT status,frames FROM project", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    if status == "finished" {
        return Ok(());
    }
    ensure!(
        status == "active" || status == "incomplete",
        "Cannot recover this project"
    );
    tx.execute_batch(include_str!("events.sql"))?;
    let (id, relative, start): (i64, String, i64) = tx.query_row(
        "SELECT id,path,start_frame FROM segments WHERE device=(SELECT device FROM project) ORDER BY id DESC LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let path = dir.join(&relative);
    ensure!(
        path.canonicalize()?.starts_with(dir.canonicalize()?) && relative.ends_with(".wv"),
        "Invalid file path"
    );
    let mut file = File::open(&path)?;
    let mut prefix = Prefix::default();
    prefix.scan(&mut file)?;
    ensure!(prefix.frames > 0, "No complete channel blocks");
    let mut saved = relative.clone();
    if prefix.bytes < file.metadata()?.len() {
        ensure!(
            fs2::available_space(dir)? > prefix.bytes + 1048576,
            "Insufficient space for a recovery copy"
        );
        let mut suffix = 1;
        loop {
            saved = format!("{}_{suffix}.wv", relative.trim_end_matches(".wv"));
            match File::create_new(dir.join(&saved)) {
                Ok(mut out) => {
                    file.rewind()?;
                    ensure!(
                        std::io::copy(&mut file.take(prefix.bytes), &mut out)? == prefix.bytes,
                        "Incomplete recovery copy"
                    );
                    out.sync_all()?;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => suffix += 1,
                Err(e) => return Err(e.into()),
            }
        }
    }
    let frames = i64::try_from(prefix.frames)?;
    let end = start + frames;
    tx.execute(
        "UPDATE segments SET path=?1,frame_count=?2 WHERE id=?3",
        params![saved, frames, id],
    )?;
    tx.execute("UPDATE takes SET start_frame=min(start_frame,?1),end_frame=min(coalesce(end_frame,?1),?1) WHERE segment=?2",params![end,id])?;
    for table in ["events", "midi"] {
        tx.execute(
            &format!("UPDATE {table} SET frame=?1 WHERE segment=?2 AND frame>?1"),
            params![end, id],
        )?;
    }
    let note = format!(
        "Recovered through frame {end}. Last known frame {}. Original file: {relative}",
        known.max(end)
    );
    tx.execute(
        "UPDATE project SET status='finished',frames=?1,error=?2",
        params![end, note],
    )?;
    tx.commit()?;
    Ok(())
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
        project.checkpoint()?;
        drop(project);
        let db = crate::project::open(&path)?;
        let file: String = db.query_row("SELECT path FROM segments", [], |r| r.get(0))?;
        let file = path.join(file);
        let damaged = file.metadata()?.len() - 1;
        File::options().write(true).open(&file)?.set_len(damaged)?;
        recover(&path)?;
        recover(&path)?;
        let (saved, frames, end): (String, i64, i64) = db.query_row(
            "SELECT path,frame_count,end_frame FROM segments,takes",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(frames, end);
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
}
