//! The page for searching a whole drive: which one, how far it is, and the row above what it found.
use super::*;
use undelete_watch::deep::Stage;

pub(super) const ROW: f32 = 44.0;

/// A drive that can be searched.
#[derive(Clone)]
pub struct Disk {
    pub letter: char,
    pub label: String,
    pub used: f32,
    pub removable: bool,
    pub system: String,
}

pub(super) fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A button on tinted ground, as wide as its label, ending at `right`.
pub(super) fn soft(ui: &Ui, right: Pos2, id: &str, icon: &Icon, label: &str, color: Color32) -> (Rect, Response) {
    let w = if label.is_empty() { 30.0 } else { width(ui.painter(), label, &body(13.0)) + 44.0 };
    let b = Rect::from_min_size(right - vec2(w, 15.0), vec2(w, 30.0));
    ui.painter().rect_filled(b, round(9.0), color.gamma_multiply(0.14));
    (b, button(ui, b, id, icon, label, true, color))
}

impl App {
    /// Whether there is no list yet, so that the page has the place of it.
    pub(super) fn deep_waits(&self) -> bool {
        self.m.view == View::Deep && self.m.scan.as_ref().is_none_or(|s| s.error.is_some() || matches!(s.stage, Stage::Reading(_)))
    }

    pub(super) fn deep_page(&mut self, ui: &mut Ui, r: Rect) {
        let p = ui.painter().clone();
        p.rect_filled(r, round(14.0), pal().card);
        if let Some(s) = self.m.scan.as_ref().filter(|s| s.error.is_none()) {
            let Stage::Reading(percent) = s.stage else { return };
            let drive = s.drive;
            let c = r.center();
            let t = ui.input(|i| i.time) as f32;
            for i in 0..3 {
                let k = (t * 0.45 + i as f32 / 3.0).fract();
                p.circle_stroke(c - vec2(0.0, 78.0), 26.0 + 46.0 * k, Stroke::new(1.5, pal().accent.gamma_multiply(0.45 * (1.0 - k))));
            }
            p.circle_filled(c - vec2(0.0, 78.0), 30.0, pal().accent.gamma_multiply(0.16));
            icons::SCAN.paint(ui, c - vec2(0.0, 78.0), 28.0, pal().accent);
            p.text(c + vec2(0.0, 20.0), Align2::CENTER_CENTER, format!("Searching {drive}:"), strong(20.0), pal().text);
            p.text(c + vec2(0.0, 48.0), Align2::CENTER_CENTER, "A large hard disk takes about a minute. You can use the other pages meanwhile.", body(13.0), pal().dim);
            let shown = ui.ctx().animate_value_with_time(Id::unique("scan percent"), percent as f32, 0.4);
            meter(&p, pos2(c.x - 150.0, c.y + 78.0), 300.0, shown as u8, pal().accent);
            p.text(pos2(c.x, c.y + 96.0), Align2::CENTER_CENTER, format!("{percent}%"), body(12.5), pal().soft);
            if soft(ui, pos2(c.x + 37.0, c.y + 132.0), "stop scan", &icons::CLOSE, "Stop", pal().soft).1.clicked() {
                self.m.end_scan();
            }
            ui.ctx().request_repaint();
            return;
        }
        let r = Rect::from_center_size(r.center(), vec2(r.width().min(900.0), r.height())).shrink2(vec2(24.0, 0.0));
        line(&p, pos2(r.left(), r.top() + 36.0), r.width(), "Deep scan", strong(21.0), pal().text);
        line(&p, pos2(r.left(), r.top() + 64.0), r.width(), "Finds files that were deleted long ago, also on flash drives and camera cards.", body(13.5), pal().soft);
        let mut top = r.top() + 92.0;
        if let Some((drive, e)) = self.m.scan.as_ref().and_then(|s| Some((s.drive, s.error.clone()?))) {
            let b = Rect::from_min_size(pos2(r.left(), top), vec2(r.width(), 42.0));
            p.rect_filled(b, round(10.0), pal().poor.gamma_multiply(0.13));
            icons::WARN.paint(ui, pos2(b.left() + 22.0, b.center().y), 17.0, pal().poor);
            line(&p, pos2(b.left() + 42.0, b.center().y), b.width() - 54.0, &format!("{drive}: could not be searched: {e}"), body(13.0), pal().text);
            top += 54.0;
        }
        let foot = r.bottom() - 52.0;
        let mut go = None;
        ui.scope_builder(UiBuilder::new().max_rect(Rect::from_min_max(pos2(r.left(), top), pos2(r.right(), foot - 8.0))), |ui| {
            ScrollArea::vertical().id_salt("disks").auto_shrink(false).show(ui, |ui| {
                let columns = if ui.available_width() > 560.0 { 2 } else { 1 };
                let w = (ui.available_width() - 12.0 * (columns - 1) as f32) / columns as f32;
                let rows = self.disks.len().div_ceil(columns);
                let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), rows as f32 * 86.0), Sense::hover());
                for (i, d) in self.disks.iter().enumerate() {
                    let b = Rect::from_min_size(all.min + vec2((w + 12.0) * (i % columns) as f32, 86.0 * (i / columns) as f32), vec2(w, 74.0));
                    let resp = ui.interact(b, Id::unique(("disk", d.letter)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    let p = ui.painter();
                    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
                    p.rect_filled(b, round(14.0), veil(9 + (9.0 * t) as u8));
                    p.rect_stroke(b, round(14.0), Stroke::new(1.0, pal().accent.gamma_multiply(0.6 * t)), StrokeKind::Inside);
                    let tile = Rect::from_center_size(pos2(b.left() + 38.0, b.center().y), Vec2::splat(44.0));
                    p.rect_filled(tile, round(12.0), pal().accent.gamma_multiply(0.14));
                    (if d.removable { &icons::USB } else { &icons::DRIVE }).paint(ui, tile.center(), 21.0, pal().accent);
                    let x = tile.right() + 14.0;
                    let label = "Scan";
                    let lw = width(p, label, &strong(13.0));
                    let end = b.right() - 34.0 - lw;
                    line(p, pos2(x, b.center().y - 10.0), end - x - 8.0, &format!("{} ({}:)", d.label, d.letter), strong(14.0), pal().text);
                    let kind = match self.m.drives.get(&d.letter).and_then(|d| d.state.as_ref()) {
                        _ if d.removable => "Flash drive or card",
                        Some(Ok(Media::Hdd)) => "Hard disk",
                        Some(Ok(Media::Trim)) => "SSD, so little is left to find",
                        _ => "Drive",
                    };
                    line(p, pos2(x, b.center().y + 11.0), end - x - 8.0, &format!("{kind}  ·  {}", d.system), body(12.5), pal().dim);
                    line(p, pos2(end, b.center().y), lw + 1.0, label, strong(13.0), pal().accent);
                    icons::RIGHT.paint(ui, pos2(b.right() - 20.0 + 3.0 * t, b.center().y), 15.0, pal().accent);
                    if resp.clicked() {
                        go = Some(d.letter);
                    }
                }
            });
        });
        for (i, s) in ["It only reads. Nothing on the drive is changed.", "Dates show when a file was last changed, and old folder names can be missing."].into_iter().enumerate() {
            line(&p, pos2(r.left(), foot + 10.0 + 20.0 * i as f32), r.width(), s, body(12.5), pal().dim);
        }
        if let Some(d) = go {
            self.m.deep_scan(d);
        }
    }

    /// Above the list: what is shown, and how to go on from there.
    pub(super) fn above(&mut self, ui: &mut Ui, r: Rect) {
        let p = ui.painter().clone();
        let b = r.shrink2(vec2(10.0, 3.0));
        p.rect_filled(b, round(10.0), pal().accent.gamma_multiply(0.10));
        let cy = b.center().y;
        let x = b.left() + 36.0;
        if self.m.view == View::Deep {
            let Some(s) = &self.m.scan else { return };
            let (drive, left) = (s.drive, s.found + s.more);
            icons::SCAN.paint(ui, pos2(b.left() + 19.0, cy), 16.0, pal().accent);
            let text = match s.stage {
                Stage::Checking(n) => format!("Checking what is left of them, {} of {}", thousands(n), thousands(s.found)),
                _ if s.more > 0 => format!("{} deleted files on {drive}:, the most useful {} are here", thousands(left), thousands(s.found)),
                _ => format!("{} deleted {} found on {drive}:", thousands(s.found), if s.found == 1 { "file" } else { "files" }),
            };
            let (a, other) = soft(ui, pos2(b.right() - 5.0, cy), "other drive", &icons::DRIVE, "Another drive", pal().soft);
            let (a, again) = soft(ui, pos2(a.left() - 6.0, cy), "scan again", &icons::RESTORE, "Scan again", pal().soft);
            line(&p, pos2(x, cy), a.left() - x - 10.0, &text, body(13.0), pal().text);
            if other.clicked() {
                self.m.end_scan();
            } else if again.clicked() {
                self.m.deep_scan(drive);
            }
            return;
        }
        let Some(q) = self.m.quest.clone() else { return };
        icons::SEARCH.paint(ui, pos2(b.left() + 19.0, cy), 15.0, pal().accent);
        let (a, clear) = soft(ui, pos2(b.right() - 5.0, cy), "end quest", &icons::CLOSE, "", pal().soft);
        let (a, deep) = soft(ui, pos2(a.left() - 6.0, cy), "quest deep", &icons::SCAN, "Not here? Deep scan", pal().accent);
        let clear = tip(clear, "End this search and show everything");
        tip(ui.interact(Rect::from_center_size(pos2(b.left() + 19.0, cy), Vec2::splat(28.0)), Id::unique("quest"), Sense::hover()), &format!("Looking for {}", q.label));
        let mut x = x;
        if q.places.is_empty() {
            line(&p, pos2(x, cy), a.left() - x - 10.0, "Nothing fits here", body(13.0), pal().text);
        }
        for (v, n) in &q.places {
            let name = match v {
                View::Protected => "Protected",
                View::Bin => "In the bin",
                _ => "Deleted",
            };
            let n = thousands(*n);
            let (w, k) = (width(&p, name, &body(13.0)), width(&p, &n, &body(11.5)));
            let c = Rect::from_min_size(pos2(x, cy - 14.0), vec2(w + k + 28.0, 28.0));
            if c.right() > a.left() - 6.0 {
                break;
            }
            let on = self.m.view == *v;
            let resp = ui.interact(c, Id::unique(("quest place", name)), Sense::click());
            p.rect_filled(c, round(14.0), if on { pal().text } else { veil(if resp.hovered() { 24 } else { 12 }) });
            line(&p, pos2(x + 11.0, cy), w + 1.0, name, body(13.0), if on { pal().card } else { pal().text });
            line(&p, pos2(x + 17.0 + w, cy), k + 1.0, &n, body(11.5), if on { pal().card.gamma_multiply(0.75) } else { pal().dim });
            if resp.clicked() {
                self.m.view = *v;
                self.m.selected.clear();
            }
            x = c.right() + 6.0;
        }
        if clear.clicked() {
            self.end_quest();
        } else if deep.clicked() {
            self.go_deep();
        }
    }

    pub(super) fn end_quest(&mut self) {
        if self.m.quest.take().is_some() {
            (self.m.only, self.m.kind) = (None, None);
            self.m.search.clear();
        }
    }

    /// Looks for the same thing with a deep scan, right away if it is known where.
    pub(super) fn go_deep(&mut self) {
        let drive = self.m.quest.take().and_then(|q| q.drive).or(self.m.only);
        (self.m.view, self.m.good, self.settings) = (View::Deep, false, false);
        self.m.selected.clear();
        if let Some(d) = drive.filter(|d| self.m.scan.as_ref().is_none_or(|s| s.drive != *d)) {
            self.m.deep_scan(d);
        }
    }
}
