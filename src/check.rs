//! Reads a deleted file's clusters to see whether they still look like that file.
use crate::noise::extension;
use crate::volume::{Layout, Source};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// Not read yet.
    Waiting,
    /// The beginning and the end are what this type of file has.
    Whole,
    /// The beginning is right. The end is not, or this type has nothing to tell it by.
    Start,
    /// It reads as text from beginning to end.
    Text,
    /// There is something, but nothing tells whether it is this file.
    Unknown,
    /// The beginning belongs to something else.
    Other,
    /// Nothing but zeros.
    Zeros,
}

const PDF_END: &[u8] = b"%%EOF";
const ZIP_END: &[u8] = b"PK\x05\x06";

/// Where the mark is, the mark itself, and what the last kilobyte holds.
type Marks = &'static [(usize, &'static [u8])];
fn known(ext: &str) -> Option<(Marks, Option<&'static [u8]>)> {
    Some(match ext {
        "jpg" | "jpeg" => (&[(0, b"\xff\xd8\xff")], Some(b"\xff\xd9")),
        "png" => (&[(0, b"\x89PNG\r\n\x1a\n")], Some(b"IEND")),
        "gif" => (&[(0, b"GIF8")], None),
        "bmp" => (&[(0, b"BM")], None),
        "webp" => (&[(8, b"WEBP")], None),
        "psd" => (&[(0, b"8BPS")], None),
        "tif" | "tiff" | "cr2" | "nef" | "dng" => (&[(0, b"II*\0"), (0, b"MM\0*")], None),
        "heic" | "mp4" | "m4a" | "m4v" | "mov" | "3gp" => (&[(4, b"ftyp"), (4, b"moov"), (4, b"mdat"), (4, b"wide"), (4, b"free")], None),
        "mkv" | "webm" => (&[(0, b"\x1a\x45\xdf\xa3")], None),
        "avi" | "wav" => (&[(0, b"RIFF")], None),
        "wmv" | "wma" | "asf" => (&[(0, b"\x30\x26\xb2\x75")], None),
        "flv" => (&[(0, b"FLV")], None),
        "mp3" => (&[(0, b"ID3"), (0, b"\xff\xfb"), (0, b"\xff\xfa"), (0, b"\xff\xf3"), (0, b"\xff\xf2")], None),
        "flac" => (&[(0, b"fLaC"), (0, b"ID3")], None),
        "ogg" | "opus" => (&[(0, b"OggS")], None),
        "pdf" => (&[(0, b"%PDF")], Some(PDF_END)),
        "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "epub" | "zip" | "apk" | "jar" => (&[(0, b"PK\x03\x04"), (0, b"PK\x05\x06")], Some(ZIP_END)),
        "doc" | "xls" | "ppt" | "msi" => (&[(0, b"\xd0\xcf\x11\xe0")], None),
        "rar" => (&[(0, b"Rar!\x1a\x07")], None),
        "7z" => (&[(0, b"7z\xbc\xaf")], None),
        "gz" => (&[(0, b"\x1f\x8b")], None),
        "exe" | "dll" | "sys" => (&[(0, b"MZ")], None),
        "sqlite" | "db3" => (&[(0, b"SQLite format 3")], None),
        _ => return None,
    })
}

fn is_text_type(ext: &str) -> bool {
    matches!(ext, "txt" | "md" | "log" | "csv" | "srt" | "rtf" | "svg" | "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp" | "cs" | "java" | "go" | "php" | "html" | "htm" | "css" | "json" | "xml" | "toml" | "yaml" | "yml" | "sql" | "ini" | "bat" | "cmd" | "ps1" | "sh")
}

fn reads_as_text(b: &[u8]) -> bool {
    b.iter().all(|c| *c >= 32 || matches!(c, 9 | 10 | 12 | 13 | 27))
}

/// `head` and `tail` are the first and last bytes, `middle` some from in between.
pub fn judge(ext: &str, head: &[u8], middle: &[u8], tail: &[u8]) -> Check {
    if [head, middle, tail].iter().all(|b| b.iter().all(|c| *c == 0)) {
        return Check::Zeros;
    }
    if let Some((starts, end)) = known(ext) {
        return if !starts.iter().any(|(at, m)| head.get(*at..).is_some_and(|h| h.starts_with(m))) {
            Check::Other
        } else if end.is_some_and(|e| tail.windows(e.len()).any(|w| w == e)) {
            Check::Whole
        } else {
            Check::Start
        };
    }
    if is_text_type(ext) {
        // UTF-16 is full of zeros and cannot be told from other data this simply.
        return match head {
            [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => Check::Start,
            _ if [head, middle, tail].iter().all(|b| reads_as_text(b)) => Check::Text,
            _ => Check::Other,
        };
    }
    Check::Unknown
}

/// Three short reads. None if the drive would not give them.
pub fn check(v: &dyn Source, l: &Layout, path: &str) -> Option<Check> {
    let end = l.size.min(l.written);
    if end == 0 {
        return Some(Check::Zeros);
    }
    let n = end.min(4096);
    let head = v.read_part(l, 0, n)?;
    let middle = v.read_part(l, end / 2, n.min(end - end / 2))?;
    let tail_len = end.min(1024);
    let tail = v.read_part(l, end - tail_len, tail_len)?;
    Some(judge(&extension(path).to_lowercase(), &head, &middle, &tail))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contents_are_told_apart() {
        let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[7; 50]].concat();
        assert_eq!(judge("png", &png, &[1; 9], b"xxIEND\xaeB`\x82"), Check::Whole);
        assert_eq!(judge("png", &png, &[1; 9], &[9; 20]), Check::Start);
        assert_eq!(judge("png", b"PK\x03\x04", &[1; 9], b"IEND"), Check::Other);
        assert_eq!(judge("docx", b"PK\x03\x04...", b"..", b"PK\x05\x06...."), Check::Whole);
        assert_eq!(judge("txt", "أهلا\r\n".as_bytes(), b"abc", b"end"), Check::Text);
        assert_eq!(judge("txt", b"abc", &[0, 1, 2], b"end"), Check::Other);
        assert_eq!(judge("dat", b"abc", b"d", b"e"), Check::Unknown);
        assert_eq!(judge("jpg", &[0; 9], &[0; 9], &[0; 9]), Check::Zeros);
    }
}
