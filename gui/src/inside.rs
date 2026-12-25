//! Finds deleted files by the words in them. The text of documents is read the first time someone
//! searches this way, one file after another, and remembered until the program ends.
use crate::model::{Model, Row, View, SYSTEM, TEMPORARY};
use crate::preview::{can_read, read_file, words, Source};
use eframe::egui::Context;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const LARGEST: u64 = 16 << 20;
/// Of all remembered text together.
const MEMORY: usize = 64 << 20;

pub struct Inside {
    /// In lower case. None: there is nothing to read in it.
    text: HashMap<usize, Option<String>>,
    used: usize,
    pending: Option<(usize, Instant)>,
    ask: Sender<(usize, String, Source)>,
    answers: Receiver<(usize, Option<String>)>,
    query: String,
    /// Files read, of how many. Equal when done.
    pub progress: (usize, usize),
}

fn worth(r: &Row) -> bool {
    can_read(r.ext()) && r.est.percent > 0 && r.path_noise() & (SYSTEM | TEMPORARY) == 0 && r.size.is_some_and(|s| s > 0 && s <= LARGEST)
}

impl Inside {
    pub fn new(ctx: &Context) -> Inside {
        let (ask, jobs) = channel::<(usize, String, Source)>();
        let (tell, answers) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for (id, ext, source) in jobs {
                let bytes = match source {
                    Source::Bytes(b) => b,
                    Source::File(f) => read_file(&f, LARGEST),
                };
                // The contents may be damaged in any way.
                let text = std::panic::catch_unwind(|| bytes.ok().and_then(|b| words(&ext, &b))).unwrap_or(None);
                if tell.send((id, text.map(|t| t.to_lowercase()))).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Inside { text: HashMap::new(), used: 0, pending: None, ask, answers, query: String::new(), progress: (0, 0) }
    }

    /// Contents that arrived from a drive, if they were asked for here.
    pub fn arrived(&mut self, m: &Model, id: usize, bytes: &Result<Vec<u8>, String>) {
        if self.pending.is_some_and(|p| p.0 == id) {
            let ext = m.row(id).map_or(String::new(), |r| r.ext().into());
            let _ = self.ask.send((id, ext, Source::Bytes(bytes.clone())));
        }
    }

    /// Keeps reading while someone searches, and tells the list what was found.
    pub fn poll(&mut self, m: &mut Model) {
        let q = m.search.trim().to_lowercase();
        let on = m.prefs.inside && q.chars().count() > 1;
        let mut changed = q != self.query || !on;
        while let Ok((id, text)) = self.answers.try_recv() {
            self.used += text.as_ref().map_or(0, |t| t.len());
            self.text.insert(id, text);
            self.pending = self.pending.filter(|p| p.0 != id);
            changed = true;
        }
        if !on {
            self.query.clear();
            m.hits.clear();
            self.progress = (0, 0);
            return;
        }
        if self.pending.is_some_and(|p| p.1.elapsed() > Duration::from_secs(12)) {
            let (id, _) = self.pending.take().unwrap();
            self.text.insert(id, None);
        }
        let all: Vec<&Row> = m.rows.iter().filter(|r| r.deep == (m.view == View::Deep) && worth(r)).collect();
        let next = all.iter().find(|r| !self.text.contains_key(&r.id));
        self.progress = (all.iter().filter(|r| self.text.contains_key(&r.id)).count(), all.len());
        match next {
            Some(r) if self.pending.is_none() && self.used < MEMORY => {
                self.pending = Some((r.id, Instant::now()));
                let sent = match r.source() {
                    Some(s) => self.ask.send((r.id, r.ext().into(), Source::File(s.into()))).is_ok(),
                    None => m.read(r, LARGEST),
                };
                if !sent {
                    self.pending = None;
                    self.text.insert(r.id, None);
                }
            }
            Some(_) if self.used >= MEMORY => self.progress.1 = self.progress.0,
            _ => {}
        }
        if changed {
            m.hits = self.text.iter().filter(|t| t.1.as_ref().is_some_and(|t| t.contains(&q))).map(|t| *t.0).collect::<HashSet<_>>();
            self.query = q;
        }
    }

    /// The words around the first place where the search was found.
    pub fn around(&self, id: usize) -> Option<String> {
        let t = self.text.get(&id)?.as_ref()?;
        if self.query.is_empty() {
            return None;
        }
        Some(cut(t, t.find(&self.query)?, self.query.len()))
    }
}

fn cut(t: &str, at: usize, len: usize) -> String {
    let start = t[..at].char_indices().rev().nth(24).map_or(0, |c| c.0);
    let end = at + len + t[at + len..].char_indices().nth(60).map_or(t.len() - at - len, |c| c.0);
    let words = t[start..end].split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}{words}{}", if start > 0 { "…" } else { "" }, if end < t.len() { "…" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cutting_never_splits_a_letter() {
        let t = "ميزانية المشروع لسنة كاملة مع كل التفاصيل المهمة جدا ".repeat(4);
        let at = t.match_indices("كاملة").nth(1).unwrap().0;
        let c = cut(&t, at, "كاملة".len());
        assert!(c.contains("كاملة") && c.starts_with('…') && c.ends_with('…'));
        assert_eq!(cut("abc", 1, 1), "abc");
    }
}
