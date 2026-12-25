//! Finds deleted files in the snapshots Windows takes of a drive (shadow copies: System Restore,
//! point-in-time restore, backups). They hold whole files, also where an SSD has erased the original.
//! Snapshots are only read, never made or removed.
use crate::files::free_name;
use crate::restore::Report;
use std::fs::OpenOptions;
use std::io::{Error, Result};
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub drive: char,
    /// Stands for the drive's root, without a backslash at its end.
    pub root: String,
    pub time: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub source: String,
    pub size: u64,
    /// When the snapshot was taken.
    pub taken: i64,
}

/// Every snapshot on this PC, newest first. Windows describes them only through WMI, so its own
/// PowerShell is asked. Takes a second or two.
pub fn shots() -> Result<Vec<Shot>> {
    const ASK: &str = "$ErrorActionPreference='Stop'; $s=@(Get-CimInstance Win32_ShadowCopy); $v=@{}; \
        Get-CimInstance Win32_Volume | Where-Object DriveLetter | ForEach-Object { $v[$_.DeviceID]=$_.DriveLetter }; \
        $s | ForEach-Object { \"$($v[$_.VolumeName])|$($_.DeviceObject)|$($_.InstallDate.ToFileTimeUtc())\" }";
    const NO_WINDOW: u32 = 0x0800_0000;
    let shell = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into()) + "\\System32\\WindowsPowerShell\\v1.0\\powershell.exe";
    let out = Command::new(shell).args(["-NoProfile", "-NonInteractive", "-Command", ASK]).creation_flags(NO_WINDOW).stdin(Stdio::null()).output()?;
    if !out.status.success() {
        return Err(Error::other("Windows' snapshot service is not available on this PC"));
    }
    Ok(parse(&String::from_utf8_lossy(&out.stdout)))
}

fn parse(text: &str) -> Vec<Shot> {
    let one = |l: &str| {
        let p: Vec<&str> = l.trim().split('|').collect();
        let [drive, root, time] = p[..] else { return None };
        let drive = drive.strip_suffix(':')?.chars().next()?.to_ascii_uppercase();
        root.starts_with("\\\\?\\GLOBALROOT\\Device\\").then_some(())?;
        Some(Shot { drive, root: root.trim_end_matches('\\').into(), time: time.parse().ok()? })
    };
    let mut v: Vec<Shot> = text.lines().filter_map(one).collect();
    v.sort_by_key(|s| std::cmp::Reverse(s.time));
    v
}

/// The newest copy of `path` from before it was deleted.
pub fn find(shots: &[Shot], path: &str, deleted: i64) -> Option<Found> {
    let drive = path.chars().next()?.to_ascii_uppercase();
    let rest = path.get(2..).filter(|r| r.starts_with('\\') && !r.contains("\\..\\"))?;
    shots.iter().filter(|s| s.drive == drive && s.time <= deleted).find_map(|s| {
        let source = format!("{}{rest}", s.root);
        let m = std::fs::symlink_metadata(&source).ok().filter(|m| m.is_file() && m.len() > 0)?;
        // One whose contents are only in the cloud cannot be read from a snapshot.
        const ELSEWHERE: u32 = 0x1000 | 0x4_0000 | 0x40_0000;
        (m.file_attributes() & ELSEWHERE == 0).then(|| Found { source, size: m.len(), taken: s.time })
    })
}

/// Copies `source` to `path`, or to "name (2).ext" beside it. Nothing is ever replaced.
pub fn copy_back(source: &str, path: &str) -> Result<Report> {
    let mut from = std::fs::File::open(source)?;
    let meta = from.metadata()?;
    let to = std::cell::RefCell::new(None);
    let made = free_name(path, |p| {
        *to.borrow_mut() = Some(OpenOptions::new().write(true).create_new(true).open(format!("\\\\?\\{p}"))?);
        Ok(())
    })?;
    let mut to = to.into_inner().unwrap();
    let done = to.set_len(meta.len()).and_then(|_| std::io::copy(&mut from, &mut to)).and_then(|n| {
        if n != meta.len() {
            return Err(Error::other("the copy ended early"));
        }
        let _ = meta.modified().and_then(|t| to.set_modified(t));
        to.sync_all()
    });
    drop(to);
    if let Err(e) = done {
        let _ = std::fs::remove_file(format!("\\\\?\\{made}")); // our own unfinished copy
        return Err(e);
    }
    Ok(Report { path: made.into(), size: meta.len(), damaged: 0, total: 0, fresh: false, all_zero: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read_and_nonsense_is_not() {
        let t = "C:|\\\\?\\GLOBALROOT\\Device\\HarddiskVolumeShadowCopy1|10\r\n|\\\\?\\GLOBALROOT\\Device\\X|5\r\nC:|\\\\?\\GLOBALROOT\\Device\\HarddiskVolumeShadowCopy2|20\r\nC:|D:\\|9\r\nbroken";
        let v = parse(t);
        assert_eq!(v.iter().map(|s| (s.drive, s.time)).collect::<Vec<_>>(), [('C', 20), ('C', 10)]);
        assert!(v[0].root.ends_with("ShadowCopy2"));
    }

    /// Plain folders stand in for snapshots.
    #[test]
    fn the_newest_copy_before_the_deletion_comes_back_beside_what_is_there() {
        let base = std::env::temp_dir().join(format!("uw-shots-{}", std::process::id())).to_string_lossy().into_owned();
        let shot = |n: i64| Shot { drive: 'Q', root: format!("{base}\\{n}"), time: n };
        for (n, text) in [(1, "one"), (2, "two"), (3, "three")] {
            std::fs::create_dir_all(format!("{base}\\{n}\\work")).unwrap();
            std::fs::write(format!("{base}\\{n}\\work\\a.txt"), text).unwrap();
        }
        std::fs::write(format!("{base}\\1\\work\\old.txt"), "old").unwrap();
        let shots = [shot(3), shot(2), shot(1)];
        let f = find(&shots, "q:\\work\\a.txt", 2).unwrap();
        assert_eq!((f.taken, f.size), (2, 3));
        assert_eq!(find(&shots, "Q:\\work\\old.txt", 9).unwrap().taken, 1);
        assert!(find(&shots, "Q:\\work\\a.txt", 0).is_none() && find(&shots, "R:\\work\\a.txt", 9).is_none() && find(&shots, "Q:\\work", 9).is_none());
        let to = format!("{base}\\back\\a.txt");
        assert_eq!(copy_back(&f.source, &to).unwrap().path.to_string_lossy(), to);
        assert!(copy_back(&f.source, &to).unwrap().path.ends_with("a (2).txt"));
        assert_eq!(std::fs::read(&to).unwrap(), b"two");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
