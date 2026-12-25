//! The first page: a card for every other page, each with what is going on there.
use super::*;
use crate::mascot::{self, Mascot};

#[derive(Clone, Copy)]
enum Go {
    To(View),
    Settings,
}

struct Card {
    go: Go,
    icon: &'static Icon,
    color: Color32,
    name: &'static str,
    about: &'static str,
    /// What is going on there, and its colour.
    now: (String, Color32),
}

fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

const CARDS_GAP: f32 = 12.0;

impl App {
    pub(super) fn home(&mut self, ui: &mut Ui, r: Rect, list: &List) {
        let p = ui.painter().clone();
        // In a large window everything stays together in the middle.
        let r = Rect::from_center_size(r.center(), vec2(r.width().min(1180.0), r.height().min(740.0)));
        let columns = if r.width() > 640.0 { 3 } else { 2 };
        let cards = self.cards(list);
        let rows = cards.len().div_ceil(columns) as f32;
        let foot = 30.0;
        let mut h = ((r.height() * 0.42 - CARDS_GAP * (rows - 1.0)) / rows).clamp(60.0, 122.0);
        let below = CARDS_GAP + rows * h + (rows - 1.0) * CARDS_GAP + foot;
        let mut hero_box = r.with_max_y(r.bottom() - below);
        if hero_box.height() < 90.0 {
            // No room for the picture, so the cards have it all.
            hero_box.max.y = r.top() - CARDS_GAP;
            h = ((r.height() - foot - CARDS_GAP * (rows - 1.0)) / rows).clamp(60.0, 122.0);
        } else {
            if hero(ui, hero_box, &mut self.mascot) {
                self.lost = Some(Default::default());
            }
        }

        let w = (r.width() - CARDS_GAP * (columns - 1) as f32) / columns as f32;
        for (i, c) in cards.into_iter().enumerate() {
            let at = pos2(r.left() + (w + CARDS_GAP) * (i % columns) as f32, hero_box.bottom() + CARDS_GAP + (h + CARDS_GAP) * (i / columns) as f32);
            if card(ui, Rect::from_min_size(at, vec2(w, h)), &c) {
                match c.go {
                    Go::To(v) => {
                        self.end_quest();
                        (self.m.view, self.m.good, self.m.kind) = (v, false, None);
                        self.m.selected.clear();
                    }
                    Go::Settings => self.settings = true,
                }
            }
        }

        // Which drives are being looked after.
        let (ok, bad): (Vec<_>, Vec<_>) = self.m.drives.iter().partition(|d| !matches!(d.1.state, Some(Err(_))));
        let names = |d: &[(&char, &crate::model::Drive)]| d.iter().map(|d| format!("{}:", d.0)).collect::<Vec<_>>().join("  ");
        let (text, c) = match () {
            _ if !bad.is_empty() => (format!("Not being watched:  {}", names(&bad)), pal().poor),
            _ if ok.iter().any(|d| d.1.state.is_none()) => ("Looking through your drives".into(), pal().fair),
            _ => (format!("Watching for deleted files on  {}", names(&ok)), pal().good),
        };
        let w = width(&p, &text, &body(12.5)) + 14.0;
        let at = pos2(r.center().x - w / 2.0, r.bottom() - 10.0);
        p.circle_filled(at + vec2(3.0, 0.0), 3.5, c);
        line(&p, at + vec2(14.0, 0.0), w, &text, body(12.5), pal().dim);
    }

    fn cards(&self, list: &List) -> [Card; 6] {
        let n = |v: View| list.views[View::ALL.iter().position(|x| *x == v).unwrap()];
        let states: Vec<_> = self.m.prefs.protect.iter().map(|f| guard_state(&self.m, f)).collect();
        // Trouble with any folder comes first.
        let guard = match states.iter().find(|s| s.1 == pal().poor || s.1 == pal().fair) {
            Some(s) => (s.2.clone(), s.1),
            None if states.is_empty() => ("No folders yet".into(), pal().fair),
            None => (format!("{} protected", count(states.len(), "folder")), pal().good),
        };
        let some = |n: usize, one: &str, none: &str| if n > 0 { (count(n, one), pal().soft) } else { (none.to_string(), pal().dim) };
        let c = |r, g, b| theme::tone(Color32::from_rgb(r, g, b));
        let page = |v: View, color, about, now| {
            let (name, icon) = view_name(v);
            Card { go: Go::To(v), icon, color, name, about, now }
        };
        [
            page(View::Deleted, pal().accent, "Bring back lost files", if list.good > 0 { (format!("{} can likely come back", list.good), pal().good) } else { ("Nothing likely right now".into(), pal().dim) }),
            page(View::Deep, c(176, 142, 250), "Older files, USB and cards", some(n(View::Deep), "file", "Searches a whole drive")),
            page(View::Bin, c(240, 158, 104), "Undo a normal delete", some(n(View::Bin), "file", "Empty")),
            page(View::Protected, c(104, 206, 140), "Keep what you delete", guard),
            page(View::Restored, c(112, 170, 246), "Files you brought back", some(n(View::Restored), "file", "None yet")),
            Card { go: Go::Settings, icon: &icons::SETTINGS, color: c(240, 130, 176), name: "Settings", about: "Colours and text size", now: (format!("Theme: {}", self.m.prefs.theme.label()), pal().dim) },
        ]
    }
}

/// Whether it was clicked. All of it is one button.
fn card(ui: &Ui, r: Rect, c: &Card) -> bool {
    let resp = ui.interact(r, Id::unique(("home card", c.name)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.14);
    let p = ui.painter();
    let low = r.height() < 96.0;
    let r = r.translate(vec2(0.0, -3.0 * t));
    if t > 0.0 {
        let s = Shadow { offset: [0, 8], blur: 22, spread: 0, color: c.color.gamma_multiply(0.22 * t) };
        p.add(s.as_shape(r, round(16.0)));
    }
    p.rect_filled(r, round(16.0), pal().card);
    p.rect_filled(r, round(16.0), c.color.gamma_multiply(0.05 + 0.06 * t));
    p.rect_stroke(r, round(16.0), Stroke::new(1.0, c.color.gamma_multiply(0.18 + 0.6 * t)), StrokeKind::Inside);
    let size = if low { 38.0 } else { 50.0 };
    let tile = Rect::from_center_size(pos2(r.left() + if low { 12.0 } else { 18.0 } + size / 2.0, r.center().y), Vec2::splat(size));
    p.rect_filled(tile, round(size * 0.3), c.color.gamma_multiply(0.18 + 0.1 * t));
    c.icon.paint(ui, tile.center(), size * 0.48, c.color);
    let x = tile.right() + if low { 12.0 } else { 16.0 };
    let w = r.right() - x - 14.0;
    let cy = r.center().y;
    if low {
        line(p, pos2(x, cy - 10.0), w, c.name, strong(14.5), pal().text);
        line(p, pos2(x, cy + 10.0), w, &c.now.0, body(12.0), c.now.1);
    } else {
        line(p, pos2(x, cy - 25.0), w - 16.0, c.name, strong(16.5), pal().text);
        line(p, pos2(x, cy - 2.0), w, c.about, body(12.5), pal().soft);
        line(p, pos2(x, cy + 24.0), w, &c.now.0, strong(12.5), c.now.1);
        icons::RIGHT.paint(ui, pos2(r.right() - 20.0 + 3.0 * t, cy - 25.0), 15.0, pal().dim.lerp_to_gamma(c.color, t));
    }
    resp.clicked()
}

/// The mascot in a small world of its own, and what the program is for.
/// Returns whether its button was clicked.
fn hero(ui: &Ui, r: Rect, mascot: &mut Mascot) -> bool {
    const CORNER: f32 = 20.0;
    let p = ui.painter().with_clip_rect(r);
    let a = pal().accent;
    let light = pal().light;
    p.rect_filled(r, round(CORNER), pal().card);
    p.rect_filled(r, round(CORNER), a.gamma_multiply(0.05));
    let tall = r.height() > 250.0;

    let mut x = r.left() + 20.0;
    while x < r.right() - 10.0 {
        let mut y = r.top() + 20.0;
        while y < r.bottom() - 30.0 {
            p.circle_filled(pos2(x, y), 0.9, veil(if light { 26 } else { 20 }));
            y += 26.0;
        }
        x += 26.0;
    }
    let art = if tall { pos2(r.center().x, r.top() + 14.0 + (r.height() - 164.0) / 2.0) } else { pos2(r.left() + 92.0, r.center().y) };
    glow(&p, art, if tall { 250.0 } else { 130.0 }, a.gamma_multiply(if light { 0.22 } else { 0.16 }));

    // Hills along the bottom, higher at the sides.
    let corner = round(CORNER);
    for (n, (height, wave, alpha)) in [(58.0, 3.1, 0.16), (38.0, 4.3, 0.30), (20.0, 5.7, 0.75)].into_iter().enumerate() {
        let k = if tall { 1.0 } else { 0.5 };
        let c = a.gamma_multiply(alpha);
        let mut m = Mesh::default();
        let mut top = vec![];
        let steps = (r.width() / 3.0) as usize; // fine enough for the corners
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let x = r.left() + r.width() * t;
            let side = (2.0 * t - 1.0).powi(2);
            let up = k * (height * (0.25 + 0.95 * side) + 5.0 * (t * wave * std::f32::consts::TAU + n as f32 * 1.7).sin());
            // The rounded corners of the box itself.
            let d = (x - r.left()).min(r.right() - x);
            let cut = if d < corner { corner - (corner * corner - (corner - d).powi(2)).max(0.0).sqrt() } else { 0.0 };
            let (hi, lo) = (pos2(x, r.bottom() - up.max(cut)), pos2(x, r.bottom() - cut));
            m.colored_vertex(hi, c);
            m.colored_vertex(lo, c);
            if i > 0 {
                let v = 2 * i as u32;
                m.add_triangle(v - 2, v - 1, v);
                m.add_triangle(v - 1, v, v + 1);
            }
            top.push(hi);
        }
        p.add(m);
        p.add(Shape::line(top, Stroke::new(1.0, c)));
    }

    // Files adrift, and a few stars.
    let c = |r, g, b| theme::tone(Color32::from_rgb(r, g, b)).gamma_multiply(if light { 0.75 } else { 0.55 });
    if tall {
        for (x, y, icon, size, color) in [
            (0.08, 0.20, &icons::IMAGE, 30.0, c(96, 204, 214)),
            (0.20, 0.46, &icons::MUSIC, 24.0, c(240, 130, 176)),
            (0.11, 0.66, &icons::DOCUMENT, 26.0, c(112, 170, 246)),
            (0.27, 0.16, &icons::ARCHIVE, 20.0, c(232, 190, 96)),
            (0.91, 0.24, &icons::VIDEO, 30.0, c(176, 142, 250)),
            (0.79, 0.44, &icons::SHEET, 24.0, c(104, 206, 140)),
            (0.88, 0.67, &icons::CODE, 26.0, c(240, 158, 104)),
            (0.73, 0.15, &icons::DOCUMENT, 20.0, c(112, 170, 246)),
        ] {
            icon.paint(ui, r.min + r.size() * vec2(x, y), size, color);
        }
        for (x, y, s) in [(0.16, 0.12, 5.0), (0.04, 0.44, 4.0), (0.29, 0.62, 4.0), (0.34, 0.34, 5.0), (0.67, 0.36, 5.0), (0.84, 0.12, 4.0), (0.96, 0.48, 5.0), (0.72, 0.64, 4.0)] {
            let at = r.min + r.size() * vec2(x, y);
            let s1 = Stroke::new(1.5, a.gamma_multiply(0.6));
            p.line_segment([at - vec2(s, 0.0), at + vec2(s, 0.0)], s1);
            p.line_segment([at - vec2(0.0, s), at + vec2(0.0, s)], s1);
        }
    }

    let h = if tall { r.height() - 172.0 } else { r.height() - 20.0 };
    let at = art + vec2(0.0, if tall { 4.0 } else { 0.0 });
    mascot.show(ui, &p, Rect::from_center_size(at, vec2(h * mascot::SIZE.x / mascot::SIZE.y, h)));

    let (one, two) = ("Shift Deleted it?", "Bring it back.");
    let big = if tall { 34.0 } else { 21.0 };
    let (at, align) = if tall { (pos2(r.center().x, r.bottom() - 124.0), Align2::CENTER_CENTER) } else { (pos2(r.left() + 180.0, r.center().y - 32.0), Align2::LEFT_CENTER) };
    let next = at + vec2(0.0, big * 1.18);
    p.text(at, align, one, strong(big), pal().text);
    if !light {
        for (d, k) in [(1.5, 0.10), (3.0, 0.06), (5.0, 0.035)] {
            for i in 0..8 {
                p.text(next + d * Vec2::angled(i as f32 * std::f32::consts::TAU / 8.0), align, two, strong(big), a.gamma_multiply(k));
            }
        }
    }
    p.text(next, align, two, strong(big), a);
    let label = "Help me find it";
    let size = vec2(width(&p, label, &strong(13.5)) + 58.0, if tall { 38.0 } else { 30.0 });
    let b = if tall { Rect::from_center_size(next + vec2(0.0, big * 0.6 + 28.0), size) } else { Rect::from_min_size(next + vec2(0.0, big * 0.6 + 4.0), size) };
    primary(ui, b, label, &icons::SEARCH, true).clicked()
}

fn glow(p: &Painter, c: Pos2, radius: f32, color: Color32) {
    const N: u32 = 48;
    let mut m = Mesh::default();
    m.colored_vertex(c, color);
    for i in 0..N {
        m.colored_vertex(c + radius * Vec2::angled(i as f32 / N as f32 * std::f32::consts::TAU), Color32::TRANSPARENT);
        m.add_triangle(0, i + 1, (i + 1) % N + 1);
    }
    p.add(m);
}
