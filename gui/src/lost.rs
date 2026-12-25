//! "What did you lose?": a few questions that lead to the page where the file most likely is.
use super::deep::Disk;
use super::*;
use crate::model::Quest;

const DAY: i64 = 24 * 3600 * 10_000_000;
const WHAT: [(Option<Kind>, &str); 6] =
    [(None, "Anything"), (Some(Kind::Document), "Document"), (Some(Kind::Picture), "Picture"), (Some(Kind::Video), "Video"), (Some(Kind::Music), "Music"), (Some(Kind::Archive), "Archive")];
/// With how many days back that is.
const WHEN: [(&str, i64); 5] = [("Not sure", 0), ("Today", 1), ("This week", 7), ("This month", 31), ("Longer ago", -1)];

#[derive(Default)]
pub struct Lost {
    what: usize,
    when: usize,
    place: Option<char>,
    name: String,
}

enum Say {
    Nothing,
    Close,
    Find,
}

/// Choices in a row that goes on in the next line if it has to. Returns the one that was clicked.
fn choices(ui: &mut Ui, id: &str, all: &[(String, Option<&Icon>)], now: usize) -> Option<usize> {
    let mut clicked = None;
    let (left, right) = (ui.max_rect().left(), ui.max_rect().right());
    let (mut x, mut y) = (left, ui.cursor().top());
    for (i, (name, icon)) in all.iter().enumerate() {
        let w = width(ui.painter(), name, &body(13.0)) + if icon.is_some() { 48.0 } else { 28.0 };
        if x + w > right && x > left {
            (x, y) = (left, y + 40.0);
        }
        let b = Rect::from_min_size(pos2(x, y), vec2(w, 34.0));
        let resp = ui.interact(b, Id::unique((id, i)), Sense::click());
        let on = i == now;
        let p = ui.painter();
        p.rect_filled(b, round(10.0), if on { pal().accent.gamma_multiply(0.2) } else { veil(if resp.hovered() { 22 } else { 11 }) });
        if on {
            p.rect_stroke(b, round(10.0), Stroke::new(1.5, pal().accent.gamma_multiply(0.8)), StrokeKind::Inside);
        }
        let ink = if on { pal().text } else { pal().soft };
        if let Some(icon) = icon {
            icon.paint(ui, pos2(x + 19.0, b.center().y), 15.0, if on { pal().accent } else { pal().soft });
        }
        line(p, pos2(x + if icon.is_some() { 33.0 } else { 14.0 }, b.center().y), w, name, body(13.0), ink);
        if resp.clicked() {
            clicked = Some(i);
        }
        x += w + 6.0;
    }
    ui.allocate_rect(Rect::from_min_max(pos2(left, ui.cursor().top()), pos2(right, y + 34.0)), Sense::hover());
    clicked
}

impl Lost {
    fn show(&mut self, ctx: &Context, disks: &[Disk]) -> Say {
        let mut say = Say::Nothing;
        let m = Modal::new(Id::unique("what did you lose")).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (r, _) = ui.allocate_exact_size(vec2(620.0, 74.0), Sense::hover());
            line(ui.painter(), pos2(r.left() + 10.0, r.top() + 24.0), 500.0, "What did you lose?", strong(22.0), pal().text);
            line(ui.painter(), pos2(r.left() + 10.0, r.top() + 51.0), 560.0, "Answer what you know and skip the rest.", body(13.5), pal().soft);
            let x = Rect::from_center_size(pos2(r.right() - 16.0, r.top() + 20.0), Vec2::splat(30.0));
            if button(ui, x, "close lost", &icons::CLOSE, "", true, pal().dim).clicked() {
                say = Say::Close;
            }
            let inner = Rect::from_min_max(pos2(r.left() + 10.0, r.bottom()), pos2(r.right() - 10.0, r.bottom() + 600.0));
            let used = ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
                let ask = |ui: &mut Ui, s: &str| {
                    ui.add_space(14.0);
                    let (r, _) = ui.allocate_exact_size(vec2(600.0, 28.0), Sense::hover());
                    line(ui.painter(), pos2(r.left(), r.top() + 11.0), 500.0, s, strong(13.5), pal().text);
                };
                ask(ui, "What was it?");
                let all: Vec<_> = WHAT.iter().map(|(k, n)| (n.to_string(), k.map(kind_icon))).collect();
                self.what = choices(ui, "lost what", &all, self.what).unwrap_or(self.what);
                ask(ui, "When was it deleted?");
                let all: Vec<_> = WHEN.iter().map(|w| (w.0.to_string(), None)).collect();
                self.when = choices(ui, "lost when", &all, self.when).unwrap_or(self.when);
                ask(ui, "Where was it?");
                let mut all = vec![("Not sure".to_string(), None)];
                all.extend(disks.iter().map(|d| (format!("{} ({}:)", d.label, d.letter), Some(if d.removable { &icons::USB } else { &icons::DRIVE }))));
                let now = self.place.and_then(|c| disks.iter().position(|d| d.letter == c)).map_or(0, |i| i + 1);
                if let Some(i) = choices(ui, "lost where", &all, now) {
                    self.place = if i == 0 { None } else { Some(disks[i - 1].letter) };
                }
                ask(ui, "Part of its name or folder");
                let (b, _) = ui.allocate_exact_size(vec2(600.0, 38.0), Sense::hover());
                ui.painter().rect_filled(b, round(10.0), veil(11));
                let edit = TextEdit::singleline(&mut self.name).id(Id::unique("lost name")).hint_text("Optional").font(body(13.5)).frame(Frame::NONE);
                ui.put(b.shrink2(vec2(14.0, 10.0)), edit);
                ui.add_space(20.0);
                let (b, _) = ui.allocate_exact_size(vec2(600.0, 40.0), Sense::hover());
                let go = b.with_min_x(b.right() - 132.0);
                if primary(ui, go, "Find it", &icons::SEARCH, true).clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                    say = Say::Find;
                }
                ui.add_space(4.0);
            });
            let _ = used;
        });
        if m.is_top_modal && ctx.input(|i| i.key_pressed(Key::Escape)) {
            say = Say::Close;
        }
        say
    }
}

impl App {
    pub(super) fn ask_lost(&mut self, ctx: &Context) {
        let Some(l) = &mut self.lost else { return };
        match l.show(ctx, &self.disks) {
            Say::Nothing => {}
            Say::Close => self.lost = None,
            Say::Find => {
                let l = self.lost.take().unwrap();
                self.find_lost(l);
                ctx.request_repaint();
            }
        }
    }

    fn find_lost(&mut self, l: Lost) {
        let (days, name) = (WHEN[l.when].1, l.name.trim().to_string());
        let removable = l.place.is_some_and(|c| self.disks.iter().any(|d| d.letter == c && d.removable));
        let mut parts = vec![WHAT[l.what].1.to_lowercase()];
        if l.when > 0 {
            parts.push(WHEN[l.when].0.to_lowercase());
        }
        parts.extend(l.place.map(|d| format!("on {d}:")));
        if !name.is_empty() {
            parts.push(format!("“{name}”"));
        }
        self.settings = false;
        self.m.selected.clear();
        self.m.good = false;
        (self.m.kind, self.m.search, self.m.only) = (WHAT[l.what].0, name, None);
        self.m.quest = Some(Quest { label: parts.join(", "), since: if days > 0 { now() - days * DAY } else { i64::MIN }, drive: l.place, places: vec![] });
        // Drives that can be taken out are not watched, and the journal does not go back for long.
        if removable || days < 0 {
            return self.go_deep();
        }
        self.m.only = l.place;
        self.m.earlier = false;
        let mut places = Vec::new();
        for v in [View::Protected, View::Bin, View::Deleted] {
            self.m.view = v;
            places.push((v, self.m.list().sections.iter().map(|s| s.items.len()).sum::<usize>()));
        }
        places.retain(|p| p.1 > 0);
        // By its name the surest place is best. Otherwise the one with most to look through.
        let best = if self.m.search.is_empty() { places.iter().max_by_key(|p| p.1) } else { places.first() };
        self.m.view = best.map_or(View::Deleted, |p| p.0);
        if let Some(q) = &mut self.m.quest {
            q.places = places;
        }
    }
}
