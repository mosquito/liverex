//! Deleted projects and exports wait here until somebody erases them. Every item
//! keeps its place: `deleted-<time>/recordings/<project>`, so it can be put back
//! by hand, and two items with the same name do not meet.
use super::*;
use chrono::{Local, NaiveDateTime, TimeZone};
use std::sync::mpsc;

const DELETED: &str = "deleted-";
const TIME: &str = "%Y-%m-%d_%H-%M-%S";

/// What Samba keeps for its users. The files have no time in their path.
const SAMBA: &str = "smb";
/// Something in the trash has this many names: when or how, what and which.
const DEPTH: usize = 3;
const CHECK: Duration = Duration::from_secs(600);
const DAY: i64 = 24 * 3600;

pub struct Trash {
    main: PathBuf,
    wake: Option<mpsc::Sender<()>>,
    /// What was erased, for the log.
    pub erased: Option<mpsc::Receiver<Erased>>,
}

pub struct Erased {
    pub names: Vec<String>,
    pub reason: String,
}

impl Trash {
    pub fn new(recordings: &Path) -> Self {
        let main = env::var_os("LIVEREX_TRASH").filter(|v| !v.is_empty());
        Self {
            main: main.map_or_else(|| recordings.join(".trash"), PathBuf::from),
            wake: None,
            erased: None,
        }
    }
    /// Erases old items from now on.
    pub fn start(&mut self, folders: [&Path; 2]) -> Result<()> {
        let rules = Rules::new()?;
        let mut places = vec![self.main.clone()];
        for folder in folders {
            let own = folder.join(".trash");
            if !places.contains(&own) {
                places.push(own);
            }
        }
        let recordings = folders[0].to_owned();
        let (wake, woken) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        (self.wake, self.erased) = (Some(wake), Some(rx));
        std::thread::spawn(move || {
            give_way();
            let mut clock = (Instant::now(), now() / 1000);
            loop {
                let jump = now() / 1000 - clock.1 - clock.0.elapsed().as_secs() as i64;
                clock = (Instant::now(), now() / 1000);
                archive::tidy(&recordings);
                for place in &places {
                    // Somebody has set the clock. Nothing became older by that.
                    if jump > 60 {
                        postpone(place, jump);
                    }
                    for erased in rules.apply(place, clock.1, &space) {
                        if tx.send(erased).is_err() {
                            return;
                        }
                    }
                }
                if let Err(mpsc::RecvTimeoutError::Disconnected) = woken.recv_timeout(CHECK) {
                    return;
                }
            }
        });
        Ok(())
    }
    /// Moves `folder/name` here. Nothing is copied, so it takes no time and no space.
    pub fn take(&self, kind: &str, folder: &Path, name: &str) -> Result<()> {
        let source = folder.join(name);
        ensure!(
            source.symlink_metadata().is_ok_and(|m| m.is_dir()),
            "Not found: {name}"
        );
        if let Err(e) = put(&self.main, kind, &source, name) {
            // A folder cannot move to another disk without a copy. It stays on its own.
            let own = folder.join(".trash");
            if own == self.main {
                return Err(e);
            }
            put(&own, kind, &source, name)?;
        }
        // The disk may be full.
        if let Some(wake) = &self.wake {
            let _ = wake.send(());
        }
        Ok(())
    }
}

fn put(trash: &Path, kind: &str, source: &Path, name: &str) -> Result<()> {
    let mut at = Local::now();
    let (top, folder) = loop {
        let top = trash.join(format!("{DELETED}{}", at.format(TIME)));
        let folder = top.join(kind);
        if folder.join(name).symlink_metadata().is_err() {
            break (top, folder);
        }
        at += chrono::Duration::seconds(1);
    };
    let moved = fs::create_dir_all(&folder).and_then(|()| fs::rename(source, folder.join(name)));
    if moved.is_err() {
        // Only when they are empty.
        let _ = fs::remove_dir(&folder).and_then(|()| fs::remove_dir(&top));
    }
    moved.with_context(|| format!("Cannot move {name} to the trash"))
}

struct Rules {
    days: i64,
    /// Bytes that must stay free, or a share of the disk.
    free: Option<u64>,
}

/// The free and the total space at a path.
fn space(path: &Path) -> std::io::Result<(u64, u64)> {
    Ok((fs2::available_space(path)?, fs2::total_space(path)?))
}

struct Item {
    path: PathBuf,
    name: String,
    time: i64,
    /// What the disk gets back.
    size: u64,
}

impl Rules {
    fn new() -> Result<Self> {
        let number = |key: &str| -> Result<Option<u64>> {
            let Some(text) = env::var(key).ok().filter(|v| !v.is_empty()) else {
                return Ok(None);
            };
            let value = text.parse().ok().filter(|n| *n <= 1_000_000);
            value
                .with_context(|| format!("{key} must be a whole number"))
                .map(Some)
        };
        Ok(Self {
            days: number("LIVEREX_TRASH_DAYS")?.unwrap_or(30) as i64,
            free: number("LIVEREX_TRASH_FREE")?.map(|gb| gb * 1_000_000_000),
        })
    }
    fn apply(
        &self,
        trash: &Path,
        now: i64,
        space: &dyn Fn(&Path) -> std::io::Result<(u64, u64)>,
    ) -> Vec<Erased> {
        let (old, mut rest): (Vec<_>, Vec<_>) = items(trash)
            .into_iter()
            .partition(|i| now - i.time >= self.days * DAY);
        let mut erased = vec![];
        let mut report = |names: Vec<String>, reason: String| {
            if !names.is_empty() {
                erased.push(Erased { names, reason })
            }
        };
        let names = old.into_iter().filter_map(|i| erase(trash, i)).collect();
        report(names, format!("Deleted {} days ago or earlier", self.days));

        if let Ok((free, total)) = space(trash) {
            let wanted = self.free.unwrap_or((total / 10).max(20_000_000_000));
            let mut missing = wanted.saturating_sub(free);
            // An item that is still in use elsewhere gives no space back.
            rest.retain(|i| i.size > 0);
            rest.sort_by_key(|i| i.time);
            let mut names = vec![];
            for item in rest {
                if missing == 0 {
                    break;
                }
                let size = item.size;
                if let Some(name) = erase(trash, item) {
                    names.push(name);
                    missing = missing.saturating_sub(size);
                }
            }
            let gb = wanted.div_ceil(1_000_000_000);
            report(names, format!("Less than {gb} GB was free"));
        }
        erased
    }
}

fn deleted(name: &str) -> Option<i64> {
    let time = NaiveDateTime::parse_from_str(name.strip_prefix(DELETED)?, TIME).ok()?;
    Some(Local.from_local_datetime(&time).earliest()?.timestamp())
}

fn erase(trash: &Path, item: Item) -> Option<String> {
    // Links are never followed.
    let folder = item.path.symlink_metadata().ok()?.is_dir();
    let done = if folder {
        fs::remove_dir_all(&item.path)
    } else {
        fs::remove_file(&item.path)
    };
    if let Err(e) = done {
        eprintln!("Cannot erase {}: {e}", item.path.display());
        return None;
    }
    for parent in item.path.ancestors().skip(1) {
        if parent == trash || fs::remove_dir(parent).is_err() {
            break;
        }
    }
    Some(item.name)
}

/// Only what LiveRex or Samba has put here. Other files stay.
fn items(trash: &Path) -> Vec<Item> {
    let mut found = vec![];
    for top in fs::read_dir(trash).into_iter().flatten().flatten() {
        let name = top.file_name().to_string_lossy().into_owned();
        let time = deleted(&name);
        if (time.is_some() || name == SAMBA) && top.file_type().is_ok_and(|t| t.is_dir()) {
            collect(&top.path(), 1, time, &mut found);
        }
    }
    found
}
fn collect(folder: &Path, depth: usize, time: Option<i64>, found: &mut Vec<Item>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if depth + 1 < DEPTH && entry.file_type().is_ok_and(|t| t.is_dir()) {
            collect(&path, depth + 1, time, found);
            continue;
        }
        // Somebody may be erasing it over the network right now.
        if let Ok((newest, size)) = measure(&path) {
            found.push(Item {
                name: entry.file_name().to_string_lossy().into_owned(),
                time: time.unwrap_or(newest),
                path,
                size,
            });
        }
    }
}

/// The time of the last change in a folder and the space that only it takes.
fn measure(path: &Path) -> std::io::Result<(i64, u64)> {
    let info = path.symlink_metadata()?;
    #[cfg(unix)]
    let (mut newest, mut size) = {
        use std::os::unix::fs::MetadataExt;
        let only = info.is_file() && info.nlink() == 1;
        // Nobody can set this time, and a move changes it.
        (info.ctime(), if only { info.blocks() * 512 } else { 0 })
    };
    #[cfg(not(unix))]
    let (mut newest, mut size) = {
        let times = [info.modified(), info.created()].into_iter().flatten();
        let seconds = |t: std::time::SystemTime| {
            let since = t.duration_since(std::time::UNIX_EPOCH);
            since.map_or(0, |d| d.as_secs() as i64)
        };
        (
            times.map(seconds).max().unwrap_or(i64::MAX),
            if info.is_file() { info.len() } else { 0 },
        )
    };
    if info.is_dir() {
        for entry in fs::read_dir(path)? {
            let (time, more) = measure(&entry?.path())?;
            newest = newest.max(time);
            size += more;
        }
    }
    Ok((newest, size))
}

/// Gives everything its age back after the clock went forward by `jump` seconds.
fn postpone(trash: &Path, jump: i64) {
    let all: Vec<_> = fs::read_dir(trash)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    for top in all {
        let name = top.file_name().to_string_lossy().into_owned();
        let Some(mut time) = deleted(&name) else {
            continue;
        };
        time += jump;
        let free = loop {
            let Some(at) = Local.timestamp_opt(time, 0).single() else {
                break None;
            };
            let path = trash.join(format!("{DELETED}{}", at.format(TIME)));
            if path.symlink_metadata().is_err() {
                break Some(path);
            }
            time += 1;
        };
        if let Some(Err(e)) = free.map(|path| fs::rename(top.path(), path)) {
            eprintln!("Cannot keep {name} longer: {e}");
        }
    }
    // A change of the attributes sets the time that counts here.
    let mut found = vec![];
    if trash
        .join(SAMBA)
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir())
    {
        collect(&trash.join(SAMBA), 1, None, &mut found);
    }
    for item in found {
        let now = std::time::SystemTime::now();
        if !item.path.is_symlink() {
            let _ = fs::File::open(&item.path).and_then(|f| f.set_modified(now));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(trash: &Path) -> Vec<String> {
        let mut found = vec![];
        for top in fs::read_dir(trash).into_iter().flatten().flatten() {
            for file in ["exports/x/a", "recordings/x/a"] {
                if let Ok(text) = fs::read_to_string(top.path().join(file)) {
                    found.push(format!("{file} {text}"));
                }
            }
        }
        found.sort();
        found
    }

    #[test]
    fn items_with_the_same_name_stay_apart() -> Result<()> {
        let root = tempfile::tempdir()?;
        let exports = root.path().join("exports");
        let trash = Trash {
            main: root.path().join("trash"),
            wake: None,
            erased: None,
        };
        for text in ["1", "2", "3"] {
            fs::create_dir_all(exports.join("x"))?;
            fs::write(exports.join("x/a"), text)?;
            trash.take("exports", &exports, "x")?;
            assert!(!exports.join("x").exists());
        }
        assert_eq!(
            found(&trash.main),
            ["exports/x/a 1", "exports/x/a 2", "exports/x/a 3"]
        );
        assert!(trash.take("exports", &exports, "x").is_err());
        Ok(())
    }

    #[test]
    fn an_item_stays_on_its_disk() -> Result<()> {
        let root = tempfile::tempdir()?;
        let exports = root.path().join("exports");
        fs::create_dir_all(exports.join("x"))?;
        fs::write(exports.join("x/a"), "1")?;
        // A file in the place of the trash fails like another disk.
        let main = root.path().join("trash");
        fs::write(&main, "")?;
        let trash = Trash {
            main,
            wake: None,
            erased: None,
        };
        trash.take("exports", &exports, "x")?;
        assert_eq!(found(&exports.join(".trash")), ["exports/x/a 1"]);
        Ok(())
    }

    const GB: u64 = 1_000_000_000;
    const RULES: Rules = Rules {
        days: 30,
        free: None,
    };
    fn plenty(_: &Path) -> std::io::Result<(u64, u64)> {
        Ok((500 * GB, 1000 * GB))
    }
    /// Puts 4 KiB into the trash as if it was deleted `age` days before `now`.
    fn old(trash: &Path, now: i64, age: i64, name: &str) -> Result<()> {
        let at = Local.timestamp_opt(now - age * DAY, 0).unwrap();
        let folder = trash.join(format!("{DELETED}{}/recordings/{name}", at.format(TIME)));
        fs::create_dir_all(&folder)?;
        Ok(fs::write(folder.join("a"), [1; 4096])?)
    }
    fn names(trash: &Path) -> Vec<String> {
        let mut names: Vec<_> = items(trash).into_iter().map(|i| i.name).collect();
        names.sort();
        names
    }

    #[test]
    fn items_leave_after_their_days() -> Result<()> {
        let root = tempfile::tempdir()?;
        let trash = root.path();
        let now = now() / 1000;
        old(trash, now, 29, "young")?;
        old(trash, now, 31, "old")?;
        fs::create_dir_all(trash.join("mine/a/b"))?;
        fs::write(trash.join("deleted-by-hand"), "")?;
        // The clock went back: nothing is old.
        assert!(RULES.apply(trash, now - 40 * DAY, &plenty).is_empty());
        let erased = RULES.apply(trash, now, &plenty);
        assert_eq!(erased.len(), 1);
        assert_eq!(erased[0].names, ["old"]);
        assert_eq!(names(trash), ["young"]);
        // Its empty folders are gone, and strange files stay.
        assert_eq!(fs::read_dir(trash)?.count(), 3);
        Ok(())
    }

    #[test]
    fn a_full_disk_takes_the_oldest_first() -> Result<()> {
        let root = tempfile::tempdir()?;
        let trash = root.path();
        let now = now() / 1000;
        for (age, name) in [(3, "c"), (20, "a"), (10, "b")] {
            old(trash, now, age, name)?;
        }
        // One byte is missing, so one item is enough.
        let one = |_: &Path| Ok((100 * GB - 1, 1000 * GB));
        let erased = RULES.apply(trash, now, &one);
        assert_eq!(erased[0].names, ["a"]);
        assert_eq!(erased[0].reason, "Less than 100 GB was free");
        // A small disk keeps 20 GB.
        let small = |_: &Path| Ok((20 * GB, 100 * GB));
        assert!(RULES.apply(trash, now, &small).is_empty());
        let full = |_: &Path| Ok((0, 100 * GB));
        assert_eq!(RULES.apply(trash, now, &full)[0].names, ["b", "c"]);
        assert!(RULES.apply(trash, now, &full).is_empty());
        Ok(())
    }

    #[test]
    fn a_clock_that_jumps_makes_nothing_older() -> Result<()> {
        let root = tempfile::tempdir()?;
        let trash = root.path();
        let now = now() / 1000;
        old(trash, now, 1, "a")?;
        old(trash, now, 5, "b")?;
        postpone(trash, 300 * DAY);
        let later = now + 300 * DAY;
        assert!(RULES.apply(trash, later + 24 * DAY, &plenty).is_empty());
        let erased = RULES.apply(trash, later + 26 * DAY, &plenty);
        assert_eq!(erased[0].names, ["b"]);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn links_and_shared_files_are_safe() -> Result<()> {
        let root = tempfile::tempdir()?;
        let trash = root.path().join("trash");
        let project = root.path().join("project");
        fs::create_dir(&project)?;
        fs::write(project.join("a"), [1; 4096])?;
        let now = now() / 1000;
        old(&trash, now, 40, "x")?;
        let top = items(&trash)[0].path.clone();
        std::os::unix::fs::symlink(&project, top.join("inside"))?;
        std::os::unix::fs::symlink(&project, top.with_file_name("link"))?;
        std::os::unix::fs::symlink(root.path(), trash.join(SAMBA))?;
        std::os::unix::fs::symlink(&project, trash.join("deleted-2020-01-01_00-00-00"))?;
        RULES.apply(&trash, now, &plenty);
        assert!(names(&trash).is_empty());
        assert!(project.join("a").exists());
        // The project is still in use, so this copy gives no space.
        old(&trash, now, 1, "y")?;
        let copy = items(&trash)[0].path.join("a");
        fs::remove_file(&copy)?;
        fs::hard_link(project.join("a"), &copy)?;
        assert!(RULES.apply(&trash, now, &|_| Ok((0, GB))).is_empty());
        Ok(())
    }

    #[test]
    fn samba_files_count_from_their_removal() -> Result<()> {
        let root = tempfile::tempdir()?;
        let trash = root.path();
        let folder = trash.join("smb/recordings/x/media");
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("a"), [1; 10])?;
        let long_ago = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        #[cfg(unix)]
        fs::File::open(folder.join("a"))?.set_modified(long_ago)?;
        let _ = long_ago;
        let now = now() / 1000;
        assert!(RULES.apply(trash, now + 29 * DAY, &plenty).is_empty());
        let erased = RULES.apply(trash, now + 31 * DAY, &plenty);
        assert_eq!(erased[0].names, ["x"]);
        assert!(!trash.join(SAMBA).exists());
        Ok(())
    }
}
