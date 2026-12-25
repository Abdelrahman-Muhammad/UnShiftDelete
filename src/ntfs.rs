//! Pure parsing of NTFS on-disk structures and USN records. No I/O.

pub fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
pub fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
pub fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

/// Low 48 bits of a file reference: the MFT record number.
pub fn index_of(r: u64) -> u64 {
    r & 0xFFFF_FFFF_FFFF
}
/// High 16 bits: the sequence number, bumped when the record is freed.
pub fn seq_of(r: u64) -> u16 {
    (r >> 48) as u16
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// None for a sparse hole, which occupies no disk space.
    pub lcn: Option<u64>,
    pub len: u64,
}

pub fn parse_runs(mut b: &[u8]) -> Option<Vec<Run>> {
    let (mut runs, mut lcn) = (Vec::new(), 0i64);
    loop {
        let h = *b.first()?;
        if h == 0 {
            return Some(runs);
        }
        let (ln, on) = ((h & 15) as usize, (h >> 4) as usize);
        if ln == 0 || ln > 8 || on > 8 || b.len() < 1 + ln + on {
            return None;
        }
        let len = b[1..1 + ln].iter().rev().fold(0u64, |a, &x| a << 8 | x as u64);
        if on == 0 {
            runs.push(Run { lcn: None, len });
        } else {
            let off = &b[1 + ln..1 + ln + on];
            let sign = if off[on - 1] & 0x80 != 0 { -1i64 } else { 0 };
            lcn = lcn.checked_add(off.iter().rev().fold(sign, |a, &x| a << 8 | x as i64))?;
            runs.push(Run { lcn: Some(u64::try_from(lcn).ok()?), len });
        }
        b = &b[1 + ln + on..];
    }
}

#[derive(Clone, Debug)]
pub enum Body {
    Resident(Vec<u8>),
    NonResident { start_vcn: u64, last_vcn: u64, size: u64, written: u64, runs: Vec<Run> },
}

#[derive(Clone, Debug)]
pub struct Attr {
    pub kind: u32,
    pub named: bool,
    /// Compressed or encrypted: the clusters do not hold the plain contents.
    pub encoded: bool,
    pub body: Body,
}

#[derive(Clone, Debug)]
pub struct Record {
    pub seq: u16,
    pub in_use: bool,
    /// A folder.
    pub dir: bool,
    pub base: u64,
    pub attrs: Vec<Attr>,
}

pub const ATTR_STANDARD_INFO: u32 = 0x10;
pub const ATTR_LIST: u32 = 0x20;
pub const ATTR_FILE_NAME: u32 = 0x30;
pub const ATTR_DATA: u32 = 0x80;

/// `raw`: straight from disk, so a torn or invalid update sequence is an error.
/// Records returned by the file system driver already have it undone.
pub fn parse_record(buf: &mut [u8], raw: bool) -> Option<Record> {
    if buf.get(..4)? != b"FILE" {
        return None;
    }
    let (uo, un) = (u16_at(buf, 4)? as usize, u16_at(buf, 6)? as usize);
    let usn = u16_at(buf, uo)?;
    let sealed = un > 1 && (1..un).all(|i| u16_at(buf, i * 512 - 2) == Some(usn));
    if sealed {
        for i in 1..un {
            let v = [*buf.get(uo + i * 2)?, *buf.get(uo + i * 2 + 1)?];
            buf[i * 512 - 2..i * 512].copy_from_slice(&v);
        }
    } else if raw {
        return None;
    }
    let mut attrs = Vec::new();
    let mut o = u16_at(buf, 0x14)? as usize;
    loop {
        let kind = u32_at(buf, o)?;
        if kind == u32::MAX {
            break;
        }
        let len = u32_at(buf, o + 4)? as usize;
        if len < 0x18 {
            return None;
        }
        let a = buf.get(o..o + len)?;
        let body = if a[8] == 0 {
            let (n, off) = (u32_at(a, 0x10)? as usize, u16_at(a, 0x14)? as usize);
            Body::Resident(a.get(off..off + n)?.to_vec())
        } else {
            let start_vcn = u64_at(a, 0x10)?;
            Body::NonResident {
                start_vcn,
                last_vcn: u64_at(a, 0x18)?,
                size: if start_vcn == 0 { u64_at(a, 0x30)? } else { 0 },
                written: if start_vcn == 0 { u64_at(a, 0x38)? } else { 0 },
                runs: parse_runs(a.get(u16_at(a, 0x20)? as usize..)?)?,
            }
        };
        attrs.push(Attr { kind, named: a[9] != 0, encoded: u16_at(a, 0xC)? & 0x4001 != 0, body });
        o += len;
    }
    Some(Record { seq: u16_at(buf, 0x10)?, in_use: u16_at(buf, 0x16)? & 1 != 0, dir: u16_at(buf, 0x16)? & 2 != 0, base: u64_at(buf, 0x20)?, attrs })
}

/// MFT references holding pieces of the unnamed $DATA stream, from an $ATTRIBUTE_LIST.
pub fn parse_attr_list(mut b: &[u8]) -> Vec<u64> {
    let mut v = Vec::new();
    while let (Some(kind), Some(len)) = (u32_at(b, 0), u16_at(b, 4)) {
        if len < 0x1A || b.len() < len as usize {
            break;
        }
        if kind == ATTR_DATA && b[6] == 0 {
            v.extend(u64_at(b, 0x10));
        }
        b = &b[len as usize..];
    }
    v.dedup();
    v
}

/// Whether an on-disk record still describes the file `file_ref` that was just deleted.
#[derive(Debug, PartialEq, Eq)]
pub enum Match {
    Ours,
    /// The disk copy predates this file: Windows has not flushed it yet.
    NotFlushed,
    Reused,
}

pub fn match_record(file_ref: u64, rec: &Record) -> Match {
    let want = seq_of(file_ref);
    let next = if want == u16::MAX { 1 } else { want + 1 };
    if (rec.seq == want && rec.in_use) || (rec.seq == next && !rec.in_use) {
        Match::Ours
    } else if rec.seq == want || (rec.seq.wrapping_sub(want) as i16) < 0 {
        Match::NotFlushed
    } else {
        Match::Reused
    }
}

#[derive(Clone, Debug)]
pub struct UsnRecord {
    pub file: u64,
    pub parent: u64,
    pub time: i64,
    pub reason: u32,
    pub is_dir: bool,
    pub name: String,
}

pub fn parse_usn(mut b: &[u8]) -> Vec<UsnRecord> {
    let mut v = Vec::new();
    while let Some(len) = u32_at(b, 0).map(|l| l as usize) {
        if len < 60 || len > b.len() {
            break;
        }
        let r = &b[..len];
        if u16_at(r, 4) == Some(2) {
            let (n, o) = (u16_at(r, 56).unwrap() as usize, u16_at(r, 58).unwrap() as usize);
            if let Some(name) = r.get(o..o + n) {
                let w: Vec<u16> = name.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                v.push(UsnRecord {
                    file: u64_at(r, 8).unwrap(),
                    parent: u64_at(r, 16).unwrap(),
                    time: u64_at(r, 32).unwrap() as i64,
                    reason: u32_at(r, 40).unwrap(),
                    is_dir: u32_at(r, 52).unwrap() & 0x10 != 0,
                    name: String::from_utf16_lossy(&w),
                });
            }
        }
        b = &b[len..];
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_with_negative_offset_and_hole() {
        // 0x18 clusters at 0x5634, a 5-cluster hole, then 0x10 clusters at 0x5634 - 0x20.
        let r = parse_runs(&[0x21, 0x18, 0x34, 0x56, 0x01, 0x05, 0x11, 0x10, 0xE0, 0]).unwrap();
        assert_eq!(r, [Run { lcn: Some(0x5634), len: 0x18 }, Run { lcn: None, len: 5 }, Run { lcn: Some(0x5614), len: 0x10 }]);
    }
    #[test]
    fn bad_runs_are_rejected() {
        assert!(parse_runs(&[0x21, 0x18, 0x34]).is_none()); // truncated
        assert!(parse_runs(&[0x11, 0x01, 0x80, 0]).is_none()); // negative cluster
    }
    #[test]
    fn sequence_rules() {
        let r = |seq, in_use| Record { seq, in_use, dir: false, base: 0, attrs: vec![] };
        let f = 7u64 << 48 | 1234;
        assert_eq!(match_record(f, &r(7, true)), Match::Ours);
        assert_eq!(match_record(f, &r(8, false)), Match::Ours);
        assert_eq!(match_record(f, &r(8, true)), Match::Reused);
        assert_eq!(match_record(f, &r(9, false)), Match::Reused);
        assert_eq!(match_record(f, &r(7, false)), Match::NotFlushed);
        assert_eq!(match_record(f, &r(6, true)), Match::NotFlushed);
        assert_eq!(match_record(0xFFFFu64 << 48, &r(1, false)), Match::Ours); // wraps past 0
    }
    #[test]
    fn torn_record_is_rejected() {
        let mut b = vec![0u8; 1024];
        b[..4].copy_from_slice(b"FILE");
        (b[4], b[6], b[0x30]) = (0x30, 3, 9);
        assert!(parse_record(&mut b, true).is_none());
    }
}
