//! Shows what is in a file before it is restored: pictures, text, PDF and Office documents, and zip lists.
use crate::inside::Inside;
use crate::model::{Model, Row};
use crate::text::line;
use crate::theme::{pal, round, veil};
use crate::icons;
use crate::widgets::{body, button, primary, strong};
use eframe::egui::*;
use std::io::Read;
use std::sync::mpsc::{channel, Receiver, Sender};

const TEXT: u64 = 64 << 10;
const WHOLE: u64 = 48 << 20;
const LINES: usize = 400;

#[derive(Clone, Copy, PartialEq, Debug)]
enum How {
    Picture,
    Text,
    /// A zip whose parts hold the text, by the start of their names.
    Office(&'static str),
    Zip,
    Pdf,
}

fn how(ext: &str) -> Option<How> {
    Some(match ext.trim_start_matches('.') {
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" => How::Picture,
        "txt" | "md" | "log" | "csv" | "srt" | "svg" | "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "cs" | "java" | "go" | "php" | "html" | "htm" | "css" | "json"
        | "xml" | "toml" | "yaml" | "yml" | "sql" | "ini" | "bat" | "cmd" | "ps1" | "sh" => How::Text,
        "docx" => How::Office("word/document.xml"),
        "xlsx" => How::Office("xl/sharedStrings.xml"),
        "pptx" => How::Office("ppt/slides/slide"),
        "odt" | "ods" | "odp" => How::Office("content.xml"),
        "pdf" => How::Pdf,
        "zip" | "apk" | "jar" => How::Zip,
        _ => return None,
    })
}

enum Shown {
    Loading,
    Picture(TextureHandle),
    Text(Vec<String>),
    Nothing(String),
}

enum Made {
    Picture(ColorImage),
    Text(Vec<String>),
}

pub enum Source {
    Bytes(Result<Vec<u8>, String>),
    File(String),
}

pub struct Preview {
    of: Option<usize>,
    how: How,
    shown: Shown,
    /// Shown large, over the window.
    pub open: bool,
    ask: Sender<(usize, How, Source)>,
    answers: Receiver<(usize, Result<Made, String>)>,
}

impl Preview {
    pub fn new(ctx: &Context) -> Preview {
        let (ask, jobs) = channel::<(usize, How, Source)>();
        let (tell, answers) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            while let Ok(mut job) = jobs.recv() {
                // Only the latest choice matters.
                while let Ok(newer) = jobs.try_recv() {
                    job = newer;
                }
                let (id, how, source) = job;
                let bytes = match source {
                    Source::Bytes(b) => b,
                    Source::File(f) => read_file(&f, limit(how)),
                };
                // The contents may be damaged in any way, so nothing about them is trusted.
                let made = std::panic::catch_unwind(|| bytes.and_then(|b| make(how, &b))).unwrap_or_else(|_| Err("Too damaged to show".into()));
                if tell.send((id, made)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Preview { of: None, how: How::Text, shown: Shown::Loading, open: false, ask, answers }
    }

    /// Takes in what has arrived.
    pub fn poll(&mut self, m: &mut Model, ctx: &Context, inside: &mut Inside) {
        for (id, bytes) in std::mem::take(&mut m.contents) {
            inside.arrived(m, id, &bytes);
            if self.of == Some(id) {
                let _ = self.ask.send((id, self.how, Source::Bytes(bytes)));
            }
        }
        while let Ok((id, made)) = self.answers.try_recv() {
            if self.of == Some(id) {
                self.shown = match made {
                    Ok(Made::Picture(i)) => Shown::Picture(ctx.load_texture("preview", i, TextureOptions::LINEAR)),
                    Ok(Made::Text(t)) if t.iter().all(|l| l.trim().is_empty()) => Shown::Nothing("No text in it".into()),
                    Ok(Made::Text(t)) => Shown::Text(t),
                    Err(e) => Shown::Nothing(e),
                };
            }
        }
    }

    fn choose(&mut self, row: &Row, m: &Model) {
        if self.of == Some(row.id) {
            return;
        }
        self.of = Some(row.id);
        self.shown = Shown::Loading;
        let Some(how) = how(row.ext()) else {
            self.shown = Shown::Nothing("No preview for this type".into());
            return;
        };
        self.how = how;
        if row.est.percent == 0 {
            self.shown = Shown::Nothing("Nothing left to show".into());
        } else if how != How::Text && row.size.is_some_and(|s| s > WHOLE) {
            self.shown = Shown::Nothing("Too large for a preview".into());
        } else if let Some(s) = row.source() {
            let _ = self.ask.send((row.id, how, Source::File(s.into())));
        } else if !m.read(row, limit(how)) {
            self.shown = Shown::Nothing("This drive is not being watched".into());
        }
    }

    /// Draws into `tile`. Returns false if there is nothing to see, so an icon can stand there.
    pub fn show(&mut self, ui: &mut Ui, tile: Rect, row: &Row, m: &Model) -> bool {
        self.choose(row, m);
        let p = ui.painter().with_clip_rect(tile.shrink(1.0));
        match &self.shown {
            Shown::Loading => {
                ui.put(Rect::from_center_size(tile.center(), vec2(18.0, 18.0)), Spinner::new().size(18.0).color(pal().accent));
                return true;
            }
            Shown::Nothing(why) => {
                p.text(pos2(tile.center().x, tile.bottom() - 16.0), Align2::CENTER_CENTER, why, body(11.5), pal().dim);
                return false;
            }
            Shown::Picture(t) => {
                Image::new(t).corner_radius(5.0).paint_at(ui, fit(t.size_vec2(), tile.shrink(6.0)));
            }
            Shown::Text(lines) => {
                for (i, l) in lines.iter().take((tile.height() / 15.0) as usize).enumerate() {
                    line(&p, pos2(tile.left() + 10.0, tile.top() + 15.0 + i as f32 * 15.0), tile.width() - 20.0, l, body(11.5), pal().soft);
                }
            }
        }
        let resp = ui.interact(tile, Id::unique("preview"), Sense::click());
        if resp.hovered() {
            p.rect_stroke(tile, round(8.0), Stroke::new(1.0, pal().accent.gamma_multiply(0.6)), StrokeKind::Inside);
        }
        if resp.on_hover_cursor(CursorIcon::ZoomIn).clicked() {
            self.open = true;
        }
        true
    }

    /// The file shown large, while that is open. Returns true when it should be restored.
    #[allow(clippy::too_many_arguments)]
    pub fn large(&mut self, ctx: &Context, row: &Row, m: &Model, kind: &crate::icons::Shown, own: bool, (size, note, color): (&str, &str, Color32), can: bool) -> bool {
        if !self.open {
            return false;
        }
        self.choose(row, m);
        let window = ctx.content_rect().size();
        let room = (window - vec2(110.0, 70.0)).min(vec2(1100.0, 860.0));
        // Pictures decide the size of the window around them.
        let area = match &self.shown {
            Shown::Picture(t) => fit(t.size_vec2(), Rect::from_min_size(Pos2::ZERO, room - vec2(24.0, 118.0))).size().max(vec2(460.0, 200.0)),
            Shown::Text(_) => vec2(room.x.min(780.0), room.y - 118.0),
            _ => vec2(520.0, 270.0),
        };
        let mut restore = false;
        let shown = Modal::new(Id::unique("quick look")).show(ctx, |ui| {
            let (all, _) = ui.allocate_exact_size(area + vec2(12.0, 104.0), Sense::hover());
            let p = ui.painter().clone();
            let (x, y) = (all.left() + 6.0, all.top() + 18.0);
            kind.paint(ui, pos2(x + 13.0, y), 24.0, own);
            let facts = if size.is_empty() { note.to_string() } else { format!("{size}  ·  {note}") };
            line(&p, pos2(x + 36.0, y - 9.0), area.x - 80.0, row.name(), strong(14.5), pal().text);
            line(&p, pos2(x + 36.0, y + 10.0), area.x - 80.0, &facts, body(12.0), color);
            let close = Rect::from_center_size(pos2(all.right() - 16.0, y), vec2(28.0, 28.0));
            let closed = button(ui, close, "close look", &icons::CLOSE, "", true, pal().soft).clicked();

            let view = Rect::from_min_size(pos2(x, all.top() + 46.0), area);
            p.rect_filled(view, round(10.0), veil(9));
            match &self.shown {
                Shown::Picture(t) => Image::new(t).corner_radius(round(8.0)).paint_at(ui, fit(t.size_vec2(), view)),
                Shown::Text(lines) => {
                    ui.scope_builder(UiBuilder::new().max_rect(view.shrink2(vec2(16.0, 12.0))), |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ScrollArea::vertical().id_salt(("look", row.id)).auto_shrink(false).show_rows(ui, 20.0, lines.len(), |ui, rows| {
                            for l in &lines[rows] {
                                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                                line(ui.painter(), r.left_center(), r.width() - 8.0, l, body(13.0), pal().text);
                            }
                        });
                    });
                }
                Shown::Loading => _ = ui.put(Rect::from_center_size(view.center(), Vec2::splat(26.0)), Spinner::new().size(26.0).color(pal().accent)),
                Shown::Nothing(why) => {
                    kind.paint(ui, view.center() - vec2(0.0, 24.0), 72.0, own);
                    p.text(view.center() + vec2(0.0, 42.0), Align2::CENTER_CENTER, why, body(13.0), pal().soft);
                }
            }
            let cy = all.bottom() - 21.0;
            line(&p, pos2(x + 2.0, cy), area.x - 150.0, "Space closes   ·   Up and Down for the next file", body(12.0), pal().dim);
            let go = Rect::from_min_size(pos2(all.right() - 118.0, cy - 17.0), vec2(112.0, 34.0));
            restore = primary(ui, go, "Restore", &icons::RESTORE, can).clicked();
            closed
        });
        if shown.inner || restore || shown.should_close() {
            self.open = false;
        }
        restore
    }
}

/// As large as fits, but never larger than twice its size.
fn fit(size: Vec2, room: Rect) -> Rect {
    let scale = (room.width() / size.x).min(room.height() / size.y).min(2.0);
    Rect::from_center_size(room.center(), size * scale)
}

fn limit(how: How) -> u64 {
    if how == How::Text { TEXT } else { WHOLE }
}

pub fn read_file(path: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut b = Vec::new();
    let long = if path.starts_with("\\\\?\\") { path.to_string() } else { format!("\\\\?\\{path}") };
    let f = std::fs::File::open(long).map_err(|e| e.to_string())?;
    f.take(limit).read_to_end(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}

/// Whether there is text in this kind of file that can be searched.
pub fn can_read(ext: &str) -> bool {
    matches!(how(ext), Some(How::Text | How::Office(_) | How::Pdf))
}

/// All text of a document, if that is what it still is.
pub fn words(ext: &str, b: &[u8]) -> Option<String> {
    match how(ext)? {
        How::Text => readable(b).ok(),
        How::Office(part) => office(part, b).ok(),
        How::Pdf => crate::pdf::text(b).ok(),
        _ => None,
    }
}

fn readable(b: &[u8]) -> Result<String, String> {
    let text = decode(b);
    // A few odd characters are normal in text. Many mean that it is something else.
    let odd = text.chars().take(4000).filter(|c| *c == '\u{fffd}' || (c.is_control() && !c.is_whitespace())).count();
    if odd * 10 > text.chars().take(4000).count() {
        return Err("It is no longer text".into());
    }
    Ok(text)
}

fn office(part: &str, b: &[u8]) -> Result<String, String> {
    let mut found: Vec<Part> = parts(b).ok_or("Its contents are damaged")?.into_iter().filter(|p| p.name.starts_with(part)).collect();
    found.sort_by_key(|p| (p.name.len(), p.name.clone())); // slide2 before slide10
    let mut text = String::new();
    for p in found.iter().take(40) {
        text += &plain(&String::from_utf8_lossy(&unpack(b, p).ok_or("Its contents are damaged")?));
    }
    Ok(text)
}

fn make(how: How, b: &[u8]) -> Result<Made, String> {
    match how {
        How::Picture => {
            let damaged = |_| "The picture is too damaged to show".to_string();
            let mut r = image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().map_err(|e| e.to_string())?;
            let mut limits = image::Limits::default();
            (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(20_000), Some(20_000), Some(600 << 20));
            r.limits(limits);
            let mut d = r.into_decoder().map_err(damaged)?;
            // Phones store pictures lying down, with a note of which way is up.
            let turn = image::ImageDecoder::orientation(&mut d).unwrap_or(image::metadata::Orientation::NoTransforms);
            let mut i = image::DynamicImage::from_decoder(d).map_err(damaged)?;
            if i.width().max(i.height()) > 1600 {
                i = i.thumbnail(1600, 1600);
            }
            i.apply_orientation(turn);
            let i = i.into_rgba8();
            Ok(Made::Picture(ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i)))
        }
        How::Text => Ok(Made::Text(lines(&readable(b)?))),
        How::Zip => {
            let names: Vec<String> = parts(b).ok_or("The list of its files is gone")?.into_iter().map(|p| p.name).take(LINES).collect();
            Ok(Made::Text(names))
        }
        How::Office(part) => Ok(Made::Text(lines(&office(part, b)?))),
        How::Pdf => Ok(Made::Text(lines(&crate::pdf::text(b)?))),
    }
}

fn lines(text: &str) -> Vec<String> {
    text.lines().take(LINES).map(|l| l.replace('\t', "    ").chars().filter(|c| !c.is_control()).take(300).collect()).collect()
}

fn decode(b: &[u8]) -> String {
    let wide = |f: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b[2..].chunks_exact(2).map(|c| f([c[0], c[1]])).collect::<Vec<_>>());
    match b {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => match std::str::from_utf8(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b)) {
            Ok(s) => s.into(),
            // Cut in the middle of a letter
            Err(e) if e.error_len().is_none() => String::from_utf8_lossy(&b[..e.valid_up_to()]).into(),
            Err(_) => crate::sys::from_ansi(b),
        },
    }
}

/// The text of an Office document's XML, one paragraph or cell to a line.
fn plain(xml: &str) -> String {
    let mut out = String::new();
    for piece in xml.split('<').skip(1) {
        let Some((tag, text)) = piece.split_once('>') else { continue };
        if matches!(tag, "/w:p" | "/a:p" | "/si" | "/text:p" | "/text:h") {
            out.push('\n');
        } else if tag.starts_with("w:tab/") {
            out.push(' ');
        }
        if !tag.starts_with('?') {
            out += text;
        }
    }
    for (a, b) in [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")] {
        out = out.replace(a, b);
    }
    out
}

struct Part {
    name: String,
    packed: bool,
    len: usize,
    at: usize,
}

/// A zip's own list of what is in it.
fn parts(b: &[u8]) -> Option<Vec<Part>> {
    let u16_at = |o: usize| Some(u16::from_le_bytes(b.get(o..o.checked_add(2)?)?.try_into().unwrap()) as usize);
    let u32_at = |o: usize| Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().unwrap()) as usize);
    let end = b.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let (count, mut at) = (u16_at(end + 10)?, u32_at(end + 16)?);
    let mut out = Vec::new();
    for _ in 0..count {
        if b.get(at..at.checked_add(4)?)? != b"PK\x01\x02" {
            return None;
        }
        let n = u16_at(at + 28)?;
        let name = String::from_utf8_lossy(b.get(at + 46..at + 46 + n)?).into_owned();
        out.push(Part { name, packed: u16_at(at + 10)? == 8, len: u32_at(at + 20)?, at: u32_at(at + 42)? });
        at += 46 + n + u16_at(at + 30)? + u16_at(at + 32)?;
    }
    Some(out)
}

fn unpack(b: &[u8], p: &Part) -> Option<Vec<u8>> {
    let h = b.get(p.at..)?;
    let n = |o: usize| Some(u16::from_le_bytes(h.get(o..o + 2)?.try_into().unwrap()) as usize);
    let data = h.get(30 + n(26)? + n(28)?..)?;
    let data = &data[..p.len.min(data.len())];
    if !p.packed {
        return Some(data.to_vec());
    }
    // Longer than this is cut, not refused.
    Some(miniz_oxide::inflate::decompress_to_vec_with_limit(data, 4 << 20).unwrap_or_else(|e| e.output)).filter(|o| !o.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(m: Result<Made, String>) -> Vec<String> {
        match m {
            Ok(Made::Text(t)) => t,
            Ok(_) => panic!("a picture"),
            Err(e) => panic!("{e}"),
        }
    }

    fn zip(name: &str, data: &[u8]) -> Vec<u8> {
        let packed = miniz_oxide::deflate::compress_to_vec(data, 6);
        let n = (name.len() as u16).to_le_bytes();
        let len = (packed.len() as u32).to_le_bytes();
        let mut b = [b"PK\x03\x04".as_slice(), &[0; 22], &n, &[0; 2], name.as_bytes(), &packed].concat();
        let start = (b.len() as u32).to_le_bytes();
        b.extend([b"PK\x01\x02".as_slice(), &[0; 6], &[8, 0], &[0; 8], &len, &[0; 4], &n, &[0; 16], name.as_bytes()].concat());
        b.extend([b"PK\x05\x06".as_slice(), &[0; 6], &[1, 0], &[0; 4], &start, &[0; 2]].concat());
        b
    }

    #[test]
    fn office_text_and_zip_lists() {
        let xml = "<?xml?><w:p><w:r><w:t>أهلا &amp; سهلا</w:t></w:r></w:p><w:p><w:t>two</w:t></w:p>";
        let b = zip("word/document.xml", xml.as_bytes());
        assert_eq!(text(make(How::Office("word/document.xml"), &b)), ["أهلا & سهلا", "two"]);
        assert_eq!(text(make(How::Zip, &b)), ["word/document.xml"]);
    }

    #[test]
    fn damage_is_never_fatal() {
        let whole = zip("word/document.xml", b"<w:p>some text that is long enough to be packed, long enough</w:p>");
        for how in [How::Picture, How::Text, How::Zip, How::Office("word/")] {
            for cut in 0..whole.len() {
                let _ = make(how, &whole[..cut]);
                let mut b = whole.clone();
                b[cut] ^= 0xff;
                let _ = make(how, &b);
            }
        }
        assert!(make(How::Text, &[1; 500]).is_err());
    }

    #[test]
    fn text_in_several_encodings() {
        assert_eq!(decode("\u{feff}مرحبا".as_bytes()), "مرحبا");
        assert_eq!(decode(&"مرحبا".as_bytes()[..9]), "مرحب");
        let wide: Vec<u8> = "\u{feff}abc".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode(&wide), "abc");
    }
}
