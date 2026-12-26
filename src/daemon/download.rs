//! Local exports: the list, the download as one tar file, and the removal.
//!
//! The archive never exists on the disk. Its length is known beforehand, so the
//! browser can show how much is left.
use super::*;
use axum::body::Body;
use std::io::Read;

/// Checks the name of an export folder: `<project>-<format>-<random>`. Anything
/// else in the folder is not ours to list, send or delete.
fn parse(name: &str) -> Option<(&str, &str)> {
    let id = name.get(..19).filter(|id| archive::valid(id))?;
    let (format, random) = name.get(19..)?.strip_prefix('-')?.split_once('-')?;
    let known = matches!(format, "RPP" | "STEMS")
        && !random.is_empty()
        && random.bytes().all(|c| c.is_ascii_alphanumeric());
    known.then_some((id, format))
}

struct Entry {
    path: PathBuf,
    /// Relative to the export, with slashes.
    name: String,
    size: u64,
    modified: u64,
}

/// Every regular file below `dir`. Links are left out: the folder can be shared,
/// and a link could lead anywhere.
fn entries(dir: &Path) -> Result<Vec<Entry>> {
    let mut found = vec![];
    let mut folders = vec![(dir.to_owned(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if kind.is_dir() {
                folders.push((entry.path(), format!("{name}/")));
            } else if kind.is_file() {
                let info = entry.metadata()?;
                let modified = info.modified()?.duration_since(std::time::UNIX_EPOCH);
                found.push(Entry {
                    path: entry.path(),
                    name,
                    size: info.len(),
                    modified: modified.map_or(0, |t| t.as_secs()),
                });
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// The finished exports, newest first.
pub fn list(exports: &Path) -> Vec<V> {
    let mut found = vec![];
    for entry in fs::read_dir(exports).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((id, format)) = parse(&name) else {
            continue;
        };
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        // Somebody may be deleting it over the network right now.
        let (Ok(files), Ok(info)) = (entries(&entry.path()), entry.metadata()) else {
            continue;
        };
        let media = files.iter().find_map(|f| {
            let extension = Path::new(&f.name).extension()?.to_str()?;
            ["wav", "flac", "m4a", "opus", "ogg", "wv"]
                .contains(&extension)
                .then(|| extension.to_uppercase())
        });
        let made: chrono::DateTime<chrono::Local> =
            info.modified().unwrap_or(std::time::UNIX_EPOCH).into();
        found.push(json!({
            "name": name, "id": id, "format": format, "media": media,
            "size": files.iter().map(|f| f.size).sum::<u64>() as f64 / 1e9,
            "timestamp": made.format("%Y-%m-%d_%H-%M-%S").to_string(),
        }));
    }
    found.sort_by(|a, b| b["timestamp"].as_str().cmp(&a["timestamp"].as_str()));
    found
}

/// Takes an export off the list at once and frees its space in the background.
pub fn delete(exports: &Path, name: &str) -> Result<()> {
    ensure!(parse(name).is_some(), "Unknown export");
    let hidden = exports.join(format!(".{name}"));
    fs::rename(exports.join(name), &hidden).context("Unknown export")?;
    erase(vec![hidden]);
    Ok(())
}

/// Removes what a power cut left behind: exports that were being written or
/// deleted. Both have a dot before their name.
pub fn sweep(exports: &Path) {
    let old = fs::read_dir(exports).into_iter().flatten().flatten();
    let old = old.filter(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        name.strip_prefix('.').is_some_and(|n| parse(n).is_some())
            && e.file_type().is_ok_and(|t| t.is_dir())
    });
    erase(old.map(|e| e.path()).collect());
}

fn erase(folders: Vec<PathBuf>) {
    std::thread::spawn(move || {
        give_way();
        for folder in folders {
            if let Err(e) = fs::remove_dir_all(&folder) {
                eprintln!("Cannot delete {}: {e}", folder.display());
            }
        }
    });
}

/// What stands before a file in the archive. Names that are long or not ASCII
/// and sizes from 8 GiB need an extended header first.
fn head(name: &str, size: u64, modified: u64) -> Vec<u8> {
    const LIMIT: u64 = 1 << 33;
    let mut out = vec![];
    if name.len() > 100 || !name.is_ascii() || size >= LIMIT {
        let mut extended = record("path", name);
        if size >= LIMIT {
            extended.extend(record("size", &size.to_string()));
        }
        out.extend(block("PaxHeader", extended.len() as u64, modified, b'x'));
        out.extend(&extended);
        out.resize(out.len().next_multiple_of(512), 0);
    }
    let plain: String = name
        .chars()
        .map(|c| if c.is_ascii() { c } else { '_' })
        .take(100)
        .collect();
    out.extend(block(&plain, size.min(LIMIT - 1), modified, b'0'));
    out
}

/// `length key=value`, where the length counts itself.
fn record(key: &str, value: &str) -> Vec<u8> {
    let rest = key.len() + value.len() + 3;
    let mut length = rest;
    while length != rest + length.to_string().len() {
        length = rest + length.to_string().len();
    }
    format!("{length} {key}={value}\n").into_bytes()
}

fn block(name: &str, size: u64, modified: u64, kind: u8) -> [u8; 512] {
    let mut b = [0; 512];
    let mut put = |at: usize, text: &str| b[at..at + text.len()].copy_from_slice(text.as_bytes());
    put(0, name);
    put(100, "0000644\0");
    put(108, "0000000\0");
    put(116, "0000000\0");
    put(124, &format!("{size:011o}\0"));
    put(136, &format!("{:011o}\0", modified.min((1 << 33) - 1)));
    put(148, "        ");
    put(257, "ustar\x0000");
    b[156] = kind;
    let sum: u32 = b.iter().map(|&v| u32::from(v)).sum();
    b[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    b
}

/// The length of the archive and its parts one after the other.
fn archive_of(
    exports: &Path,
    name: &str,
) -> Result<(u64, tokio::sync::mpsc::Receiver<std::io::Result<Bytes>>)> {
    ensure!(parse(name).is_some(), "Unknown export");
    let dir = exports.join(name);
    ensure!(dir.symlink_metadata()?.is_dir(), "Unknown export");
    let mut files = vec![];
    let mut length = 1024;
    for f in entries(&dir)? {
        let head = head(&format!("{name}/{}", f.name), f.size, f.modified);
        length += head.len() as u64 + f.size.next_multiple_of(512);
        files.push((f, head));
    }
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    std::thread::spawn(move || {
        give_way();
        let send = |data: Vec<u8>| tx.blocking_send(Ok(data.into())).is_ok();
        let run = || -> std::io::Result<()> {
            for (f, head) in files {
                let mut file = fs::File::open(&f.path)?;
                if !send(head) {
                    return Ok(());
                }
                let mut left = f.size;
                while left > 0 {
                    let mut data = vec![0; left.min(256 * 1024) as usize];
                    file.read_exact(&mut data)?;
                    left -= data.len() as u64;
                    if left == 0 {
                        data.resize(data.len() + (f.size.wrapping_neg() % 512) as usize, 0);
                    }
                    if !send(data) {
                        return Ok(());
                    }
                }
            }
            send(vec![0; 1024]);
            Ok(())
        };
        if let Err(e) = run() {
            // The browser reports a broken download instead of a short archive.
            let _ = tx.blocking_send(Err(e));
        }
    });
    Ok((length, rx))
}

pub async fn send(
    State(s): State<Arc<Server>>,
    axum::extract::Path(file): axum::extract::Path<String>,
    h: HeaderMap,
) -> Response {
    if !s.authenticated(&h) {
        return Code::UNAUTHORIZED.into_response();
    }
    let Some(name) = file.strip_suffix(".tar").map(str::to_owned) else {
        return Code::NOT_FOUND.into_response();
    };
    let disposition = format!("attachment; filename=\"{file}\"");
    let opened = tokio::task::spawn_blocking(move || archive_of(&s.exports, &name)).await;
    let Ok(Ok((length, rx))) = opened else {
        return Code::NOT_FOUND.into_response();
    };
    let parts = futures_util::stream::unfold(rx, |mut rx| async {
        rx.recv().await.map(|part| (part, rx))
    });
    let headers = [
        (header::CONTENT_TYPE, "application/x-tar".to_owned()),
        (header::CONTENT_LENGTH, length.to_string()),
        (header::CONTENT_DISPOSITION, disposition),
    ];
    (headers, Body::from_stream(parts)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "2026-12-26_19-30-00-STEMS-aB3dEf";

    fn collect(exports: &Path, name: &str) -> Result<Vec<u8>> {
        let (length, mut rx) = archive_of(exports, name)?;
        let mut data = vec![];
        while let Some(part) = rx.blocking_recv() {
            data.extend(part?);
        }
        assert_eq!(data.len() as u64, length);
        Ok(data)
    }

    #[test]
    fn lists_sends_and_deletes_only_exports() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join(NAME);
        fs::create_dir_all(dir.join("media"))?;
        fs::write(dir.join("media/01 Kick.opus"), vec![7; 1000])?;
        for other in [
            "notes",
            ".2026-12-26_19-30-00-STEMS-half",
            "2026-12-26_19-30-00-Copy-x",
        ] {
            fs::create_dir(root.path().join(other))?;
        }
        let found = list(root.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["name"], NAME);
        assert_eq!(found[0]["id"], "2026-12-26_19-30-00");
        assert_eq!(found[0]["media"], "OPUS");
        for bad in [
            "notes",
            "..",
            "",
            "2026-12-26_19-30-00",
            "2026-12-26_19-30-00-STEMS-../x",
            "2026-12-26_19-30-00-STEMS-none",
        ] {
            assert!(archive_of(root.path(), bad).is_err(), "{bad}");
            assert!(delete(root.path(), bad).is_err(), "{bad}");
        }
        delete(root.path(), NAME)?;
        assert!(list(root.path()).is_empty());
        sweep(root.path());
        let gone = |name: &str| !root.path().join(name).exists();
        for _ in 0..200 {
            if gone(&format!(".{NAME}")) && gone(".2026-12-26_19-30-00-STEMS-half") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(gone(&format!(".{NAME}")) && gone(".2026-12-26_19-30-00-STEMS-half"));
        assert!(!gone("notes"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn tar_unpacks_to_the_same_files() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join(NAME);
        let deep = format!("media/{}", "long ".repeat(30));
        fs::create_dir_all(dir.join(&deep))?;
        let mut expected = vec![];
        for (i, name) in ["session.rpp", "02 Барабан 3–4.flac", "empty", "block"]
            .into_iter()
            .map(str::to_owned)
            .chain([format!("{deep}/x.wav")])
            .enumerate()
        {
            let size = [777, 600_000, 0, 512, 262_144][i];
            let data: Vec<u8> = (0..size).map(|n| (n * 31 + i) as u8).collect();
            fs::write(dir.join(&name), &data)?;
            expected.push((name, data));
        }
        std::os::unix::fs::symlink("/etc/hostname", dir.join("link"))?;
        let out = tempfile::tempdir()?;
        let file = out.path().join("x.tar");
        fs::write(&file, collect(root.path(), NAME)?)?;
        let done = Command::new("tar")
            .arg("-xf")
            .arg(&file)
            .arg("-C")
            .arg(out.path())
            .output()?;
        assert!(done.status.success() && done.stderr.is_empty(), "{done:?}");
        for (name, data) in expected {
            assert!(
                fs::read(out.path().join(NAME).join(&name))? == data,
                "{name}"
            );
        }
        assert!(!out.path().join(NAME).join("link").exists());
        Ok(())
    }

    #[test]
    fn sizes_beyond_the_old_limit_have_an_extended_header() {
        let size = 9_u64 << 30;
        let head = head("a.wav", size, 0);
        assert_eq!(head.len(), 3 * 512);
        let text = String::from_utf8_lossy(&head[512..1024]);
        assert!(
            text.starts_with("14 path=a.wav\n19 size=9663676416\n"),
            "{text}"
        );
        assert_eq!(record("path", &"x".repeat(89)).len(), 98);
        assert!(record("path", &"x".repeat(92)).starts_with(b"102 "));
    }
}
