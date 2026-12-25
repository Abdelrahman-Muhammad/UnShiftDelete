//! What the window shows, fed by the watcher threads.
use crate::prefs::{Group, Prefs, Sort};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use undelete_watch::chance::{Estimate, Media};
#[cfg(feature = "selftest")]
use crate::demo::{ntfs_drives, protect, scan, watch};
#[cfg(not(feature = "selftest"))]
use undelete_watch::{deep::scan, vault::protect, watcher::watch, win::ntfs_drives};
use undelete_watch::deep::{Progress, Stage};
use undelete_watch::restore::summary;
pub use undelete_watch::noise::{noise, BUILD, DOT, SYSTEM, TEMPORARY};
use undelete_watch::snapshot::{self, Found, Shot};
use undelete_watch::vault::{Command, Notice, Status, STORE};
use undelete_watch::watcher::{Event, Options, Request};
use undelete_watch::who::Who;
use undelete_watch::win::{local_date_time, now};

const MAX_ROWS: usize = 20_000;
const SECOND: i64 = 10_000_000;

#[derive(Clone, PartialEq)]
pub enum Job {
    Idle,
    Running,
    Done { path: PathBuf, note: String, warn: bool },
    Failed(String),
}

pub struct Kept {
    pub source: String,
    /// Earlier contents of a file that is still there.
    pub version: bool,
}

pub struct Row {
    pub id: usize,
    pub drive: char,
    pub path: String,
    lower: String,
    noise: u8,
    pub kind: Kind,
    pub time: i64,
    pub size: Option<u64>,
    pub binned: bool,
    /// Found by a deep scan. `time` is then when it was last changed, as nothing tells when it was deleted.
    pub deep: bool,
    /// Its contents were kept, as it was in a protected folder.
    pub kept: Option<Kept>,
    pub est: Estimate,
    /// Its chance on the drive itself, without the help of a snapshot.
    own: u8,
    /// In one of Windows' snapshots.
    pub snap: Option<Found>,
    /// How much was overwritten, in percent, and when that last grew.
    lost: u8,
    hit: Option<Instant>,
    pub job: Job,
}

impl Row {
    fn new(id: usize, drive: char, path: String, time: i64, size: Option<u64>, binned: bool, est: Estimate) -> Row {
        let lower = path.to_lowercase();
        let (noise, kind) = (noise(&lower), Kind::of(extension(lower.rsplit('\\').next().unwrap())));
        Row { id, drive, path, lower, noise, kind, time, size, binned, deep: false, kept: None, own: est.percent, est, snap: None, lost: 0, hit: None, job: Job::Idle }
    }
    pub fn name(&self) -> &str {
        self.path.rsplit('\\').next().unwrap_or(&self.path)
    }
    pub fn dir(&self) -> &str {
        self.path.rsplit_once('\\').map_or("", |p| p.0)
    }
    /// Goes back to its own folder, without a copy on another drive.
    pub fn in_place(&self) -> bool {
        self.binned || self.kept.is_some() || self.from_snapshot()
    }
    /// The snapshot is the better way to get it back.
    pub fn from_snapshot(&self) -> bool {
        self.snap.is_some() && self.own < 85 && self.kept.is_none() && !self.binned
    }
    /// A file that has its contents whole.
    pub fn source(&self) -> Option<&str> {
        match &self.kept {
            Some(k) => Some(&k.source),
            None => self.snap.as_ref().filter(|_| self.from_snapshot()).map(|s| s.source.as_str()),
        }
    }
    /// Kept, but only because something newer took its place.
    pub fn earlier(&self) -> bool {
        self.kept.as_ref().is_some_and(|k| k.version || self.noise & REPLACED != 0)
    }
    /// What its path alone says.
    pub fn path_noise(&self) -> u8 {
        self.noise
    }
    fn use_snapshot(&mut self) {
        if let Some(s) = self.snap.as_ref().filter(|_| self.from_snapshot()) {
            let why = format!("Windows has a whole copy of it, from {}. Changes made after that are not in it", &local_date_time(s.taken)[..16]);
            self.est = Estimate { percent: 95, label: "SAFE", why };
            self.size = Some(s.size);
        }
    }
    /// With its dot, in lower case. Empty if the file has none.
    pub fn ext(&self) -> &str {
        let name = &self.lower[self.lower.rfind('\\').map_or(0, |i| i + 1)..];
        name.rfind('.').map_or("", |i| &name[i..])
    }
    pub fn noise(&self) -> u8 {
        self.noise | if self.size == Some(0) || self.est.label == "BROKEN" { EMPTY } else { 0 } | if self.est.percent < 30 { UNLIKELY } else { 0 }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum View {
    /// The first page, which only leads to the others.
    Home,
    Deleted,
    /// Files deleted long ago, or on drives that are not watched.
    Deep,
    Bin,
    Restored,
    Protected,
}

/// Further reasons, on top of those a path gives away.
pub const EMPTY: u8 = 16;
pub const REPLACED: u8 = 32;
pub const UNLIKELY: u8 = 64;

fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |p| p.1)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Document,
    Picture,
    Video,
    Music,
    Archive,
    Code,
    Program,
    Other,
}

impl Kind {
    pub const ALL: [(Kind, &str); 8] = [
        (Kind::Document, "Documents"),
        (Kind::Picture, "Pictures"),
        (Kind::Video, "Videos"),
        (Kind::Music, "Music"),
        (Kind::Archive, "Archives"),
        (Kind::Code, "Code"),
        (Kind::Program, "Programs"),
        (Kind::Other, "Other"),
    ];

    pub fn label(self) -> &'static str {
        Self::ALL[self as usize].1
    }

    pub fn of(ext: &str) -> Kind {
        match ext {
            "txt" | "md" | "rtf" | "doc" | "docx" | "odt" | "pdf" | "xls" | "xlsx" | "csv" | "ods" | "ppt" | "pptx" | "odp" | "epub" | "log" => Kind::Document,
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "psd" | "ai" | "svg" | "ico" | "tif" | "tiff" | "raw" | "cr2" | "nef" | "dng" => Kind::Picture,
            "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "flv" | "3gp" | "mpg" | "mpeg" | "m4v" | "asf" => Kind::Video,
            "mp3" | "wav" | "flac" | "m4a" | "ogg" | "opus" | "aac" | "wma" | "amr" => Kind::Music,
            "zip" | "rar" | "7z" | "gz" | "tar" | "iso" | "cab" => Kind::Archive,
            "rs" | "py" | "js" | "ts" | "tsx" | "c" | "h" | "cpp" | "cs" | "java" | "go" | "php" | "html" | "css" | "json" | "xml" | "toml" | "yaml" | "yml" | "sql" | "ini" => Kind::Code,
            "exe" | "dll" | "msi" | "bat" | "cmd" | "ps1" | "sys" | "apk" => Kind::Program,
            _ => Kind::Other,
        }
    }
}

pub struct Section {
    pub title: String,
    order: u32,
    pub size: u64,
    /// Positions in `rows`.
    pub items: Vec<usize>,
}

/// What the window shows right now.
#[derive(Default)]
pub struct List {
    pub sections: Vec<Section>,
    pub views: [usize; 6],
    /// Kept files: deleted ones, and earlier versions.
    pub kept: [usize; 2],
    pub kinds: [usize; 8],
    /// With a good chance, whether only those are shown or not.
    pub good: usize,
    /// Good, some and little chance.
    pub chances: [usize; 3],
    /// How many files the clean-up choices keep out of this list.
    pub hidden: usize,
    /// Deletions of the same file that one row (by id) stands for.
    pub copies: HashMap<usize, usize>,
}

pub struct Drive {
    /// Drive kind once watching, or why it is not being watched.
    pub state: Option<Result<Media, String>>,
    tx: Sender<Request>,
    guard: Sender<Command>,
    pub guarding: Status,
}

/// A search of a whole drive. It keeps its thread for as long as its files can be restored.
pub struct Scan {
    pub drive: char,
    pub stage: Stage,
    pub found: usize,
    /// Left out, as there were too many.
    pub more: usize,
    pub error: Option<String>,
    number: usize,
    stop: Arc<AtomicBool>,
    tx: Sender<Request>,
}

/// What someone answered to "What did you lose?".
#[derive(Clone, PartialEq)]
pub struct Quest {
    pub label: String,
    /// Deleted no earlier than this.
    pub since: i64,
    /// Where a deep scan would look.
    pub drive: Option<char>,
    /// The pages with files that fit, and how many.
    pub places: Vec<(View, usize)>,
}

pub struct Model {
    pub rows: Vec<Row>,
    pub drives: BTreeMap<char, Drive>,
    pub view: View,
    pub search: String,
    pub kind: Option<Kind>,
    /// Of the deleted files, only those with a good chance.
    pub good: bool,
    /// Of the kept files, the earlier versions instead of the deleted ones.
    pub earlier: bool,
    /// Files with the searched words in them.
    pub hits: HashSet<usize>,
    /// Windows' snapshots, once looked for.
    pub shots: Option<Result<Vec<Shot>, String>>,
    who: Arc<OnceLock<Who>>,
    copier: Sender<(usize, String, String)>,
    pub prefs: Prefs,
    /// Titles of the groups that are closed.
    pub folded: HashSet<String>,
    pub selected: HashSet<usize>,
    pub scan: Option<Scan>,
    scans: usize,
    pub quest: Option<Quest>,
    sink: Sender<Msg>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Show only this drive.
    pub only: Option<char>,
    pub gap: bool,
    /// Beginnings of files asked for with [`Model::read`].
    pub contents: Vec<(usize, Result<Vec<u8>, String>)>,
    /// The protected folders that the drives were last told.
    told: Option<(Vec<String>, bool)>,
    /// Starts watching a drive.
    watcher: Option<Watch>,
    /// Drives still looking at everything again, since when, and when they were done.
    refreshing: HashSet<char>,
    asked: Option<Instant>,
    pub refreshed: Option<Instant>,
    events: Receiver<Msg>,
}

/// Follows deletions on a drive, and keeps its protected folders.
struct Watch {
    follow: Box<dyn Fn(char) -> Sender<Request>>,
    guard: Box<dyn Fn(char) -> Sender<Command>>,
}

enum Msg {
    Event(Event),
    /// From the deep scan with this number.
    Deep(usize, Event),
    Progress(usize, Progress),
    Failed(usize, String),
    Notice(Notice),
    /// There is a file at this row's path again: a program saved it by replacing it.
    Replaced(usize),
    Snapshot(usize, Found),
    Shots(Result<Vec<Shot>, String>),
    /// The drives there are now.
    Drives(Vec<char>),
}

impl Watch {
    fn open(&self, d: char) -> Drive {
        Drive { state: None, tx: (self.follow)(d), guard: (self.guard)(d), guarding: Status::default() }
    }
}

impl Model {
    fn new(drives: BTreeMap<char, Drive>, prefs: Prefs, sink: Sender<Msg>, wake: Arc<dyn Fn() + Send + Sync>, events: Receiver<Msg>, copier: Sender<(usize, String, String)>) -> Model {
        Model { rows: vec![], drives, view: View::Deleted, search: String::new(), kind: None, good: false, earlier: false, hits: HashSet::new(), shots: None, who: Default::default(), copier, prefs, folded: HashSet::new(), selected: HashSet::new(), scan: None, scans: 0, quest: None, sink, wake, only: None, gap: false, contents: vec![], told: None, watcher: None, refreshing: HashSet::new(), asked: None, refreshed: None, events }
    }

    /// `wake` is called whenever there is something new to show.
    pub fn start(wake: impl Fn() + Send + Sync + Clone + 'static) -> Model {
        let (tx, events) = channel();
        // Looks a moment after the deletion, off the watcher's thread as disks can be slow.
        let (check, checks) = channel::<(usize, String, Instant)>();
        let (found, wake2) = (tx.clone(), wake.clone());
        std::thread::spawn(move || {
            for (id, path, at) in checks {
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
                if std::fs::symlink_metadata(&path).is_ok() && found.send(Msg::Replaced(id)).is_ok() {
                    wake2();
                }
            }
        });
        let (ask, asked) = channel::<(usize, String, i64)>();
        let (tell, wake2) = (tx.clone(), wake.clone());
        std::thread::spawn(move || search_snapshots(asked, &|m| {
            let _ = tell.send(m);
            wake2();
        }));
        let (copier, jobs) = channel::<(usize, String, String)>();
        let (tell, wake2) = (tx.clone(), wake.clone());
        std::thread::spawn(move || {
            for (id, source, path) in jobs {
                let _ = tell.send(Msg::Event(Event::Restored { id, result: snapshot::copy_back(&source, &path) }));
                wake2();
            }
        });
        let who: Arc<OnceLock<Who>> = Default::default();
        let set = who.clone();
        std::thread::spawn(move || {
            // Without it everything else works, only the names of programs are missing.
            if let Ok(w) = Who::start(if cfg!(feature = "selftest") { "UnShiftDelete-test" } else { "UnShiftDelete" }) {
                let _ = set.set(w);
            }
        });
        let (tx2, check2, wake2) = (tx.clone(), check.clone(), wake.clone());
        let guard = move |d: char| {
            let (guard, commands) = channel();
            let (tx, check, wake) = (tx2.clone(), check2.clone(), wake2.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                let store = if cfg!(feature = "selftest") { ".UnShiftDelete-test" } else { STORE };
                protect(d, store, commands, &|n| {
                    if let Notice::Kept { id, path, version: false, .. } = &n {
                        let _ = check.send((*id, path.clone(), Instant::now() + Duration::from_secs(2)));
                    }
                    let _ = tx.send(Msg::Notice(n));
                    wake();
                })
            });
            guard
        };
        let (tx2, wake2) = (tx.clone(), wake.clone());
        let follow = move |d: char| {
            let (req, rx) = channel();
            let (tx, check, ask, wake) = (tx2.clone(), check.clone(), ask.clone(), wake2.clone());
            std::thread::spawn(move || {
                // The window comes first: reading four drives at once slows everything else down.
                std::thread::sleep(Duration::from_millis(400));
                let o = Options { history: true, ..Default::default() };
                watch(d, o, rx, &Arc::new(AtomicBool::new(false)), &|e| {
                    if let Event::Update { id, path, time, first: true, binned: false, .. } = &e {
                        let _ = ask.send((*id, path.clone(), *time));
                        let _ = check.send((*id, path.clone(), Instant::now() + Duration::from_secs(2)));
                    }
                    let _ = tx.send(Msg::Event(e));
                    wake();
                })
            });
            req
        };
        let watcher = Watch { follow: Box::new(follow), guard: Box::new(guard) };
        let drives = ntfs_drives().into_iter().map(|d| (d, watcher.open(d))).collect();
        let mut m = Model::new(drives, Prefs::load(), tx, Arc::new(wake), events, copier);
        (m.who, m.watcher) = (who, Some(watcher));
        m
    }

    /// Looks at everything again: the drives' lists, or the drive that was scanned.
    pub fn refresh(&mut self) {
        if self.view == View::Deep {
            if let Some(d) = self.scan.as_ref().filter(|s| s.stage == Stage::Done || s.error.is_some()).map(|s| s.drive) {
                self.deep_scan(d);
            }
            return;
        }
        if self.refreshing() {
            return;
        }
        (self.asked, self.refreshed, self.gap) = (Some(Instant::now()), None, false);
        for (letter, d) in self.drives.iter().filter(|d| matches!(d.1.state, Some(Ok(_)))) {
            if d.tx.send(Request::Refresh).is_ok() {
                self.refreshing.insert(*letter);
            }
        }
        // Drives can be slow to answer.
        let (sink, wake) = (self.sink.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let _ = sink.send(Msg::Drives(ntfs_drives()));
            wake();
        });
    }

    /// For a moment at least, so that it can be seen.
    pub fn refreshing(&self) -> bool {
        !self.refreshing.is_empty() || self.asked.is_some_and(|t| t.elapsed() < Duration::from_millis(700))
    }

    /// Follows drives that were connected since the start, and those that had failed.
    fn meet(&mut self, now: Vec<char>) {
        let Some(w) = &self.watcher else { return };
        for d in now {
            match self.drives.get_mut(&d) {
                None => {
                    self.drives.insert(d, w.open(d));
                    self.told = None; // it has to hear about its protected folders
                }
                Some(known) if matches!(known.state, Some(Err(_))) => {
                    (known.tx, known.state) = ((w.follow)(d), None);
                    // They come again under new numbers.
                    self.rows.retain(|r| r.drive != d || r.deep || r.kept.is_some() || r.job != Job::Idle);
                }
                _ => {}
            }
        }
        self.selected.retain(|id| self.rows.iter().any(|r| r.id == *id));
    }

    pub fn poll(&mut self) {
        let mut index: Option<HashMap<usize, usize>> = None;
        let mut added = false;
        let mut met = None;
        while let Ok(e) = self.events.try_recv() {
            let index = index.get_or_insert_with(|| self.rows.iter().enumerate().map(|(i, r)| (r.id, i)).collect());
            let (e, deep) = match e {
                Msg::Deep(n, e) if self.scan.as_ref().is_some_and(|s| s.number == n) => (Msg::Event(e), true),
                Msg::Deep(..) => continue,
                e => (e, false),
            };
            let e = match e {
                Msg::Event(e) => e,
                Msg::Deep(..) => continue,
                Msg::Progress(n, p) => {
                    if let Some(s) = self.scan.as_mut().filter(|s| s.number == n) {
                        (s.stage, s.found, s.more) = (p.stage, p.found, p.more);
                    }
                    continue;
                }
                Msg::Failed(n, e) => {
                    if let Some(s) = self.scan.as_mut().filter(|s| s.number == n) {
                        s.error = Some(e);
                    }
                    continue;
                }
                Msg::Notice(Notice::Event(e)) => e,
                Msg::Notice(Notice::Status(s)) => {
                    if let Some(d) = self.drives.get_mut(&s.drive) {
                        d.guarding = s;
                    }
                    continue;
                }
                Msg::Notice(Notice::Kept { id, drive, path, time, size, source, version }) => {
                    let why = if version { "What was in it before a later save. Restore puts it beside the file as it is now" } else { "Kept whole, as its folder is protected. It stays until you delete it" }.to_string();
                    index.insert(id, self.rows.len());
                    let mut row = Row { kept: Some(Kept { source, version }), ..Row::new(id, drive, path, time, Some(size), false, Estimate { percent: 100, label: "SAFE", why }) };
                    row.noise |= if version { REPLACED } else { 0 };
                    self.rows.push(row);
                    added = true;
                    continue;
                }
                Msg::Replaced(id) => {
                    if let Some(&i) = index.get(&id) {
                        self.rows[i].noise |= REPLACED;
                    }
                    continue;
                }
                Msg::Snapshot(id, found) => {
                    if let Some(&i) = index.get(&id) {
                        self.rows[i].snap = Some(found);
                        self.rows[i].use_snapshot();
                    }
                    continue;
                }
                Msg::Drives(d) => {
                    met = Some(d);
                    continue;
                }
                Msg::Shots(s) => {
                    self.shots = Some(s);
                    continue;
                }
            };
            match e {
                Event::Started { drive, media, .. } => self.set_state(drive, Ok(media)),
                Event::Failed { drive, error } => {
                    self.refreshing.remove(&drive);
                    self.set_state(drive, Err(error.to_string()));
                }
                Event::Refreshed { drive } => _ = self.refreshing.remove(&drive),
                Event::Gap { .. } => self.gap = true,
                Event::Update { id, drive, path, time, size, binned, estimate, lost, .. } => match index.get(&id) {
                    Some(&i) => {
                        let r = &mut self.rows[i];
                        if lost > r.lost && r.own >= 60 {
                            r.hit = Some(Instant::now());
                        }
                        (r.own, r.lost, r.est, r.size) = (estimate.percent, lost, estimate, size);
                        r.use_snapshot();
                    }
                    None => {
                        index.insert(id, self.rows.len());
                        self.rows.push(Row { deep, ..Row::new(id, drive, path, time, size, binned, estimate) });
                        added = true;
                    }
                },
                Event::Gone { id } => {
                    if let Some(&i) = index.get(&id) {
                        self.rows[i].time = i64::MIN; // swept below
                        added = true;
                    }
                }
                Event::Contents { id, result } => self.contents.push((id, result.map_err(|e| e.to_string()))),
                Event::Restoring { id } => self.set_job(index.get(&id), Job::Running),
                Event::Restored { id, result } => {
                    let job = match result {
                        Ok(r) => {
                            let s = summary(&r);
                            let note = s.lines().nth(1).unwrap_or("").trim().to_string();
                            Job::Done { path: r.path, warn: !note.is_empty(), note }
                        }
                        Err(e) => Job::Failed(e.to_string()),
                    };
                    self.set_job(index.get(&id), job)
                }
            }
        }
        if let Some(d) = met {
            self.meet(d);
        }
        if self.asked.is_some() && !self.refreshing() {
            (self.asked, self.refreshed) = (None, Some(Instant::now()));
        }
        if added {
            self.rows.retain(|r| r.time != i64::MIN);
            self.selected.retain(|id| self.rows.iter().any(|r| r.id == *id));
            self.rows.sort_by_key(|r| (std::cmp::Reverse(r.time), r.id));
            // Only of followed files: a full Recycle Bin must not push them out, and what a deep scan
            // found has a limit of its own.
            let watched = self.rows.iter().filter(|r| !r.deep && !r.in_place()).count();
            if watched > MAX_ROWS {
                // Drop noise first, then the oldest.
                let mut extra = watched - MAX_ROWS;
                for pass in [true, false] {
                    for i in (0..self.rows.len()).rev() {
                        if extra > 0 && self.rows[i].job == Job::Idle && !self.rows[i].deep && !self.rows[i].in_place() && (self.rows[i].noise != 0 || !pass) {
                            self.rows.remove(i);
                            extra -= 1;
                        }
                    }
                }
            }
        }
    }

    fn set_state(&mut self, d: char, s: Result<Media, String>) {
        if let Some(d) = self.drives.get_mut(&d) {
            d.state = Some(s);
        }
    }

    fn set_job(&mut self, i: Option<&usize>, job: Job) {
        if let Some(r) = i.and_then(|i| self.rows.get_mut(*i)) {
            r.job = job;
        }
    }

    /// Kept out of sight by the clean-up choices. What the user restored always shows.
    fn unwanted(&self, r: &Row) -> bool {
        // Files are kept on purpose too, but a version that was only replaced can wait on its own page.
        if r.job != Job::Idle || r.kept.is_some() && (self.view == View::Protected || self.prefs.show_replaced || r.noise & REPLACED == 0) {
            return false;
        }
        let p = &self.prefs;
        let mut mask = 0;
        for (show, bit) in [
            (p.show_system, SYSTEM),
            (p.show_build, BUILD),
            (p.show_dot, DOT),
            (p.show_temporary, TEMPORARY),
            (p.show_empty, EMPTY),
            (p.show_replaced, REPLACED),
            (p.show_unlikely, UNLIKELY),
        ] {
            // Someone put the files in the Recycle Bin on purpose, so only system files count there.
            if !show && (!r.binned || bit == SYSTEM) {
                mask |= bit;
            }
        }
        let rule = |h: &String| if h.starts_with('.') { r.ext() == h } else { r.lower.strip_prefix(h.as_str()).is_some_and(|rest| rest.starts_with('\\')) };
        r.noise() & mask != 0 || p.hide.iter().any(rule)
    }

    pub fn list(&self) -> List {
        let mut l = List::default();
        let in_view = |r: &Row, v: View| match v {
            View::Home | View::Deleted => !r.binned && !r.deep && !r.kept.as_ref().is_some_and(|k| k.version),
            View::Deep => r.deep,
            View::Bin => r.binned && !matches!(r.job, Job::Done { .. }),
            View::Restored => matches!(r.job, Job::Done { .. }),
            View::Protected => r.kept.is_some() && !matches!(r.job, Job::Done { .. }) && !r.earlier(),
        };
        let mut keep: Vec<bool> = self.rows.iter().map(|r| !self.unwanted(r)).collect();
        if !self.prefs.show_repeats {
            // One row per file: the deletion with the best chance, the newest if they are equal.
            let mut best: HashMap<(bool, &str), (usize, usize)> = HashMap::new();
            for (i, r) in self.rows.iter().enumerate().filter(|(i, r)| keep[*i] && !r.in_place() && r.job == Job::Idle) {
                let b = best.entry((r.deep, &r.lower)).or_insert((i, 0));
                b.1 += 1;
                let rank = |i: usize| (self.rows[i].est.percent, self.rows[i].time);
                if rank(i) > rank(b.0) {
                    b.0 = i;
                }
            }
            for (i, r) in self.rows.iter().enumerate().filter(|(_, r)| !r.in_place() && r.job == Job::Idle) {
                keep[i] &= best.get(&(r.deep, r.lower.as_str())).is_some_and(|b| b.0 == i);
            }
            l.copies = best.into_values().filter(|b| b.1 > 1).map(|(i, n)| (self.rows[i].id, n)).collect();
        }
        let q = self.search.trim().to_lowercase();
        let since = self.quest.as_ref().map_or(i64::MIN, |q| q.since);
        let mut found = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            if !r.deep && self.only.is_some_and(|d| d != r.drive) {
                continue;
            }
            if keep[i] || r.kept.is_some() {
                for (n, v) in View::ALL.into_iter().enumerate().filter(|v| keep[i] || v.1 == View::Protected) {
                    l.views[n] += in_view(r, v) as usize;
                }
            }
            if r.kept.is_some() && !matches!(r.job, Job::Done { .. }) {
                l.kept[r.earlier() as usize] += 1;
            }
            let here = if self.view == View::Protected && self.earlier { r.earlier() && !matches!(r.job, Job::Done { .. }) } else { in_view(r, self.view) };
            if !here || !r.deep && r.time < since || !(r.lower.contains(&q) || self.hits.contains(&r.id)) {
                continue;
            }
            let good = r.est.percent >= 85;
            l.good += (keep[i] && good && self.kind.is_none_or(|k| k == r.kind)) as usize;
            if self.good && matches!(self.view, View::Deleted | View::Deep) && !good {
                continue;
            }
            l.kinds[r.kind as usize] += keep[i] as usize;
            if self.kind.is_none_or(|k| k == r.kind) {
                if keep[i] {
                    l.chances[match r.est.percent {
                        85.. => 0,
                        30.. => 1,
                        _ => 2,
                    }] += 1;
                    found.push(i);
                } else {
                    l.hidden += 1;
                }
            }
        }
        self.sort(&mut found);
        self.group(found, &mut l.sections);
        l
    }

    fn sort(&self, v: &mut [usize]) {
        let r = |i: usize| &self.rows[i];
        match self.prefs.sort {
            Sort::Time => v.reverse(), // rows are kept newest first
            Sort::Name => v.sort_by_cached_key(|&i| r(i).name().to_lowercase()),
            Sort::Folder => v.sort_by_cached_key(|&i| r(i).dir().to_lowercase()),
            Sort::Kind => v.sort_by_key(|&i| (r(i).kind as u8, r(i).ext())),
            Sort::Size => v.sort_by_key(|&i| r(i).size),
            Sort::Chance => v.sort_by_key(|&i| r(i).est.percent),
        }
        if self.prefs.descending {
            v.reverse();
        }
    }

    fn group(&self, items: Vec<usize>, out: &mut Vec<Section>) {
        const HOUR: i64 = 36_000_000_000;
        let now = now();
        let day = |t: i64| local_date_time(t)[..10].to_string();
        let (today, yesterday) = (day(now), day(now - 24 * HOUR));
        let mut at: HashMap<String, usize> = HashMap::new();
        for i in items {
            let r = &self.rows[i];
            let (order, title): (u32, String) = match self.prefs.group {
                Group::None => (0, String::new()),
                Group::Date => match now - r.time {
                    ..HOUR => (0, "Last hour".into()),
                    _ if day(r.time) == today => (1, "Earlier today".into()),
                    _ if day(r.time) == yesterday => (2, "Yesterday".into()),
                    d if d < 7 * 24 * HOUR => (3, "This week".into()),
                    _ => (4, "Older".into()),
                },
                Group::Kind => (r.kind as u32, r.kind.label().into()),
                Group::Chance => match r.est.percent {
                    _ if r.binned => (0, "In the Recycle Bin".into()),
                    85.. => (1, "Good chance".into()),
                    30.. => (2, "Some chance".into()),
                    _ => (3, "Little chance".into()),
                },
                Group::Folder => (0, r.dir().into()), // in the order the sorting brings them up
                Group::Drive => (r.drive as u32, format!("Drive {}:", r.drive)),
                Group::Size => match r.size {
                    None => (5, "Size unknown".into()),
                    Some(104_857_600..) => (0, "Over 100 MB".into()),
                    Some(10_485_760..) => (1, "10 to 100 MB".into()),
                    Some(1_048_576..) => (2, "1 to 10 MB".into()),
                    Some(102_400..) => (3, "100 KB to 1 MB".into()),
                    _ => (4, "Under 100 KB".into()),
                },
            };
            let n = *at.entry(title.clone()).or_insert(out.len());
            if n == out.len() {
                out.push(Section { title, order, size: 0, items: vec![] });
            }
            out[n].size += r.size.unwrap_or(0);
            out[n].items.push(i);
        }
        out.sort_by_key(|s| s.order);
        if self.prefs.group == Group::Date && self.prefs.sort == Sort::Time && !self.prefs.descending {
            out.reverse();
        }
    }

    pub fn row(&self, id: usize) -> Option<&Row> {
        self.rows.iter().find(|r| r.id == id)
    }

    pub fn busy(&self) -> bool {
        self.rows.iter().any(|r| r.job == Job::Running)
    }

    pub fn restore(&mut self, id: usize, folder: &str) {
        let Some(r) = self.rows.iter_mut().find(|r| r.id == id && r.job != Job::Running) else { return };
        if r.deep {
            let sent = self.scan.as_ref().is_some_and(|s| s.tx.send(Request::Restore { id, folder: folder.into() }).is_ok());
            r.job = if sent { Job::Running } else { Job::Failed("the drive has to be scanned again".into()) };
            return;
        }
        let sent = self.drives.get(&r.drive).is_some_and(|d| match r.kept {
            Some(_) => d.guard.send(Command::Restore(id)).is_ok(),
            None if r.from_snapshot() => self.copier.send((id, r.source().unwrap_or_default().into(), r.path.clone())).is_ok(),
            None => d.tx.send(Request::Restore { id, folder: folder.into() }).is_ok(),
        });
        r.job = if sent { Job::Running } else { Job::Failed("this drive is not being watched".into()) };
    }
}

impl View {
    pub const ALL: [View; 6] = [View::Home, View::Deleted, View::Deep, View::Bin, View::Restored, View::Protected];
}

impl Model {
    /// Asks for the file's beginning, which arrives in `contents`.
    pub fn read(&self, r: &Row, limit: u64) -> bool {
        if r.deep {
            return self.scan.as_ref().is_some_and(|s| s.tx.send(Request::Read { id: r.id, limit }).is_ok());
        }
        self.drives.get(&r.drive).is_some_and(|d| d.tx.send(Request::Read { id: r.id, limit }).is_ok())
    }

    /// Searches the whole drive for deleted files, instead of whatever was searched before.
    pub fn deep_scan(&mut self, drive: char) {
        self.end_scan();
        self.scans += 1;
        let (number, stop) = (self.scans, Arc::new(AtomicBool::new(false)));
        let (tx, requests) = channel();
        let (sink, wake, stop2) = (self.sink.clone(), self.wake.clone(), stop.clone());
        std::thread::spawn(move || {
            let tell = |m| {
                let _ = sink.send(m);
                wake();
            };
            if let Err(e) = scan(drive, requests, &stop2, &|e| tell(Msg::Deep(number, e)), &|p| tell(Msg::Progress(number, p))) {
                tell(Msg::Failed(number, e.to_string()));
            }
        });
        self.scan = Some(Scan { drive, stage: Stage::Reading(0), found: 0, more: 0, error: None, number, stop, tx });
    }

    /// Lets go of the drive and of what was found on it, except what was restored.
    pub fn end_scan(&mut self) {
        if let Some(s) = self.scan.take() {
            s.stop.store(true, Ordering::Relaxed);
        }
        self.rows.retain(|r| !r.deep || matches!(r.job, Job::Done { .. }));
        self.selected.clear();
    }

    /// Tells the drives when the choice of protected folders has changed.
    pub fn tell_guards(&mut self) {
        let want = (self.prefs.protect.clone(), self.prefs.versions);
        if self.told.as_ref() == Some(&want) {
            return;
        }
        for (letter, d) in &self.drives {
            let _ = d.guard.send(Command::Versions(want.1));
            let _ = d.guard.send(Command::Folders(self.prefs.protect.iter().filter(|f| f.starts_with(*letter)).cloned().collect()));
        }
        self.told = Some(want);
    }

    /// Adds a protected folder. One that holds others takes their place.
    pub fn protect(&mut self, folder: String) {
        let within = |a: &str, b: &str| a.to_lowercase().strip_prefix(&b.to_lowercase()).is_some_and(|r| r.is_empty() || r.starts_with('\\'));
        let list = &mut self.prefs.protect;
        if !list.iter().any(|f| within(&folder, f)) {
            list.retain(|f| !within(f, &folder));
            list.push(folder);
        }
    }

    /// Deletes kept files for good.
    pub fn forget(&self, ids: &[usize]) {
        for r in self.rows.iter().filter(|r| r.kept.is_some() && ids.contains(&r.id)) {
            if let Some(d) = self.drives.get(&r.drive) {
                let _ = d.guard.send(Command::Forget(r.id));
            }
        }
    }
}

/// Deleted files that are being overwritten now, and those on the same drive still worth saving.
#[derive(Clone, PartialEq)]
pub struct Danger {
    pub drive: char,
    pub hit: usize,
    pub left: Vec<usize>,
}

impl Model {
    /// The program that deleted it, if this was running then.
    pub fn deleted_by(&self, r: &Row) -> Option<Arc<str>> {
        if r.deep {
            return None;
        }
        #[cfg(feature = "selftest")]
        if let Some(name) = crate::demo::deleted_by() {
            return Some(name);
        }
        self.who.get()?.find(&r.lower, r.time)
    }

    /// Several files were partly overwritten in the last minutes while others are still whole.
    pub fn danger(&self) -> Option<Danger> {
        const HITS: usize = 3;
        let week = now() - 7 * 24 * 3600 * SECOND;
        let on = |d: char| self.rows.iter().filter(move |r| r.drive == d && !r.deep && r.noise == 0 && !r.binned && r.job == Job::Idle && r.time > week);
        self.drives.keys().filter_map(|&drive| {
            let hit = on(drive).filter(|r| r.hit.is_some_and(|h| h.elapsed() < Duration::from_secs(180))).count();
            let left: Vec<usize> = on(drive).filter(|r| r.own >= 85 && !r.in_place() && !self.unwanted(r)).map(|r| r.id).collect();
            (hit >= HITS && !left.is_empty()).then_some(Danger { drive, hit, left })
        }).max_by_key(|d| d.hit)
    }

    /// Restores files to `folder`. Those from different folders keep their places among each other.
    pub fn restore_all(&mut self, ids: &[usize], folder: &str) {
        let dirs: Vec<(usize, String)> = ids.iter().filter_map(|id| Some((*id, self.row(*id)?.dir().to_string()))).collect();
        let places = tree(&dirs.iter().map(|d| d.1.as_str()).collect::<Vec<_>>());
        for ((id, _), place) in dirs.iter().zip(places) {
            self.restore(*id, &if place.is_empty() { folder.to_string() } else { format!("{}\\{place}", folder.trim_end_matches('\\')) });
        }
    }
}

impl Model {
    /// Windows would go on collecting for us otherwise.
    pub fn stop(&self) {
        if let Some(w) = self.who.get() {
            w.stop();
        }
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Each folder without the part that all of them share.
fn tree(dirs: &[&str]) -> Vec<String> {
    let parts: Vec<Vec<&str>> = dirs.iter().map(|d| d.split('\\').collect()).collect();
    let shared = parts.first().map_or(0, |first| (0..first.len()).take_while(|&i| parts.iter().all(|p| p.get(i).is_some_and(|x| x.eq_ignore_ascii_case(first[i])))).count());
    parts.iter().map(|p| p[shared..].join("\\").replace(':', "")).collect()
}

/// Looks for deleted files in Windows' snapshots, and for new snapshots now and then.
fn search_snapshots(asked: Receiver<(usize, String, i64)>, tell: &dyn Fn(Msg)) {
    std::thread::sleep(Duration::from_secs(2));
    let look = || {
        // Test builds can have a plain folder stand in for one: C=F:\folder
        #[cfg(feature = "selftest")]
        if let Some((d, root)) = std::env::var("UW_SHOT").ok().as_deref().and_then(|s| s.split_once('=')) {
            return Ok(vec![Shot { drive: d.chars().next().unwrap(), root: root.into(), time: now() - 3600 * SECOND }]);
        }
        snapshot::shots().map_err(|e| e.to_string())
    };
    let mut shots = look();
    let mut at = Instant::now();
    tell(Msg::Shots(shots.clone()));
    for (id, path, time) in asked {
        if at.elapsed() > Duration::from_secs(if shots.is_ok() { 900 } else { 6 * 3600 }) {
            (shots, at) = (look(), Instant::now());
            tell(Msg::Shots(shots.clone()));
        }
        let Ok(s) = &shots else { continue };
        if noise(&path.to_lowercase()) & (SYSTEM | TEMPORARY) == 0 {
            if let Some(f) = snapshot::find(s, &path, time) {
                tell(Msg::Snapshot(id, f));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::Choice;

    fn model(rows: &[(&str, u8)]) -> Model {
        let mut m = Model::new(BTreeMap::new(), Prefs::default(), channel().0, Arc::new(|| {}), channel().1, channel().0);
        let start = now();
        for (i, (path, percent)) in rows.iter().enumerate() {
            let est = Estimate { percent: *percent, label: Default::default(), why: Default::default() };
            m.rows.push(Row::new(i, 'C', path.to_string(), start - i as i64, Some(9), false, est));
        }
        m
    }
    fn shown(m: &Model) -> Vec<usize> {
        m.list().sections.iter().flat_map(|s| s.items.clone()).collect()
    }

    #[test]
    fn repeats_become_the_most_recoverable_one() {
        let mut m = model(&[("C:\\a.txt", 5), ("C:\\A.txt", 90), ("C:\\a.txt", 90), ("C:\\b.txt", 5)]);
        assert_eq!(shown(&m), [1, 3]);
        assert_eq!(m.list().copies[&1], 3);
        assert_eq!(m.list().hidden, 2);
        m.prefs.show_repeats = true;
        assert_eq!(shown(&m), [0, 1, 2, 3]);
    }

    #[test]
    fn a_wider_folder_replaces_the_ones_inside_it() {
        let mut m = model(&[]);
        for f in ["C:\\a\\b", "C:\\a\\c", "C:\\ab", "c:\\A", "C:\\a\\d"] {
            m.protect(f.into());
        }
        assert_eq!(m.prefs.protect, ["C:\\ab", "c:\\A"]);
    }

    #[test]
    fn good_chance_filters_only_the_deleted_files() {
        let mut m = model(&[("C:\\a.txt", 5), ("C:\\b.txt", 90)]);
        assert_eq!((m.list().good, shown(&m).len()), (1, 2));
        m.good = true;
        assert_eq!((m.list().good, shown(&m)), (1, vec![1]));
    }

    #[test]
    fn overwriting_warns_while_something_can_be_saved() {
        let mut m = model(&[("C:\\a.txt", 50), ("C:\\b.txt", 40), ("C:\\c.txt", 30), ("C:\\d.txt", 90)]);
        m.drives.insert('C', Drive { state: None, tx: channel().0, guard: channel().0, guarding: Status::default() });
        assert!(m.danger().is_none());
        m.rows.iter_mut().take(3).for_each(|r| r.hit = Some(Instant::now()));
        let d = m.danger().unwrap();
        assert_eq!((d.drive, d.hit, d.left), ('C', 3, vec![3]));
        m.rows[3].own = 10;
        assert!(m.danger().is_none());
    }

    #[test]
    fn a_snapshot_helps_only_when_the_drive_does_not() {
        let mut m = model(&[("C:\\a.txt", 5), ("C:\\b.txt", 96)]);
        for r in &mut m.rows {
            r.snap = Some(Found { source: "S".into(), size: 7, taken: 9 });
            r.use_snapshot();
        }
        assert_eq!((m.rows[0].est.percent, m.rows[0].source(), m.rows[0].in_place()), (95, Some("S"), true));
        assert_eq!((m.rows[1].est.percent, m.rows[1].source(), m.rows[1].in_place()), (96, None, false));
    }

    #[test]
    fn restored_files_keep_their_places() {
        assert_eq!(tree(&["D:\\w\\a", "D:\\W\\a\\b", "D:\\w\\c"]), ["a", "a\\b", "c"]);
        assert_eq!(tree(&["D:\\w", "D:\\w"]), ["", ""]);
        assert_eq!(tree(&["D:\\w", "C:\\x"]), ["D\\w", "C\\x"]);
    }

    #[test]
    fn hide_rules_match_whole_folders_and_types() {
        let mut m = model(&[("C:\\Pics\\a.jpg", 90), ("C:\\Pics2\\a.jpg", 90), ("C:\\x.key", 90)]);
        m.prefs.hide = vec!["c:\\pics".into(), ".key".into()];
        assert_eq!(shown(&m), [1]);
        m.rows[2].job = Job::Running; // never hidden while something happens to it
        assert_eq!(shown(&m), [1, 2]);
        m.prefs.show_everything();
        assert_eq!(shown(&m).len(), 3);
    }

    #[test]
    fn every_grouping_and_sorting_keeps_every_file() {
        let mut m = model(&[("C:\\p\\a.jpg", 90), ("C:\\q\\b.txt", 40), ("C:\\q\\c.zip", 5)]);
        for g in Group::ALL {
            for s in Sort::ALL {
                (m.prefs.group, m.prefs.sort) = (*g, *s);
                let mut v = shown(&m);
                v.sort();
                assert_eq!(v, [0, 1, 2]);
            }
        }
        (m.prefs.group, m.prefs.sort, m.prefs.descending) = (Group::Chance, Sort::Name, false);
        assert_eq!(m.list().sections.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Good chance", "Some chance", "Little chance"]);
    }
}
