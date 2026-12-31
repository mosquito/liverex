//! A ZIP archive that is packed while it is sent.
//!
//! Nothing is compressed: the audio already is. So the length is known beforehand,
//! and the browser can show how much is left. The checksum of a file is not known
//! before the file has been read, so it follows the file instead of preceding it.
use super::*;
use axum::body::Body;
use chrono::{Datelike, Timelike};
use std::io::Read;

pub enum Source {
    File(PathBuf),
    Memory(Vec<u8>),
}
pub struct Entry {
    pub source: Source,
    /// The path in the archive, with slashes.
    pub name: String,
    pub size: u64,
    /// Seconds since 1970.
    pub modified: u64,
}

pub fn modified(info: &fs::Metadata) -> u64 {
    let time = info.modified().ok();
    time.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_secs())
}

/// From here on a number does not fit its old field and goes to a ZIP64 one.
const LIMIT: u64 = u32::MAX as u64;
/// The checksum follows the data; the name is UTF-8.
const FLAGS: u16 = (1 << 3) | (1 << 11);

macro_rules! bytes {
    ($($field:expr),* $(,)?) => {{
        let mut out = Vec::new();
        $(out.extend($field.to_le_bytes());)*
        out
    }};
}

impl Entry {
    fn large(&self) -> bool {
        self.size >= LIMIT
    }
    /// Version, flags, method, time and date are the same in both headers.
    fn common(&self, zip64: bool) -> Vec<u8> {
        let time = chrono::DateTime::from_timestamp(self.modified as i64, 0)
            .unwrap_or_default()
            .with_timezone(&chrono::Local);
        // The format counts from 1980 and in steps of two seconds.
        let (date, clock) = match time.year() {
            year @ 1980..=2107 => (
                ((year as u32 - 1980) << 9) | (time.month() << 5) | time.day(),
                (time.hour() << 11) | (time.minute() << 5) | (time.second() / 2),
            ),
            _ => ((1 << 5) | 1, 0),
        };
        let version = if zip64 { 45u16 } else { 20 };
        bytes![version, FLAGS, 0u16, clock as u16, date as u16]
    }
    fn local(&self) -> Vec<u8> {
        let size = if self.large() { u32::MAX } else { 0 };
        let extra = if self.large() {
            bytes![1u16, 16u16, 0u64, 0u64]
        } else {
            vec![]
        };
        let mut out = bytes![0x04034b50u32];
        out.extend(self.common(self.large()));
        out.extend(bytes![0u32, size, size]);
        out.extend(bytes![self.name.len() as u16, extra.len() as u16]);
        out.extend(self.name.as_bytes());
        out.extend(extra);
        out
    }
    fn descriptor(&self, crc: u32) -> Vec<u8> {
        let mut out = bytes![0x08074b50u32, crc];
        if self.large() {
            out.extend(bytes![self.size, self.size]);
        } else {
            out.extend(bytes![self.size as u32, self.size as u32]);
        }
        out
    }
    fn central(&self, crc: u32, offset: u64) -> Vec<u8> {
        let mut extra = vec![];
        if self.large() {
            extra.extend(bytes![self.size, self.size]);
        }
        if offset >= LIMIT {
            extra.extend(bytes![offset]);
        }
        if !extra.is_empty() {
            extra = [bytes![1u16, extra.len() as u16], extra].concat();
        }
        let size = self.size.min(LIMIT) as u32;
        // Made on Unix, so that the permissions count.
        let mut out = bytes![0x02014b50u32, (3u16 << 8) | 45];
        out.extend(self.common(!extra.is_empty()));
        out.extend(bytes![crc, size, size]);
        out.extend(bytes![self.name.len() as u16, extra.len() as u16]);
        out.extend(bytes![0u16, 0u16, 0u16, 0o100644u32 << 16]);
        out.extend(bytes![offset.min(LIMIT) as u32]);
        out.extend(self.name.as_bytes());
        out.extend(extra);
        out
    }
}

/// What closes the archive: where its directory starts and how long it is.
fn end(count: usize, start: u64, size: u64) -> Vec<u8> {
    let mut out = vec![];
    if start >= LIMIT {
        let n = count as u64;
        out.extend(bytes![0x06064b50u32, 44u64, (3u16 << 8) | 45, 45u16]);
        out.extend(bytes![0u32, 0u32, n, n, size, start]);
        out.extend(bytes![0x07064b50u32, 0u32, start + size, 1u32]);
    }
    let n = count as u16;
    out.extend(bytes![0x06054b50u32, 0u16, 0u16, n, n]);
    out.extend(bytes![size as u32, start.min(LIMIT) as u32, 0u16]);
    out
}

type Parts = tokio::sync::mpsc::Receiver<std::io::Result<Bytes>>;

/// The length of the archive and its parts one after the other.
pub fn pack(entries: Vec<Entry>) -> Result<(u64, Parts)> {
    ensure!(
        entries.len() < usize::from(u16::MAX)
            && entries.iter().all(|e| e.name.len() < usize::from(u16::MAX)),
        "Too many files or too long names"
    );
    let (mut start, mut directory) = (0, 0);
    for e in &entries {
        directory += e.central(0, start).len() as u64;
        start += (e.local().len() + e.descriptor(0).len()) as u64 + e.size;
    }
    let length = start + directory + end(entries.len(), start, directory).len() as u64;
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    std::thread::spawn(move || {
        give_way();
        let send = |data: Vec<u8>| tx.blocking_send(Ok(data.into())).is_ok();
        // Ends early when nobody listens any more.
        let run = || -> std::io::Result<()> {
            let mut offset = 0;
            let mut directory = vec![];
            for e in &entries {
                let mut input: Box<dyn Read> = match &e.source {
                    Source::File(path) => Box::new(fs::File::open(path)?),
                    Source::Memory(data) => Box::new(data.as_slice()),
                };
                let head = e.local();
                let size = head.len() as u64 + e.size;
                if !send(head) {
                    return Ok(());
                }
                let mut sum = crc32fast::Hasher::new();
                let mut left = e.size;
                while left > 0 {
                    let mut data = vec![0; left.min(256 * 1024) as usize];
                    input.read_exact(&mut data)?;
                    left -= data.len() as u64;
                    sum.update(&data);
                    if !send(data) {
                        return Ok(());
                    }
                }
                let crc = sum.finalize();
                let tail = e.descriptor(crc);
                directory.extend(e.central(crc, offset));
                offset += size + tail.len() as u64;
                if !send(tail) {
                    return Ok(());
                }
            }
            let end = end(entries.len(), offset, directory.len() as u64);
            directory.extend(end);
            send(directory);
            Ok(())
        };
        if let Err(e) = run() {
            // The browser reports a broken download instead of a short archive.
            let _ = tx.blocking_send(Err(e));
        }
    });
    Ok((length, rx))
}

/// `ticket` is dropped when the download ends, also when the client goes away.
pub fn response<T: Send + 'static>(name: &str, (length, rx): (u64, Parts), ticket: T) -> Response {
    let parts = futures_util::stream::unfold((rx, ticket), |(mut rx, ticket)| async {
        rx.recv().await.map(|part| (part, (rx, ticket)))
    });
    let headers = [
        (header::CONTENT_TYPE, "application/zip".to_owned()),
        (header::CONTENT_LENGTH, length.to_string()),
        (
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}.zip\""),
        ),
    ];
    (headers, Body::from_stream(parts)).into_response()
}

#[cfg(test)]
pub fn collect((length, mut rx): (u64, Parts)) -> Result<Vec<u8>> {
    let mut data = vec![];
    while let Some(part) = rx.blocking_recv() {
        data.extend(part?);
    }
    assert_eq!(data.len() as u64, length);
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_files_and_offsets_use_zip64() {
        let entry = |size| Entry {
            source: Source::Memory(vec![]),
            name: "a.wv".into(),
            size,
            modified: 0,
        };
        let (small, large) = (entry(LIMIT - 1), entry(LIMIT));
        assert_eq!(small.local().len(), 30 + 4);
        assert_eq!(small.descriptor(0).len(), 16);
        assert_eq!(small.central(0, 0).len(), 46 + 4);
        assert_eq!(large.local().len(), 30 + 4 + 20);
        assert_eq!(large.descriptor(0).len(), 24);
        assert_eq!(large.central(0, 0).len(), 46 + 4 + 4 + 16);
        // The offset comes last, with or without the sizes.
        for (e, len) in [(small, 8), (large, 24)] {
            let head = e.central(7, LIMIT + 5);
            assert_eq!(head.len(), 46 + 4 + 4 + len);
            assert_eq!(head[42..46], [0xff; 4]);
            assert_eq!(head[head.len() - 8..], (LIMIT + 5).to_le_bytes());
        }
        assert_eq!(end(1, LIMIT - 1, 50).len(), 22);
        assert_eq!(end(1, LIMIT, 50).len(), 56 + 20 + 22);
    }

    #[test]
    fn a_file_that_became_shorter_breaks_the_download() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("a.wv");
        fs::write(&path, [1; 10])?;
        let parts = pack(vec![Entry {
            source: Source::File(path),
            name: "a.wv".into(),
            size: 11,
            modified: 0,
        }])?;
        assert!(collect(parts).is_err());
        Ok(())
    }
}
