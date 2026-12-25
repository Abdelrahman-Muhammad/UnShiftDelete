//! Read-only access to one NTFS volume: change journal, file table and cluster bitmap.
use crate::chance::{is_stub, Media, State};
use crate::ntfs::*;
use crate::win::Handle;
use std::io::{Error, Result};

const FSCTL_GET_NTFS_VOLUME_DATA: u32 = 0x0009_0064;
const FSCTL_GET_NTFS_FILE_RECORD: u32 = 0x0009_0068;
const FSCTL_GET_VOLUME_BITMAP: u32 = 0x0009_006F;
const FSCTL_READ_USN_JOURNAL: u32 = 0x0009_00BB;
const FSCTL_QUERY_USN_JOURNAL: u32 = 0x0009_00F4;
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;

pub const FILE_CREATE: u32 = 0x100;
pub const FILE_DELETE: u32 = 0x200;
pub const HARD_LINK_CHANGE: u32 = 0x1_0000;
pub const RENAME_OLD: u32 = 0x1000;
pub const RENAME_NEW: u32 = 0x2000;
/// Contents written, added or cut off.
pub const DATA_CHANGE: u32 = 7;
pub const CLOSE: u32 = 0x8000_0000;
const JOURNAL_ENTRY_DELETED: i32 = 1181;

fn bad(m: &str) -> Error {
    Error::other(m.to_string())
}

/// Where a file's contents live on disk.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub size: u64,
    /// Contents of a tiny file, which NTFS keeps inside its table.
    pub resident: Option<Vec<u8>>,
    /// Bytes past this were never written and read as zero.
    pub written: u64,
    pub encoded: bool,
    pub modified: i64,
    pub runs: Vec<Run>,
    /// Clusters that exist but whose location could not be read.
    pub missing: u64,
    /// Later of creation and last write, as a FILETIME.
    pub touched: i64,
}

impl Layout {
    pub fn clusters(&self) -> u64 {
        self.runs.iter().filter(|r| r.lcn.is_some()).map(|r| r.len).sum::<u64>() + self.missing
    }
}

/// A drive that files are looked for on.
pub trait Source {
    fn cluster(&self) -> u64;
    fn media(&self) -> Media;
    fn read_clusters(&self, lcn: u64, count: u64) -> Result<Vec<u8>>;
    /// Calls `taken(n)` for each cluster of the layout (numbered from 0) now allocated.
    fn allocated(&self, l: &Layout, taken: &mut dyn FnMut(u64)) -> Result<()>;
    /// Learns again which clusters are in use, if that is remembered.
    fn refresh(&mut self) -> Result<()>;

    /// Part of a file. None if any of it cannot be read.
    fn read_part(&self, l: &Layout, offset: u64, len: u64) -> Option<Vec<u8>> {
        if let Some(b) = &l.resident {
            return Some(b.get(offset as usize..(offset + len) as usize)?.to_vec());
        }
        let mut out = Vec::with_capacity(len as usize);
        let (mut at, end) = (0, (offset + len).div_ceil(self.cluster()));
        let first = offset / self.cluster();
        for r in &l.runs {
            let (from, to) = (first.max(at), end.min(at + r.len));
            if from < to {
                match r.lcn {
                    Some(lcn) => out.extend(self.read_clusters(lcn + from - at, to - from).ok()?),
                    None => out.resize(out.len() + ((to - from) * self.cluster()) as usize, 0),
                }
            }
            at += r.len;
        }
        let skip = (offset - first * self.cluster()) as usize;
        let mut out = out.get(skip..skip + len as usize)?.to_vec();
        // Never written, so whatever is on the disk there is not the file's.
        out.iter_mut().skip(l.written.saturating_sub(offset) as usize).for_each(|b| *b = 0);
        Some(out)
    }
}

pub enum Lookup {
    Found(Layout),
    NotFlushed,
    Reused,
}

pub struct Volume {
    /// Which journal reasons `poll` returns.
    pub reasons: u32,
    pub letter: char,
    pub media: Media,
    pub cluster: u64,
    h: Handle,
    root: Handle,
    record_size: u64,
    mft: Vec<Run>,
    journal: u64,
    next_usn: u64,
}

impl Volume {
    /// To follow what is deleted, which needs the drive's journal.
    pub fn open(letter: char) -> Result<Volume> {
        let mut v = Volume::open_table(letter)?;
        let mut j = [0u8; 80];
        v.h.ioctl(FSCTL_QUERY_USN_JOURNAL, &[], &mut j)?;
        (v.journal, v.next_usn) = (u64_at(&j, 0).unwrap(), u64_at(&j, 16).unwrap());
        Ok(v)
    }

    /// Only to read its table of files.
    pub fn open_table(letter: char) -> Result<Volume> {
        let h = Handle::volume(letter)?;
        let mut d = [0u8; 128];
        h.ioctl(FSCTL_GET_NTFS_VOLUME_DATA, &[], &mut d)?;
        let mut v = Volume {
            reasons: FILE_DELETE | RENAME_OLD | RENAME_NEW,
            letter,
            media: media(&h),
            cluster: u32_at(&d, 44).unwrap() as u64,
            record_size: u32_at(&d, 48).unwrap() as u64,
            root: Handle::root_dir(letter)?,
            mft: vec![],
            journal: 0,
            next_usn: 0,
            h,
        };
        v.reload_mft()?;
        Ok(v)
    }

    /// Makes the next `poll` start from the oldest record the journal still has.
    pub fn rewind(&mut self) -> Result<()> {
        let mut j = [0u8; 80];
        self.h.ioctl(FSCTL_QUERY_USN_JOURNAL, &[], &mut j)?;
        self.next_usn = u64_at(&j, 8).unwrap();
        Ok(())
    }

    pub fn dir_path(&self, file_ref: u64) -> Option<String> {
        self.root.path_by_id(file_ref)
    }

    /// New journal records since the last call; the flag reports a gap (records lost).
    pub fn poll(&mut self) -> Result<(Vec<UsnRecord>, bool)> {
        let (mut all, mut gap) = (Vec::new(), false);
        let mut out = vec![0u8; 256 * 1024];
        loop {
            let mut q = Vec::with_capacity(40);
            q.extend(self.next_usn.to_le_bytes());
            q.extend(self.reasons.to_le_bytes());
            q.extend([0u8; 20]); // every record, no timeout, never block
            q.extend(self.journal.to_le_bytes());
            let n = match self.h.ioctl(FSCTL_READ_USN_JOURNAL, &q, &mut out) {
                Ok((n, _)) => n,
                Err(e) if e.raw_os_error() == Some(JOURNAL_ENTRY_DELETED) && !gap => {
                    let mut j = [0u8; 80];
                    self.h.ioctl(FSCTL_QUERY_USN_JOURNAL, &[], &mut j)?;
                    self.next_usn = u64_at(&j, 8).unwrap();
                    gap = true;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let next = u64_at(&out[..n], 0).ok_or_else(|| bad("short journal read"))?;
            all.extend(parse_usn(&out[8..n]));
            if next == self.next_usn || n <= 8 {
                self.next_usn = next;
                return Ok((all, gap));
            }
            self.next_usn = next;
        }
    }

    fn live_record(&self, index: u64) -> Option<Record> {
        let mut out = vec![0u8; 12 + self.record_size as usize];
        self.h.ioctl(FSCTL_GET_NTFS_FILE_RECORD, &index.to_le_bytes(), &mut out).ok()?;
        // The driver answers with the nearest lower in-use record when this one is free.
        (index_of(u64_at(&out, 0)?) == index).then(|| parse_record(&mut out[12..], false))?
    }

    fn reload_mft(&mut self) -> Result<()> {
        let rec = self.live_record(0).ok_or_else(|| bad("cannot read $MFT record"))?;
        let l = self.layout(0, &rec, &|i| self.live_record(i)).ok_or_else(|| bad("cannot map $MFT"))?;
        if l.missing > 0 {
            return Err(bad("incomplete $MFT map"));
        }
        self.mft = l.runs;
        Ok(())
    }

    fn disk_record(&self, index: u64) -> Option<Record> {
        let mut off = index * self.record_size;
        for r in &self.mft {
            let bytes = r.len * self.cluster;
            if off < bytes {
                let mut b = self.h.read_at(r.lcn? * self.cluster + off, self.record_size as usize).ok()?;
                return parse_record(&mut b, true);
            }
            off -= bytes;
        }
        None
    }

    fn read_runs(&self, runs: &[Run], size: u64) -> Option<Vec<u8>> {
        let mut v = Vec::new();
        for r in runs {
            v.extend(self.h.read_at(r.lcn? * self.cluster, (r.len * self.cluster) as usize).ok()?);
        }
        v.truncate(size as usize);
        Some(v)
    }

    fn layout(&self, index: u64, rec: &Record, load: &dyn Fn(u64) -> Option<Record>) -> Option<Layout> {
        let mut attrs: Vec<Attr> = rec.attrs.clone();
        for a in rec.attrs.iter().filter(|a| a.kind == ATTR_LIST) {
            let list = match &a.body {
                Body::Resident(b) => b.clone(),
                Body::NonResident { size, runs, .. } if *size <= 1 << 20 => self.read_runs(runs, *size)?,
                _ => return None,
            };
            let mut seen = vec![index];
            for r in parse_attr_list(&list) {
                let i = index_of(r);
                if !seen.contains(&i) {
                    seen.push(i);
                    if let Some(x) = load(i).filter(|x| index_of(x.base) == index) {
                        attrs.extend(x.attrs);
                    }
                }
            }
        }
        let mut l = Layout::default();
        if let Some(Body::Resident(b)) = rec.attrs.iter().find(|a| a.kind == ATTR_STANDARD_INFO).map(|a| &a.body) {
            l.modified = u64_at(b, 8)? as i64;
            l.touched = u64_at(b, 0)?.max(u64_at(b, 8)?) as i64;
        }
        let (mut pieces, mut any) = (Vec::new(), false);
        for a in attrs.into_iter().filter(|a| a.kind == ATTR_DATA && !a.named) {
            any = true;
            match a.body {
                Body::Resident(b) => (l.size, l.resident) = (b.len() as u64, Some(b)),
                Body::NonResident { start_vcn, size, written, runs, .. } => {
                    l.size = l.size.max(size);
                    l.written = l.written.max(written);
                    l.encoded |= a.encoded;
                    pieces.push((start_vcn, runs));
                }
            }
        }
        if !any {
            return None;
        }
        pieces.sort_by_key(|p| p.0);
        let mut vcn = 0;
        for (start, runs) in pieces {
            let gap = start.saturating_sub(vcn);
            if gap > 0 {
                l.missing += gap;
                l.runs.push(Run { lcn: None, len: gap }); // keeps later pieces in place
            }
            vcn = start + runs.iter().map(|r| r.len).sum::<u64>();
            l.runs.extend(runs);
        }
        if l.resident.is_none() {
            l.missing += l.size.div_ceil(self.cluster).saturating_sub(vcn);
        }
        Some(l)
    }

    /// Every entry of the table that is whole, with its number, how far this is, and how far it goes.
    /// Returns whether it came to the end, as `each` can say no.
    pub fn records(&self, each: &mut dyn FnMut(u64, Record, u64, u64) -> bool) -> Result<bool> {
        let size = self.record_size as usize;
        let all = self.mft.iter().map(|r| r.len).sum::<u64>() * self.cluster / self.record_size;
        let mut index = 0;
        for r in &self.mft {
            let mut done = 0;
            while done < r.len {
                let n = (r.len - done).min((4u64 << 20).div_ceil(self.cluster));
                // One bad place on the drive must not end the search.
                let b = r.lcn.and_then(|l| self.read_clusters(l + done, n).ok());
                if let Some(mut b) = b {
                    for (i, rec) in b.chunks_exact_mut(size).enumerate() {
                        if let Some(rec) = parse_record(rec, true) {
                            if !each(index + i as u64, rec, index, all) {
                                return Ok(false);
                            }
                        }
                    }
                }
                index += n * self.cluster / self.record_size;
                done += n;
            }
        }
        Ok(true)
    }

    /// Where a file was whose entry says that it is deleted.
    pub fn deleted_layout(&self, index: u64, rec: &Record) -> Option<Layout> {
        self.layout(index, rec, &|n| self.disk_record(n))
    }

    /// Finds a deleted file's old location from what is still on disk.
    pub fn lookup(&mut self, file_ref: u64) -> Lookup {
        let i = index_of(file_ref);
        let mut rec = self.disk_record(i);
        if rec.is_none() && self.reload_mft().is_ok() {
            rec = self.disk_record(i); // the table may have grown
        }
        let Some(rec) = rec else { return Lookup::NotFlushed };
        match match_record(file_ref, &rec) {
            Match::Ours => self.layout(i, &rec, &|n| self.disk_record(n)).map_or(Lookup::NotFlushed, Lookup::Found),
            Match::NotFlushed => Lookup::NotFlushed,
            Match::Reused => Lookup::Reused,
        }
    }

    /// Raw contents of the clusters a layout points at. Used to check that the map is right.
    pub fn read_layout(&self, l: &Layout) -> Option<Vec<u8>> {
        self.read_runs(&l.runs, l.size)
    }
}

impl Source for Volume {
    fn cluster(&self) -> u64 {
        self.cluster
    }
    fn media(&self) -> Media {
        self.media
    }
    fn read_clusters(&self, lcn: u64, count: u64) -> Result<Vec<u8>> {
        self.h.read_at(lcn * self.cluster, (count * self.cluster) as usize)
    }
    fn allocated(&self, l: &Layout, taken: &mut dyn FnMut(u64)) -> Result<()> {
        let mut base = 0;
        for r in &l.runs {
            let Some(lcn) = r.lcn else { continue };
            let mut done = 0;
            while done < r.len {
                let from = lcn + done;
                let want = (r.len - done).min(1 << 19);
                let mut out = vec![0u8; 16 + (want as usize + 7) / 8 + 8];
                let (n, _) = self.h.ioctl(FSCTL_GET_VOLUME_BITMAP, &from.to_le_bytes(), &mut out)?;
                let first = u64_at(&out, 0).ok_or_else(|| bad("short bitmap"))?;
                let have = ((n.saturating_sub(16)) as u64 * 8).saturating_sub(from - first).min(want);
                if have == 0 {
                    return Err(bad("run outside the volume"));
                }
                for k in 0..have {
                    let bit = from - first + k;
                    if out[16 + (bit / 8) as usize] >> (bit % 8) & 1 == 1 {
                        taken(base + done + k);
                    }
                }
                done += have;
            }
            base += r.len;
        }
        Ok(())
    }
    fn refresh(&mut self) -> Result<()> {
        Ok(()) // Windows is asked each time
    }
}

pub(crate) fn media(h: &Handle) -> Media {
    let ask = |property: u32| {
        let mut q = [0u8; 12];
        q[..4].copy_from_slice(&property.to_le_bytes());
        let mut out = [0u8; 12];
        h.ioctl(IOCTL_STORAGE_QUERY_PROPERTY, &q, &mut out).ok().filter(|(n, _)| *n >= 9).map(|_| out[8] != 0)
    };
    match (ask(8), ask(7)) {
        (Some(true), _) => Media::Trim,        // TRIM enabled
        (_, Some(true)) => Media::Hdd,         // seeking costs time
        (_, Some(false)) => Media::Trim,       // SSD that does not report TRIM
        _ => Media::Unknown,
    }
}

/// A deleted file whose clusters are being followed.
pub struct Tracked {
    pub file: u64,
    deleted_at: i64,
    fresh: bool,
    layout: Option<Layout>,
    record: Seen,
    lost: Vec<u64>,
    lookups: u32,
}

#[derive(PartialEq)]
enum Seen {
    Ours,
    NotFlushed,
    Reused,
}

impl Tracked {
    pub fn new(file: u64, deleted_at: i64) -> Self {
        Tracked { file, deleted_at, fresh: false, layout: None, record: Seen::NotFlushed, lost: vec![], lookups: 0 }
    }

    pub fn size(&self) -> Option<u64> {
        self.layout.as_ref().map(|l| l.size)
    }

    /// `sticky`: remember reallocated clusters forever, since a later free does not
    /// bring the old contents back. Off while the deletion itself is settling.
    pub fn refresh(&mut self, v: &mut Volume, sticky: bool) -> State {
        // Each lookup reads the disk. Once the location is known it cannot change any more.
        let settled = self.lookups >= if self.layout.is_some() { 3 } else { 6 };
        if self.record != Seen::Reused && !settled {
            self.lookups += 1;
            self.record = match v.lookup(self.file) {
                Lookup::Found(l) => {
                    // Deletion can truncate the on-disk map, so never trade down.
                    if self.layout.as_ref().map_or(true, |old| l.clusters() > old.clusters()) {
                        self.layout = Some(l);
                        self.lost.clear();
                    }
                    Seen::Ours
                }
                Lookup::NotFlushed => Seen::NotFlushed,
                Lookup::Reused => Seen::Reused,
            };
        }
        // Windows writes cached data out lazily, over several seconds.
        const FLUSH_WINDOW: i64 = 10 * 10_000_000;
        self.fresh |= match &self.layout {
            None => true, // no record on disk yet, so the contents are not there either
            Some(l) => self.deleted_at - l.touched < FLUSH_WINDOW,
        };
        let fresh = self.fresh;
        let Some(l) = &self.layout else {
            return if self.record == Seen::Reused { State::RecordReused } else { State::NeverFlushed };
        };
        if l.size == 0 {
            // A fresh file may only look empty because its real size was never written.
            return if fresh { State::NeverFlushed } else { State::Empty };
        }
        if let Some(b) = &l.resident {
            return if is_stub(b) { State::Stub } else { State::Resident };
        }
        let total = l.clusters();
        // Contents but no clusters: Windows keeps them compressed in another stream.
        if l.encoded || total == 0 {
            return State::Unsupported;
        }
        let mut now = self.lost.clone();
        let ok = v.allocated(l, &mut |n| {
            let w = (n / 64) as usize;
            if now.len() <= w {
                now.resize(w + 1, 0);
            }
            now[w] |= 1 << (n % 64);
        });
        if ok.is_err() {
            return State::Clusters { total, intact: 0, fresh };
        }
        let lost: u64 = now.iter().map(|w| w.count_ones() as u64).sum();
        if sticky {
            self.lost = now;
        }
        State::Clusters { total, intact: total.saturating_sub(lost + l.missing), fresh }
    }

    /// Whether the n-th on-disk cluster has been seen reallocated.
    pub fn is_lost(&self, n: u64) -> bool {
        self.lost.get((n / 64) as usize).is_some_and(|w| w >> (n % 64) & 1 == 1)
    }

    pub fn layout(&self) -> Option<&Layout> {
        self.layout.as_ref()
    }
}
