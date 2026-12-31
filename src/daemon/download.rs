//! Downloads as ZIP files: finished projects and local exports. Also the list of
//! the exports and their removal.
use super::*;
use zip::{Entry, Source};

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

/// Every regular file below `dir`, by its path from there. Links are left out: the folder can be shared,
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
                found.push(Entry {
                    source: Source::File(entry.path()),
                    name,
                    size: info.len(),
                    modified: zip::modified(&info),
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

pub fn delete(trash: &trash::Trash, exports: &Path, name: &str) -> Result<()> {
    ensure!(parse(name).is_some(), "Unknown export");
    trash.take("exports", exports, name)
}

/// What is being downloaded now. A project must not move away from under it.
#[derive(Clone, Default)]
pub struct Sending(Arc<std::sync::Mutex<Vec<String>>>);
/// Ends with the download.
struct Ticket(Sending, String);
impl Sending {
    fn names(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn has(&self, name: &str) -> bool {
        self.names().iter().any(|n| n == name)
    }
    fn begin(&self, name: &str) -> Ticket {
        self.names().push(name.into());
        Ticket(self.clone(), name.into())
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        let mut names = self.0.names();
        if let Some(i) = names.iter().position(|n| *n == self.1) {
            names.swap_remove(i);
        }
    }
}

/// Removes the exports that a power cut left half written. They have a dot
/// before their name.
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

fn export(exports: &Path, name: &str) -> Result<Vec<Entry>> {
    ensure!(parse(name).is_some(), "Unknown export");
    let dir = exports.join(name);
    ensure!(dir.symlink_metadata()?.is_dir(), "Unknown export");
    let mut files = entries(&dir)?;
    for f in &mut files {
        f.name = format!("{name}/{}", f.name);
    }
    Ok(files)
}

/// The files of a project, or `None` while it is not finished.
fn project(root: &Path, id: &str) -> Result<Option<Vec<Entry>>> {
    ensure!(archive::valid(id), "Unknown project");
    let dir = root.join(id);
    let db = archive::db(&dir)?;
    let status: String = db.query_row("SELECT status FROM project WHERE id=1", [], |r| r.get(0))?;
    if status != "finished" {
        return Ok(None);
    }
    // Somebody may resume the project before the download ends. The copy of the
    // database stays as it is and knows only the files that are complete now.
    let temp = tempfile::tempdir()?;
    let copy = temp.path().join("project.sqlite3");
    db.execute(
        "VACUUM INTO ?",
        [copy.to_str().context("Invalid temporary path")?],
    )?;
    let saved = rusqlite::Connection::open(&copy)?;
    let status: String =
        saved.query_row("SELECT status FROM project WHERE id=1", [], |r| r.get(0))?;
    if status != "finished" {
        return Ok(None);
    }
    let paths = saved
        .prepare("SELECT path FROM segments ORDER BY id")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(saved);
    let data = fs::read(&copy)?;
    let mut files = vec![Entry {
        name: format!("{id}/project.sqlite3"),
        size: data.len() as u64,
        modified: zip::modified(&dir.join("project.sqlite3").metadata()?),
        source: Source::Memory(data),
    }];
    for path in paths {
        let file = archive::media(&dir, &path)?;
        let info = file.metadata().with_context(|| format!("Missing {path}"))?;
        files.push(Entry {
            name: format!("{id}/{path}"),
            size: info.len(),
            modified: zip::modified(&info),
            source: Source::File(file),
        });
    }
    Ok(Some(files))
}

/// Sends what `find` returns for the name before `.zip`.
async fn send(
    s: Arc<Server>,
    h: HeaderMap,
    file: String,
    find: fn(&Server, &str) -> Result<Option<Vec<Entry>>>,
) -> Response {
    if !s.authenticated(&h) {
        return Code::UNAUTHORIZED.into_response();
    }
    let Some(name) = file.strip_suffix(".zip").map(str::to_owned) else {
        return Code::NOT_FOUND.into_response();
    };
    let opened = tokio::task::spawn_blocking(move || {
        let ticket = s.sending.begin(&name);
        let parts = find(&s, &name)?.map(zip::pack).transpose()?;
        anyhow::Ok((name, ticket, parts))
    })
    .await;
    match opened {
        Ok(Ok((name, ticket, Some(parts)))) => zip::response(&name, parts, ticket),
        Ok(Ok((.., None))) => (Code::CONFLICT, "Finish the project first").into_response(),
        _ => Code::NOT_FOUND.into_response(),
    }
}
type Name = axum::extract::Path<String>;
pub async fn send_export(State(s): State<Arc<Server>>, file: Name, h: HeaderMap) -> Response {
    send(s, h, file.0, |s, name| export(&s.exports, name).map(Some)).await
}
pub async fn send_project(State(s): State<Arc<Server>>, file: Name, h: HeaderMap) -> Response {
    send(s, h, file.0, |s, id| project(&s.recordings, id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "2026-12-26_19-30-00-STEMS-aB3dEf";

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
        let trash = trash::Trash::new(root.path());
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
            assert!(export(root.path(), bad).is_err(), "{bad}");
            assert!(delete(&trash, root.path(), bad).is_err(), "{bad}");
        }
        delete(&trash, root.path(), NAME)?;
        assert!(list(root.path()).is_empty());
        sweep(root.path());
        let gone = |name: &str| !root.path().join(name).exists();
        for _ in 0..200 {
            if gone(".2026-12-26_19-30-00-STEMS-half") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(gone(".2026-12-26_19-30-00-STEMS-half") && gone(NAME));
        assert!(!gone("notes") && !gone(".trash"));
        Ok(())
    }

    #[test]
    fn a_download_holds_its_project() {
        let sending = Sending::default();
        let (first, second) = (sending.begin("a"), sending.begin("a"));
        drop(first);
        assert!(sending.has("a") && !sending.has("b"));
        drop(second);
        assert!(!sending.has("a"));
    }

    #[cfg(unix)]
    fn unpack(files: Vec<Entry>) -> Result<tempfile::TempDir> {
        let out = tempfile::tempdir()?;
        let file = out.path().join("x.zip");
        fs::write(&file, zip::collect(zip::pack(files)?)?)?;
        // Any warning about the structure is an error here.
        let done = Command::new("unzip")
            .arg("-q")
            .arg(&file)
            .arg("-d")
            .arg(out.path())
            .output()?;
        assert!(done.status.success() && done.stderr.is_empty(), "{done:?}");
        Ok(out)
    }

    #[cfg(unix)]
    #[test]
    fn an_export_unpacks_to_the_same_files() -> Result<()> {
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
        let out = unpack(export(root.path(), NAME)?)?;
        for (name, data) in expected {
            assert!(
                fs::read(out.path().join(NAME).join(&name))? == data,
                "{name}"
            );
        }
        assert!(!out.path().join(NAME).join("link").exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_finished_project_unpacks_with_its_recordings() -> Result<()> {
        const ID: &str = "2026-12-26_19-30-00";
        const FILE: &str = "media/XR18/multitrack-2026-12-26_19-30-00.wv";
        let root = tempfile::tempdir()?;
        let base = root.path().canonicalize()?;
        let dir = base.join(ID);
        fs::create_dir_all(dir.join("media/XR18"))?;
        fs::write(dir.join(FILE), vec![5; 300_000])?;
        fs::write(dir.join("media/XR18/unknown.wv"), "not in the project")?;
        let db = rusqlite::Connection::open(dir.join("project.sqlite3"))?;
        db.execute_batch(&format!(
            "CREATE TABLE project(id INTEGER, status TEXT);
             INSERT INTO project VALUES(1,'active');
             CREATE TABLE segments(id INTEGER, path TEXT);
             INSERT INTO segments VALUES(1,'{FILE}');"
        ))?;
        assert!(project(&base, ID)?.is_none());
        db.execute("UPDATE project SET status='finished'", [])?;
        let files = project(&base, ID)?.unwrap();
        // The project goes on before the download has started.
        db.execute("UPDATE project SET status='active'", [])?;
        let out = unpack(files)?;
        let copy = out.path().join(ID);
        assert!(fs::read(copy.join(FILE))? == vec![5; 300_000]);
        assert!(!copy.join("media/XR18/unknown.wv").exists());
        let status: String = rusqlite::Connection::open(copy.join("project.sqlite3"))?.query_row(
            "SELECT status FROM project",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(status, "finished");
        db.execute("UPDATE project SET status='finished'", [])?;
        for path in ["../secret", "media/XR18/../../secret.wv"] {
            db.execute("UPDATE segments SET path=?", [path])?;
            assert!(project(&base, ID).is_err(), "{path}");
        }
        for bad in ["", "..", "2026-12-26_19-30-01", "2026-12-26_19-30-0/"] {
            assert!(project(&base, bad).is_err(), "{bad}");
        }
        Ok(())
    }
}
