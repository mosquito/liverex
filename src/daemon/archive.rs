use super::*;
use control::found;
use rusqlite::{Connection, OpenFlags, params};

pub fn valid(id: &str) -> bool {
    id.len() == 19 && chrono::NaiveDateTime::parse_from_str(id, "%Y-%m-%d_%H-%M-%S").is_ok()
}
pub fn db(dir: &Path) -> Result<Connection> {
    let file = dir.join("project.sqlite3");
    ensure!(file.canonicalize()? == file, "Invalid database path");
    Ok(Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}
pub fn media(dir: &Path, path: &str) -> Result<PathBuf> {
    let parts: Vec<_> = path.split('/').collect();
    ensure!(
        parts.len() == 3
            && parts[0] == "media"
            && !parts[1].is_empty()
            && parts[1]
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_'),
        "Invalid media path"
    );
    let stamp = parts[2]
        .strip_prefix("multitrack-")
        .and_then(|s| s.strip_suffix(".wv"))
        .context("Invalid media name")?;
    ensure!(
        stamp.get(..19).is_some_and(valid)
            && (stamp.len() == 19
                || stamp[19..]
                    .strip_prefix('_')
                    .is_some_and(|s| s.parse::<u64>().is_ok())),
        "Invalid timestamp"
    );
    let file = dir.join(path);
    if file.try_exists()? {
        ensure!(
            file.canonicalize()? == file && file.is_file(),
            "Invalid media file"
        )
    }
    Ok(file)
}
/// Audio the project knows to be missing. Recordings from before gaps had their
/// own kind marked an overrun by a marker with a count and nothing else.
pub fn gap(kind: &str, data: &V) -> Option<V> {
    match kind {
        "gap" => Some(data.clone()),
        "marker.add" if !data["dropout"].is_null() => Some(json!({
            "source": null, "cause": "xrun", "frames": null, "estimated": true,
            "spread": 0, "count": data["dropout"]
        })),
        _ => None,
    }
}

/// Whether a marker says that the project was resumed there.
pub fn resume(data: &V) -> bool {
    data["resume"] == true
}

/// Leaves the reason with the project, for whoever recovers it later.
pub fn blame(root: &Path, id: &str, reason: &str) -> Result<()> {
    let path = root.join(id).join("project.sqlite3");
    ensure!(valid(id) && path.canonicalize()? == path, "Invalid path");
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?.execute(
        "UPDATE project SET error=?1 WHERE status='active' AND error IS NULL",
        [reason],
    )?;
    Ok(())
}

pub fn read(root: &Path, id: &str, devices: &[V]) -> Result<V> {
    ensure!(valid(id), "Invalid project");
    let dir = root.join(id);
    let db = db(&dir)?;
    let (device, count, rate, bits, frames, status, error) = db.query_row(
        "SELECT device,channels,rate,bits,frames,status,error FROM project WHERE id=1",
        [],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u16>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        },
    )?;
    ensure!(rate > 0 && count > 0, "Invalid project format");
    let ms = |f: i64| (f * 1000 + rate / 2) / rate;
    let mut size = dir.join("project.sqlite3").metadata()?.len();
    let mut max = size;
    let mut periods = vec![];
    for row in db
        .prepare("SELECT started,path,device FROM segments ORDER BY id")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
    {
        let (timestamp, path, source) = row?;
        let bytes = media(&dir, &path)?
            .metadata()
            .map(|m| m.len())
            .unwrap_or_default();
        size += bytes;
        max = max.max(bytes);
        periods.push(json!({"timestamp":timestamp,"path":path,"device":source}));
    }
    ensure!(!periods.is_empty(), "Missing segments");
    let takes = db
        .prepare("SELECT start_frame,end_frame FROM takes ORDER BY id")?
        .query_map([], |r| {
            Ok(json!({"start":ms(r.get(0)?),"end":r.get::<_,Option<i64>>(1)?.map(ms)}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut p = json!({"id":id,"device":device,"rate":rate,"currentBits":bits,"bits":bits,"duration":ms(frames),"size":size as f64/1e9,"maxFile":max,"periods":periods,"takes":takes,"reason":error,"incomplete":status!="finished","secondary":[],"inactive":[],"midi":[],"exportOptions":{},"channels":[],"markers":[],"resumes":[],"gaps":[]});
    let mut rotations = 0;
    if db.table_exists(None, "events")? {
        for row in db
            .prepare("SELECT kind,frame,data,segment FROM events ORDER BY id")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            })?
        {
            let (kind, frame, data, segment) = row?;
            if matches!(kind.as_str(), "gap" | "marker.add")
                && let Some(gap) = gap(&kind, &serde_json::from_str(&data)?)
            {
                p["gaps"].as_array_mut().unwrap().push(json!({
                    "start": ms(frame), "source": gap["source"], "cause": gap["cause"],
                    "length": gap["frames"].as_i64().map(ms), "estimated": gap["estimated"],
                    "count": gap["count"]
                }));
                continue;
            }
            let key = match kind.as_str() {
                "marker.add" if resume(&serde_json::from_str(&data)?) => {
                    let (path, timestamp): (String, String) = db.query_row(
                        "SELECT path,started FROM segments WHERE id=?1",
                        [segment],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    p["resumes"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"at":ms(frame),"path":path,"timestamp":timestamp}));
                    continue;
                }
                "marker.add" => {
                    p["markers"].as_array_mut().unwrap().push(ms(frame).into());
                    continue;
                }
                "capture.start" | "precision" => {
                    rotations += usize::from(kind == "precision");
                    p["bits"] = num(&p["bits"]).max(data.parse::<u64>()?).into();
                    continue;
                }
                "metro" | "template.tempo" => "savedTempo",
                "template" => "template",
                "inputs" => "secondary",
                "inactive" => "inactive",
                "midi.ports" => "midi",
                "export.options" => "exportOptions",
                "channel.label" | "channel.set" | "channel.arm" | "gates.set" | "layout" => {
                    "channels"
                }
                _ => continue,
            };
            p[key] = serde_json::from_str(&data)?;
        }
    }
    p["resumed"] =
        (periods.iter().filter(|s| s["device"] == device).count() > rotations + 1).into();
    p["available"] = found(&json!(device), devices)
        .is_some_and(|d| d["rate"] == rate && d["count"] == count)
        .into();
    let mut offset = 0;
    let mut banks = vec![];
    for pair in std::iter::once(&json!([device, count])).chain(array(&p["secondary"])) {
        let n = num(&pair[1]) as usize;
        ensure!(
            n > 0 && n <= u16::MAX as usize && offset + n <= 65535,
            "Invalid channel count"
        );
        let name = found(&pair[0], devices)
            .map(|d| &d["name"])
            .unwrap_or(&pair[0]);
        banks.push(json!({"id":pair[0],"name":name,"count":n,"offset":offset}));
        offset += n;
    }
    p["banks"] = json!(banks);
    for gap in p["gaps"].as_array_mut().unwrap() {
        if let Some(bank) = banks.iter().find(|b| b["id"] == gap["source"]) {
            gap["source"] = bank["name"].clone()
        }
    }
    p["inputs"] = V::Array(banks.iter().map(|b| b["name"].clone()).collect());
    let channels = p["channels"].as_array_mut().context("Invalid layout")?;
    channels.resize(
        offset,
        serde_json::from_str(include_str!("../channel.json"))?,
    );
    for ch in channels {
        if ch["dynamics"]["enabled"] == false {
            ch["gate"] = (-100).into();
            ch["dynamics"]["enabled"] = true.into()
        }
    }
    Ok(p)
}
pub fn save(root: &Path, id: &str, kind: &str, data: &V) -> Result<()> {
    let path = root.join(id).join("project.sqlite3");
    ensure!(path.canonicalize()? == path, "Invalid path");
    let mut conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("../events.sql"))?;
    ensure!(tx.execute("INSERT INTO events(frame,kind,data) SELECT frames,?,? FROM project WHERE status='finished'",params![kind,data.to_string()])?==1,"Project is open");
    tx.commit()?;
    Ok(())
}
pub fn revoke(root: &Path, id: &str) -> Result<()> {
    let base = root.join(".smb");
    if !base.try_exists()? {
        return Ok(());
    }
    ensure!(
        valid(id) && base.canonicalize()? == base && fs::read(base.join("owner"))? == b"LiveRex",
        "Invalid share"
    );
    let visible = base.join("recordings");
    ensure!(visible.canonicalize()? == visible, "Invalid share path");
    let path = visible.join(id);
    if path.try_exists()? {
        let staging = tempfile::tempdir_in(base)?;
        fs::rename(path, staging.path().join("old"))?;
    }
    Ok(())
}
/// Takes projects from the share that somebody has deleted by hand. Their files
/// would keep the space.
pub fn tidy(root: &Path) {
    let shared = fs::read_dir(root.join(".smb/recordings"));
    for entry in shared.into_iter().flatten().flatten() {
        let id = entry.file_name().to_string_lossy().into_owned();
        if valid(&id)
            && matches!(root.join(&id).try_exists(), Ok(false))
            && let Err(e) = revoke(root, &id)
        {
            eprintln!("Cannot take {id} from the share: {e}")
        }
    }
}
pub fn publish(root: &Path, p: &mut V) -> Result<()> {
    let id = string(&p["id"])?;
    revoke(root, id)?;
    let Ok(url) = env::var("LIVEREX_SMB") else {
        return Ok(());
    };
    if p["incomplete"] == true {
        return Ok(());
    }
    ensure!(
        url.starts_with("smb://")
            && url.ends_with("/recordings")
            && url
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ":/._-".contains(c)),
        "Invalid share URL"
    );
    let base = root.join(".smb");
    if !base.try_exists()? {
        fs::create_dir(&base)?;
        fs::write(base.join("owner"), "LiveRex")?;
        fs::create_dir(base.join("recordings"))?;
    }
    let dir = root.join(id);
    let staging = tempfile::tempdir_in(&base)?;
    db(&dir)?.execute(
        "VACUUM INTO ?",
        [staging
            .path()
            .join("project.sqlite3")
            .to_str()
            .context("Invalid path")?],
    )?;
    for s in array(&p["periods"]) {
        let file = string(&s["path"])?;
        let src = media(&dir, file)?;
        let target = staging.path().join(file);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::hard_link(src, target)?;
    }
    fs::rename(staging.path(), base.join("recordings").join(id))?;
    p["share"] = format!("{url}/{id}/").into();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_forgets_what_was_deleted_by_hand() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let shared = root.join(".smb/recordings");
        let (kept, gone) = ("2026-12-26_19-30-00", "2026-12-27_19-30-00");
        for name in [kept, gone, "notes"] {
            fs::create_dir_all(shared.join(name))?;
        }
        fs::create_dir(root.join(kept))?;
        tidy(&root);
        assert!(shared.join(gone).exists(), "Not a share of LiveRex");
        fs::write(root.join(".smb/owner"), "LiveRex")?;
        tidy(&root);
        assert!(shared.join(kept).exists() && shared.join("notes").exists());
        assert!(!shared.join(gone).exists());
        Ok(())
    }
}
