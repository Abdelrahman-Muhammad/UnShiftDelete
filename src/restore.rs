//! Copies a deleted file's contents to a folder on another drive.
use crate::chance::{Media, State};
use crate::ntfs::Run;
use crate::volume::{Layout, Source, Tracked, Volume};
use crate::win::real_path;
use std::fs::{File, OpenOptions};
use std::io::{Error, Result, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

pub struct Report {
    pub path: PathBuf,
    pub size: u64,
    /// Clusters that were gone and were filled with zeros.
    pub damaged: u64,
    pub total: u64,
    /// Changed so close to its deletion that the contents may be stale.
    pub fresh: bool,
    pub all_zero: bool,
}

pub fn summary(r: &Report) -> String {
    let mut s = format!("restored {} bytes to {}", r.size, r.path.display());
    if r.damaged > 0 {
        s += &format!("\n  DAMAGED: {} of {} clusters were overwritten and are filled with zeros", r.damaged, r.total);
    }
    if r.all_zero {
        s += "\n  WARNING: everything read back as zeros, the contents are probably gone";
    } else if r.fresh {
        s += "\n  WARNING: changed just before deletion, open it and check the contents";
    }
    s
}

/// Fails if `folder` is on `letter`: writing there could overwrite the very file being saved.
fn check_target(folder: &Path, letter: char) -> Result<()> {
    if !folder.is_absolute() {
        return Err(Error::other("give the target folder as a full path, like G:\\Recovered"));
    }
    // Checked on the nearest folder that exists, before creating anything.
    let existing = folder.ancestors().find(|p| p.exists()).ok_or_else(|| Error::other("target drive not found"))?;
    let real = real_path(&existing.to_string_lossy())?;
    if real.to_uppercase().starts_with(&format!("{letter}:")) {
        return Err(Error::other(format!("the target must be on another drive than {letter}:, or it could overwrite the file")));
    }
    Ok(())
}

/// Creates a new file, never touching an existing one.
fn create(folder: &Path, name: &str) -> Result<(File, PathBuf)> {
    let n = Path::new(name);
    let stem = n.file_stem().unwrap_or_default().to_string_lossy();
    let ext = n.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for i in 1..1000 {
        let p = folder.join(if i == 1 { name.to_string() } else { format!("{stem} ({i}){ext}") });
        match OpenOptions::new().write(true).create_new(true).open(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            r => return r.map(|f| (f, p)),
        }
    }
    Err(Error::other("too many files with that name in the target folder"))
}

/// Writes `size` bytes. Holes, lost clusters and bytes past `written` become zeros.
/// Returns whether every byte was zero.
fn copy(
    runs: &[Run],
    cluster: u64,
    size: u64,
    written: u64,
    lost: impl Fn(u64) -> bool,
    read: impl Fn(u64, u64) -> Result<Vec<u8>>,
    out: &mut (impl Write + Seek),
) -> Result<bool> {
    const CHUNK: u64 = 256;
    let end = size.min(written);
    let (mut pos, mut n, mut zero) = (0u64, 0u64, true);
    out.seek(SeekFrom::Start(0))?;
    for r in runs {
        let mut done = 0;
        while done < r.len && pos < size {
            let count = (r.len - done).min(CHUNK);
            let mut buf = match r.lcn {
                Some(lcn) => read(lcn + done, count)?,
                None => vec![0; (count * cluster) as usize],
            };
            if r.lcn.is_some() {
                for k in (0..count).filter(|k| lost(n + k)) {
                    buf[(k * cluster) as usize..((k + 1) * cluster) as usize].fill(0);
                }
                n += count;
            }
            let valid = end.saturating_sub(pos).min(buf.len() as u64) as usize;
            buf[valid..].fill(0);
            buf.truncate((size - pos).min(buf.len() as u64) as usize);
            zero &= buf.iter().all(|b| *b == 0);
            out.write_all(&buf)?;
            pos += buf.len() as u64;
            done += count;
        }
    }
    Ok(zero)
}

pub fn restore(v: &mut Volume, t: &mut Tracked, original: &str, folder: &str) -> Result<Report> {
    let folder = Path::new(folder);
    check_target(folder, v.letter)?;
    let mut state = t.refresh(v, true);
    match state {
        State::Clusters { intact: 0, .. } => return Err(Error::other("all of its clusters were overwritten")),
        State::Unsupported => return Err(Error::other("it was compressed or encrypted by Windows, which is not supported yet")),
        State::NeverFlushed => return Err(Error::other("it was deleted before Windows recorded its location")),
        State::RecordReused => return Err(Error::other("its table entry was reused, so its location is unknown")),
        _ => {}
    }
    let l = t.layout().ok_or_else(|| Error::other("location unknown"))?.clone();
    std::fs::create_dir_all(folder)?;
    let name = original.rsplit('\\').next().unwrap_or(original);
    let (mut f, mut path) = create(folder, name)?;

    let mut run = || -> Result<(u64, u64, bool, bool)> {
        f.set_len(l.size)?; // a full drive fails here, before copying
        let mut result = (0, 0, false, false);
        if let Some(data) = &l.resident {
            f.write_all(data)?;
        } else if l.size > 0 {
            // Copy again if clusters were reallocated while copying.
            for attempt in 1.. {
                let zero = copy(&l.runs, v.cluster, l.size, l.written, |n| t.is_lost(n), |c, n| v.read_clusters(c, n), &mut f)?;
                let after = t.refresh(v, true);
                let State::Clusters { total, intact, fresh } = after else { return Err(Error::other("lost track of the file")) };
                result = (total - intact, total, fresh, zero);
                if after == state {
                    break;
                }
                if attempt == 5 {
                    return Err(Error::other("the file is being overwritten right now"));
                }
                state = after;
            }
        }
        if l.modified > 0 {
            // FILETIME counts from 1601, SystemTime from 1970.
            let since = (l.modified as u64).saturating_sub(116_444_736_000_000_000);
            let _ = f.set_modified(UNIX_EPOCH + Duration::from_nanos(since * 100));
        }
        f.sync_all()?;
        Ok(result)
    };
    let done = run();
    drop(f);
    let (damaged, total, fresh, all_zero) = done.inspect_err(|_| {
        let _ = std::fs::remove_file(&path); // our own unfinished copy
    })?;
    if damaged > 0 {
        let p = path.with_file_name(format!("DAMAGED {}", path.file_name().unwrap().to_string_lossy()));
        if !p.exists() && std::fs::rename(&path, &p).is_ok() {
            path = p;
        }
    }
    let fresh = fresh || (all_zero && v.media == Media::Trim);
    Ok(Report { path, size: l.size, damaged, total, fresh, all_zero })
}

/// The same for a file found by a deep scan. `lost`: which of its clusters are in use again.
pub fn restore_layout(v: &dyn Source, letter: char, l: &Layout, lost: &[u64], original: &str, folder: &str) -> Result<Report> {
    let folder = Path::new(folder);
    check_target(folder, letter)?;
    let total = l.clusters();
    let damaged = (lost.len() as u64 + l.missing).min(total);
    if l.resident.is_none() && damaged == total {
        return Err(Error::other("all of its clusters were overwritten"));
    }
    if l.encoded {
        return Err(Error::other("it was compressed or encrypted by Windows, which is not supported yet"));
    }
    std::fs::create_dir_all(folder)?;
    let (mut f, mut path) = create(folder, original.rsplit('\\').next().unwrap_or(original))?;
    let mut run = || -> Result<bool> {
        f.set_len(l.size)?; // a full drive fails here, before copying
        let zero = match &l.resident {
            Some(data) => f.write_all(data).map(|_| false)?,
            None => copy(&l.runs, v.cluster(), l.size, l.written, |n| lost.binary_search(&n).is_ok(), |c, n| v.read_clusters(c, n), &mut f)?,
        };
        if l.modified > 0 {
            let since = (l.modified as u64).saturating_sub(116_444_736_000_000_000);
            let _ = f.set_modified(UNIX_EPOCH + Duration::from_nanos(since * 100));
        }
        f.sync_all()?;
        Ok(zero)
    };
    let done = run();
    drop(f);
    let all_zero = done.inspect_err(|_| {
        let _ = std::fs::remove_file(&path); // our own unfinished copy
    })?;
    if damaged > 0 {
        let p = path.with_file_name(format!("DAMAGED {}", path.file_name().unwrap().to_string_lossy()));
        if !p.exists() && std::fs::rename(&path, &p).is_ok() {
            path = p;
        }
    }
    Ok(Report { path, size: l.size, damaged, total, fresh: false, all_zero })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn lost_clusters_holes_and_unwritten_tail_become_zeros() {
        // Two clusters at 10, a hole, two at 20; 4-byte clusters filled with their own number.
        let runs = [Run { lcn: Some(10), len: 2 }, Run { lcn: None, len: 1 }, Run { lcn: Some(20), len: 2 }];
        let read = |lcn: u64, n: u64| Ok((lcn..lcn + n).flat_map(|c| [c as u8; 4]).collect());
        let mut out = Cursor::new(Vec::new());
        // On-disk cluster 1 (at 11) is lost, 18 bytes long, only 17 ever written.
        let zero = copy(&runs, 4, 18, 17, |n| n == 1, read, &mut out).unwrap();
        assert!(!zero);
        assert_eq!(out.into_inner(), [10, 10, 10, 10, 0, 0, 0, 0, 0, 0, 0, 0, 20, 20, 20, 20, 21, 0]);
    }

    #[test]
    fn same_drive_is_refused() {
        let e = check_target(Path::new("C:\\no-such-folder\\x"), 'C').unwrap_err();
        assert!(e.to_string().contains("another drive"));
        assert!(check_target(Path::new("relative"), 'C').is_err());
    }
}
