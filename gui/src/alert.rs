//! The strip above the list for what cannot wait: deleted files that are being overwritten.
use super::*;
use crate::model::Danger;
use std::sync::Mutex;
use std::time::Instant;

pub(super) const STRIP: f32 = 58.0;
/// How long "Not now" lasts for overwriting.
const QUIET: Duration = Duration::from_secs(3600);

#[derive(Default)]
pub(super) struct Alerts {
    danger: Option<Danger>,
    looked: Option<Instant>,
    quiet: Option<Instant>,
    /// What writes the most right now, asked once for each warning.
    writer: Arc<Mutex<Option<String>>>,
}

enum Do {
    Nothing,
    Restore(Vec<usize>),
    Quiet,
}

impl App {
    /// Whether there is something to warn about.
    pub(super) fn alert(&mut self, ctx: &Context) -> bool {
        let a = &mut self.alerts;
        if a.looked.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            a.looked = Some(Instant::now());
            let calm = !self.m.prefs.rescue || a.quiet.is_some_and(|t| t.elapsed() < QUIET);
            let danger = if calm { None } else { self.m.danger() };
            if danger.is_some() && a.danger.is_none() {
                let (writer, ctx) = (a.writer.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let name = undelete_watch::who::busiest_writer(Duration::from_secs(3));
                    *writer.lock().unwrap() = name;
                    ctx.request_repaint();
                });
            }
            a.danger = danger;
        }
        a.danger.is_some()
    }

    pub(super) fn strip(&mut self, ui: &mut Ui, r: Rect) {
        let ctx = ui.ctx().clone();
        let Some(d) = &self.alerts.danger else { return };
        let title = format!("Deleted files on {}: are being overwritten", d.drive);
        let writer = self.alerts.writer.lock().unwrap().clone();
        let stop = writer.map_or("Avoid saving to this drive".to_string(), |w| format!("{w} writes the most right now, close it if you can"));
        let n = d.left.len();
        let about = format!("{n} {} still whole. {stop}", if n == 1 { "is" } else { "are" });
        match warning(ui, r, &title, &about, &format!("Save {n}"), Do::Restore(d.left.clone())) {
            Do::Nothing => return,
            Do::Restore(ids) => self.restore(&ctx, ids),
            Do::Quiet => self.alerts.quiet = Some(Instant::now()),
        }
        self.alerts.looked = None;
        ctx.request_repaint();
    }
}

fn warning(ui: &mut Ui, r: Rect, title: &str, about: &str, label: &str, go: Do) -> Do {
    let p = ui.painter().clone();
    let c = pal().fair;
    p.rect_filled(r, round(14.0), pal().card);
    p.rect_filled(r, round(14.0), c.gamma_multiply(0.13));
    p.rect_stroke(r, round(14.0), Stroke::new(1.0, c.gamma_multiply(0.5)), StrokeKind::Inside);
    let cy = r.center().y;
    icons::WARN.paint(ui, pos2(r.left() + 26.0, cy), 20.0, c);
    let mut said = Do::Nothing;
    let x = Rect::from_center_size(pos2(r.right() - 24.0, cy), Vec2::splat(28.0));
    if tip(button(ui, x, "close warning", &icons::CLOSE, "", true, pal().dim), "Dismiss").clicked() {
        said = Do::Quiet;
    }
    let w = width(&p, label, &strong(13.5)) + 50.0;
    let b = Rect::from_min_size(pos2(x.left() - 6.0 - w, cy - 17.0), vec2(w, 34.0));
    // Not `primary`, as the bar below the list has the one button of that kind.
    let resp = ui.interact(b, Id::unique("warning go"), Sense::click());
    p.rect_filled(b, round(10.0), if resp.hovered() { pal().accent.gamma_multiply(0.85) } else { pal().accent });
    icons::RESTORE.paint(ui, pos2(b.left() + 20.0, cy), 16.0, pal().ink);
    line(&p, pos2(b.left() + 34.0, cy), w, label, strong(13.5), pal().ink);
    if resp.clicked() {
        said = go;
    }
    let (x, w) = (r.left() + 48.0, b.left() - r.left() - 64.0);
    line(&p, pos2(x, cy - 9.5), w, title, strong(14.0), pal().text);
    line(&p, pos2(x, cy + 10.5), w, about, body(12.5), pal().soft);
    tip(ui.interact(Rect::from_min_max(pos2(x, r.top()), pos2(x + w, r.bottom())), Id::unique("warning text"), Sense::hover()), about);
    said
}
