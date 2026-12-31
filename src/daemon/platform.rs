use super::*;
fn run(bin: &str, args: &[&str]) -> Result<String> {
    let output = command(bin).args(args).output()?;
    ensure!(
        output.status.success(),
        "Cannot run {bin}. Check permissions."
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}
fn ps(script: &str) -> Result<String> {
    run(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("$ErrorActionPreference='Stop'; {script}"),
        ],
    )
}
const TIME_SERVICES: [&str; 6] = [
    "systemd-timesyncd",
    "chrony",
    "chronyd",
    "ntp",
    "ntpd",
    "ntpsec",
];
/// Reads one state per line. Without systemd there is none.
fn any_active(states: &str) -> Option<bool> {
    let mut states = states.lines().map(str::trim).peekable();
    states.peek()?;
    Some(states.any(|s| matches!(s, "active" | "activating" | "reloading")))
}
pub fn zone() -> String {
    iana_time_zone::get_timezone().unwrap_or("UTC".into())
}
/// Must not disturb the system: it runs again and again.
pub fn ntp() -> Option<bool> {
    let value = match env::consts::OS {
        // timedatectl would start a service that stops again half a minute later.
        // The kernel logs both, and on a slow console that costs audio.
        "linux" => {
            let units = command("systemctl")
                .arg("is-active")
                .args(TIME_SERVICES)
                .output()
                .ok()?;
            return any_active(&String::from_utf8_lossy(&units.stdout));
        }
        "macos" => run("/usr/sbin/systemsetup", &["-getusingnetworktime"]),
        "windows" => ps("(Get-Service W32Time).Status.ToString()"),
        _ => return None,
    }
    .ok()?;
    match value
        .split_whitespace()
        .last()?
        .to_ascii_lowercase()
        .as_str()
    {
        "on" | "yes" | "running" => Some(true),
        "off" | "no" | "stopped" => Some(false),
        _ => None,
    }
}
fn local_time(local: &str) -> Result<chrono::NaiveDateTime> {
    const FORMAT: &str = "%Y-%m-%dT%H:%M:%S";
    chrono::NaiveDateTime::parse_from_str(local, FORMAT)
        .ok()
        .filter(|date| local.starts_with("20") && date.format(FORMAT).to_string() == local)
        .context("Check the date")
}
/// Goes past a running time service. timedatectl refuses while there is one, and
/// systemd-timesyncd, once stopped, does not start again with an earlier time than it
/// has seen. While it runs it takes the new time over, or corrects it if it is online.
fn force_time(local: &str) -> Result<String> {
    let done = run("date", &["--set", local])?;
    // Nobody else writes the hardware clock before the network has confirmed the time.
    if Path::new("/dev/rtc0").exists() {
        let zone = match fs::read_to_string("/etc/adjtime") {
            Ok(text) if text.lines().nth(2) == Some("LOCAL") => "--localtime",
            _ => "--utc",
        };
        if let Err(e) = run("hwclock", &["--systohc", "--noadjfile", zone]) {
            eprintln!("The time is set, but will be lost with a restart: {e}");
        }
    }
    Ok(done)
}
/// The operator is right about the time, whatever a time service says.
pub fn set_time(local: &str) -> Result<()> {
    let date = local_time(local)?;
    match env::consts::OS {
        // Without CAP_SYS_TIME there may still be a polkit rule.
        "linux" => force_time(local).or_else(|_| {
            run(
                "timedatectl",
                &["--no-ask-password", "set-time", &local.replace('T', " ")],
            )
        }),
        "macos" => run("/bin/date", &[&date.format("%m%d%H%M%Y.%S").to_string()]),
        "windows" => ps(&format!(
            "Set-Date -Date ([DateTime]::ParseExact('{local}','yyyy-MM-ddTHH:mm:ss',[cultureinfo]::InvariantCulture))"
        )),
        _ => bail!("Unsupported system"),
    }?;
    Ok(())
}
fn mac(args: &[&str]) -> Result<V> {
    use std::io::Write;
    use std::process::Stdio;
    let data = command("diskutil").args(args).output()?;
    ensure!(data.status.success(), "Cannot list disks");
    let mut child = command("plutil")
        .args(["-convert", "json", "-o", "-", "--", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&data.stdout)?;
    Ok(serde_json::from_slice(&child.wait_with_output()?.stdout)?)
}
/// Fills in the filesystem and the label if lsblk does not know them. The one of
/// Alpine, so also of the container, is built without udev and would have to read
/// the disk itself, which LiveRex may not.
fn ask_udev(device: &mut V) {
    if device["fstype"].is_null()
        && let Some(number) = device["maj:min"].as_str()
        && let Ok(text) = fs::read_to_string(format!("/run/udev/data/b{}", number.trim()))
    {
        (device["fstype"], device["label"]) = filesystem(&text);
    }
    let parts = device.get_mut("children").and_then(V::as_array_mut);
    parts.into_iter().flatten().for_each(ask_udev);
}
/// The type and the label in an entry of the udev database.
fn filesystem(entry: &str) -> (V, V) {
    let value = |key| entry.lines().find_map(|line| line.strip_prefix(key));
    let label = value("E:ID_FS_LABEL_ENC=").map(|text| {
        // Unusual characters are written as \x20.
        let mut parts = text.split("\\x");
        let mut out = parts.next().unwrap_or_default().as_bytes().to_vec();
        for part in parts {
            let code = part.get(..2).and_then(|c| u8::from_str_radix(c, 16).ok());
            out.extend(code);
            out.extend(part.get(2..).unwrap_or_default().as_bytes());
        }
        String::from_utf8_lossy(&out).into_owned()
    });
    (json!(value("E:ID_FS_TYPE=")), json!(label))
}
pub fn drives() -> Result<Vec<V>> {
    let mut list = vec![];
    match env::consts::OS {
        "linux" => {
            let mut data: V = serde_json::from_str(&run(
                "lsblk",
                &[
                    "-J",
                    "--tree",
                    "-o",
                    "PATH,TYPE,TRAN,FSTYPE,LABEL,MOUNTPOINT,MAJ:MIN",
                ],
            )?)?;
            for disk in data["blockdevices"].as_array_mut().into_iter().flatten() {
                ask_udev(disk);
            }
            for disk in array(&data["blockdevices"])
                .iter()
                .filter(|d| d["tran"] == "usb")
            {
                for p in disk
                    .get("children")
                    .and_then(V::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(disk))
                {
                    if p["fstype"].is_string()
                        && !matches!(
                            p["mountpoint"].as_str(),
                            Some("/" | "/boot" | "/home" | "[SWAP]")
                        )
                    {
                        list.push(json!({"id":p["path"],"device":disk["path"],"fs":p["fstype"],"name":p["label"],"path":p["mountpoint"]}))
                    }
                }
            }
        }
        "macos" => {
            for disk in
                array(&mac(&["list", "-plist", "external", "physical"])?["AllDisksAndPartitions"])
            {
                let parts = array(&disk["Partitions"]);
                for p in if parts.is_empty() {
                    std::slice::from_ref(disk)
                } else {
                    parts
                } {
                    if p["Content"] == "EFI" {
                        continue;
                    }
                    let info = mac(&["info", "-plist", string(&p["DeviceIdentifier"])?])?;
                    if info["Internal"] == false && info["BusProtocol"] == "USB" {
                        list.push(json!({"id":p["DeviceIdentifier"],"device":disk["DeviceIdentifier"],"fs":info["FilesystemName"],"name":info["VolumeName"],"path":info["MountPoint"]}))
                    }
                }
            }
        }
        "windows" => {
            list = serde_json::from_str(&ps(
                r#"$v=@(Get-Disk | Where-Object { $_.BusType -eq 'USB' -and !$_.IsSystem -and !$_.IsBoot } | Get-Partition | ForEach-Object {
 $p=$_; $vol=$p | Get-Volume; if($vol.FileSystem){[pscustomobject]@{id="$($p.DiskNumber)-$($p.PartitionNumber)";name=$vol.FileSystemLabel;path=if($vol.DriveLetter){"$($vol.DriveLetter):\"};fs=$vol.FileSystem;device=$p.DiskNumber}}
 }); ConvertTo-Json -Compress -InputObject $v"#,
            )?)?
        }
        _ => (),
    }
    for d in &mut list {
        if d["name"].as_str().is_none_or(str::is_empty) {
            d["name"] = d["id"].clone()
        }
        let path = d["path"].as_str().filter(|s| !s.is_empty());
        let free = path
            .and_then(|p| fs2::available_space(p).ok())
            .unwrap_or_default();
        d["status"] = if path.is_some() {
            "Mounted"
        } else {
            "Unmounted"
        }
        .into();
        d["free"] = (free as f64 / 1e9).into();
        d["entries"] = json!([]);
        if ["vfat", "fat32", "ms-dos"].iter().any(|prefix| {
            d["fs"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .starts_with(prefix)
        }) {
            d["fs"] = "FAT32".into()
        }
    }
    Ok(list)
}
/// All folders, then the first files, and how many files there are besides. Every
/// client gets the list with every change, so it must not grow with the drive.
fn entries(dir: &Path, root: &Path) -> Result<(Vec<V>, usize)> {
    let (mut folders, mut files) = (vec![], vec![]);
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || component(&name).is_err() {
            continue;
        }
        let path = item.path();
        let path = path
            .strip_prefix(root)?
            .to_string_lossy()
            .replace('\\', "/");
        let kind = item.file_type()?;
        if kind.is_dir() {
            folders.push((name.to_lowercase(), json!({"path":path})));
        } else if kind.is_file() {
            files.push((name.to_lowercase(), path, item));
        }
    }
    folders.sort_by(|a, b| a.0.cmp(&b.0));
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let more = files.len().saturating_sub(LISTED_FILES);
    files.truncate(LISTED_FILES);
    let mut list: Vec<V> = folders.into_iter().map(|(_, folder)| folder).collect();
    for (_, path, item) in files {
        list.push(json!({"path":path,"size":item.metadata()?.len() as f64 / 1e9}));
    }
    Ok((list, more))
}
const LISTED_FILES: usize = 200;
fn component(name: &str) -> Result<&str> {
    ensure!(
        !name.trim().is_empty()
            && name.len() <= 255
            && !name.ends_with(['.', ' '])
            && !name.contains(['/', ':', '\\'])
            && !name.chars().any(char::is_control),
        "Invalid folder"
    );
    Ok(name)
}
fn folder(d: &V, p: &V) -> Result<PathBuf> {
    ensure!(d["status"] == "Mounted", "Select a mounted drive");
    let mut path = PathBuf::from(string(&d["path"])?);
    if let Some(v) = p.get("folder")
        && !string(v)?.is_empty()
    {
        for part in string(v)?.split('/') {
            path.push(component(part)?);
            ensure!(path.symlink_metadata()?.is_dir(), "Invalid folder")
        }
    }
    Ok(path)
}
pub fn destination(s: &mut V, p: &V) -> Result<PathBuf> {
    s["drives"] = json!(drives()?);
    folder(
        array(&s["drives"])
            .iter()
            .find(|d| d["id"] == p["drive"])
            .context("Drive unavailable")?,
        p,
    )
}
pub fn usb(s: &mut V, method: &str, p: &V, root: &Path, exports: &Path) -> Result<()> {
    let mut list = drives()?;
    let Some(i) = list
        .iter()
        .position(|v| v["id"] == p["drive"] || method == "usb.list" && p["drive"].is_null())
    else {
        ensure!(method == "usb.list", "Drive unavailable");
        s["drives"] = json!(list);
        return Ok(());
    };
    let d = &list[i];
    if matches!(method, "usb.mount" | "usb.eject") {
        let eject = method == "usb.eject";
        let id = string(&d["id"])?;
        ensure!(
            eject == (d["status"] == "Mounted") && s["job"]["status"] != "Running",
            "Check the drive and export"
        );
        if eject {
            if let Some(start) = p.get("start") {
                let job = &s["job"];
                ensure!(
                    job["start"] == *start
                        && job["drive"] == d["id"]
                        && job["target"] == "usb"
                        && job["status"] == "Completed"
                        && job["ejected"] != true,
                    "Check the completed export"
                );
                let path = Path::new(string(&job["path"])?);
                ensure!(
                    path.starts_with(string(&d["path"])?) && path.is_dir(),
                    "Check the USB drive"
                );
                ensure!(
                    !list.iter().any(|v| v["device"] == d["device"]
                        && v["id"] != d["id"]
                        && v["status"] == "Mounted"),
                    "Eject the other volumes first"
                );
            }
            for v in list
                .iter()
                .filter(|v| v["device"] == d["device"] && v["status"] == "Mounted")
            {
                let mount = Path::new(string(&v["path"])?).canonicalize()?;
                ensure!(
                    !root.starts_with(&mount)
                        && !exports
                            .canonicalize()
                            .is_ok_and(|dir| dir.starts_with(&mount)),
                    "Recorder disk in use"
                );
            }
        }
        match env::consts::OS {
            "linux" => {
                if eject {
                    run("udisksctl", &["unmount", "--no-user-interaction", "-b", id])?
                } else {
                    run(
                        "udisksctl",
                        &[
                            "mount",
                            "--no-user-interaction",
                            "-b",
                            id,
                            "--options",
                            "noexec,nosymfollow",
                        ],
                    )?
                }
            }
            "macos" => {
                if eject {
                    run("diskutil", &["eject", string(&d["device"])?])?
                } else {
                    run("diskutil", &["mount", id])?
                }
            }
            "windows" => {
                if eject {
                    let letter = string(&d["path"])?.chars().next().context("Missing disk")?;
                    ensure!(letter.is_ascii_alphabetic(), "Invalid disk");
                    ps(&format!(
                        "(New-Object -ComObject Shell.Application).Namespace(17).ParseName('{letter}:').InvokeVerb('Eject')"
                    ))?
                } else {
                    let (disk, part) = id.split_once('-').context("Invalid disk")?;
                    ps(&format!(
                        "Add-PartitionAccessPath -DiskNumber {} -PartitionNumber {} -AssignDriveLetter",
                        disk.parse::<u32>()?,
                        part.parse::<u32>()?
                    ))?
                }
            }
            _ => bail!("Unsupported system"),
        };
        list = drives()?;
        if eject && s["job"]["drive"] == p["drive"] && s["job"]["status"] == "Completed" {
            ensure!(
                !list
                    .iter()
                    .any(|v| v["id"] == p["drive"] && v["status"] == "Mounted"),
                "Drive still mounted"
            );
            s["job"]["ejected"] = true.into();
        }
    } else if d["status"] == "Mounted" {
        let path = folder(d, p)?;
        if method == "usb.mkdir" {
            fs::create_dir(path.join(component(string(&p["name"])?)?))?
        }
        let (entries, more) = entries(&path, Path::new(string(&d["path"])?))?;
        list[i]["entries"] = entries.into();
        list[i]["more"] = more.into();
        list[i]["folder"] = p["folder"].as_str().unwrap_or_default().into();
    }
    s["drives"] = json!(list);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_running_time_service_counts() {
        assert_eq!(any_active("active\ninactive\n"), Some(true));
        assert_eq!(any_active("inactive\nactivating\n"), Some(true));
        assert_eq!(any_active("inactive\nfailed\n"), Some(false));
        assert_eq!(any_active(""), None);
    }

    #[test]
    fn udev_knows_the_filesystem_and_the_label() {
        let entry = "S:disk/by-uuid/1\nE:ID_FS_LABEL=My_Drive\n\
                     E:ID_FS_LABEL_ENC=My\\x20\\xc3\\x9cbung\nE:ID_FS_TYPE=exfat\n";
        assert_eq!(filesystem(entry), (json!("exfat"), json!("My Übung")));
        assert_eq!(filesystem("E:ID_FS_TYPE=vfat\n"), (json!("vfat"), V::Null));
        assert_eq!(filesystem("E:ID_BUS=usb\n"), (V::Null, V::Null));
        assert_eq!(filesystem("E:ID_FS_LABEL_ENC=a\\x\n").1, "a");
    }

    #[test]
    fn folders_come_first_and_files_are_not_all_listed() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Концерты");
        for name in ["b", "A", ".hidden"] {
            fs::create_dir_all(dir.join(name)).unwrap();
        }
        for i in 0..LISTED_FILES + 3 {
            fs::write(dir.join(format!("{i:04}.wav")), [0; 1000]).unwrap();
        }
        let (list, more) = entries(&dir, root.path()).unwrap();
        assert_eq!(more, 3);
        assert_eq!(list.len(), LISTED_FILES + 2);
        assert_eq!(list[0], json!({"path":"Концерты/A"}));
        assert_eq!(list[1], json!({"path":"Концерты/b"}));
        assert_eq!(list[2], json!({"path":"Концерты/0000.wav","size":1e-6}));
    }

    #[test]
    fn only_dates_that_exist_reach_the_clock() {
        assert!(local_time("2028-02-29T14:35:12").is_ok());
        for wrong in [
            "2027-02-29T14:35:12",
            "2027-02-28T25:00:00",
            "1999-12-31T23:59:59",
            "2027-2-3T4:05:06",
            "2027-02-03T04:05:06;x",
            "--help",
        ] {
            assert!(local_time(wrong).is_err(), "{wrong}");
        }
    }
}
