//! Reads the current user's Recycle Bin itself, on one drive.
//! Each deleted thing is a pair there: `$R…` is the file or folder, `$I…` a note of where it was.
use crate::files::{free_name, list_dir, rename, DIRECTORY};
use crate::restore::Report;
use crate::watcher::new_id;
use crate::win::user_sid;
use std::collections::HashMap;
use std::io::{Error, Result};

#[derive(Clone)]
pub struct Binned {
    pub id: usize,
    pub file: u64,
    /// The file as it is in the bin.
    pub at: String,
    pub path: String,
    pub size: u64,
    pub time: i64,
    pub folder: bool,
}

pub struct Bin {
    dir: String,
    pub items: HashMap<String, Binned>,
}

/// The note's original path, size and time of deletion.
pub(crate) fn parse(b: &[u8]) -> Option<(String, u64, i64)> {
    let int = |o: usize| Some(i64::from_le_bytes(b.get(o..o + 8)?.try_into().unwrap()));
    let text = match int(0)? {
        1 => b.get(24..)?,
        2 => b.get(28..)?,
        _ => return None,
    };
    let text: Vec<u16> = text.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    let path = String::from_utf16(&text).ok()?;
    let full = path.as_bytes().get(1..3) == Some(b":\\") && !path.contains("\\..\\");
    full.then_some((path, int(8)?.max(0) as u64, int(16)?))
}

impl Bin {
    pub fn new(letter: char) -> Bin {
        Bin { dir: format!("{letter}:\\$Recycle.Bin\\{}", user_sid().unwrap_or_default()), items: HashMap::new() }
    }

    /// What came and what went since the last time.
    pub fn poll(&mut self) -> (Vec<Binned>, Vec<Binned>) {
        let entries = match list_dir(&self.dir) {
            Ok(e) => e,
            // No bin yet is an empty one. Any other failure says nothing about what is in it.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(_) => return (vec![], vec![]),
        };
        let files: HashMap<String, _> = entries.into_iter().filter_map(|e| Some((e.name.strip_prefix("$R")?.to_string(), e))).collect();
        let gone: Vec<String> = self.items.iter().filter(|(k, i)| files.get(*k).is_none_or(|e| e.id != i.file)).map(|i| i.0.clone()).collect();
        let gone = gone.iter().filter_map(|k| self.items.remove(k)).collect();
        let mut new = Vec::new();
        for (key, e) in files {
            if self.items.contains_key(&key) {
                continue;
            }
            // Windows writes the note first. Without one the original place is unknown.
            let Some((path, size, time)) = std::fs::read(format!("{}\\$I{key}", self.dir)).ok().and_then(|b| parse(&b)) else { continue };
            let i = Binned { id: new_id(), file: e.id, at: format!("{}\\{}", self.dir, e.name), path, size, time, folder: e.attributes & DIRECTORY != 0 };
            new.push(i.clone());
            self.items.insert(key, i);
        }
        (new, gone)
    }

    /// Where the newest thing that was at `path` is in the bin now.
    pub fn poll_for(&mut self, path: &str) -> Option<String> {
        self.poll();
        self.items.values().filter(|i| i.path == path).max_by_key(|i| i.time).map(|i| i.at.clone())
    }

    pub fn find(&self, id: usize) -> Option<&Binned> {
        self.items.values().find(|i| i.id == id)
    }

    /// Moves it back to where it was, never over something that is there now.
    pub fn restore(&mut self, id: usize) -> Result<Report> {
        let i = self.find(id).ok_or_else(|| Error::other("it is no longer in the Recycle Bin"))?.clone();
        let path = free_name(&i.path, |p| rename(&i.at, p))?;
        let key = i.at.rsplit("\\$R").next().unwrap().to_string();
        self.items.remove(&key);
        let _ = std::fs::remove_file(format!("{}\\$I{key}", self.dir));
        Ok(Report { path: path.into(), size: i.size, damaged: 0, total: 0, fresh: false, all_zero: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_of_both_kinds() {
        let name: Vec<u8> = "D:\\صور\\a.jpg\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let head = |v: i64| [v, 1234, 99].iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>();
        let want = Some(("D:\\صور\\a.jpg".to_string(), 1234, 99));
        assert_eq!(parse(&[head(2), 13u32.to_le_bytes().to_vec(), name.clone()].concat()), want);
        assert_eq!(parse(&[head(1), name, vec![0; 40]].concat()), want);
        assert_eq!(parse(&head(3)), None);
        assert_eq!(parse(b""), None);
    }
}
