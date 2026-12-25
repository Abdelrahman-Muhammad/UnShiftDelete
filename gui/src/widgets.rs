//! Small controls shared by the window, its menus and the settings page.
use crate::icons::{self, Icon};
use crate::prefs::Choice;
use crate::text::{line, width};
use crate::theme::{pal, round, veil};
use eframe::egui::*;

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}
pub fn strong(s: f32) -> FontId {
    FontId::new(s, bold())
}
pub fn body(s: f32) -> FontId {
    FontId::proportional(s)
}
pub fn hairline() -> Stroke {
    Stroke::new(1.0, veil(13))
}

/// A tooltip that keeps Arabic readable, unlike egui's own.
pub fn tip(r: Response, text: &str) -> Response {
    r.on_hover_ui(|ui| {
        for part in text.lines() {
            let w = width(ui.painter(), part, &body(12.5)).min(560.0);
            let (rect, _) = ui.allocate_exact_size(vec2(w, 17.0), Sense::hover());
            line(ui.painter(), rect.left_center(), w + 1.0, part, body(12.5), pal().text);
        }
    })
}

/// A quiet button: only an icon, or an icon and a label. Lights up under the pointer.
pub fn button(ui: &Ui, r: Rect, id: &str, icon: &Icon, label: &str, on: bool, color: Color32) -> Response {
    let resp = ui.interact(r, Id::unique(id), if on { Sense::click() } else { Sense::hover() });
    let c = if on { color } else { pal().dim.gamma_multiply(0.6) };
    if on && resp.hovered() {
        ui.painter().rect_filled(r, round(6.0), veil(if resp.is_pointer_button_down_on() { 30 } else { 18 }));
    }
    if label.is_empty() {
        icon.paint(ui, r.center(), 16.0, c);
    } else {
        icon.paint(ui, pos2(r.left() + 17.0, r.center().y), 16.0, c);
        line(ui.painter(), pos2(r.left() + 32.0, r.center().y), r.width() - 38.0, label, body(13.0), if on { pal().text } else { c });
    }
    resp
}

/// The one filled button: what to do with the selected files.
pub fn primary(ui: &Ui, b: Rect, label: &str, icon: &Icon, on: bool) -> Response {
    let resp = ui.interact(b, Id::unique(("go", ui.layer_id())), if on { Sense::click() } else { Sense::hover() });
    let accent = pal().accent;
    let (fill, ink) = match () {
        _ if !on => (veil(14), pal().dim),
        _ if resp.is_pointer_button_down_on() => (accent.gamma_multiply(0.85), pal().ink),
        _ if resp.hovered() => (accent.lerp_to_gamma(Color32::WHITE, 0.15), pal().ink),
        _ => (accent, pal().ink),
    };
    let p = ui.painter();
    p.rect_filled(b, round(10.0), fill);
    let w = width(p, label, &strong(13.5));
    icon.paint(ui, pos2(b.center().x - w / 2.0 - 4.0, b.center().y), 16.0, ink);
    line(p, pos2(b.center().x - w / 2.0 + 11.0, b.center().y), w + 2.0, label, strong(13.5), ink);
    resp
}

/// Marks the current choice.
pub fn chosen(p: &Painter, r: Rect, radius: f32) {
    p.rect_filled(r, round(radius), pal().accent.gamma_multiply(if pal().light { 0.13 } else { 0.15 }));
}

/// A soft shadow, for what floats above the rest.
pub fn floating(p: &Painter, r: Rect, radius: f32) {
    let s = Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if pal().light { 40 } else { 130 }) };
    p.add(s.as_shape(r, round(radius)));
    p.rect_filled(r, round(radius), pal().popup);
}

/// A few words on a tinted ground, ending at `right`. Returns where it starts.
pub fn pill(p: &Painter, right: Pos2, text: &str, c: Color32, icon: Option<(&Ui, &Icon)>) -> f32 {
    let w = width(p, text, &strong(12.0)) + if icon.is_some() { 36.0 } else { 20.0 };
    let b = Rect::from_min_size(right - vec2(w, 12.0), vec2(w, 24.0));
    p.rect_filled(b, round(12.0), c.gamma_multiply(if pal().light { 0.12 } else { 0.15 }));
    if let Some((ui, i)) = icon {
        i.paint(ui, pos2(b.left() + 15.0, b.center().y), 13.0, c);
    }
    let x = b.right() - 10.0 - width(p, text, &strong(12.0));
    line(p, pos2(x, b.center().y), w, text, strong(12.0), c);
    b.left()
}

pub fn meter(p: &Painter, left: Pos2, width: f32, percent: u8, c: Color32) {
    let r = Rect::from_min_size(left - vec2(0.0, 2.0), vec2(width, 4.0));
    p.rect_filled(r, 2.0, veil(24));
    p.rect_filled(r.with_max_x(r.left() + (width * percent as f32 / 100.0).max(4.0)), 2.0, c);
}

/// A menu under a button that stays open while choosing.
pub fn menu(button: &Response, w: f32, add: impl FnOnce(&mut Ui)) {
    Popup::menu(button).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(w);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        add(ui)
    });
}

pub fn menu_title(ui: &mut Ui, s: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    line(ui.painter(), pos2(r.left() + 10.0, r.center().y), r.width() - 20.0, s, strong(12.0), pal().dim);
}

pub fn menu_line(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, hairline());
}

/// One line of a menu. `note` goes to the right, dimmed.
pub fn menu_item(ui: &mut Ui, icon: Option<&Icon>, label: &str, note: &str) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, round(6.0), veil(18));
    }
    if let Some(i) = icon {
        i.paint(ui, pos2(r.left() + 17.0, r.center().y), 15.0, pal().accent);
    }
    let w = width(ui.painter(), note, &body(12.0));
    line(ui.painter(), pos2(r.left() + 34.0, r.center().y), r.width() - w - 52.0, label, body(13.0), pal().text);
    line(ui.painter(), pos2(r.right() - 10.0 - w, r.center().y), w + 1.0, note, body(12.0), pal().dim);
    resp
}

/// Every option of a choice as menu lines, the current one ticked.
pub fn menu_choice<T: Choice>(ui: &mut Ui, now: &mut T) -> bool {
    let before = *now;
    for &c in T::ALL {
        if menu_item(ui, (c == before).then_some(&icons::CHECK), c.label(), "").clicked() {
            *now = c;
        }
    }
    *now != before
}

/// A setting's row: what it is on the left, room for its control on the right.
pub fn setting(ui: &mut Ui, title: &str, about: &str) -> Rect {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r.shrink2(vec2(0.0, 2.0)), round(10.0), veil(8));
    let (x, cy) = (r.left() + 16.0, r.center().y);
    line(p, pos2(x, if about.is_empty() { cy } else { cy - 8.0 }), r.width() * 0.6, title, body(13.5), pal().text);
    line(p, pos2(x, cy + 10.0), r.width() * 0.56, about, body(12.0), pal().dim);
    r.shrink2(vec2(14.0, 0.0))
}

pub fn segments<T: Choice>(ui: &mut Ui, row: Rect, now: &mut T) {
    let p = ui.painter().clone();
    let widths: Vec<f32> = T::ALL.iter().map(|c| width(&p, c.label(), &body(12.5)) + 24.0).collect();
    let all = Rect::from_center_size(pos2(row.right() - widths.iter().sum::<f32>() / 2.0, row.center().y), vec2(widths.iter().sum(), 30.0));
    p.rect_filled(all, round(7.0), veil(12));
    let mut x = all.left();
    for (&c, w) in T::ALL.iter().zip(widths) {
        let b = Rect::from_min_size(pos2(x, all.top()), vec2(w, 30.0));
        let resp = ui.interact(b, Id::unique(("segment", std::any::type_name::<T>(), c.label())), Sense::click());
        let on = c == *now;
        if on {
            p.rect_filled(b.shrink(3.0), round(5.0), pal().accent);
        } else if resp.hovered() {
            p.rect_filled(b.shrink(3.0), round(5.0), veil(18));
        }
        p.text(b.center(), Align2::CENTER_CENTER, c.label(), body(12.5), if on { pal().ink } else { pal().soft });
        if resp.clicked() {
            *now = c;
        }
        x += w;
    }
}

pub fn switch(ui: &mut Ui, row: Rect, on: &mut bool, id: &str) {
    let r = Rect::from_center_size(pos2(row.right() - 20.0, row.center().y), vec2(40.0, 22.0));
    let resp = ui.interact(r, Id::unique(("switch", id)), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
    let p = ui.painter();
    p.rect_filled(r, round(11.0), veil(if resp.hovered() { 40 } else { 30 }).lerp_to_gamma(pal().accent, t));
    p.circle_filled(pos2(lerp(r.left() + 11.0..=r.right() - 11.0, t), r.center().y), 7.0, pal().soft.lerp_to_gamma(pal().ink, t));
}
