//! One-line text with correct Arabic. egui joins Arabic letters but gives a whole line one
//! direction, so "ملف.docx" comes out as "xcod". Here each direction is laid out on its own.
use eframe::egui::{pos2, Color32, FontFamily, FontId, Galley, Painter, Pos2};
use std::sync::Arc;
use unicode_bidi::{bidi_class, BidiClass, BidiInfo, Level};

/// The variant of a font family that starts with a font that has Arabic letters. Otherwise the
/// spaces come from another font than the letters, which splits the text and reorders its words.
pub fn arabic(f: &FontFamily) -> FontFamily {
    FontFamily::Name(format!("{f} arabic").into())
}

fn has_rtl(s: &str) -> bool {
    s.chars().any(|c| matches!(bidi_class(c), BidiClass::R | BidiClass::AL))
}

fn mirror(c: char) -> char {
    match c {
        '(' => ')', ')' => '(', '[' => ']', ']' => '[', '{' => '}', '}' => '{', '<' => '>', '>' => '<',
        c => c,
    }
}

/// Splits into single-direction pieces, in the order they appear on screen from left to right.
pub fn visual_pieces(text: &str) -> Vec<String> {
    if text.is_ascii() {
        return vec![text.to_string()];
    }
    let info = BidiInfo::new(text, Some(Level::ltr()));
    let mut out = Vec::new();
    for p in &info.paragraphs {
        let (levels, runs) = info.visual_runs(p, p.range.clone());
        for r in runs {
            let s = &text[r.clone()];
            // The shaper reverses a run only if it finds Arabic or Hebrew letters in it.
            out.push(if levels[r.start].is_rtl() && !has_rtl(s) { s.chars().rev().map(mirror).collect() } else { s.to_string() });
        }
    }
    out
}

fn layout(p: &Painter, text: &str, font: &FontId, color: Color32) -> (Vec<Arc<Galley>>, f32) {
    let g: Vec<_> = visual_pieces(text)
        .into_iter()
        .map(|s| {
            let family = if has_rtl(&s) { arabic(&font.family) } else { font.family.clone() };
            p.layout_no_wrap(s, FontId::new(font.size, family), color)
        })
        .collect();
    let w = g.iter().map(|g| g.size().x).sum();
    (g, w)
}

pub fn width(p: &Painter, text: &str, font: &FontId) -> f32 {
    layout(p, text, font, Color32::WHITE).1
}

/// Shortens in the middle, so both the start and the extension stay readable.
fn elide(chars: &[char], keep: usize) -> String {
    let tail = keep * 2 / 5;
    chars[..keep - tail].iter().chain(&['…']).chain(&chars[chars.len() - tail..]).collect()
}

/// Draws `text` vertically centred on `at`, cut to `max` wide. Returns the width used.
pub fn line(p: &Painter, at: Pos2, max: f32, text: &str, font: FontId, color: Color32) -> f32 {
    let (mut g, mut w) = layout(p, text, &font, color);
    if w > max {
        let chars: Vec<char> = text.chars().collect();
        let (mut lo, mut hi) = (0, chars.len().saturating_sub(1).min(400));
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            if layout(p, &elide(&chars, mid), &font, color).1 <= max { lo = mid } else { hi = mid - 1 }
        }
        (g, w) = layout(p, &elide(&chars, lo), &font, color);
    }
    let mut x = at.x;
    for g in g {
        let s = g.size();
        p.galley(pos2(x, at.y - s.y / 2.0), g, color);
        x += s.x;
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extension_stays_after_an_arabic_name() {
        assert_eq!(visual_pieces("ملف مهم.docx"), ["ملف مهم", ".docx"]);
        assert_eq!(visual_pieces("report عربي mixed.txt"), ["report ", "عربي", " mixed.txt"]);
        assert_eq!(visual_pieces("plain.txt"), ["plain.txt"]);
    }
    #[test]
    fn numbers_inside_arabic_go_to_the_left() {
        assert_eq!(visual_pieces("صور 2026 العيد"), [" العيد", "2026", "صور "]);
    }
    #[test]
    fn elision_keeps_both_ends() {
        let c: Vec<char> = "abcdefghij.txt".chars().collect();
        assert_eq!(elide(&c, 10), "abcdef….txt");
    }
}
