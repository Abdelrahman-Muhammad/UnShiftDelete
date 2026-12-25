//! Follows deletions on one drive and reports them as events. Shared by the command line and the window.
use crate::noise::{is_system, noise};
use crate::bin::Bin;
use crate::check::{check, Check};
use crate::chance::{estimate, Estimate, Media, State};
use crate::ntfs::UsnRecord;
use crate::restore::{restore, Report};
use crate::volume::*;
use std::collections::{HashMap, VecDeque};
use std::io::Result;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// Freed clusters take a moment to show as free.
const SETTLE: Duration = Duration::from_secs(3);
const RECHECK: Duration = Duration::from_secs(10);
const MAX_TRACKED: usize = 10_000;
const MAX_HISTORY: usize = 1000;
/// Items examined per tick, so a long list never delays noticing new deletions.
const PER_TICK: usize = 100;

/// NTFS' own holding folder, in lower case.
const DELETED: &str = ":\\$extend\\$deleted";

static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

pub fn new_id() -> usize {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub enum Event {
    /// Everything was looked at again, as asked.
    Refreshed { drive: char },
    Started { drive: char, media: Media, cluster: u64 },
    Failed { drive: char, error: std::io::Error },
    /// The change journal overflowed and some deletions were missed.
    Gap { drive: char },
    /// A new deletion, or a changed estimate for a known one.
    /// `lost`: how much of it was overwritten, in percent.
    Update { id: usize, drive: char, path: String, time: i64, size: Option<u64>, binned: bool, first: bool, lost: u8, estimate: Estimate },
    /// Left the Recycle Bin: restored from it, or deleted for good (then a new `Update` follows).
    Gone { id: usize },
    Restoring { id: usize },
    Restored { id: usize, result: Result<Report> },
    /// The answer to [`Request::Read`]: the file's beginning.
    Contents { id: usize, result: Result<Vec<u8>> },
}

pub enum Request {
    /// What is in the Recycle Bin goes back where it was, whatever the folder.
    Restore { id: usize, folder: String },
    /// At most `limit` bytes, for a preview.
    Read { id: usize, limit: u64 },
    /// Look at everything again now, answered by [`Event::Refreshed`]. The journal is not read anew:
    /// it has been followed all along, and what was seen as files were deleted would be lost.
    Refresh,
}

#[derive(Clone, Copy, Default)]
pub struct Options {
    pub hide_system: bool,
    /// Also report files deleted earlier, as far back as the journal goes. Never system files.
    pub history: bool,
    pub until: Option<Instant>,
}

type Sink<'a> = &'a dyn Fn(Event);

fn same_path(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

struct Item {
    id: usize,
    path: String,
    /// Probably not a file the user cares about, so the first to be dropped.
    noise: bool,
    time: i64,
    due: Instant,
    shown: Option<Estimate>,
    /// Seen being deleted, not read back from the journal.
    live: bool,
    check: Check,
    over: bool,
    t: Tracked,
}

struct Watcher {
    v: Volume,
    hide_system: bool,
    /// Searching the journal for this one path instead of watching.
    want: Option<String>,
    want_binned: bool,
    dirs: HashMap<u64, String>,
    gone_dirs: HashMap<u64, (String, u64)>,
    old_names: HashMap<u64, (String, u64)>,
    /// Folders being renamed: the second half may come with the next records.
    renaming: HashMap<u64, (String, u64)>,
    /// Records already read for the names in them, but not handled yet, and whether some were lost.
    ahead: Vec<UsnRecord>,
    ahead_gap: bool,
    /// Original paths of files moved to the Recycle Bin or to NTFS' own holding folder.
    moved: HashMap<u64, String>,
    bin: Bin,
    /// Where folders in the bin came from, by their path there in lower case.
    bin_dirs: HashMap<String, String>,
    bin_due: Instant,
    /// Asked to look at everything again, and when.
    again: Option<Instant>,
    items: VecDeque<Item>,
}

impl Watcher {
    fn new(v: Volume, hide_system: bool, want: Option<String>) -> Self {
        Watcher {
            bin: Bin::new(v.letter),
            bin_dirs: HashMap::new(),
            bin_due: Instant::now(),
            again: None,
            v,
            hide_system,
            want,
            want_binned: false,
            dirs: HashMap::new(),
            gone_dirs: HashMap::new(),
            old_names: HashMap::new(),
            renaming: HashMap::new(),
            ahead: Vec::new(),
            ahead_gap: false,
            moved: HashMap::new(),
            items: VecDeque::new(),
        }
    }

    /// The journal's new records, after any that `dir` had to read early.
    fn poll(&mut self) -> Result<(Vec<UsnRecord>, bool)> {
        let (new, gap) = self.v.poll()?;
        let mut recs = std::mem::take(&mut self.ahead);
        recs.extend(new);
        Ok((recs, gap | std::mem::take(&mut self.ahead_gap)))
    }

    /// Remembers what deleted folders were called.
    fn learn(&mut self, recs: &[UsnRecord]) {
        // Many programs have Windows move a folder to `$Deleted` first, under another name.
        for r in recs.iter().filter(|r| r.is_dir) {
            if r.reason & RENAME_NEW != 0 {
                let Some(old) = self.renaming.remove(&r.file) else { continue };
                if self.v.dir_path(r.parent).is_some_and(|p| p.to_lowercase().ends_with(DELETED)) {
                    self.gone_dirs.insert(r.file, old);
                }
            } else if r.reason & RENAME_OLD != 0 {
                self.renaming.insert(r.file, (r.name.clone(), r.parent));
            }
        }
        // Folders are deleted after their contents, so learn their names first.
        for r in recs.iter().filter(|r| r.is_dir && r.reason & FILE_DELETE != 0) {
            self.gone_dirs.entry(r.file).or_insert_with(|| (r.name.clone(), r.parent));
        }
    }

    fn dir(&mut self, r: u64) -> String {
        if let Some(p) = self.dirs.get(&r) {
            return p.clone();
        }
        let p = match self.v.dir_path(r) {
            Some(p) if !p.to_lowercase().contains(DELETED) => p,
            _ => {
                // It may have gone only now, and the records that name it are still to be read.
                if !self.gone_dirs.contains_key(&r) {
                    if let Ok((new, gap)) = self.v.poll() {
                        self.learn(&new);
                        self.ahead.extend(new);
                        self.ahead_gap |= gap;
                    }
                }
                match self.gone_dirs.get(&r).cloned() {
                    Some((name, parent)) if parent != r => format!("{}\\{name}", self.dir(parent)),
                    _ => format!("{}:\\(deleted folder)", self.v.letter),
                }
            }
        };
        self.dirs.insert(r, p.clone());
        p
    }

    /// `live`: these just happened, as opposed to being read back from the journal.
    fn handle(&mut self, recs: Vec<UsnRecord>, live: bool) {
        for m in [&mut self.gone_dirs, &mut self.old_names, &mut self.renaming] {
            if m.len() > 50_000 {
                m.clear();
            }
        }
        if self.dirs.len() > 50_000 {
            self.dirs.clear();
        }
        self.learn(&recs);
        for r in recs {
            if r.reason & FILE_DELETE != 0 {
                if r.reason & CLOSE == 0 {
                    continue;
                }
                let moved = self.moved.remove(&r.file);
                if r.is_dir || self.items.iter().any(|i| i.t.file == r.file) {
                    continue;
                }
                let path = match moved {
                    Some(path) => path,
                    None => format!("{}\\{}", self.dir(r.parent), r.name),
                };
                let path = self.before_bin(path);
                self.deleted(r.file, r.time, path, live);
            } else if r.reason & RENAME_NEW != 0 {
                if let Some((name, parent)) = self.old_names.remove(&r.file) {
                    let target = self.dir(r.parent).to_lowercase();
                    let to_bin = target.contains(":\\$recycle.bin");
                    let before = self.moved.remove(&r.file);
                    // Files deleted while still open wait in $Deleted until closed.
                    if to_bin || target.ends_with(DELETED) {
                        let path = match before {
                            Some(path) => path,
                            None => format!("{}\\{name}", self.dir(parent)),
                        };
                        if let Some(w) = &self.want {
                            self.want_binned |= to_bin && same_path(w, &path);
                        }
                        self.moved.insert(r.file, path);
                    }
                }
                if r.is_dir {
                    self.dirs.clear(); // cached paths below it are stale
                }
            } else if r.reason & RENAME_OLD != 0 {
                self.old_names.insert(r.file, (r.name, r.parent));
            }
        }
    }

    /// Where something deleted from the Recycle Bin had been before it got there.
    fn before_bin(&self, path: String) -> String {
        let l = path.to_lowercase();
        if l.get(1..).is_some_and(|l| l.starts_with(":\\$recycle.bin\\")) {
            // drive, bin, user, thing: the rest is inside a folder that was binned whole
            if let Some(end) = path.match_indices('\\').nth(3).map(|m| m.0).or(Some(path.len())) {
                if let Some(from) = self.bin_dirs.get(&path[..end].to_lowercase()) {
                    return format!("{from}{}", &path[end..]);
                }
            }
        }
        path
    }

    fn look_in_bin(&mut self, sink: Sink) {
        if self.bin_due > Instant::now() {
            return;
        }
        self.bin_due = Instant::now() + Duration::from_secs(2);
        let (new, gone) = self.bin.poll();
        for i in gone {
            sink(Event::Gone { id: i.id });
        }
        for i in new {
            if i.folder {
                self.bin_dirs.insert(i.at.to_lowercase(), i.path.clone());
            } else {
                self.moved.insert(i.file, i.path.clone());
            }
            if self.hide_system && is_system(&i.path) {
                continue;
            }
            let estimate = estimate(State::RecycleBin, self.v.media, Check::Waiting, true);
            sink(Event::Update { id: i.id, drive: self.v.letter, path: i.path, time: i.time, size: Some(i.size), binned: true, first: true, lost: 0, estimate });
        }
    }

    /// Reads some of the files not looked into yet, for a moment only.
    fn inspect(&mut self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(120) {
            let ready = |i: &Item| i.check == Check::Waiting && i.shown.is_some() && i.t.layout().is_some_and(|l| l.resident.is_none() && l.size > 0);
            let next = self.items.iter().rposition(|i| ready(i) && !i.noise).or_else(|| self.items.iter().rposition(ready));
            let Some(i) = next.and_then(|n| self.items.get_mut(n)) else { return };
            i.check = i.t.layout().and_then(|l| check(&self.v, l, &i.path)).unwrap_or(Check::Unknown);
            i.due = Instant::now();
        }
    }

    fn read(&mut self, id: usize, limit: u64) -> Result<Vec<u8>> {
        use std::io::{Error, Read};
        if let Some(i) = self.bin.find(id) {
            let mut b = Vec::new();
            std::fs::File::open(format!("\\\\?\\{}", i.at))?.take(limit).read_to_end(&mut b)?;
            return Ok(b);
        }
        let l = self.items.iter().find(|i| i.id == id).and_then(|i| i.t.layout()).ok_or_else(|| Error::other("its place is not known"))?;
        if l.encoded {
            return Err(Error::other("it was compressed or encrypted by Windows"));
        }
        self.v.read_part(l, 0, l.size.min(limit)).ok_or_else(|| Error::other("the drive could not be read"))
    }

    fn deleted(&mut self, file: u64, time: i64, path: String, live: bool) {
        let system = is_system(&path);
        let l = path.to_lowercase();
        // Our own, let go on purpose. And the Recycle Bin's notes about its files.
        if l.contains(":\\.unshiftdelete") || l.contains(":\\$recycle.bin\\") && l.contains("\\$i") {
            return;
        }
        if let Some(w) = &self.want {
            if !same_path(w, &path) {
                return;
            }
            self.want_binned = false;
        } else if system && (self.hide_system || !live) {
            return;
        }
        let mut t = Tracked::new(file, time);
        let mut due = Instant::now();
        if live {
            t.refresh(&mut self.v, false); // grab the location before it is reused
            due += SETTLE;
        }
        if self.items.len() >= if live { MAX_TRACKED } else { MAX_HISTORY } {
            let i = self.items.iter().position(|i| i.noise).unwrap_or(0);
            self.items.remove(i);
        }
        let noise = noise(&path.to_lowercase()) != 0;
        self.items.push_back(Item { id: new_id(), path, noise, time, due, shown: None, live, check: Check::Waiting, over: false, t });
    }

    fn recheck(&mut self, sink: Sink) {
        let now = Instant::now();
        // What nobody has seen yet goes first, the newest of it before the rest. Then whatever waited longest.
        let mut due: Vec<usize> = (0..self.items.len()).filter(|&i| self.items[i].due <= now).collect();
        due.sort_by_key(|&i| match self.items[i].shown {
            None => (None, usize::MAX - i),
            Some(_) => (Some(self.items[i].due), i),
        });
        for i in due.into_iter().take(PER_TICK) {
            let it = &mut self.items[i];
            let state = it.t.refresh(&mut self.v, true);
            let e = estimate(state, self.v.media, it.check, it.live);
            let lost = match state {
                State::Clusters { total, intact, .. } if total > 0 => ((total - intact) * 100).div_ceil(total) as u8,
                _ => 0,
            };
            if it.shown.as_ref() != Some(&e) {
                let first = it.shown.is_none();
                it.shown = Some(e.clone());
                it.over = e.percent == 0 && state != State::NeverFlushed;
                sink(Event::Update {
                    id: it.id,
                    drive: self.v.letter,
                    path: it.path.clone(),
                    time: it.time,
                    size: it.t.size(),
                    binned: false,
                    first,
                    lost,
                    estimate: e,
                });
            }
            it.due = now + RECHECK;
        }
        self.items.retain(|i| !i.over); // nothing left to follow
    }
}

fn run(drive: char, o: Options, requests: Receiver<Request>, stop: &AtomicBool, sink: Sink) -> Result<()> {
    let v = Volume::open(drive)?;
    sink(Event::Started { drive, media: v.media, cluster: v.cluster });
    let mut w = Watcher::new(v, o.hide_system, None);
    w.look_in_bin(sink); // first, as it tells where things deleted from it had been
    if o.history {
        w.v.rewind()?;
        let (recs, _) = w.poll()?;
        w.handle(recs, false);
    }
    while !stop.load(Ordering::Relaxed) && o.until.map_or(true, |u| Instant::now() < u) {
        let (recs, gap) = w.poll()?;
        if gap {
            sink(Event::Gap { drive });
        }
        w.handle(recs, true);
        w.look_in_bin(sink);
        w.recheck(sink);
        if w.again.is_some_and(|t| w.items.iter().all(|i| i.due > t)) {
            w.again = None;
            sink(Event::Refreshed { drive });
        }
        w.inspect();
        while let Ok(request) = requests.try_recv() {
            match request {
                Request::Restore { id, folder } => {
                    sink(Event::Restoring { id });
                    let result = match w.items.iter_mut().find(|i| i.id == id) {
                        _ if w.bin.find(id).is_some() => w.bin.restore(id),
                        Some(it) => restore(&mut w.v, &mut it.t, &it.path, &folder),
                        None => Err(std::io::Error::other("it is no longer being followed")),
                    };
                    sink(Event::Restored { id, result });
                }
                Request::Refresh => {
                    let now = Instant::now();
                    // Those not shown yet are only waiting for Windows to settle.
                    w.items.iter_mut().filter(|i| i.shown.is_some()).for_each(|i| i.due = i.due.min(now));
                    (w.again, w.bin_due) = (Some(now), now);
                }
                Request::Read { id, limit } => {
                    let result = w.read(id, limit);
                    sink(Event::Contents { id, result });
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Watches until told to stop. Errors arrive as [`Event::Failed`].
pub fn watch(drive: char, o: Options, requests: Receiver<Request>, stop: &AtomicBool, sink: Sink) {
    if let Err(error) = run(drive, o, requests, stop, sink) {
        sink(Event::Failed { drive, error });
    }
}

pub enum Search {
    InRecycleBin,
    NotFound { oldest: Option<i64> },
    /// `count`: how many times that path was deleted. The latest one is used.
    Found { count: usize, time: i64, result: Result<Report> },
}

/// Finds the newest deletion of `path` in the change journal and restores it.
pub fn restore_path(path: &str, folder: &str) -> Result<Search> {
    let path = path.replace('/', "\\");
    let letter = match path.as_bytes() {
        [d, b':', b'\\', ..] if d.is_ascii_alphabetic() => d.to_ascii_uppercase() as char,
        _ => return Err(std::io::Error::other("give the file's old full path, like D:\\work\\a.txt")),
    };
    let mut w = Watcher::new(Volume::open(letter)?, false, Some(path));
    w.v.rewind()?;
    let (recs, _) = w.poll()?;
    let oldest = recs.first().map(|r| r.time);
    w.handle(recs, false);
    if w.want_binned {
        return Ok(Search::InRecycleBin);
    }
    let count = w.items.len();
    let Some(mut it) = w.items.pop_back() else { return Ok(Search::NotFound { oldest }) };
    let result = restore(&mut w.v, &mut it.t, &it.path, folder);
    Ok(Search::Found { count, time: it.time, result })
}
