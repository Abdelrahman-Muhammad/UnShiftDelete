//! The text in a PDF, for searching and a look at it. Works from the objects themselves instead of
//! the file's index, so that a damaged file still gives what is left. Pages that are only a scanned
//! picture have no text, and very old or unusual ways of packing are left out.
use std::collections::HashMap;

const PAGES: usize = 200;
const OUT: usize = 2 << 20;
/// Of one unpacked stream.
const STREAM: usize = 16 << 20;

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Num(f64),
    Name(String),
    Str(Vec<u8>),
    Array(Vec<Val>),
    Dict(HashMap<String, Val>),
    Ref(u32),
    /// An operator, or a word as `true`.
    Word(String),
}
use Val::*;

struct Lexer<'a> {
    b: &'a [u8],
    at: usize,
}

fn space(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}
fn mark(c: u8) -> bool {
    b"()<>[]{}/%".contains(&c)
}

impl Lexer<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.at).copied()
    }

    fn skip(&mut self) {
        while let Some(c) = self.peek() {
            if c == b'%' {
                while self.peek().is_some_and(|c| c != b'\n' && c != b'\r') {
                    self.at += 1;
                }
            } else if space(c) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn word(&mut self) -> &str {
        let from = self.at;
        while self.peek().is_some_and(|c| !space(c) && !mark(c)) {
            self.at += 1;
        }
        std::str::from_utf8(&self.b[from..self.at]).unwrap_or("")
    }

    fn next(&mut self, depth: usize) -> Option<Val> {
        self.skip();
        let c = self.peek()?;
        if depth > 40 {
            return None;
        }
        Some(match c {
            b'/' => {
                self.at += 1;
                Name(self.word().to_string())
            }
            b'(' => Str(self.text()),
            b'<' if self.b.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                let mut d = HashMap::new();
                loop {
                    self.skip();
                    if self.b[self.at..].starts_with(b">>") {
                        self.at += 2;
                        break;
                    }
                    let Name(k) = self.next(depth + 1)? else { continue };
                    d.insert(k, self.object(depth + 1)?);
                }
                Dict(d)
            }
            b'<' => {
                self.at += 1;
                let mut digits = Vec::new();
                while let Some(c) = self.peek() {
                    self.at += 1;
                    if c == b'>' {
                        break;
                    }
                    digits.extend((c as char).to_digit(16).map(|d| d as u8));
                }
                Str(digits.chunks(2).map(|p| p[0] << 4 | p.get(1).unwrap_or(&0)).collect())
            }
            b'[' => {
                self.at += 1;
                let mut a = Vec::new();
                loop {
                    self.skip();
                    if self.peek()? == b']' {
                        self.at += 1;
                        break;
                    }
                    a.push(self.object(depth + 1)?);
                }
                Array(a)
            }
            _ if mark(c) => {
                self.at += 1;
                Word((c as char).to_string())
            }
            _ => {
                let w = self.word();
                match w.parse::<f64>() {
                    Ok(n) if n.is_finite() => Num(n),
                    _ if w.is_empty() => {
                        self.at += 1;
                        Word(String::new())
                    }
                    _ => Word(w.to_string()),
                }
            }
        })
    }

    /// A value, where `12 0 R` counts as one.
    fn object(&mut self, depth: usize) -> Option<Val> {
        let v = self.next(depth)?;
        if let Num(n) = v {
            let back = self.at;
            if n >= 0.0 && n.fract() == 0.0 && matches!(self.next(depth), Some(Num(_))) && self.next(depth) == Some(Word("R".into())) {
                return Some(Ref(n as u32));
            }
            self.at = back;
        }
        Some(v)
    }

    fn text(&mut self) -> Vec<u8> {
        self.at += 1;
        let (mut out, mut open) = (Vec::new(), 1);
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                b'(' => open += 1,
                b')' => {
                    open -= 1;
                    if open == 0 {
                        break;
                    }
                }
                b'\\' => {
                    let Some(e) = self.peek() else { break };
                    self.at += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\r' if self.peek() == Some(b'\n') => self.at += 1,
                        b'\r' | b'\n' => {}
                        b'0'..=b'7' => {
                            let mut n = (e - b'0') as u32;
                            for _ in 0..2 {
                                let Some(d @ b'0'..=b'7') = self.peek() else { break };
                                n = n * 8 + (d - b'0') as u32;
                                self.at += 1;
                            }
                            out.push(n as u8);
                        }
                        _ => out.push(e),
                    }
                    continue;
                }
                _ => {}
            }
            out.push(c);
        }
        out
    }
}

fn find(b: &[u8], what: &[u8], from: usize) -> Option<usize> {
    b.get(from..)?.windows(what.len()).position(|w| w == what).map(|i| i + from)
}

struct Object<'a> {
    val: Val,
    stream: Option<&'a [u8]>,
}

struct Pdf<'a> {
    objects: HashMap<u32, Object<'a>>,
}

type Fonts = HashMap<String, std::rc::Rc<Font>>;

struct Font {
    /// Bytes to a letter.
    wide: bool,
    letters: Option<HashMap<u32, String>>,
    widths: HashMap<u32, f64>,
    other: f64,
}

/// A few letters and where they stand on the page.
struct Piece {
    x: f64,
    y: f64,
    end: f64,
    size: f64,
    letters: Vec<String>,
}

type Matrix = [f64; 6];
fn times(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

pub fn text(b: &[u8]) -> Result<String, String> {
    if !b[..b.len().min(1024)].windows(5).any(|w| w == b"%PDF-") {
        return Err("It is no longer a PDF".into());
    }
    let pdf = Pdf::new(b);
    if pdf.objects.values().any(|o| matches!(&o.val, Dict(d) if d.contains_key("O") && d.contains_key("U") && d.contains_key("P"))) {
        return Err("Locked, so there is no preview".into());
    }
    let pages = pdf.pages();
    if pages.is_empty() {
        return Err("Its pages are damaged".into());
    }
    let mut out = String::new();
    for (page, resources) in pages.iter().take(PAGES) {
        let mut pieces = Vec::new();
        let mut code = Vec::new();
        match pdf.get(page, "Contents") {
            Some(Array(parts)) => parts.iter().for_each(|p| {
                code.extend(pdf.unpack(p).unwrap_or_default());
                code.push(b'\n');
            }),
            _ => code = page.get("Contents").and_then(|c| pdf.unpack(c)).unwrap_or_default(),
        }
        pdf.run(&code, *resources, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0, &mut pieces);
        arrange(&pieces, &mut out);
        if out.len() > OUT {
            break;
        }
    }
    if out.trim().is_empty() {
        return Err("No text in it, only pictures".into());
    }
    Ok(out)
}

impl<'a> Pdf<'a> {
    fn new(b: &'a [u8]) -> Pdf<'a> {
        let mut p = Pdf { objects: HashMap::new() };
        let mut at = 0;
        while let Some(i) = find(b, b" obj", at) {
            at = i + 4;
            // Backwards over "12 0"
            let digits = |mut e: usize| {
                let end = e;
                while e > 0 && b[e - 1].is_ascii_digit() {
                    e -= 1;
                }
                (e, std::str::from_utf8(&b[e..end]).ok().and_then(|s| s.parse::<u32>().ok()))
            };
            let (e, version) = digits(i);
            if version.is_none() || e == 0 || !space(b[e - 1]) {
                continue;
            }
            let (_, Some(id)) = digits(e - 1) else { continue };
            let mut l = Lexer { b, at };
            let Some(val) = l.object(0) else { continue };
            l.skip();
            let mut stream = None;
            if b[l.at..].starts_with(b"stream") {
                let mut from = l.at + 6;
                from += b[from..].starts_with(b"\r") as usize;
                from += b[from..].starts_with(b"\n") as usize;
                let told = match &val {
                    Dict(d) => match d.get("Length") {
                        Some(Num(n)) => Some(from.saturating_add(*n as usize)).filter(|e| b.get(*e..(e + 12).min(b.len())).is_some_and(|t| find(t, b"endst", 0).is_some())),
                        _ => None,
                    },
                    _ => None,
                };
                let end = told.or_else(|| find(b, b"endstream", from)).unwrap_or(b.len());
                stream = b.get(from..end);
                l.at = end;
            }
            at = l.at.max(at);
            p.objects.insert(id, Object { val, stream }); // a later one replaces an earlier one
        }
        // Newer files pack most of their objects together.
        let packs: Vec<u32> = p.objects.iter().filter(|o| matches!(&o.1.val, Dict(d) if d.get("Type") == Some(&Name("ObjStm".into())))).map(|o| *o.0).collect();
        for id in packs {
            let Some(data) = p.unpack(&Ref(id)) else { continue };
            let Dict(d) = &p.objects[&id].val else { continue };
            let (Some(Num(n)), Some(Num(first))) = (d.get("N"), d.get("First")) else { continue };
            let (n, first) = (*n as usize, *first as usize);
            let mut head = Lexer { b: &data, at: 0 };
            let mut list = Vec::new();
            while list.len() < n {
                let (Some(Num(id)), Some(Num(o))) = (head.next(0), head.next(0)) else { break };
                list.push((id as u32, first.saturating_add(o as usize)));
            }
            for (id, o) in list.into_iter().filter(|x| x.1 < data.len()) {
                if let Some(val) = (Lexer { b: &data, at: o }).object(0) {
                    p.objects.entry(id).or_insert(Object { val, stream: None });
                }
            }
        }
        p
    }

    fn real<'v>(&'v self, mut v: &'v Val) -> Option<&'v Val> {
        for _ in 0..10 {
            let Ref(id) = v else { return Some(v) };
            v = &self.objects.get(id)?.val;
        }
        None
    }

    fn get<'v>(&'v self, d: &'v HashMap<String, Val>, key: &str) -> Option<&'v Val> {
        self.real(d.get(key)?)
    }

    fn dict<'v>(&'v self, d: &'v HashMap<String, Val>, key: &str) -> Option<&'v HashMap<String, Val>> {
        match self.get(d, key)? {
            Dict(d) => Some(d),
            _ => None,
        }
    }

    fn unpack(&self, v: &Val) -> Option<Vec<u8>> {
        let Ref(id) = v else { return None };
        let o = self.objects.get(id)?;
        let (Dict(d), Some(data)) = (&o.val, o.stream) else { return None };
        let filter = match self.get(d, "Filter") {
            Some(Array(a)) if a.len() == 1 => self.real(&a[0]),
            Some(Array(a)) if !a.is_empty() => return None,
            Some(Array(_)) => None,
            f => f,
        };
        match filter {
            None => Some(data[..data.len().min(STREAM)].to_vec()),
            Some(Name(n)) if n == "FlateDecode" || n == "Fl" => Some(miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, STREAM).unwrap_or_else(|e| e.output)),
            _ => None,
        }
    }

    /// The pages in order, with what each may use.
    fn pages(&self) -> Vec<(&HashMap<String, Val>, Option<&HashMap<String, Val>>)> {
        let kind = |d: &HashMap<String, Val>, k: &str| d.get("Type") == Some(&Name(k.into()));
        let mut out = Vec::new();
        let mut roots: Vec<&u32> = self.objects.iter().filter(|o| matches!(&o.1.val, Dict(d) if kind(d, "Catalog"))).map(|o| o.0).collect();
        roots.sort();
        if let Some(Dict(root)) = roots.last().and_then(|id| Some(&self.objects.get(id)?.val)) {
            let mut todo = vec![(self.dict(root, "Pages"), None, 0)];
            while let Some((d, above, depth)) = todo.pop() {
                let Some(d) = d.filter(|_| depth < 30 && out.len() < PAGES && todo.len() < 100_000) else { continue };
                let resources = self.dict(d, "Resources").or(above);
                match self.get(d, "Kids") {
                    Some(Array(kids)) => todo.extend(kids.iter().rev().map(|k| (self.real(k).and_then(|k| if let Dict(k) = k { Some(k) } else { None }), resources, depth + 1))),
                    _ => out.push((d, resources)),
                }
            }
        }
        if out.is_empty() {
            // The way to them is gone, so any that are left.
            let mut ids: Vec<&u32> = self.objects.iter().filter(|o| matches!(&o.1.val, Dict(d) if kind(d, "Page"))).map(|o| o.0).collect();
            ids.sort();
            out = ids.into_iter().filter_map(|id| if let Dict(d) = &self.objects[id].val { Some((d, self.dict(d, "Resources"))) } else { None }).collect();
        }
        out
    }

    fn font(&self, f: &HashMap<String, Val>) -> Font {
        let wide = f.get("Subtype") == Some(&Name("Type0".into()));
        let letters = f.get("ToUnicode").and_then(|u| self.unpack(u)).map(|c| map(&c));
        let mut widths = HashMap::new();
        let mut other = 500.0;
        if wide {
            let below = match self.get(f, "DescendantFonts") {
                Some(Array(a)) => a.first().and_then(|d| self.real(d)),
                _ => None,
            };
            if let Some(Dict(d)) = below {
                other = if let Some(Num(n)) = self.get(d, "DW") { *n } else { 1000.0 };
                if let Some(Array(w)) = self.get(d, "W") {
                    let mut i = 0;
                    while let (Some(Num(a)), Some(b)) = (w.get(i), w.get(i + 1).and_then(|b| self.real(b))) {
                        match (b, w.get(i + 2)) {
                            (Array(list), _) => {
                                widths.extend(list.iter().enumerate().filter_map(|(k, n)| if let Num(n) = n { Some((*a as u32 + k as u32, *n)) } else { None }));
                                i += 2;
                            }
                            (Num(b), Some(Num(n))) => {
                                widths.extend((*a as u32..=(*b as u32).min(*a as u32 + 65535)).map(|c| (c, *n)));
                                i += 3;
                            }
                            _ => break,
                        }
                    }
                }
            }
        } else if let (Some(Num(first)), Some(Array(w))) = (self.get(f, "FirstChar"), self.get(f, "Widths")) {
            widths = w.iter().enumerate().filter_map(|(k, n)| if let Some(Num(n)) = self.real(n) { Some((*first as u32 + k as u32, *n)) } else { None }).collect();
            if f.get("Subtype") == Some(&Name("Type3".into())) {
                // Counted in the font's own units.
                let k = if let Some(Array(m)) = self.get(f, "FontMatrix") { if let Some(Num(n)) = m.first() { n * 1000.0 } else { 1.0 } } else { 1.0 };
                widths.values_mut().for_each(|w| *w *= k);
            }
        }
        Font { wide, letters, widths, other }
    }

    /// Follows a page's drawing instructions, as far as they place text.
    fn run(&self, code: &[u8], resources: Option<&HashMap<String, Val>>, start: Matrix, depth: usize, out: &mut Vec<Piece>) {
        const ONE: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let mut l = Lexer { b: code, at: 0 };
        let mut args: Vec<Val> = Vec::new();
        let mut fonts: Fonts = HashMap::new();
        let (mut font, mut size, mut lead, mut letter, mut word, mut stretch) = (None::<std::rc::Rc<Font>>, 1.0, 0.0, 0.0, 0.0, 1.0);
        let (mut page, mut stack, mut line, mut at) = (start, Vec::new(), ONE, ONE);
        while let Some(v) = l.next(0) {
            let Word(op) = v else {
                if args.len() < 64 {
                    args.push(v);
                }
                continue;
            };
            let n = |i: usize| if let Some(Num(n)) = args.get(i) { *n } else { 0.0 };
            let mut show: Vec<&Val> = Vec::new();
            match op.as_str() {
                "q" if stack.len() < 1000 => stack.push(page),
                "Q" => page = stack.pop().unwrap_or(page),
                "cm" => page = times([n(0), n(1), n(2), n(3), n(4), n(5)], page),
                "BT" => (line, at) = (ONE, ONE),
                "Tm" => {
                    line = [n(0), n(1), n(2), n(3), n(4), n(5)];
                    at = line;
                }
                "Td" | "TD" => {
                    if op == "TD" {
                        lead = -n(1);
                    }
                    line = times([1.0, 0.0, 0.0, 1.0, n(0), n(1)], line);
                    at = line;
                }
                "TL" => lead = n(0),
                "Tc" => letter = n(0),
                "Tw" => word = n(0),
                "Tz" => stretch = n(0) / 100.0,
                "Tf" => {
                    size = n(1);
                    if let Some(Name(name)) = args.first() {
                        if !fonts.contains_key(name) {
                            let f = resources.and_then(|r| self.dict(self.dict(r, "Font")?, name));
                            if let Some(f) = f {
                                fonts.insert(name.clone(), self.font(f).into());
                            }
                        }
                        font = fonts.get(name).cloned();
                    }
                }
                "T*" | "'" | "\"" => {
                    if op == "\"" {
                        (word, letter) = (n(0), n(1));
                    }
                    line = times([1.0, 0.0, 0.0, 1.0, 0.0, -lead], line);
                    at = line;
                    if op != "T*" {
                        show.extend(args.last());
                    }
                }
                "Tj" => show.extend(args.last()),
                "TJ" => {
                    if let Some(Array(a)) = args.last() {
                        show.extend(a);
                    }
                }
                "BI" => {
                    // A small picture in the middle of the instructions.
                    l.at = find(code, b"EI", l.at).map_or(code.len(), |i| i + 2);
                }
                "Do" if depth < 4 => {
                    let form = if let Some(Name(name)) = args.first() { resources.and_then(|r| self.dict(r, "XObject")?.get(name)) } else { None };
                    if let Some((Dict(d), form)) = form.and_then(|f| Some((self.real(f)?, f))) {
                        if d.get("Subtype") == Some(&Name("Form".into())) {
                            let m = match self.get(d, "Matrix") {
                                Some(Array(m)) if m.len() == 6 => std::array::from_fn(|i| if let Num(n) = m[i] { n } else { 0.0 }),
                                _ => ONE,
                            };
                            if let Some(code) = self.unpack(form) {
                                self.run(&code, self.dict(d, "Resources").or(resources), times(m, page), depth + 1, out);
                            }
                        }
                    }
                }
                _ => {}
            }
            for v in show {
                match (v, &font) {
                    (Num(n), _) => at = times([1.0, 0.0, 0.0, 1.0, -n / 1000.0 * size * stretch, 0.0], at),
                    (Str(s), Some(f)) => {
                        let from = times(at, page);
                        let mut letters = Vec::new();
                        for c in s.chunks(if f.wide { 2 } else { 1 }) {
                            let c = c.iter().fold(0u32, |a, b| a << 8 | *b as u32);
                            let gap = letter + if c == 32 && !f.wide { word } else { 0.0 };
                            let w = f.widths.get(&c).copied().unwrap_or(f.other) / 1000.0 * size + gap;
                            at = times([1.0, 0.0, 0.0, 1.0, w * stretch, 0.0], at);
                            match &f.letters {
                                Some(m) if m.contains_key(&c) => letters.push(m[&c].clone()),
                                _ if !f.wide && c >= 32 => letters.push(crate::sys::from_ansi_page(1252, &[c as u8])),
                                _ => {}
                            }
                        }
                        let to = times(at, page);
                        let high = size.abs() * (times(at, page)[2].abs() + times(at, page)[3].abs());
                        if out.len() < 500_000 && !letters.is_empty() {
                            out.push(Piece { x: from[4], y: from[5], end: to[4], size: high, letters });
                        }
                    }
                    _ => {}
                }
            }
            args.clear();
        }
    }
}

/// A font's own list of which letter each number stands for.
fn map(b: &[u8]) -> HashMap<u32, String> {
    let mut l = Lexer { b, at: 0 };
    let mut out = HashMap::new();
    let mut args: Vec<Val> = Vec::new();
    let num = |v: &Val| if let Str(s) = v { s.iter().fold(0u32, |a, b| a << 8 | *b as u32) } else { 0 };
    let letters = |v: &Val, add: u32| {
        let Str(s) = v else { return String::new() };
        let mut w: Vec<u16> = s.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        if let Some(last) = w.last_mut() {
            *last = last.wrapping_add(add as u16);
        }
        String::from_utf16_lossy(&w).replace('\0', "")
    };
    while let Some(v) = l.next(0) {
        let Word(op) = &v else {
            args.push(v);
            continue;
        };
        match op.as_str() {
            "endbfchar" => out.extend(args.chunks_exact(2).map(|p| (num(&p[0]), letters(&p[1], 0)))),
            "endbfrange" => {
                for p in args.chunks_exact(3) {
                    let (from, to) = (num(&p[0]), num(&p[1]).min(num(&p[0]).saturating_add(65535)));
                    match &p[2] {
                        Array(a) => out.extend((from..=to).zip(a).map(|(c, v)| (c, letters(v, 0)))),
                        v => out.extend((from..=to).map(|c| (c, letters(v, c - from)))),
                    }
                }
            }
            _ => {}
        }
        args.clear();
    }
    out
}

/// Whether a letter runs from right to left.
fn rtl(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}'))
}

/// Puts the pieces of a page into lines, as they are read.
fn arrange(pieces: &[Piece], out: &mut String) {
    let mut from = 0;
    while from < pieces.len() {
        let first = &pieces[from];
        let to = pieces[from..].iter().position(|p| (p.y - first.y).abs() > first.size.max(p.size) * 0.45).map_or(pieces.len(), |n| from + n);
        let mut line: Vec<&Piece> = pieces[from..to].iter().collect();
        line.sort_by(|a, b| a.x.total_cmp(&b.x));
        // What stands from left to right on the paper.
        let mut row: Vec<&str> = Vec::new();
        let mut end = f64::NAN;
        for p in line {
            if p.x - end > p.size * 0.18 && row.last().is_some_and(|l| *l != " ") {
                row.push(" ");
            }
            row.extend(p.letters.iter().map(|s| s.as_str()));
            end = p.end;
        }
        if row.iter().filter(|s| rtl(s)).count() * 2 > row.iter().filter(|s| s.chars().any(char::is_alphabetic)).count() {
            row.reverse();
            turn(&mut row, |s| !rtl(s));
        } else {
            turn(&mut row, rtl);
        }
        row.iter().for_each(|s| base(s, out));
        out.push('\n');
        from = to;
    }
}

/// Turns around every stretch of letters for which `other` holds, with the spaces within it.
fn turn(row: &mut [&str], other: impl Fn(&str) -> bool) {
    let strong = |s: &str| s.chars().any(char::is_alphanumeric);
    let mut i = 0;
    while i < row.len() {
        if !(strong(row[i]) && other(row[i])) {
            i += 1;
            continue;
        }
        let (mut last, mut k) = (i, i);
        while k < row.len() && (!strong(row[k]) || other(row[k])) {
            if strong(row[k]) {
                last = k;
            }
            k += 1;
        }
        row[i..=last].reverse();
        i = last + 1;
    }
}

/// Adds a letter, without the shape Arabic letters have within a word.
fn base(s: &str, out: &mut String) {
    const FORMS: [(char, u32); 38] = [
        ('ء', 1), ('آ', 2), ('أ', 2), ('ؤ', 2), ('إ', 2), ('ئ', 4), ('ا', 2), ('ب', 4), ('ة', 2), ('ت', 4), ('ث', 4), ('ج', 4), ('ح', 4),
        ('خ', 4), ('د', 2), ('ذ', 2), ('ر', 2), ('ز', 2), ('س', 4), ('ش', 4), ('ص', 4), ('ض', 4), ('ط', 4), ('ظ', 4), ('ع', 4), ('غ', 4),
        ('ف', 4), ('ق', 4), ('ك', 4), ('ل', 4), ('م', 4), ('ن', 4), ('ه', 4), ('و', 2), ('ى', 2), ('ي', 4), ('آ', 2), ('أ', 2),
    ];
    for c in s.chars() {
        let n = c as u32;
        match n {
            0xfe80..=0xfef4 => {
                let mut left = n - 0xfe80;
                for (l, forms) in FORMS {
                    if left < forms {
                        out.push(l);
                        break;
                    }
                    left -= forms;
                }
            }
            0xfef5..=0xfefc => out.push_str(["لآ", "لأ", "لإ", "لا"][(n - 0xfef5) as usize / 2]),
            0xfbfc..=0xfbff => out.push('ي'),
            0xfb8e..=0xfb91 => out.push('ك'),
            0xfba6..=0xfba9 => out.push('ه'),
            0xfb00..=0xfb06 => out.push_str(["ff", "fi", "fl", "ffi", "ffl", "st", "st"][(n - 0xfb00) as usize]),
            _ => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple(code: &str) -> Vec<u8> {
        format!("%PDF-1.4\n1 0 obj <</Type/Catalog/Pages 2 0 R>> endobj\n2 0 obj <</Type/Pages/Kids[3 0 R]/Count 1>> endobj\n3 0 obj <</Type/Page/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>> endobj\n4 0 obj <</Length {}>> stream\n{code}\nendstream endobj\n5 0 obj <</Type/Font/Subtype/Type1>> endobj", code.len()).into_bytes()
    }

    #[test]
    fn words_and_lines() {
        let b = simple("BT /F1 10 Tf 10 100 Td (Hello \\(big\\)) Tj [(wo) 20 (rld) -600 (and) ] TJ 0 -12 Td <6d6f7265> Tj ET");
        assert_eq!(text(&b).unwrap(), "Hello (big)world and\nmore\n");
        assert_eq!(text(&simple("0 0 10 10 re f")), Err("No text in it, only pictures".into()));
    }

    #[test]
    fn letters_and_their_direction() {
        let m = map(b"2 beginbfchar <0003> <0628> <04> <00660069> endbfchar 1 beginbfrange <10> <12> <0041> endbfrange");
        assert_eq!((m[&3].as_str(), m[&4].as_str(), m[&0x12].as_str()), ("ب", "fi", "C"));
        // On paper, from the left: 5202 ماع in its final shapes
        let piece = |x: f64, s: &str| Piece { x, y: 0.0, end: x + s.chars().count() as f64, size: 1.0, letters: s.chars().map(String::from).collect() };
        let mut out = String::new();
        arrange(&[piece(6.0, "\u{fee1}\u{fe8e}\u{fecb}"), piece(0.0, "2025")], &mut out);
        assert_eq!(out, "عام 2025\n");
    }

    #[test]
    fn damage_is_never_fatal() {
        let whole = simple("BT /F1 10 Tf 10 100 Td [(some) -300 (text)] TJ (more) ' ET");
        for i in 0..whole.len() {
            let _ = text(&whole[..i]);
            let mut b = whole.clone();
            b[i] ^= 0x15;
            let _ = text(&b);
        }
    }

    /// A real one: UW_PDF=file, with the words it should have in UW_PDF_WORDS, split by "|".
    #[test]
    #[ignore]
    fn real_file() {
        let t = text(&std::fs::read(std::env::var("UW_PDF").unwrap()).unwrap()).unwrap();
        println!("{t}");
        for w in std::env::var("UW_PDF_WORDS").unwrap().split('|') {
            assert!(t.contains(w), "{w}");
        }
    }
}
