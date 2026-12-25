//! How it works: at the very first start a choice of look, then three pages: getting a file back, which files can come back, and the folders to
//! protect, which can be chosen right there.
use crate::icons::{self, Icon};
use crate::prefs::Theme;
use crate::text::{line, width};
use crate::theme::{pal, round, veil};
use crate::widgets::*;
use eframe::egui::*;

/// An icon, its colour, and what there is to say about a protected folder.
pub type State = (&'static Icon, Color32, String);

pub enum Say {
    Nothing,
    Close,
    /// Choose a folder to protect. This stays open.
    Add,
    Remove(String),
    /// Whether to start with Windows.
    Start(bool),
}

pub struct Intro {
    page: usize,
    /// The look is asked for once. After that it is in Settings.
    first: usize,
}

const PAGES: [(&str, &str); 4] = [
    ("Choose your look", "Click one to try it. You can change it at any time in Settings."),
    ("Get a deleted file back", "For files deleted with Shift+Delete, or emptied from the Recycle Bin."),
    ("Protect a folder, and its files come back", "Protection covers what you delete from then on, so set it up early."),
    ("Choose folders to protect", "Needed on an SSD, useful on a hard disk too. Deleted files are kept for you to restore."),
];

impl Intro {
    pub fn new(ask_look: bool) -> Intro {
        let first = if ask_look { 0 } else { 1 };
        Intro { page: first, first }
    }

    /// `drives`: whether each one is an SSD, if known.
    pub fn show(&mut self, ctx: &Context, drives: &[(char, Option<bool>)], folders: &[(String, State)], theme: &mut Theme, start: Option<bool>, updates: &mut bool) -> Say {
        let mut say = Say::Nothing;
        let frame = Frame::new().fill(pal().card).corner_radius(round(18.0)).inner_margin(0.0);
        let m = Modal::new(Id::unique("introduction")).frame(frame).backdrop_color(Color32::from_black_alpha(if pal().light { 90 } else { 170 })).show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(660.0, 430.0), Sense::hover());
            let p = ui.painter().clone();
            let inner = r.shrink2(vec2(30.0, 0.0));
            let (title, about) = PAGES[self.page];
            line(&p, pos2(inner.left(), r.top() + 40.0), inner.width() - 40.0, title, strong(22.0), pal().text);
            line(&p, pos2(inner.left(), r.top() + 68.0), inner.width(), about, body(14.0), pal().soft);
            let x = Rect::from_center_size(pos2(r.right() - 30.0, r.top() + 30.0), Vec2::splat(30.0));
            if button(ui, x, "close introduction", &icons::CLOSE, "", true, pal().dim).clicked() {
                say = Say::Close;
            }

            let area = Rect::from_min_max(pos2(inner.left(), r.top() + 92.0), pos2(inner.right(), r.bottom() - 76.0));
            match self.page {
                0 => {
                    let r = area.shrink2(vec2(4.0, 14.0));
                    ui.scope_builder(UiBuilder::new().max_rect(r), |ui| crate::ui::themes(ui, theme));
                }
                1 => steps(ui, &p, area),
                2 => places(ui, &p, area, drives),
                _ => {
                    if let Some(s) = protect(ui, &p, area, folders, start, updates) {
                        say = s;
                    }
                }
            }

            let cy = r.bottom() - 38.0;
            let last = self.page + 1 == PAGES.len();
            line(&p, pos2(inner.left(), cy), 80.0, &format!("{} of {}", self.page + 1 - self.first, PAGES.len() - self.first), body(13.0), pal().dim);
            let (label, icon) = if last { ("Close", &icons::CHECK) } else { ("Next", &icons::RIGHT) };
            let go = Rect::from_min_size(pos2(inner.right() - 116.0, cy - 18.0), vec2(116.0, 36.0));
            let on = primary(ui, go, label, icon, true).clicked();
            let mut back = false;
            if self.page > self.first {
                let w = width(&p, "Back", &body(13.5)) + 32.0;
                let b = Rect::from_min_size(pos2(go.left() - 8.0 - w, cy - 18.0), vec2(w, 36.0));
                let resp = ui.interact(b, Id::unique("back"), Sense::click());
                p.rect_filled(b, round(10.0), veil(if resp.hovered() { 24 } else { 10 }));
                line(&p, pos2(b.left() + 16.0, cy), w, "Back", body(13.5), pal().text);
                back = resp.clicked();
            }
            let (right, left) = ui.input(|i| (i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::Enter), i.key_pressed(Key::ArrowLeft)));
            if on && last {
                say = Say::Close;
            } else if (on || right) && !last {
                self.page += 1;
            } else if (back || left) && self.page > self.first {
                self.page -= 1;
            }
        });
        // A click beside it is too easily made by accident.
        if m.is_top_modal && ctx.input(|i| i.key_pressed(Key::Escape)) {
            say = Say::Close;
        }
        say
    }
}

/// Text over several lines. Returns where it ends.
fn paragraph(p: &Painter, at: Pos2, w: f32, text: &str, size: f32) -> f32 {
    let mut job = text::LayoutJob::simple(text.into(), body(size), pal().soft, w);
    job.sections[0].format.line_height = Some(size * 1.45);
    let g = p.layout_job(job);
    let end = at.y + g.size().y;
    p.galley(at, g, pal().soft);
    end
}

/// Find, check, restore, each with a piece of the real window.
fn steps(ui: &Ui, p: &Painter, r: Rect) {
    const STEPS: [(&str, &str); 3] = [
        ("1.  Find it", "Open Deleted files and click the file. You can search by name."),
        ("2.  Check it", "The percentage is its chance of coming back. Press Space to look inside."),
        ("3.  Restore it", "Press Restore. If asked where to save it, pick a different drive."),
    ];
    let w = (r.width() - 24.0) / 3.0;
    for (i, (title, text)) in STEPS.into_iter().enumerate() {
        let c = Rect::from_min_size(r.min + vec2((w + 12.0) * i as f32, 0.0), vec2(w, r.height()));
        p.rect_filled(c, round(14.0), veil(9));
        let art = Rect::from_min_size(c.min + vec2(12.0, 12.0), vec2(w - 24.0, 96.0));
        p.rect_filled(art, round(10.0), pal().accent.gamma_multiply(0.12));
        let m = art.center();
        match i {
            0 => {
                for (n, name) in ["report.docx", "photo.jpg"].into_iter().enumerate() {
                    let b = Rect::from_center_size(m + vec2(0.0, -17.0 + 34.0 * n as f32), vec2(art.width() - 24.0, 29.0));
                    p.rect_filled(b, round(7.0), if n == 1 { pal().accent.gamma_multiply(0.3) } else { veil(12) });
                    [&icons::DOCUMENT, &icons::IMAGE][n].paint(ui, pos2(b.left() + 17.0, b.center().y), 15.0, pal().text);
                    line(p, pos2(b.left() + 32.0, b.center().y), b.width() - 36.0, name, body(12.5), pal().text);
                }
            }
            1 => {
                p.text(m - vec2(0.0, 14.0), Align2::CENTER_CENTER, "90%", strong(28.0), pal().good);
                let b = Rect::from_center_size(m + vec2(0.0, 23.0), vec2(96.0, 24.0));
                p.rect_filled(b, round(6.0), veil(24));
                p.text(b.center(), Align2::CENTER_CENTER, "Space", strong(12.0), pal().text);
            }
            _ => {
                let b = Rect::from_center_size(m, vec2(118.0, 36.0));
                p.rect_filled(b, round(10.0), pal().accent);
                icons::RESTORE.paint(ui, pos2(b.left() + 24.0, m.y), 16.0, pal().ink);
                line(p, pos2(b.left() + 40.0, m.y), 76.0, "Restore", strong(13.5), pal().ink);
            }
        }
        line(p, pos2(c.left() + 16.0, art.bottom() + 26.0), w - 32.0, title, strong(15.5), pal().text);
        paragraph(p, pos2(c.left() + 16.0, art.bottom() + 44.0), w - 28.0, text, 13.5);
    }
}

/// Both kinds of drive, without and with protection.
fn places(ui: &Ui, p: &Painter, r: Rect, drives: &[(char, Option<bool>)]) {
    let yours = |ssd: bool| {
        let d: Vec<String> = drives.iter().filter(|d| d.1 == Some(ssd)).map(|d| format!("{}:", d.0)).collect();
        if d.is_empty() { "You have none".into() } else { format!("Yours: {}", d.join(" ")) }
    };
    let (first, gap, top) = (134.0, 10.0, 30.0);
    let w = (r.width() - first - 2.0 * gap) / 2.0;
    let left = |col: usize| r.left() + first + gap + (w + gap) * col as f32;
    line(p, pos2(left(0) + 14.0, r.top() + 13.0), w, "Not protected", strong(13.5), pal().soft);
    icons::SHIELD.paint(ui, pos2(left(1) + 22.0, r.top() + 13.0), 16.0, pal().good);
    line(p, pos2(left(1) + 36.0, r.top() + 13.0), w, "In a protected folder", strong(13.5), pal().good);
    let rows = [
        ("Hard disk", "HDD", yours(false), "Maybe", pal().fair, "Only until something new is saved over it.", "Useful here too: nothing can be saved over it, so no hurry."),
        ("SSD", "", yours(true), "Almost never", pal().poor, "The SSD erases it by itself, often within seconds.", "This is the solution for an SSD: it cannot erase the file."),
    ];
    let h = (r.height() - top - gap) / 2.0;
    for (i, (name, short, yours, answer, color, why, solved)) in rows.into_iter().enumerate() {
        let y = r.top() + top + (h + gap) * i as f32;
        icons::DRIVE.paint(ui, pos2(r.left() + 14.0, y + 26.0), 20.0, pal().soft);
        let end = line(p, pos2(r.left() + 32.0, y + 26.0), 90.0, name, strong(15.0), pal().text);
        line(p, pos2(r.left() + 38.0 + end, y + 26.0), 40.0, short, body(12.0), pal().dim);
        line(p, pos2(r.left() + 4.0, y + 52.0), first, &yours, body(12.5), pal().dim);
        for (col, answer, color, why) in [(0, answer, color, why), (1, "Yes, complete", pal().good, solved)] {
            let c = Rect::from_min_size(pos2(left(col), y), vec2(w, h));
            p.rect_filled(c, round(14.0), if col == 1 { color.gamma_multiply(0.13) } else { veil(9) });
            if col == 1 {
                p.rect_stroke(c, round(14.0), Stroke::new(1.5, color.gamma_multiply(0.55)), StrokeKind::Inside);
            }
            let icon = if col == 1 { &icons::DONE } else { &icons::WARN };
            icon.paint(ui, pos2(c.left() + 23.0, y + 25.0), 18.0, color);
            line(p, pos2(c.left() + 40.0, y + 25.0), w - 50.0, answer, strong(16.0), color);
            paragraph(p, pos2(c.left() + 14.0, y + 43.0), w - 26.0, why, 13.0);
        }
    }
}

/// The protected folders, to add to and take from.
fn protect(ui: &mut Ui, p: &Painter, r: Rect, folders: &[(String, State)], start: Option<bool>, updates: &mut bool) -> Option<Say> {
    let mut say = None;
    p.rect_filled(r, round(14.0), veil(9));
    let add = Rect::from_min_size(r.min + vec2(12.0, 12.0), vec2(r.width() - 24.0, 40.0));
    p.rect_filled(add, round(10.0), pal().accent.gamma_multiply(0.18));
    if button(ui, add, "introduction add", &icons::FOLDER_IN, "Add folder", true, pal().accent).clicked() {
        say = Some(Say::Add);
    }
    let note = r.bottom() - 38.0;
    line(p, pos2(r.left() + 16.0, note + 20.0), r.width() - 32.0, "Deleted files still take up space, so a mistake can be undone. To free it, delete them in Protected.", body(12.5), pal().dim);
    line(p, pos2(r.left() + 16.0, note - 8.0), r.width() - 90.0, "Start with Windows, so that they are always protected", strong(13.5), pal().text);
    if let Some(now) = start {
        let mut on = now;
        switch(ui, Rect::from_center_size(pos2(r.center().x, note - 8.0), vec2(r.width() - 24.0, 24.0)), &mut on, "introduction start");
        if on != now {
            say = Some(Say::Start(on));
        }
    }
    line(p, pos2(r.left() + 16.0, note - 36.0), r.width() - 90.0, "Check for updates once a day", strong(13.5), pal().text);
    switch(ui, Rect::from_center_size(pos2(r.center().x, note - 36.0), vec2(r.width() - 24.0, 24.0)), updates, "introduction updates");
    let list = Rect::from_min_max(pos2(add.left(), add.bottom() + 8.0), pos2(add.right(), note - 54.0));
    if folders.is_empty() {
        p.text(list.center(), Align2::CENTER_CENTER, "No folders yet. Good ones to start with: Documents, Pictures, your work.", body(13.5), pal().soft);
        return say;
    }
    ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
        ScrollArea::vertical().id_salt("introduction folders").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            for (f, (icon, color, text)) in folders {
                let (b, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
                let b = b.shrink2(vec2(0.0, 2.0));
                let p = ui.painter().clone();
                p.rect_filled(b, round(8.0), veil(10));
                let cy = b.center().y;
                icon.paint(ui, pos2(b.left() + 18.0, cy), 16.0, *color);
                let w = width(&p, text, &body(12.5)).min(b.width() * 0.5);
                line(&p, pos2(b.left() + 36.0, cy), b.width() - w - 92.0, f, body(13.0), pal().text);
                line(&p, pos2(b.right() - 38.0 - w, cy), w + 1.0, text, body(12.5), *color);
                let x = Rect::from_center_size(pos2(b.right() - 18.0, cy), Vec2::splat(24.0));
                if tip(button(ui, x, &format!("introduction remove {f}"), &icons::CLOSE, "", true, pal().dim), "Stop protecting").clicked() {
                    say = Some(Say::Remove(f.clone()));
                }
            }
        });
    });
    say
}
