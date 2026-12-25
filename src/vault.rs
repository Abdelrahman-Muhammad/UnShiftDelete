//! Keeps the contents of chosen folders safe before anything is deleted.
//!
//! Every file gets a second name (an NTFS hard link) in a hidden folder on its drive. That takes
//! no space, and when the file is deleted its contents stay, whole, under the second name: nothing
//! is freed, so nothing can be overwritten or trimmed. Changes made inside a file reach both names,
//! so this protects against deleting and replacing. Against editing there are copies, see `versions`.
use crate::files::*;
use crate::noise::{noise, BUILD, TEMPORARY};
use crate::restore::Report;
use crate::versions::{Change, Copies};
use crate::volume::*;
use crate::watcher::{new_id, Event};
use crate::win::{now, ntfs_drives, real_path};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Error, Result, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

pub const STORE: &str = ".UnShiftDelete";
/// Deleted versions kept of one path, for programs that replace a file each time they save.
const VERSIONS: usize = 5;
const TRIES: u32 = 6;

pub enum Command {
    /// The protected folders on this drive, replacing the earlier ones.
    Folders(Vec<String>),
    /// Whether to keep earlier versions of documents too.
    Versions(bool),
    Restore(usize),
    /// Deletes a kept file for good.
    Forget(usize),
    ForgetAll,
}

pub enum Notice {
    /// A protected file was deleted. Its contents are at `source`.
    /// With `version` the file is still there, and these are its contents before a later save.
    Kept { id: usize, drive: char, path: String, time: i64, size: u64, source: String, version: bool },
    Event(Event),
    Status(Status),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub drive: char,
    /// Each folder, and how many files in it are safe. None if the folder is not there.
    pub folders: Vec<(String, Option<usize>)>,
    pub scanning: bool,
    /// Files that cannot get a second name, such as those only in the cloud.
    pub skipped: usize,
    pub kept: usize,
    /// Earlier versions included, in both.
    pub kept_bytes: u64,
    /// Copies of documents as they are now, to become the next earlier version.
    pub spare_bytes: u64,
    pub error: Option<String>,
}

/// The folder's real path if it can be protected, or why not.
pub fn check_folder(path: &str) -> std::result::Result<String, String> {
    let p = real_path(path).map_err(|e| e.to_string())?;
    let l = p.to_lowercase();
    if p.len() < 4 || p.starts_with('\\') {
        return Err("Choose a folder, not a whole drive or a network place".into());
    }
    if !ntfs_drives().contains(&p.chars().next().unwrap().to_ascii_uppercase()) {
        return Err("This drive cannot protect files, it needs to be a fixed NTFS drive".into());
    }
    if ["\\windows", "\\program files", "\\program files (x86)", "\\programdata", "\\$recycle.bin"].iter().any(|s| within(&l[2..], s)) || l[2..].starts_with("\\.unshiftdelete") {
        return Err("Folders of Windows and of programs cannot be protected".into());
    }
    Ok(p)
}

/// Whether `path` is `folder` or below it. Both in lower case.
fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|r| r.is_empty() || r.starts_with('\\'))
}

#[derive(Clone)]
struct Kept {
    path: String,
    ext: String,
    size: u64,
    deleted: Option<i64>,
    row: usize,
}

struct Walk {
    dirs: Vec<String>,
    seen: HashSet<u64>,
}

struct Vault<'a> {
    letter: char,
    root: String,
    /// How the hidden folder looks in a list of names, in lower case.
    inside: String,
    v: Volume,
    log: File,
    files: HashMap<u64, Kept>,
    copies: Copies,
    versions: bool,
    folders: Vec<String>,
    walk: Option<Walk>,
    retry: Vec<(String, Instant, u32)>,
    skipped: HashSet<String>,
    told: Option<Status>,
    told_at: Instant,
    sink: &'a dyn Fn(Notice),
}

/// Runs until the command side is dropped. Touches nothing on the drive before there is a
/// folder to protect or something kept from earlier.
pub fn protect(letter: char, store: &str, commands: Receiver<Command>, sink: &dyn Fn(Notice)) {
    let root = format!("{letter}:\\{store}");
    let mut vault: Option<Vault> = None;
    let mut versions = false;
    loop {
        let wait = if vault.as_ref().is_some_and(|v| v.walk.is_some()) { 1 } else { 400 };
        let mut next = match commands.recv_timeout(Duration::from_millis(wait)) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        while let Some(c) = next {
            if let Command::Versions(on) = c {
                versions = on;
            }
            if let (None, Command::Folders(f)) = (&vault, &c) {
                if !f.is_empty() || std::path::Path::new(&root).is_dir() {
                    match Vault::open(letter, &root, sink) {
                        Ok(mut v) => {
                            v.keep_versions(versions);
                            vault = Some(v);
                        }
                        Err(e) => sink(Notice::Status(Status { drive: letter, error: Some(e.to_string()), ..Default::default() })),
                    }
                }
            }
            if let Some(v) = &mut vault {
                v.command(c);
            }
            next = commands.try_recv().ok();
        }
        if let Some(v) = &mut vault {
            if let Err(e) = v.tick() {
                sink(Notice::Status(Status { drive: letter, error: Some(e.to_string()), ..Default::default() }));
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    }
}

impl<'a> Vault<'a> {
    fn open(letter: char, root: &str, sink: &'a dyn Fn(Notice)) -> Result<Vault<'a>> {
        private_dir(root)?;
        let mut v = Volume::open(letter)?;
        v.reasons = FILE_CREATE | FILE_DELETE | RENAME_OLD | RENAME_NEW | HARD_LINK_CHANGE;
        let index = format!("{root}\\index.txt");
        let mut files = read_index(&std::fs::read_to_string(&index).unwrap_or_default());
        // The links themselves are the truth. The index only adds where each file was.
        let mut there = HashSet::new();
        for e in list_dir(root)?.into_iter().filter(|e| e.attributes & DIRECTORY == 0) {
            let Some(id) = e.name.get(..16).and_then(|n| u64::from_str_radix(n, 16).ok()) else { continue };
            there.insert(id);
            files.entry(id).or_insert_with(|| {
                let ext = e.name[16..].to_string();
                Kept { path: format!("{letter}:\\Recovered\\{}", e.name), ext, size: 0, deleted: None, row: new_id() }
            });
        }
        files.retain(|id, _| there.contains(id));
        // Written afresh beside the old one, so a crash never leaves half an index.
        let new = format!("{index}.new");
        let mut f = File::create(&new)?;
        f.write_all(files.iter().map(|(id, k)| line(*id, k)).collect::<String>().as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&new, &index)?;
        let log = OpenOptions::new().append(true).open(&index)?;
        let mut s = Vault {
            letter,
            root: root.into(),
            inside: root[2..].to_lowercase() + "\\",
            v,
            log,
            files,
            copies: Copies::open(root),
            versions: false,
            folders: vec![],
            walk: None,
            retry: vec![],
            skipped: HashSet::new(),
            told: None,
            told_at: Instant::now(),
            sink,
        };
        let deleted: Vec<u64> = s.files.iter().filter(|f| f.1.deleted.is_some()).map(|f| *f.0).collect();
        for id in deleted {
            s.files.get_mut(&id).unwrap().size = info(&s.store(id)).map_or(0, |i| i.size);
            s.announce(id);
        }
        s.tell_copies();
        Ok(s)
    }

    fn store(&self, id: u64) -> String {
        format!("{}\\{id:016x}{}", self.root, self.files.get(&id).map_or("", |k| &k.ext))
    }

    fn save(&mut self, id: u64) {
        let text = self.files.get(&id).map_or_else(|| format!("x\t{id:016x}\n"), |k| line(id, k));
        let _ = self.log.write_all(text.as_bytes());
    }

    fn folder_of(&self, path: &str) -> Option<&String> {
        let l = path.to_lowercase();
        self.folders.iter().find(|f| within(&l, &f.to_lowercase()))
    }

    fn announce(&self, id: u64) {
        let k = &self.files[&id];
        let time = k.deleted.unwrap_or_else(now);
        (self.sink)(Notice::Kept {
            id: k.row,
            drive: self.letter,
            path: k.path.clone(),
            time,
            size: k.size,
            source: self.store(id),
            version: false,
        });
    }

    fn keep_versions(&mut self, on: bool) {
        self.versions = on;
        self.v.reasons = FILE_CREATE | FILE_DELETE | RENAME_OLD | RENAME_NEW | HARD_LINK_CHANGE | if on { DATA_CHANGE } else { 0 };
        if !on {
            self.copies.retain(|_| false);
            self.tell_copies();
        }
    }

    /// Passes on what became of the copies.
    fn tell_copies(&mut self) {
        for c in std::mem::take(&mut self.copies.changes) {
            (self.sink)(match c {
                Change::Gone(id) => Notice::Event(Event::Gone { id }),
                Change::Earlier(c) => Notice::Kept { id: c.row, drive: self.letter, time: c.saved, size: c.size, source: self.copies.source(&c), path: c.path, version: true },
            });
        }
    }

    fn command(&mut self, c: Command) {
        let find = |s: &Self, row| s.files.iter().find(|f| f.1.row == row && f.1.deleted.is_some()).map(|f| *f.0);
        match c {
            Command::Folders(f) => {
                self.folders = f;
                self.skipped.clear();
                self.rescan();
            }
            Command::Versions(on) => {
                if on != self.versions {
                    self.keep_versions(on);
                    self.rescan();
                }
            }
            Command::Restore(row) => {
                let result = match (find(self, row), self.copies.find(row)) {
                    (Some(id), _) => self.restore(id),
                    (None, Some(c)) => self.copies.restore(&c),
                    _ => Err(Error::other("this file is no longer kept")),
                };
                (self.sink)(Notice::Event(Event::Restored { id: row, result }));
            }
            Command::Forget(row) => {
                match find(self, row) {
                    Some(id) => self.forget(id),
                    None => self.copies.forget(row),
                }
            }
            Command::ForgetAll => {
                let all: Vec<u64> = self.files.iter().filter(|f| f.1.deleted.is_some()).map(|f| *f.0).collect();
                all.into_iter().for_each(|id| self.forget(id));
                self.copies.forget_all();
            }
        }
        self.tell_copies();
    }

    fn rescan(&mut self) {
        self.walk = Some(Walk { dirs: self.folders.clone(), seen: HashSet::new() });
    }

    fn tick(&mut self) -> Result<()> {
        let (recs, gap) = self.v.poll()?;
        if gap {
            self.rescan();
        }
        let mut dirs: HashMap<u64, Option<String>> = HashMap::new();
        let mut done = HashSet::new();
        for r in recs {
            if self.versions && r.reason & DATA_CHANGE != 0 && r.reason & CLOSE != 0 {
                if let Some(k) = self.files.get(&r.file).filter(|k| k.deleted.is_none()) {
                    self.copies.look(&k.path, None);
                }
            }
            if self.files.contains_key(&r.file) {
                if r.reason & (HARD_LINK_CHANGE | RENAME_NEW | FILE_DELETE) != 0 && done.insert(r.file) {
                    self.settle(r.file);
                }
                continue;
            }
            if self.folders.is_empty() || r.reason & FILE_DELETE != 0 || (!r.is_dir && r.reason & RENAME_OLD != 0) {
                continue;
            }
            let Some(dir) = dirs.entry(r.parent).or_insert_with(|| self.v.dir_path(r.parent)) else { continue };
            let path = format!("{}\\{}", dir.trim_end_matches('\\'), r.name);
            if r.is_dir {
                // Everything below it has moved, in or out, or it came from elsewhere.
                let l = path.to_lowercase();
                if r.reason & (RENAME_OLD | RENAME_NEW) != 0 && (self.folder_of(&path).is_some() || self.folders.iter().any(|f| within(&f.to_lowercase(), &l))) {
                    self.rescan();
                }
            } else if self.folder_of(&path).is_some() && done.insert(r.file) {
                self.add(&path, None, 0);
            }
        }
        let due: Vec<_> = {
            let t = Instant::now();
            let (due, later) = std::mem::take(&mut self.retry).into_iter().partition(|r| r.1 <= t);
            self.retry = later;
            due
        };
        for (path, _, tries) in due {
            self.add(&path, None, tries);
        }
        self.walk_on();
        if self.versions {
            self.copies.work();
        }
        self.tell_copies();
        self.report();
        Ok(())
    }

    /// Goes through the folders for a moment, then lets other work have its turn.
    fn walk_on(&mut self) {
        let Some(mut w) = self.walk.take() else { return };
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(150) {
            let Some(dir) = w.dirs.pop() else {
                // Whatever was not met has been deleted, moved, or is no longer protected.
                let gone: Vec<u64> = self.files.iter().filter(|(id, k)| k.deleted.is_none() && !w.seen.contains(id)).map(|f| *f.0).collect();
                gone.into_iter().for_each(|id| self.settle(id));
                let folders: Vec<String> = self.folders.iter().map(|f| f.to_lowercase()).collect();
                self.copies.retain(|p| folders.iter().any(|f| within(&p.to_lowercase(), f)));
                return;
            };
            for e in list_dir(&dir).unwrap_or_default() {
                let path = format!("{dir}\\{}", e.name);
                if e.attributes & DIRECTORY == 0 {
                    w.seen.insert(e.id);
                    self.add(&path, Some(&e), 0);
                    if self.versions && e.attributes & ELSEWHERE == 0 && noise(&path.to_lowercase()) & (TEMPORARY | BUILD) == 0 {
                        self.copies.look(&path, Some((e.modified, e.size)));
                    }
                } else if e.attributes & ELSEWHERE == 0 {
                    w.dirs.push(path);
                }
            }
        }
        self.walk = Some(w);
    }

    /// Gives a file its second name.
    fn add(&mut self, path: &str, seen: Option<&Entry>, tries: u32) {
        if noise(&path.to_lowercase()) & (TEMPORARY | BUILD) != 0 {
            return;
        }
        let known = |s: &mut Self, id: u64| match s.files.get_mut(&id) {
            Some(k) if k.deleted.is_none() => {
                if k.path != path {
                    s.copies.moved(&k.path, path);
                    k.path = path.into();
                    s.save(id);
                }
                true
            }
            _ => false,
        };
        if seen.is_some_and(|e| known(self, e.id)) {
            return;
        }
        let i = match info(path) {
            Ok(i) => i,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => return self.later(path, tries),
        };
        if i.attributes & DIRECTORY != 0 || known(self, i.id) {
            return;
        }
        if i.attributes & ELSEWHERE != 0 {
            self.skipped.insert(path.into());
            return;
        }
        let name = path.rsplit('\\').next().unwrap_or("");
        let ext = name.rfind('.').map_or("", |n| &name[n..]).to_string();
        let ext = if ext.len() > 40 { String::new() } else { ext };
        let store = format!("{}\\{:016x}{ext}", self.root, i.id);
        match link(path, &store) {
            Err(e) if !matches!(e.raw_os_error(), Some(80 | 183)) => return self.later(path, tries),
            _ => {}
        }
        // Another file may have taken the path in between.
        if info(&store).map_or(true, |n| n.id != i.id) {
            let _ = unlink(&store);
            return self.later(path, tries);
        }
        self.skipped.remove(path);
        self.files.insert(i.id, Kept { path: path.into(), ext, size: 0, deleted: None, row: new_id() });
        self.save(i.id);
        if self.versions {
            self.copies.look(path, None);
        }
    }

    fn later(&mut self, path: &str, tries: u32) {
        if tries < TRIES {
            self.retry.push((path.into(), Instant::now() + Duration::from_millis(500 << tries), tries + 1));
        } else {
            self.skipped.insert(path.into());
        }
    }

    /// Finds out what became of a file from the names it still has.
    fn settle(&mut self, id: u64) {
        let store = self.store(id);
        let names = match names(&store) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(k) = self.files.remove(&id).filter(|k| k.deleted.is_some()) {
                    (self.sink)(Notice::Event(Event::Gone { id: k.row }));
                }
                return self.save(id);
            }
            Err(_) => return, // busy; the next scan looks again
        };
        let others: Vec<String> = names.into_iter().filter(|n| !n.to_lowercase().starts_with(&self.inside)).map(|n| format!("{}:{n}", self.letter)).collect();
        let k = self.files[&id].clone();
        if others.is_empty() {
            if k.deleted.is_none() {
                self.deleted(id);
            }
            return;
        }
        if let Some(p) = others.iter().find(|p| self.folder_of(p).is_some()) {
            if k.deleted.is_some() || *p != k.path {
                if k.deleted.is_none() {
                    self.copies.moved(&k.path, p);
                }
                let f = self.files.get_mut(&id).unwrap();
                (f.path, f.deleted) = (p.clone(), None);
                self.save(id);
            }
            return;
        }
        // In the Recycle Bin it may still be deleted for good. And if a whole folder is missing
        // it was renamed, or its drive is not ready: no reason to let go of the files.
        let binned = others.iter().any(|p| p[2..].to_lowercase().starts_with("\\$recycle.bin\\") || p[2..].to_lowercase().starts_with("\\$extend\\"));
        let missing = self.folder_of(&k.path).is_some_and(|f| !std::path::Path::new(f).is_dir());
        if !binned && !missing {
            self.release(id);
        }
    }

    fn deleted(&mut self, id: u64) {
        let Ok(i) = info(&self.store(id)) else { return };
        if i.size == 0 {
            return self.forget(id);
        }
        let k = self.files.get_mut(&id).unwrap();
        (k.deleted, k.size, k.row) = (Some(i.changed), i.size, new_id());
        let path = k.path.to_lowercase();
        // What was copied of it is in here too, whole.
        self.copies.let_go(&path);
        self.save(id);
        self.announce(id);
        let mut same: Vec<(i64, u64)> = self.files.iter().filter_map(|(id, k)| Some((k.deleted?, *id)).filter(|_| k.path.to_lowercase() == path)).collect();
        same.sort();
        for (_, id) in &same[..same.len().saturating_sub(VERSIONS)] {
            self.forget(*id);
        }
    }

    /// Drops the second name of a file that still has another one.
    fn release(&mut self, id: u64) {
        let store = self.store(id);
        // Looked at again right before, as removing the last name would lose the contents.
        if info(&store).is_ok_and(|i| i.links > 1) && unlink(&store).is_ok() {
            self.files.remove(&id);
            self.save(id);
        }
    }

    /// Deletes a kept file for good.
    fn forget(&mut self, id: u64) {
        let store = self.store(id);
        match unlink(&store) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return, // in use, tried again later
            _ => {}
        }
        if let Some(k) = self.files.remove(&id) {
            (self.sink)(Notice::Event(Event::Gone { id: k.row }));
        }
        self.save(id);
    }

    /// Puts a file back where it was. Its contents never moved, so this is instant.
    fn restore(&mut self, id: u64) -> Result<Report> {
        let (store, path) = (self.store(id), self.files[&id].path.clone());
        let made = free_name(&path, |p| link(&store, p))?;
        let size = info(&made)?.size;
        let k = self.files.get_mut(&id).unwrap();
        (k.deleted, k.path) = (None, made.clone());
        self.save(id);
        if self.folder_of(&made).is_none() {
            self.release(id);
        }
        Ok(Report { path: made.into(), size, damaged: 0, total: 0, fresh: false, all_zero: false })
    }

    fn report(&mut self) {
        if self.told.is_some() && self.told_at.elapsed() < Duration::from_millis(700) {
            return;
        }
        self.told_at = Instant::now();
        let mut counts = vec![0; self.folders.len()];
        let lower: Vec<String> = self.folders.iter().map(|f| f.to_lowercase()).collect();
        let mut s = Status { drive: self.letter, scanning: self.walk.is_some(), skipped: self.skipped.len(), ..Default::default() };
        for k in self.files.values() {
            if k.deleted.is_some() {
                s.kept += 1;
                s.kept_bytes += k.size;
            } else if let Some(n) = lower.iter().position(|f| within(&k.path.to_lowercase(), f)) {
                counts[n] += 1;
            }
        }
        let (n, old, live) = self.copies.totals();
        s.kept += n;
        s.kept_bytes += old;
        s.spare_bytes = live;
        s.folders = self.folders.iter().cloned().zip(counts).map(|(f, n)| (f.clone(), std::path::Path::new(&f).is_dir().then_some(n))).collect();
        if self.told.as_ref() != Some(&s) {
            (self.sink)(Notice::Status(s.clone()));
            self.told = Some(s);
        }
    }
}

fn line(id: u64, k: &Kept) -> String {
    format!("{id:016x}\t{}\t{}\t{}\n", k.deleted.unwrap_or(0), k.ext, k.path)
}

/// Later lines replace earlier ones. Anything unreadable is left out.
fn read_index(text: &str) -> HashMap<u64, Kept> {
    let mut m = HashMap::new();
    for l in text.lines() {
        let p: Vec<&str> = l.splitn(4, '\t').collect();
        match p[..] {
            ["x", id] => _ = u64::from_str_radix(id, 16).map(|id| m.remove(&id)),
            [id, deleted, ext, path] => {
                if let (Ok(id), Ok(d)) = (u64::from_str_radix(id, 16), deleted.parse::<i64>()) {
                    m.insert(id, Kept { path: path.into(), ext: ext.into(), size: 0, deleted: (d > 0).then_some(d), row: new_id() });
                }
            }
            _ => {}
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_line_about_a_file_counts() {
        let k = |path: &str, deleted| Kept { path: path.into(), ext: ".txt".into(), size: 0, deleted, row: 0 };
        let text = [line(7, &k("C:\\a.txt", None)), line(9, &k("C:\\ملف.txt", None)), line(7, &k("C:\\b.txt", Some(5))), "x\t0000000000000009\n0000\tbro".into()].concat();
        let m = read_index(&text);
        assert_eq!(m.len(), 1);
        assert_eq!((m[&7].path.as_str(), m[&7].deleted), ("C:\\b.txt", Some(5)));
    }

    #[test]
    fn folders_match_whole_names() {
        assert!(within("c:\\pics\\a", "c:\\pics") && within("c:\\pics", "c:\\pics"));
        assert!(!within("c:\\pics2\\a", "c:\\pics"));
    }
}
