//! Turns measured facts into an estimate. The percentages are heuristics, not statistics.
use crate::check::Check;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Hdd,
    /// Deleted blocks are discarded by the drive itself.
    Trim,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    RecycleBin,
    Empty,
    /// Contents live inside the MFT record.
    Resident,
    /// The file itself is only a note that its contents were not copied, see `is_stub`.
    Stub,
    /// Compressed or encrypted; restoring these is not implemented.
    Unsupported,
    /// `total` clusters occupied, of which `intact` were never seen reallocated.
    /// `fresh`: changed so shortly before deletion that it may only have been in RAM.
    Clusters { total: u64, intact: u64, fresh: bool },
    /// Created and deleted before Windows wrote its record to disk.
    NeverFlushed,
    RecordReused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Estimate {
    pub percent: u8,
    pub label: &'static str,
    pub why: String,
}

/// Linux cannot read files that Windows compressed with CompactOS, and copying them leaves
/// a 76 byte link saying "unsupported reparse tag" in place of each one.
pub fn is_stub(contents: &[u8]) -> bool {
    let text = contents.strip_prefix(b"IntxLNK\x01").unwrap_or(&[]);
    let want = "unsupported reparse tag".encode_utf16().flat_map(u16::to_le_bytes);
    text.len() > 46 && text.iter().copied().zip(want).all(|(a, b)| a == b)
}

/// `watched`: the deletion was seen as it happened, so any reuse of its clusters since then was too.
pub fn estimate(state: State, media: Media, check: Check, watched: bool) -> Estimate {
    let (p, why) = match state {
        State::RecycleBin => (99.0, "In the Recycle Bin, nothing is lost".to_string()),
        State::Empty => (99.0, "The file was empty".into()),
        State::Resident => (97.0, "Tiny file, found whole in the drive's file table".into()),
        State::Stub => (1.0, "Broken before it was deleted: a failed copy, without the real contents".into()),
        State::Unsupported => (0.0, "Compressed or encrypted by Windows, which cannot be restored yet".into()),
        State::NeverFlushed => (0.0, "Deleted before Windows wrote down where it was".into()),
        State::RecordReused => (0.0, "Windows has reused its entry, so where it was is no longer known".into()),
        State::Clusters { total, intact: 0, .. } if total > 0 => (0.0, "All of it was overwritten".into()),
        State::Clusters { total, intact, fresh } => {
            let (mut p, mut why): (f64, String) = match check {
                Check::Whole => (96.0, "Its beginning and end were read and are right".into()),
                Check::Start => (90.0, "Its beginning was read and is right".into()),
                Check::Text => (88.0, "It was read and is still text".into()),
                Check::Unknown if watched => (80.0, "Nothing has overwritten it, but this type cannot be checked".into()),
                Check::Unknown => (60.0, "Its place is free, but this type cannot be checked".into()),
                Check::Waiting if watched => (80.0, "Nothing has overwritten it. Not read yet".into()),
                Check::Waiting => (60.0, "Its place is free. Not read yet".into()),
                Check::Other => (10.0, "Something else is where it began".into()),
                Check::Zeros => (3.0, "Only zeros are left where it was".into()),
            };
            let seen = matches!(check, Check::Whole | Check::Start | Check::Text);
            if intact < total {
                let f = intact as f64 / total as f64;
                p = (p * f).min(80.0); // a damaged file never counts as a safe one
                why = format!("{:.0}% of it was overwritten. {why}", ((1.0 - f) * 100.0).max(1.0));
            }
            if fresh {
                // Without the right contents there it may never have left the memory.
                p = p.min(if seen { 75.0 } else { 20.0 });
                why += ". It changed just before it was deleted, so the last changes may be missing";
            }
            match media {
                Media::Trim => {
                    p = p.min(if seen { 60.0 } else { 5.0 });
                    why += ". This SSD may erase it at any moment";
                }
                Media::Unknown if !seen => p = p.min(50.0),
                _ => {}
            }
            (p, why)
        }
    };
    let percent = p.floor() as u8;
    let label = match percent {
        _ if state == State::Stub => "BROKEN",
        97.. => "SAFE",
        85.. => "HIGH",
        30.. => "PARTIAL",
        1.. => "LOW",
        0 => "LOST",
    };
    Estimate { percent, label, why }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn c(total: u64, intact: u64, m: Media) -> (u8, &'static str) {
        let e = estimate(State::Clusters { total, intact, fresh: false }, m, Check::Start, true);
        (e.percent, e.label)
    }
    #[test]
    fn stubs_are_told_from_real_links() {
        let link = |s: &str| [b"IntxLNK\x01".to_vec(), s.encode_utf16().flat_map(u16::to_le_bytes).collect()].concat();
        assert!(is_stub(&link("unsupported reparse tag 0x80000017")));
        assert!(!is_stub(&link("/home/user/some/other/place/song.mp3")));
        assert!(!is_stub(&link("unsupported")) && !is_stub(b"") && !is_stub(&[7; 76]));
        assert_eq!(estimate(State::Stub, Media::Hdd, Check::Waiting, true).label, "BROKEN");
    }
    #[test]
    fn levels() {
        assert_eq!(c(100, 100, Media::Hdd), (90, "HIGH"));
        assert_eq!(c(1000, 999, Media::Hdd), (80, "PARTIAL"));
        assert_eq!(c(100, 50, Media::Hdd), (45, "PARTIAL"));
        assert_eq!(c(100, 0, Media::Hdd), (0, "LOST"));
        assert_eq!(c(100, 100, Media::Trim), (60, "PARTIAL"));
        let full = |fresh| State::Clusters { total: 9, intact: 9, fresh };
        let p = |fresh, media, check, watched| estimate(full(fresh), media, check, watched).percent;
        assert_eq!(p(true, Media::Hdd, Check::Unknown, true), 20);
        assert_eq!(p(true, Media::Hdd, Check::Whole, true), 75);
        assert_eq!(p(false, Media::Hdd, Check::Whole, false), 96);
        assert_eq!(p(false, Media::Hdd, Check::Waiting, false), 60);
        assert_eq!(p(false, Media::Hdd, Check::Zeros, true), 3);
        assert_eq!(p(false, Media::Trim, Check::Waiting, true), 5);
        assert_eq!(estimate(State::RecycleBin, Media::Trim, Check::Waiting, true).label, "SAFE");
    }
}
