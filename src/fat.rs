//! Reads exFAT, FAT32 and FAT16 drives, as memory cards and flash drives use, to find deleted files.
//! These systems only mark a file's entry as free, so its name, size and beginning stay readable.
use crate::chance::Media;
use crate::check::{judge, Check};
use crate::noise::extension;
use crate::ntfs::{u16_at, u32_at, u64_at, Run};
use crate::volume::{media, Layout, Source};
use crate::win::{from_local, Handle};
use std::collections::HashSet;
use std::io::{Error, Result};

type Read = Box<dyn Fn(u64, usize) -> Result<Vec<u8>> + Send>;

pub struct Fat {
    read: Read,
    media: Media,
    ex: bool,
    cluster: u64,
    /// Where cluster 2 starts. Clusters are counted from 0 in a `Layout`.
    heap: u64,
    clusters: u64,
    table_at: u64,
    /// Bytes per entry of the table: 2 or 4.
    wide: u64,
    table: Vec<u8>,
    /// Of exFAT: where its map of used clusters is.
    map: Vec<Run>,
    used: Vec<u8>,
    root: Root,
}

#[derive(Clone, Copy)]
enum Root {
    Cluster(u64),
    /// FAT16 keeps it outside the clusters.
    Fixed(u64, usize),
}

/// A deleted file and where it seems to be.
pub struct Entry {
    /// From the drive's root, without a backslash in front.
    pub path: String,
    pub modified: i64,
    pub layout: Layout,
}

struct Dir {
    name: String,
    start: u64,
    deleted: bool,
    size: Option<u64>,
}

const MAX_DIRS: usize = 200_000;
/// No folder is larger than this many bytes.
const DIR_LIMIT: u64 = 64 << 20;

fn bad(m: &str) -> Error {
    Error::other(m.to_string())
}

fn text(b: &[u8]) -> String {
    let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    String::from_utf16_lossy(&w)
}

/// A name that could have been given to a file.
fn sane(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.chars().any(|c| c < ' ' || "\\/:*?\"<>|\u{fffd}".contains(c))
}

/// Date and time as FAT writes them, in the clock of whoever wrote it. 0 if there is none.
fn stamp(date: u32, time: u32) -> i64 {
    let (y, m, d) = (1980 + (date >> 9 & 127), date >> 5 & 15, date & 31);
    if m == 0 || m > 12 || d == 0 {
        return 0;
    }
    from_local([y as u16, m as u16, 0, d as u16, (time >> 11 & 31) as u16, (time >> 5 & 63) as u16, ((time & 31) * 2).min(59) as u16, 0])
}

impl Fat {
    pub fn open(letter: char) -> Result<Fat> {
        let h = Handle::volume(letter)?;
        let m = media(&h);
        Fat::new(Box::new(move |at, n| h.read_at(at, n)), m)
    }

    fn new(read: Read, media: Media) -> Result<Fat> {
        let b = read(0, 512)?;
        let n16 = |o| u16_at(&b, o).unwrap() as u64;
        let n32 = |o| u32_at(&b, o).unwrap() as u64;
        let mut f = Fat { read, media, ex: false, cluster: 0, heap: 0, clusters: 0, table_at: 0, wide: 4, table: vec![], map: vec![], used: vec![], root: Root::Cluster(0) };
        if &b[3..11] == b"EXFAT   " {
            if !(9..=12).contains(&b[108]) || b[109] > 25 - b[108] {
                return Err(bad("its first sector is damaged"));
            }
            let sector = 1u64 << b[108];
            f.ex = true;
            f.cluster = sector << b[109];
            f.table_at = n32(80) * sector;
            f.heap = n32(88) * sector;
            f.clusters = n32(92);
            f.root = Root::Cluster(n32(96));
        } else {
            let (sector, per, tables, entries) = (n16(11), b[13] as u64, b[16] as u64, n16(17));
            if !matches!(sector, 512 | 1024 | 2048 | 4096) || !per.is_power_of_two() || tables == 0 || b[510..] != [0x55, 0xAA] {
                return Err(bad("only NTFS, exFAT, FAT32 and FAT16 drives can be searched"));
            }
            let size = if n16(22) != 0 { n16(22) } else { n32(36) };
            let all = if n16(19) != 0 { n16(19) } else { n32(32) };
            let root = (entries * 32).div_ceil(sector);
            let first = n16(14) + tables * size + root;
            f.cluster = sector * per;
            f.table_at = n16(14) * sector;
            f.heap = first * sector;
            f.clusters = all.saturating_sub(first) / per;
            if f.clusters < 4085 {
                return Err(bad("the drive is too small to search"));
            }
            if f.clusters < 65525 {
                f.wide = 2;
                f.root = Root::Fixed((n16(14) + tables * size) * sector, entries as usize * 32);
            } else {
                f.root = Root::Cluster(n32(44));
            }
        }
        if f.clusters == 0 || f.clusters > 1 << 32 {
            return Err(bad("its first sector is damaged"));
        }
        f.load_table()?;
        if f.ex {
            let Root::Cluster(root) = f.root else { unreachable!() };
            let dir = f.chain(root, None)?;
            let map = dir.chunks_exact(32).find(|e| e[0] == 0x81).ok_or_else(|| bad("its map of used space is missing"))?;
            let start = u32_at(map, 20).unwrap() as u64;
            f.map = f.runs(start, f.clusters.div_ceil(8).div_ceil(f.cluster), false);
        }
        f.refresh()?;
        Ok(f)
    }

    fn load_table(&mut self) -> Result<()> {
        let (mut left, mut at) = ((self.clusters + 2) * self.wide, self.table_at);
        self.table.clear();
        while left > 0 {
            let n = left.min(4 << 20);
            self.table.extend((self.read)(at, n as usize)?);
            (at, left) = (at + n, left - n);
        }
        Ok(())
    }

    fn next(&self, c: u64) -> u64 {
        let o = (c * self.wide) as usize;
        match (self.wide, self.ex) {
            (2, _) => u16_at(&self.table, o).map_or(0, |v| if v >= 0xFFF7 { u64::MAX } else { v as u64 }),
            (_, true) => u32_at(&self.table, o).map_or(0, |v| if v >= 0xFFFF_FFF7 { u64::MAX } else { v as u64 }),
            _ => u32_at(&self.table, o).map(|v| v & 0x0FFF_FFFF).map_or(0, |v| if v >= 0x0FFF_FFF7 { u64::MAX } else { v as u64 }),
        }
    }

    fn valid(&self, c: u64) -> bool {
        (2..self.clusters + 2).contains(&c)
    }

    fn is_used(&self, c: u64) -> bool {
        self.used.get(((c - 2) / 8) as usize).is_none_or(|b| b >> ((c - 2) % 8) & 1 == 1)
    }

    fn cluster_at(&self, c: u64, n: u64) -> Result<Vec<u8>> {
        (self.read)(self.heap + (c - 2) * self.cluster, (n * self.cluster) as usize)
    }

    /// `n` clusters from `start`: one after another, or along the table.
    fn runs(&self, start: u64, n: u64, in_a_row: bool) -> Vec<Run> {
        let mut v: Vec<Run> = Vec::new();
        let (mut c, mut left) = (start, n);
        while left > 0 && self.valid(c) {
            if in_a_row {
                let len = left.min(self.clusters + 2 - c);
                return vec![Run { lcn: Some(c - 2), len }];
            }
            match v.last_mut() {
                Some(r) if r.lcn.unwrap() + r.len == c - 2 => r.len += 1,
                _ => v.push(Run { lcn: Some(c - 2), len: 1 }),
            }
            left -= 1;
            c = self.next(c);
        }
        v
    }

    /// Contents of a folder that is still there.
    fn chain(&self, start: u64, size: Option<u64>) -> Result<Vec<u8>> {
        let limit = size.unwrap_or(DIR_LIMIT).min(DIR_LIMIT).div_ceil(self.cluster);
        let mut out = Vec::new();
        for r in self.runs(start, limit, size.is_some()) {
            let mut done = 0;
            while done < r.len {
                let n = (r.len - done).min((1u64 << 20).div_ceil(self.cluster));
                out.extend(self.cluster_at(r.lcn.unwrap() + 2 + done, n)?);
                done += n;
            }
        }
        Ok(out)
    }

    /// Calls `found` for every deleted file. `step` gets how many folders were read and are known,
    /// and returns false to end the search.
    pub fn deleted(&self, found: &mut dyn FnMut(Entry), step: &mut dyn FnMut(u64, u64) -> bool) {
        let start = match self.root {
            Root::Cluster(c) => c,
            Root::Fixed(..) => 0,
        };
        let mut seen = HashSet::from([start]);
        let mut todo = vec![Dir { name: String::new(), start, deleted: false, size: None }];
        let mut done = 0;
        while let Some(d) = todo.pop() {
            done += 1;
            if !step(done, done + todo.len() as u64) {
                return;
            }
            let data = match self.root {
                Root::Fixed(at, n) if d.start == 0 => (self.read)(at, n),
                // Of a deleted one only the beginning is certain.
                _ if d.deleted => self.cluster_at(d.start, 1),
                _ => self.chain(d.start, d.size),
            };
            let Ok(data) = data else { continue };
            let mut dirs = Vec::new();
            if self.ex {
                self.read_ex(&d, &data, found, &mut dirs);
            } else {
                self.read_old(&d, &data, found, &mut dirs);
            }
            for x in dirs {
                if self.valid(x.start) && todo.len() < MAX_DIRS && seen.insert(x.start) {
                    todo.push(x);
                }
            }
        }
    }

    fn read_ex(&self, d: &Dir, b: &[u8], found: &mut dyn FnMut(Entry), dirs: &mut Vec<Dir>) {
        let e: Vec<&[u8]> = b.chunks_exact(32).collect();
        let mut i = 0;
        while i < e.len() {
            let (at, f) = (i, e[i]);
            i += 1;
            if f[0] == 0 {
                break;
            }
            if f[0] & 0x7F != 0x05 {
                continue;
            }
            let live = f[0] & 0x80 != 0;
            let n = f[1] as usize;
            let Some(parts) = e.get(at + 1..at + 1 + n).filter(|p| n >= 2 && p[0][0] & 0x7F == 0x40 && p.iter().all(|x| (x[0] & 0x80 != 0) == live)) else { continue };
            let s = parts[0];
            let mut name: Vec<u8> = parts[1..].iter().filter(|p| p[0] & 0x7F == 0x41).flat_map(|p| p[2..].iter().copied()).collect();
            name.truncate(s[3] as usize * 2);
            let name = text(&name);
            if !sane(&name) {
                continue;
            }
            i += n;
            let (in_a_row, start) = (s[1] & 2 != 0, u32_at(s, 20).unwrap() as u64);
            let (written, size) = (u64_at(s, 8).unwrap(), u64_at(s, 24).unwrap());
            let path = format!("{}{name}", d.name);
            if u16_at(f, 4).unwrap() & 0x10 != 0 {
                if self.valid(start) && (live && !d.deleted || !self.is_used(start)) {
                    dirs.push(Dir { name: path + "\\", start, deleted: !live || d.deleted, size: in_a_row.then_some(size) });
                }
                continue;
            }
            if live && !d.deleted {
                continue;
            }
            let t = u32_at(f, 12).unwrap();
            let mut modified = stamp(t >> 16, t & 0xFFFF);
            if modified != 0 && f[23] & 0x80 != 0 {
                // Written with its distance from UTC, in quarters of an hour.
                modified = crate::win::from_utc_parts(t) - ((((f[23] & 0x7F) << 1) as i8 >> 1) as i64) * 15 * 60 * 10_000_000;
            }
            if size == 0 || !self.valid(start) || size > self.clusters * self.cluster {
                continue;
            }
            let n = size.div_ceil(self.cluster);
            let mut runs = self.runs(start, n, true);
            if !in_a_row {
                // The way through the table is often still there.
                let along = self.runs(start, n, false);
                if along.iter().map(|r| r.len).sum::<u64>() == n {
                    runs = along;
                }
            }
            found(self.entry(path, modified, size, written.min(size), runs));
        }
    }

    fn entry(&self, path: String, modified: i64, size: u64, written: u64, runs: Vec<Run>) -> Entry {
        let have: u64 = runs.iter().map(|r| r.len).sum();
        let missing = size.div_ceil(self.cluster).saturating_sub(have);
        Entry { path, modified, layout: Layout { size, written, modified, runs, missing, touched: modified, ..Default::default() } }
    }

    fn read_old(&self, d: &Dir, b: &[u8], found: &mut dyn FnMut(Entry), dirs: &mut Vec<Dir>) {
        // Pieces of the long name come first, the last piece at the front.
        let mut long: Vec<u8> = Vec::new();
        let mut sum = None;
        for e in b.chunks_exact(32) {
            if e[0] == 0 {
                break;
            }
            if e[11] == 0x0F {
                if sum != Some((e[13], e[0] == 0xE5)) || e[0] != 0xE5 && e[0] & 0x40 != 0 {
                    long.clear();
                }
                sum = Some((e[13], e[0] == 0xE5));
                long = [&e[1..11], &e[14..26], &e[28..32], &long].concat();
                continue;
            }
            let gone = e[0] == 0xE5;
            let mut name = if sum.is_some_and(|s| s.1 == gone) { text(&long) } else { String::new() };
            long.clear();
            sum = None;
            if e[11] & 0x08 != 0 {
                continue; // the drive's label
            }
            if !sane(&name) {
                let part = |b: &[u8], low: bool| {
                    let s: String = b.iter().map(|c| if c.is_ascii_graphic() || *c == b' ' { *c as char } else { '_' }).collect();
                    if low { s.trim_end().to_lowercase() } else { s.trim_end().to_string() }
                };
                let (stem, ext) = (part(&e[..8], e[12] & 8 != 0), part(&e[8..11], e[12] & 16 != 0));
                name = if ext.is_empty() { stem } else { format!("{stem}.{ext}") };
            }
            if !sane(&name) {
                continue;
            }
            let (low, high) = (u16_at(e, 26).unwrap() as u64, if self.wide == 4 { u16_at(e, 20).unwrap() as u64 } else { 0 });
            let start = high << 16 | low;
            let path = format!("{}{name}", d.name);
            if e[11] & 0x10 != 0 {
                if !gone && !d.deleted {
                    dirs.push(Dir { name: path + "\\", start, deleted: false, size: None });
                } else if let Some(start) = self.places(start).find(|c| self.is_folder(*c)) {
                    dirs.push(Dir { name: path + "\\", start, deleted: true, size: None });
                }
                continue;
            }
            let size = u32_at(e, 28).unwrap() as u64;
            if !gone && !d.deleted || size == 0 || size > self.clusters * self.cluster {
                continue;
            }
            let ext = extension(&path).to_lowercase();
            let first = self.places(start).next();
            let right = |c: &u64| {
                let Ok(b) = self.cluster_at(*c, 1) else { return false };
                let b = &b[..b.len().min(4096).min(size as usize)];
                matches!(judge(&ext, b, b, b), Check::Whole | Check::Start | Check::Text)
            };
            // Without anything to tell them apart, the first place is as good as any.
            let several = self.places(start).nth(1).is_some();
            let Some(start) = (if several { self.places(start).find(right).or(first) } else { first }) else { continue };
            let modified = stamp(u16_at(e, 24).unwrap() as u32, u16_at(e, 22).unwrap() as u32);
            found(self.entry(path, modified, size, size, self.runs(start, size.div_ceil(self.cluster), true)));
        }
    }

    /// Where a deleted entry may begin. Windows wipes the upper half of the number on FAT32, and
    /// then every place with the same lower half is possible.
    fn places(&self, start: u64) -> impl Iterator<Item = u64> + '_ {
        let all = if start >> 16 == 0 && self.wide == 4 { (self.clusters + 2) >> 16 } else { 0 };
        (0..=all).map(move |h| start + (h << 16)).filter(|c| self.valid(*c)).filter(move |c| all == 0 || !self.is_used(*c))
    }

    /// The first entry of every folder is the folder itself.
    fn is_folder(&self, c: u64) -> bool {
        !self.is_used(c)
            && self.cluster_at(c, 1).is_ok_and(|b| {
                &b[..11] == b".          " && &b[32..43] == b"..         " && (u16_at(&b, 20).unwrap() as u64) << 16 | u16_at(&b, 26).unwrap() as u64 == c
            })
    }
}

impl Source for Fat {
    fn cluster(&self) -> u64 {
        self.cluster
    }
    fn media(&self) -> Media {
        self.media
    }
    fn read_clusters(&self, lcn: u64, count: u64) -> Result<Vec<u8>> {
        self.cluster_at(lcn + 2, count)
    }
    fn allocated(&self, l: &Layout, taken: &mut dyn FnMut(u64)) -> Result<()> {
        let mut n = 0;
        for r in &l.runs {
            for c in r.lcn.unwrap()..r.lcn.unwrap() + r.len {
                if self.is_used(c + 2) {
                    taken(n);
                }
                n += 1;
            }
        }
        Ok(())
    }
    fn refresh(&mut self) -> Result<()> {
        if self.ex {
            let mut b = Vec::new();
            for r in &self.map {
                b.extend(self.cluster_at(r.lcn.unwrap() + 2, r.len)?);
            }
            if (b.len() as u64) < self.clusters.div_ceil(8) {
                return Err(bad("its map of used space could not be read"));
            }
            self.used = b;
        } else {
            self.load_table()?;
            let mut b = vec![0u8; self.clusters.div_ceil(8) as usize];
            (0..self.clusters).filter(|c| self.next(c + 2) != 0).for_each(|c| b[(c / 8) as usize] |= 1 << (c % 8));
            self.used = b;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A drive that is empty where nothing was written.
    #[derive(Default)]
    struct Image(HashMap<u64, u8>);
    impl Image {
        fn put(&mut self, at: u64, b: &[u8]) {
            self.0.extend(b.iter().enumerate().map(|(i, v)| (at + i as u64, *v)));
        }
        fn open(self) -> Fat {
            Fat::new(Box::new(move |at, n| Ok((at..at + n as u64).map(|i| self.0.get(&i).copied().unwrap_or(0)).collect())), Media::Unknown).unwrap()
        }
    }

    fn found(f: &Fat) -> HashMap<String, Layout> {
        let mut out = HashMap::new();
        f.deleted(&mut |e| _ = out.insert(e.path, e.layout), &mut |_, _| true);
        out
    }

    /// Entries for a long name, the last piece first, then the short one.
    fn old(name: &str, short: &[u8; 11], kind: u8, start: u64, size: u32, gone: bool) -> Vec<u8> {
        let mut w: Vec<u16> = name.encode_utf16().collect();
        if !w.is_empty() {
            w.push(0);
            w.resize(w.len().div_ceil(13) * 13, 0xffff);
        }
        let mut out = Vec::new();
        for (i, p) in w.chunks(13).enumerate().rev() {
            let b: Vec<u8> = p.iter().flat_map(|c| c.to_le_bytes()).collect();
            let order = i as u8 + 1 | if (i + 1) * 13 == w.len() { 0x40 } else { 0 };
            let mut e = [&[if gone { 0xE5 } else { order }], &b[..10], &[0x0F, 0, 77], &b[10..22], &[0, 0], &b[22..]].concat();
            e.truncate(32);
            out.extend(e);
        }
        let mut e = [short.as_slice(), &[kind], &[0; 20]].concat();
        // Windows wipes the upper half when it deletes.
        let high = if gone { 0 } else { (start >> 16) as u16 };
        e[20..22].copy_from_slice(&high.to_le_bytes());
        e[24..26].copy_from_slice(&(45u16 << 9 | 3 << 5 | 9).to_le_bytes());
        e[26..28].copy_from_slice(&(start as u16).to_le_bytes());
        e[28..32].copy_from_slice(&size.to_le_bytes());
        if gone {
            e[0] = 0xE5;
        }
        out.extend(e);
        out
    }

    #[test]
    fn fat32_with_a_wiped_start_and_a_deleted_folder() {
        const HEAP: u64 = (32 + 547) * 512;
        let at = |c: u64| HEAP + (c - 2) * 512;
        let mut i = Image::default();
        let mut boot = vec![0u8; 512];
        boot[11..13].copy_from_slice(&512u16.to_le_bytes());
        (boot[13], boot[14], boot[16]) = (1, 32, 1);
        boot[32..36].copy_from_slice(&(32 + 547 + 70_000u32).to_le_bytes());
        boot[36..40].copy_from_slice(&547u32.to_le_bytes());
        boot[44] = 2;
        boot[510..].copy_from_slice(&[0x55, 0xAA]);
        i.put(0, &boot);
        let fat = |i: &mut Image, c: u64, v: u32| i.put(32 * 512 + c * 4, &v.to_le_bytes());
        for c in [2, 5, 9] {
            fat(&mut i, c, 0x0FFF_FFFF);
        }
        let name = "رحلة قديمة باسم طويل.txt";
        let story: Vec<u8> = "سطر من القصة\n".repeat(60).into_bytes();
        let root = [
            old("", b"LABEL      ", 8, 0, 0, false),
            old(name, b"0123456~TXT", 0x20, 66_000, story.len() as u32, true),
            old("", b"KEEP    TXT", 0x20, 9, 100, false),
            old("Live folder", b"LIVEFO~1   ", 0x10, 5, 0, false),
            old("Old folder", b"OLDFOL~1   ", 0x10, 300, 0, true),
        ]
        .concat();
        i.put(at(2), &root);
        i.put(at(5), &old("", b"NOTES   TXT", 0x20, 400, 30, true));
        // What is at the other place it could be is no text.
        i.put(at(464), &[1, 2, 3, 0, 0, 200, 7].repeat(70));
        i.put(at(66_000), &story);
        let inside = [old("", b".          ", 0x10, 300, 0, false), old("", b"..         ", 0x10, 0, 0, false), old("in it.txt", b"INIT    TXT", 0x20, 310, 700, false)].concat();
        i.put(at(300), &inside);
        i.put(at(310), &b"words ".repeat(120)[..700]);
        let f = i.open();
        let all = found(&f);
        let mut names: Vec<&str> = all.keys().map(|k| k.as_str()).collect();
        names.sort();
        let mut want = vec!["Live folder\\\u{e5}", "Old folder\\in it.txt", name];
        want[0] = "Live folder\\_OTES.TXT";
        assert_eq!(names, want);
        let l = &all[name];
        assert_eq!(f.read_part(l, 0, l.size).unwrap(), story);
        assert!(crate::win::local_date_time(l.modified).starts_with("2025-03-09"));
        assert_eq!(f.read_part(&all["Old folder\\in it.txt"], 0, 6).unwrap(), b"words ");
        let mut used = 0;
        f.allocated(l, &mut |_| used += 1).unwrap();
        assert_eq!(used, 0);
    }

    fn new(name: &str, folder: bool, start: u32, size: u64, in_a_row: bool, live: bool) -> Vec<u8> {
        let w: Vec<u16> = name.encode_utf16().collect();
        let bit = if live { 0x80 } else { 0 };
        let parts = w.len().div_ceil(15);
        let mut f = vec![0u8; 32];
        (f[0], f[1], f[4]) = (5 | bit, 1 + parts as u8, if folder { 0x10 } else { 0x20 });
        f[12..16].copy_from_slice(&((45u32 << 9 | 3 << 5 | 9) << 16 | 12 << 11).to_le_bytes());
        f[23] = 0x80 | 8; // two hours ahead
        let mut s = vec![0u8; 32];
        (s[0], s[1], s[3]) = (0x40 | bit, 1 | if in_a_row { 2 } else { 0 }, w.len() as u8);
        s[8..16].copy_from_slice(&size.to_le_bytes());
        s[20..24].copy_from_slice(&start.to_le_bytes());
        s[24..32].copy_from_slice(&size.to_le_bytes());
        let mut out = [f, s].concat();
        for p in w.chunks(15) {
            let mut e = vec![0x41 | bit, 0];
            e.extend(p.iter().flat_map(|c| c.to_le_bytes()));
            e.resize(32, 0);
            out.extend(e);
        }
        out
    }

    #[test]
    fn exfat_in_one_piece_in_two_and_partly_overwritten() {
        let at = |c: u64| 256 * 512 + (c - 2) * 4096;
        let mut i = Image::default();
        let mut boot = vec![0u8; 512];
        boot[3..11].copy_from_slice(b"EXFAT   ");
        for (o, v) in [(80, 128u32), (88, 256), (92, 1000), (96, 4)] {
            boot[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        (boot[108], boot[109]) = (9, 3);
        i.put(0, &boot);
        for (c, v) in [(2u64, u32::MAX), (4, u32::MAX), (30, 40), (40, u32::MAX)] {
            i.put(128 * 512 + c * 4, &v.to_le_bytes());
        }
        let mut map = vec![0x81u8, 0];
        map.resize(32, 0);
        map[20] = 2;
        map[24] = 125;
        let mut bits = [0u8; 125];
        for c in [2usize, 3, 4, 21] {
            bits[(c - 2) / 8] |= 1 << ((c - 2) % 8);
        }
        i.put(at(2), &bits);
        let root = [
            map,
            new("A holiday picture with a long name.jpg", false, 20, 9000, true, false),
            new("in two parts.txt", false, 30, 6000, false, false),
            new("still here.txt", false, 3, 10, true, true),
            new("Old", true, 50, 4096, true, false),
        ]
        .concat();
        i.put(at(4), &root);
        i.put(at(30), &[b'a'; 4096]);
        i.put(at(40), &[b'b'; 4096]);
        i.put(at(50), &new("inner.md", false, 60, 5, true, false));
        i.put(at(60), b"hello");
        let f = i.open();
        let all = found(&f);
        assert_eq!(all.len(), 3);
        let two = &all["in two parts.txt"];
        let b = f.read_part(two, 0, 6000).unwrap();
        assert!(b[..4096].iter().all(|c| *c == b'a') && b[4096..].iter().all(|c| *c == b'b') && b.len() == 6000);
        assert_eq!(crate::win::local_date_time(two.modified)[..10].to_string(), "2025-03-09");
        assert_eq!(f.read_part(&all["Old\\inner.md"], 0, 5).unwrap(), b"hello");
        let mut used = Vec::new();
        f.allocated(&all["A holiday picture with a long name.jpg"], &mut |n| used.push(n)).unwrap();
        assert_eq!(used, [1]);
    }

    #[test]
    fn nonsense_is_refused() {
        for fill in [0u8, 0xff, 0x41] {
            assert!(Fat::new(Box::new(move |_, n| Ok(vec![fill; n])), Media::Unknown).is_err());
        }
    }
}
