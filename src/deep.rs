//! Searches a whole drive for files deleted long ago, by going through its file table instead of
//! its journal. Only reads. Also the way to search drives that are not watched, as memory cards.
use crate::bin;
use crate::chance::{estimate, is_stub, Estimate, State};
use crate::check::{check, Check};
use crate::fat::Fat;
use crate::noise::{extension, is_system, noise};
use crate::ntfs::*;
use crate::restore::restore_layout;
use crate::volume::{Layout, Source, Volume};
use crate::watcher::{new_id, Event, Request};
use crate::win::file_system;
use std::collections::HashMap;
use std::io::{Error, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// More than anyone looks through. People's own types of files stay first, then the newest.
pub const MOST: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    /// Going through the table, in percent.
    Reading(u8),
    /// Looking into what was found: how many of them.
    Checking(usize),
    Done,
}

pub struct Progress {
    pub stage: Stage,
    pub found: usize,
    /// Found too, but left out because there were more than `MOST`.
    pub more: usize,
}

/// Types people make or collect themselves. Programs leave behind far more of the others.
const PERSONAL: &str = " jpg jpeg png gif webp heic heif bmp tif tiff raw dng cr2 cr3 nef arw orf rw2 raf psd ai svg \
mp4 mov mkv avi wmv m4v 3gp webm mts m2ts mpg mpeg mp3 m4a wav flac ogg opus aac wma amr \
pdf doc docx odt rtf txt md epub xls xlsx ods csv ppt pptx odp pub one msg eml pst \
zip rar 7z iso blend skp dwg dxf stl prproj aep fla indd kdbx db sqlite accdb mdb ";

/// The order to keep them in when there are too many.
fn rank(i: &Item) -> (bool, std::cmp::Reverse<i64>) {
    let ext = extension(&i.path).to_lowercase();
    (ext.is_empty() || !PERSONAL.contains(&format!(" {ext} ")), std::cmp::Reverse(i.time))
}

struct Item {
    id: usize,
    path: String,
    time: i64,
    layout: Layout,
    shown: Estimate,
    check: Check,
}

/// How a file is doing now, with what of it was overwritten.
fn look(v: &dyn Source, l: &Layout, c: Check) -> (Estimate, u8, Vec<u64>) {
    let (mut lost, mut last) = (Vec::new(), 0);
    let state = if let Some(b) = &l.resident {
        if is_stub(b) { State::Stub } else { State::Resident }
    } else if l.encoded || l.clusters() == 0 {
        State::Unsupported
    } else {
        let total = l.clusters();
        let ok = v.allocated(l, &mut |n| lost.push(n));
        last = if ok.is_ok() { lost.len() as u64 + l.missing } else { total };
        last = (last.min(total) * 100).div_ceil(total);
        State::Clusters { total, intact: if ok.is_ok() { total.saturating_sub(lost.len() as u64 + l.missing) } else { 0 }, fresh: false }
    };
    (estimate(state, v.media(), c, false), last as u8, lost)
}

/// Finds deleted files on `drive`, then answers requests about them until `stop`.
pub fn scan(drive: char, requests: Receiver<Request>, stop: &AtomicBool, sink: &dyn Fn(Event), tell: &dyn Fn(Progress)) -> Result<()> {
    let going = || !stop.load(Ordering::Relaxed);
    let mut found: Vec<Item> = Vec::new();
    let mut more = 0;
    let mut told = Instant::now();
    // What will not come back at all would only hide the rest.
    let mut add = |v: &dyn Source, path: String, time: i64, layout: Layout| {
        if layout.size == 0 || is_system(&path) || noise(&path.to_lowercase()) != 0 {
            return found.len();
        }
        let (e, _, _) = look(v, &layout, Check::Waiting);
        if e.percent > 1 {
            found.push(Item { id: new_id(), path, time, layout, shown: e, check: Check::Waiting });
            if found.len() > 2 * MOST {
                found.sort_by_key(rank);
                more += found.len() - MOST;
                found.truncate(MOST);
            }
        }
        found.len()
    };
    let mut step = |done: u64, all: u64, n: usize| {
        if told.elapsed() > Duration::from_millis(300) {
            told = Instant::now();
            tell(Progress { stage: Stage::Reading((done * 100 / all.max(1)).min(99) as u8), found: n, more: 0 });
        }
        going()
    };
    let mut source: Box<dyn Source> = if file_system(drive).is_some_and(|f| f == "NTFS") {
        let v = Volume::open_table(drive)?;
        table(&v, &mut |p, t, l| add(&v, p, t, l), &mut step)?;
        Box::new(v)
    } else {
        let v = Fat::open(drive)?;
        let n = std::cell::Cell::new(0);
        v.deleted(&mut |e| n.set(add(&v, format!("{drive}:\\{}", e.path), e.modified, e.layout)), &mut |a, b| step(a, b, n.get()));
        Box::new(v)
    };
    found.sort_by_key(rank);
    more += found.len().saturating_sub(MOST);
    found.truncate(MOST);
    let update = |i: &Item, first: bool, lost: u8| {
        sink(Event::Update { id: i.id, drive, path: i.path.clone(), time: i.time, size: Some(i.layout.size), binned: false, first, lost, estimate: i.shown.clone() })
    };
    found.iter().for_each(|i| update(i, true, 0));

    // In the order they lie on the drive, which is by far the fastest, with anything asked for in between.
    let mut order: Vec<usize> = (0..found.len()).collect();
    order.sort_by_key(|n| found[*n].layout.runs.iter().find_map(|r| r.lcn));
    let mut next = 0;
    let mut fresh = Instant::now();
    while going() {
        let wait = if next < found.len() { Duration::ZERO } else { Duration::from_millis(300) };
        match requests.recv_timeout(wait) {
            Ok(r) => {
                if fresh.elapsed() > Duration::from_secs(5) {
                    source.refresh()?;
                    fresh = Instant::now();
                }
                match r {
                    Request::Refresh => {} // scanned again instead
                    Request::Restore { id, folder } => {
                        sink(Event::Restoring { id });
                        let result = match found.iter().find(|i| i.id == id) {
                            Some(i) => {
                                let (_, _, lost) = look(&*source, &i.layout, i.check);
                                restore_layout(&*source, drive, &i.layout, &lost, &i.path, &folder)
                            }
                            None => Err(Error::other("it is no longer being followed")),
                        };
                        sink(Event::Restored { id, result });
                    }
                    Request::Read { id, limit } => {
                        let l = found.iter().find(|i| i.id == id).map(|i| &i.layout);
                        let result = l.and_then(|l| source.read_part(l, 0, l.size.min(limit))).ok_or_else(|| Error::other("the drive could not be read"));
                        sink(Event::Contents { id, result });
                    }
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if next < found.len() {
            let i = &mut found[order[next]];
            if i.layout.resident.is_none() {
                i.check = check(&*source, &i.layout, &i.path).unwrap_or(Check::Unknown);
                let (e, lost, _) = look(&*source, &i.layout, i.check);
                i.shown = e;
                update(i, false, lost);
            }
            next += 1;
            if next == found.len() || told.elapsed() > Duration::from_millis(300) {
                told = Instant::now();
                let stage = if next == found.len() { Stage::Done } else { Stage::Checking(next) };
                tell(Progress { stage, found: found.len(), more });
            }
        } else if found.is_empty() && next == 0 {
            next = 1;
            tell(Progress { stage: Stage::Done, found: 0, more });
        }
    }
    Ok(())
}

struct Folder {
    parent: u64,
    /// Of a reference to it, whether it is still there or not.
    seq: u16,
    name: String,
}

/// The parent and name of a file, the long one if there are two.
fn name_of(r: &Record) -> Option<(u64, String)> {
    let names = r.attrs.iter().filter(|a| a.kind == ATTR_FILE_NAME).filter_map(|a| match &a.body {
        Body::Resident(b) => Some(b),
        _ => None,
    });
    let b = names.min_by_key(|b| b.get(65) == Some(&2))?;
    let n = *b.get(64)? as usize * 2;
    let w: Vec<u16> = b.get(66..66 + n)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some((u64_at(b, 0)?, String::from_utf16_lossy(&w)))
}

/// Windows moves a folder that is deleted while something still has it open to a place of its own,
/// under a number. Its name is gone then, but the files in it are as good as any.
fn unmoved(path: String) -> String {
    const PLACE: &str = ":\\$Extend\\$Deleted\\";
    match path.get(1..).and_then(|p| p.strip_prefix(PLACE)).and_then(|p| p.split_once('\\')) {
        Some((_, rest)) => format!("{}:\\(deleted folder)\\{rest}", &path[..1]),
        None => path,
    }
}

/// Goes through NTFS' table of files and passes on those that were deleted.
fn table(v: &Volume, add: &mut dyn FnMut(String, i64, Layout) -> usize, step: &mut dyn FnMut(u64, u64, usize) -> bool) -> Result<()> {
    let mut folders: HashMap<u64, Folder> = HashMap::new();
    let mut files: Vec<(u64, String, Layout)> = Vec::new();
    let mut notes: Vec<(u64, String, String)> = Vec::new();
    // The first round only collects names, as a folder's entry may come after its files.
    let whole = v.records(&mut |index, r, done, all| {
        if r.base == 0 {
            if let Some((parent, name)) = name_of(&r) {
                let seq = if r.in_use { r.seq } else if r.seq == 1 { u16::MAX } else { r.seq - 1 };
                if r.dir {
                    folders.insert(index, Folder { parent, seq, name });
                } else if !r.in_use {
                    // What the Recycle Bin wrote about a file it held tells its real name.
                    if let Some(key) = name.strip_prefix("$I") {
                        if let Some((path, _, _)) = r.attrs.iter().find(|a| a.kind == ATTR_DATA).and_then(|a| if let Body::Resident(b) = &a.body { bin::parse(b) } else { None }) {
                            notes.push((parent, format!("$R{key}"), path));
                        }
                    } else if noise(&name.to_lowercase()) == 0 {
                        // Taken now, as going back for each would keep the drive's head moving.
                        if let Some(l) = v.deleted_layout(index, &r).filter(|l| l.size > 0) {
                            files.push((parent, name, l));
                        }
                    }
                }
            }
        }
        step(done * 9, all * 10, files.len())
    })?;
    if !whole {
        return Ok(());
    }
    let place = |mut parent: u64| {
        let mut path = String::new();
        for _ in 0..200 {
            let i = index_of(parent);
            if i == 5 {
                return format!("{}:\\{path}", v.letter);
            }
            match folders.get(&i) {
                Some(f) if f.seq == seq_of(parent) => (path, parent) = (format!("{}\\{path}", f.name), f.parent),
                _ => break,
            }
        }
        format!("{}:\\(deleted folder)\\{path}", v.letter)
    };
    let real: HashMap<String, String> = notes.into_iter().map(|(p, name, path)| ((place(p) + &name).to_lowercase(), path)).collect();
    let all = files.len() as u64;
    let mut n = 0;
    for (k, (parent, name, l)) in files.into_iter().enumerate() {
        if !step(all * 9 + k as u64, all * 10, n) {
            return Ok(());
        }
        let mut path = unmoved(place(parent) + &name);
        if !real.is_empty() && path.get(1..).is_some_and(|p| p.to_lowercase().starts_with(":\\$recycle.bin\\")) {
            // drive, bin, user, thing: the rest is inside a folder that was binned whole
            let end = path.match_indices('\\').nth(3).map_or(path.len(), |m| m.0);
            if let Some(from) = real.get(&path[..end].to_lowercase()) {
                path = format!("{from}{}", &path[end..]);
            }
        }
        n = add(path, l.modified, l);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_a_moved_folder_are_kept() {
        let of = |p: &str| unmoved(p.into());
        assert_eq!(of("F:\\$Extend\\$Deleted\\0007F738\\a.txt"), "F:\\(deleted folder)\\a.txt");
        assert_eq!(of("F:\\$Extend\\$Deleted\\0007F738\\in\\a.txt"), "F:\\(deleted folder)\\in\\a.txt");
        assert!(!is_system(&of("F:\\$Extend\\$Deleted\\0007F738\\a.txt")));
        // The name of a file moved there itself is lost, and Windows' own files are not wanted.
        for p in ["F:\\$Extend\\$Deleted\\0007F738", "F:\\$Extend\\$RmMetadata\\x\\y", "F:\\صور\\a.jpg"] {
            assert_eq!(of(p), p);
        }
    }
}
