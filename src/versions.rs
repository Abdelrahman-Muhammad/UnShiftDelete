//! Earlier contents of protected documents. A second name (see `vault`) does not help when a program
//! writes into the same file, so a copy is made after each save, and the one before it becomes an
//! earlier version. Copies take real space, so they have limits.
use crate::files::{free_space, info, unlink};
use crate::noise::extension;
use crate::restore::Report;
use crate::snapshot::copy_back;
use crate::watcher::new_id;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{Error, Read, Result, Write};
use std::time::{Duration, Instant};

/// Earlier versions kept of one file.
const EACH: usize = 10;
const LARGEST: u64 = 50 << 20;
/// All copies on one drive together.
pub const LIMIT: u64 = 2 << 30;
/// Never fill a drive with copies.
const SPARE: u64 = 5 << 30;
/// Saves closer together than this count as one, in 100 ns.
const APART: i64 = 120 * 10_000_000;
const SETTLE: Duration = Duration::from_secs(3);

/// Documents that people write themselves.
pub fn wanted(path: &str) -> bool {
    matches!(
        extension(path).to_lowercase().as_str(),
        "txt" | "md" | "rtf" | "doc" | "docx" | "odt" | "xls" | "xlsx" | "xlsm" | "csv" | "ods" | "ppt" | "pptx" | "odp" | "tex" | "psd" | "ai" | "svg" | "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "cs" | "java" | "go" | "php" | "html" | "css" | "json" | "xml" | "toml" | "yaml" | "yml" | "sql" | "ini" | "bat" | "ps1" | "sh" | "ipynb"
    )
}

#[derive(Clone, Debug)]
pub struct Copy {
    name: String,
    pub path: String,
    /// When the file was saved with these contents.
    pub saved: i64,
    pub size: u64,
    pub row: usize,
}

pub enum Change {
    /// This copy is now an earlier version.
    Earlier(Copy),
    Gone(usize),
}

pub struct Copies {
    dir: String,
    letter: char,
    log: Option<File>,
    /// By path in lower case, oldest first. The last one has what is in the file now, if `live`.
    files: HashMap<String, Vec<Copy>>,
    live: HashSet<String>,
    queue: VecDeque<(String, Instant, u32)>,
    pub changes: Vec<Change>,
}

impl Copies {
    pub fn open(root: &str) -> Copies {
        let dir = format!("{root}\\versions");
        let mut c = Copies { letter: root.chars().next().unwrap_or('C'), log: None, files: HashMap::new(), live: HashSet::new(), queue: VecDeque::new(), changes: vec![], dir };
        let index = std::fs::read_to_string(c.index()).unwrap_or_default();
        let mut known: HashMap<&str, (&str, bool)> = HashMap::new();
        for l in index.lines() {
            match l.splitn(3, '\t').collect::<Vec<_>>()[..] {
                ["x", name] => _ = known.remove(name),
                [state @ ("live" | "old"), name, path] => _ = known.insert(name, (path, state == "live")),
                _ => {}
            }
        }
        for (name, (path, live)) in known {
            let Some(saved) = name.get(..16).and_then(|n| i64::from_str_radix(n, 16).ok()) else { continue };
            let Ok(i) = info(&format!("{}\\{name}", c.dir)) else { continue };
            let key = path.to_lowercase();
            if live {
                c.live.insert(key.clone());
            }
            c.files.entry(key).or_default().push(Copy { name: name.into(), path: path.into(), saved, size: i.size, row: new_id() });
        }
        for (key, v) in &mut c.files {
            v.sort_by_key(|x| x.saved);
            let old = v.len() - c.live.contains(key) as usize;
            c.changes.extend(v[..old].iter().cloned().map(Change::Earlier));
        }
        if !c.files.is_empty() {
            c.rewrite();
        }
        c
    }

    fn index(&self) -> String {
        format!("{}\\index.txt", self.dir)
    }

    fn all(&self) -> impl Iterator<Item = (&Copy, bool)> {
        self.files.iter().flat_map(move |(k, v)| v.iter().enumerate().map(move |(i, c)| (c, i + 1 == v.len() && self.live.contains(k))))
    }

    /// Written afresh beside the old one, so a crash never leaves half an index.
    fn rewrite(&mut self) {
        let text: String = self.all().map(|(c, live)| line(c, live)).collect();
        let new = format!("{}.new", self.index());
        self.log = None;
        if std::fs::write(&new, text).and_then(|_| std::fs::rename(&new, self.index())).is_ok() {
            self.log = OpenOptions::new().append(true).open(self.index()).ok();
        }
    }

    fn note(&mut self, text: &str) {
        if self.log.is_none() {
            self.log = OpenOptions::new().create(true).append(true).open(self.index()).ok();
        }
        if let Some(l) = &mut self.log {
            let _ = l.write_all(text.as_bytes());
        }
    }

    /// How many earlier versions there are, their size, and that of the copies of current contents.
    pub fn totals(&self) -> (usize, u64, u64) {
        self.all().fold((0, 0, 0), |t, (c, live)| if live { (t.0, t.1, t.2 + c.size) } else { (t.0 + 1, t.1 + c.size, t.2) })
    }

    /// The file may have new contents. `saved` and `size`, if known, spare looking when it has not.
    pub fn look(&mut self, path: &str, now: Option<(i64, u64)>) {
        if !wanted(path) {
            return;
        }
        let key = path.to_lowercase();
        let last = self.files.get(&key).and_then(|v| v.last()).filter(|_| self.live.contains(&key));
        if let (Some((saved, size)), Some(l)) = (now, last) {
            if (l.saved, l.size) == (saved, size) {
                return;
            }
        }
        if now.is_some_and(|n| n.1 == 0 || n.1 > LARGEST) {
            return;
        }
        // First looks can wait their turn, a save goes to the front.
        match self.queue.iter_mut().find(|q| q.0 == path) {
            Some(q) => q.1 = Instant::now() + SETTLE,
            None if now.is_some() => self.queue.push_back((path.into(), Instant::now(), 0)),
            None => self.queue.push_front((path.into(), Instant::now() + SETTLE, 0)),
        }
    }

    /// Makes the copies that are due, for a moment only.
    pub fn work(&mut self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(100) {
            let Some(i) = self.queue.iter().take(500).position(|q| q.1 <= start) else { return };
            let (path, _, tries) = self.queue.remove(i).unwrap();
            if self.copy(&path).is_err() && tries < 4 && std::path::Path::new(&path).exists() {
                self.queue.push_front((path, Instant::now() + Duration::from_secs(4 << tries), tries + 1));
            }
        }
    }

    fn copy(&mut self, path: &str) -> Result<()> {
        let key = path.to_lowercase();
        let mut f = File::open(format!("\\\\?\\{path}"))?;
        let facts = |f: &File| f.metadata().map(|m| (filetime(&m), m.len()));
        let (saved, size) = facts(&f)?;
        let live = self.live.contains(&key);
        let last = self.files.get(&key).and_then(|v| v.last()).filter(|_| live).cloned();
        if size == 0 || size > LARGEST || last.as_ref().is_some_and(|l| (l.saved, l.size) == (saved, size)) || !self.room(size) {
            return Ok(());
        }
        let mut data = Vec::with_capacity(size as usize);
        (&mut f).take(LARGEST + 1).read_to_end(&mut data)?;
        if facts(&f)? != (saved, size) || data.len() as u64 != size {
            return Err(Error::other("it is being written right now"));
        }
        if let Some(l) = &last {
            // Only touched, not changed.
            if l.size == size && std::fs::read(self.at(l)).is_ok_and(|old| old == data) {
                return Ok(());
            }
        }
        std::fs::create_dir_all(&self.dir)?;
        let ext = extension(path);
        let row = new_id();
        let mut name = format!("{saved:016x}-{row:x}.{ext}");
        while std::path::Path::new(&format!("{}\\{name}", self.dir)).exists() {
            name = format!("{saved:016x}-{row:x}-{}.{ext}", new_id());
        }
        let c = Copy { name, path: path.into(), saved, size, row };
        let to = self.at(&c);
        if let Err(e) = std::fs::write(&to, &data) {
            let _ = std::fs::remove_file(&to); // our own unfinished copy
            return Err(e);
        }
        self.note(&line(&c, true));
        if let Some(l) = last {
            if saved - l.saved < APART && saved >= l.saved {
                self.drop_copy(&l);
            } else {
                self.note(&line(&l, false));
                self.changes.push(Change::Earlier(l));
            }
        }
        self.live.insert(key.clone());
        let v = self.files.entry(key.clone()).or_default();
        v.push(c);
        let extra: Vec<Copy> = v[..v.len().saturating_sub(EACH + 1)].to_vec();
        extra.iter().for_each(|c| self.drop_copy(c));
        Ok(())
    }

    /// Whether `size` more fits, once the oldest versions have made way.
    fn room(&mut self, size: u64) -> bool {
        if free_space(self.letter).is_none_or(|f| f < SPARE + size) {
            return false;
        }
        let (_, old, live) = self.totals();
        if live + size > LIMIT {
            return false;
        }
        let mut over = (old + live + size).saturating_sub(LIMIT);
        if over > 0 {
            let mut v: Vec<Copy> = self.all().filter(|c| !c.1).map(|c| c.0.clone()).collect();
            v.sort_by_key(|c| c.saved);
            for c in v {
                if over == 0 {
                    break;
                }
                over = over.saturating_sub(c.size);
                self.drop_copy(&c);
            }
        }
        true
    }

    fn at(&self, c: &Copy) -> String {
        format!("{}\\{}", self.dir, c.name)
    }

    pub fn source(&self, c: &Copy) -> String {
        self.at(c)
    }

    fn drop_copy(&mut self, c: &Copy) {
        if unlink(&self.at(c)).is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound) {
            return; // in use; it stays listed
        }
        let key = c.path.to_lowercase();
        if let Some(v) = self.files.get_mut(&key) {
            if v.last().is_some_and(|l| l.name == c.name) {
                self.live.remove(&key);
            }
            v.retain(|x| x.name != c.name);
            if v.is_empty() {
                self.files.remove(&key);
            }
        }
        self.note(&format!("x\t{}\n", c.name));
        self.changes.push(Change::Gone(c.row));
    }

    /// The contents at `path` are kept elsewhere now, or not wanted any more.
    pub fn let_go(&mut self, path: &str) {
        let key = path.to_lowercase();
        if self.live.contains(&key) {
            if let Some(c) = self.files.get(&key).and_then(|v| v.last()).cloned() {
                self.drop_copy(&c);
            }
        }
    }

    /// Ends the copies of files that `keep` turns down. Earlier versions stay.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.queue.retain(|q| keep(&q.0));
        let out: Vec<String> = self.live.iter().filter(|k| !keep(k)).cloned().collect();
        out.iter().for_each(|k| self.let_go(k));
    }

    /// The file got another name.
    pub fn moved(&mut self, from: &str, to: &str) {
        let (a, b) = (from.to_lowercase(), to.to_lowercase());
        // Programs that save by replacing move a new file onto the old name; that is not this.
        if a == b || self.files.contains_key(&b) {
            return;
        }
        let Some(mut v) = self.files.remove(&a) else { return };
        let live = self.live.remove(&a);
        if live {
            self.live.insert(b.clone());
        }
        v.iter_mut().for_each(|c| c.path = to.into());
        let n = v.len();
        let text: String = v.iter().enumerate().map(|(i, c)| line(c, live && i + 1 == n)).collect();
        self.files.insert(b, v);
        self.note(&text);
    }

    pub fn find(&self, row: usize) -> Option<Copy> {
        self.all().find(|(c, live)| c.row == row && !live).map(|c| c.0.clone())
    }

    /// Puts an earlier version beside the file as it is now.
    pub fn restore(&self, c: &Copy) -> Result<Report> {
        copy_back(&self.at(c), &c.path)
    }

    pub fn forget(&mut self, row: usize) {
        if let Some(c) = self.find(row) {
            self.drop_copy(&c);
        }
    }

    pub fn forget_all(&mut self) {
        let old: Vec<Copy> = self.all().filter(|c| !c.1).map(|c| c.0.clone()).collect();
        old.iter().for_each(|c| self.drop_copy(c));
    }
}

fn filetime(m: &std::fs::Metadata) -> i64 {
    std::os::windows::fs::MetadataExt::last_write_time(m) as i64
}

fn line(c: &Copy, live: bool) -> String {
    format!("{}\t{}\t{}\n", if live { "live" } else { "old" }, c.name, c.path)
}
