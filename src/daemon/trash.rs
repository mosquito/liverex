//! Deleted projects and exports wait here until somebody erases them. Every item
//! keeps its place: `deleted-<time>/recordings/<project>`, so it can be put back
//! by hand, and two items with the same name do not meet.
use super::*;

const DELETED: &str = "deleted-";
const TIME: &str = "%Y-%m-%d_%H-%M-%S";

pub struct Trash {
    main: PathBuf,
}

impl Trash {
    pub fn new(recordings: &Path) -> Self {
        let main = env::var_os("LIVEREX_TRASH").filter(|v| !v.is_empty());
        Self {
            main: main.map_or_else(|| recordings.join(".trash"), PathBuf::from),
        }
    }
    /// Moves `folder/name` here. Nothing is copied, so it takes no time and no space.
    pub fn take(&self, kind: &str, folder: &Path, name: &str) -> Result<()> {
        let source = folder.join(name);
        ensure!(
            source.symlink_metadata().is_ok_and(|m| m.is_dir()),
            "Not found: {name}"
        );
        let Err(first) = put(&self.main, kind, &source, name) else {
            return Ok(());
        };
        // A folder cannot move to another disk without a copy. It stays on its own.
        let own = folder.join(".trash");
        if own == self.main {
            return Err(first);
        }
        put(&own, kind, &source, name)
    }
}

fn put(trash: &Path, kind: &str, source: &Path, name: &str) -> Result<()> {
    let mut at = chrono::Local::now();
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
        Trash { main }.take("exports", &exports, "x")?;
        assert_eq!(found(&exports.join(".trash")), ["exports/x/a 1"]);
        Ok(())
    }
}
