//! The bin that gives files back. Its parts are drawn once, as pictures, and moved separately.
use crate::theme::pal;
use eframe::egui::*;
use std::f32::consts::PI;

/// The drawing's own measures, and where they start.
pub const SIZE: Vec2 = vec2(320.0, 246.0);
const ORIGIN: Vec2 = vec2(-30.0, -6.0);
const PARTS: [&str; 9] = ["shadow", "sparks", "photo", "paper", "right arm", "body", "eyes", "happy eyes", "left arm"];
const FEET: Vec2 = vec2(130.0, 229.0);
/// How long it takes to appear, and to jump.
const ENTER: f32 = 0.7;
const JUMP: f32 = 1.05;
/// It rests when nothing has been touched for this long, so an open window costs nothing.
const RESTS: f32 = 25.0;

#[derive(Default)]
pub struct Mascot {
    parts: Vec<TextureHandle>,
    /// What the pictures were made for.
    made: (Color32, u32),
    /// Its own time, which stops while it rests.
    clock: f32,
    entered: Option<f32>,
    jumped: Option<f32>,
    awake: f32,
    was: bool,
    look: Vec2,
}

fn colours(svg: &str) -> String {
    let a = pal().accent;
    let mix = |to: Color32, t: f32| a.lerp_to_gamma(to, t);
    let set = [("{main}", a), ("{light}", mix(Color32::WHITE, 0.45)), ("{dark}", mix(Color32::BLACK, 0.32)), ("{deep}", mix(Color32::BLACK, 0.52)), ("{shade}", mix(Color32::BLACK, 0.75))];
    set.into_iter().fold(svg.to_string(), |s, (k, c)| s.replace(k, &format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())))
}

/// The same bin as in the program's icon.
pub fn logo() -> Image<'static> {
    let a = pal().accent;
    Image::from_bytes(format!("bytes://logo-{:02x}{:02x}{:02x}.svg", a.r(), a.g(), a.b()), colours(include_str!("../assets/icon.svg")).into_bytes())
}

/// From 0 to 1, a little too far, and back.
fn spring(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(4) * (t * 2.8 * PI).cos()
}
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
/// Up and down again between `a` and `b`.
fn bump(t: f32, a: f32, b: f32) -> f32 {
    (((t - a) / (b - a)).clamp(0.0, 1.0) * PI).sin()
}

/// A jump at `t` seconds: height, stretch, and how far everything loose lags behind.
fn jump(t: f32) -> (f32, f32, f32) {
    let up = bump(t, 0.16, 0.62);
    let crouch = bump(t, 0.0, 0.18);
    let land = if t > 0.60 { (-(t - 0.60) * 7.0).exp() * ((t - 0.60) * 19.0).sin() } else { 0.0 };
    let stretch = -0.14 * crouch + 0.09 * bump(t, 0.16, 0.40) - 0.17 * land;
    (up, stretch, bump(t, 0.22, 0.86))
}

impl Mascot {
    /// It appears afresh the next time.
    pub fn left(&mut self) {
        self.entered = None;
        self.jumped = None;
    }

    fn make(&mut self, ctx: &Context, height: f32) {
        // In steps, so that dragging the window's edge does not draw it again each time.
        let px = ((height * ctx.pixels_per_point()).ceil() as u32).next_multiple_of(64);
        if self.made == (pal().accent, px) && !self.parts.is_empty() {
            return;
        }
        let svg = colours(include_str!("../assets/mascot.svg"));
        let (head, _) = svg.split_once("<!--").unwrap();
        self.parts.clear();
        for name in PARTS {
            let part = svg.split(&format!("<!--{name}-->")).nth(1).unwrap().split("<!--").next().unwrap().trim_end().trim_end_matches("</svg>");
            let image = egui_extras::image::load_svg_bytes_with_size(format!("{head}{part}</svg>").as_bytes(), SizeHint::Height(px), &Default::default()).unwrap_or_default();
            self.parts.push(ctx.load_texture(name, image, TextureOptions::LINEAR));
        }
        self.made = (pal().accent, px);
    }

    pub fn show(&mut self, ui: &Ui, p: &Painter, r: Rect) {
        let ctx = ui.ctx();
        self.make(ctx, r.height());
        let resp = ui.interact(r.shrink(r.height() * 0.14), Id::unique("mascot"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let (dt, focused, touched, pointer) = ctx.input(|i| (i.stable_dt.min(0.05), i.focused, !i.events.is_empty() || i.pointer.is_moving(), i.pointer.latest_pos()));
        let touched = touched || self.entered.is_none();
        self.awake = if touched { RESTS } else { self.awake - dt };
        let awake = self.awake > 0.0 && (focused || cfg!(feature = "selftest"));
        let entered = *self.entered.get_or_insert(self.clock);
        let busy = self.jumped.is_some() || self.clock - entered < ENTER;
        if awake || busy {
            self.clock += dt;
            // Calm movement does not need every frame that the screen can show.
            ctx.request_repaint_after(std::time::Duration::from_millis(if busy { 0 } else { 33 }));
        }
        let t = self.clock;

        // Over it once is a jump. Staying there keeps it happy, a click makes it jump again.
        if self.jumped.is_some_and(|j| t - j > JUMP) {
            self.jumped = None;
        }
        if (resp.hovered() && !self.was || resp.clicked()) && self.jumped.is_none() {
            self.jumped = Some(t);
        }
        self.was = resp.hovered();
        let (up, stretch, loose) = self.jumped.map_or((0.0, 0.0, 0.0), |j| jump(t - j));
        let glad = ctx.animate_bool_with_time(resp.id.with("glad"), resp.hovered() || self.jumped.is_some(), 0.18);

        // Appearing: up from the ground, then the papers, the arms last.
        let e = t - entered;
        let grown = spring(e / ENTER);
        let out = spring((e - 0.18) / 0.6);

        let breath = (t * 2.1).sin();
        let tall = grown * (1.0 + 0.014 * breath + stretch);
        let wide = grown.min(1.06) * (1.0 - 0.010 * breath - stretch * 0.75);
        let sway = 0.026 * (t * 1.15).sin() * (1.0 - glad * 0.5) + 0.05 * loose * (t * 9.0).sin() * glad;
        let k = r.height() / SIZE.y;
        let place = |q: Vec2, lift: f32| {
            let q = q - FEET;
            let q = emath::Rot2::from_angle(sway) * vec2(q.x * wide, q.y * tall);
            r.min + (q + FEET - ORIGIN - vec2(0.0, lift)) * k
        };
        // One part, turned and sized around a point of its own, then moved.
        let part = |n: usize, around: Vec2, angle: f32, size: Vec2, by: Vec2, lift: f32, alpha: f32| {
            let mut m = Mesh::with_texture(self.parts[n].id());
            let turn = emath::Rot2::from_angle(angle);
            for uv in [vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0)] {
                let q = turn * ((uv * SIZE + ORIGIN - around) * size) + around + by;
                m.vertices.push(epaint::Vertex { pos: place(q, lift), uv: uv.to_pos2(), color: Color32::from_white_alpha((alpha * 255.0) as u8) });
            }
            m.indices = vec![0, 1, 2, 0, 2, 3];
            p.add(m);
        };
        let lift = 20.0 * up;
        let one = Vec2::splat(1.0);

        // The shadow stays on the ground.
        part(0, FEET, 0.0, Vec2::splat(1.0 - 0.35 * up), Vec2::ZERO, 0.0, grown.clamp(0.0, 1.0) * (1.0 - 0.45 * up));
        let twinkle = 0.75 + 0.25 * (t * 2.6).sin();
        part(1, vec2(130.0, 90.0), 0.0, Vec2::splat(0.94 + 0.05 * twinkle + 0.10 * loose), Vec2::ZERO, lift, smooth((e - 0.45) / 0.3) * (twinkle + glad).min(1.0));
        // The papers peek out, and fly higher than the bin does.
        let hidden = 70.0 * (1.0 - out);
        part(2, vec2(160.0, 110.0), 0.045 * (t * 1.7 + 1.0).sin() + 0.13 * loose, one, vec2(3.0 * loose, 2.5 * (t * 1.9 + 1.4).sin() - 15.0 * loose + hidden), lift, 1.0);
        part(3, vec2(112.0, 112.0), 0.035 * (t * 1.5).sin() - 0.10 * loose, one, vec2(-3.0 * loose, 2.5 * (t * 1.9).sin() - 20.0 * loose + hidden), lift, 1.0);
        // One arm waves, the other holds the lid.
        let wave = 0.10 * (t * 2.3).sin() + glad * 0.24 * (t * 11.0).sin() - 0.15 * loose;
        part(4, vec2(186.0, 157.0), wave + 0.9 * (1.0 - out), one, Vec2::ZERO, lift, 1.0);
        part(5, FEET, 0.0, one, Vec2::ZERO, lift, 1.0);

        // Eyes follow the pointer, and blink now and then, sometimes twice.
        let to = pointer.map_or(Vec2::ZERO, |at| {
            let d = at - place(vec2(131.0, 156.0), lift);
            d * (4.0 / d.length().max(90.0))
        });
        self.look += (to - self.look) * (1.0 - (-dt * 9.0).exp());
        let b = t % 3.9;
        let shut = bump(b, 3.2, 3.36).max(if (t / 3.9) as u32 % 3 == 1 { bump(b, 3.44, 3.60) } else { 0.0 });
        let glad_eyes = glad > 0.5;
        if glad_eyes {
            part(7, vec2(131.0, 154.0), 0.0, Vec2::splat(0.7 + 0.3 * ((glad - 0.5) * 2.0)), Vec2::ZERO, lift, 1.0);
        } else {
            part(6, vec2(131.0, 156.0), 0.0, vec2(1.0, (1.0 - 0.9 * shut) * (1.0 - glad * 1.6).max(0.1)), self.look, lift, 1.0);
        }
        let hold = 0.06 * (t * 1.6 + 0.6).sin() - 0.20 * loose + 0.05 * glad * (t * 11.0 + 1.0).sin();
        part(8, vec2(76.0, 157.0), hold - 0.9 * (1.0 - out), one, Vec2::ZERO, lift, 1.0);
    }
}
