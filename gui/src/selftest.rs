//! Reads commands from the file in UW_GUI_SCRIPT, one per line:
//! `wait SECONDS`, `click X Y`, `double X Y`, `ctrl X Y`, `right X Y`, `wheel DY`, `type TEXT`, `folder PATH`, `hover X Y`, `size W H`,
//! `shot FILE.ppm`, `quit`.
use crate::ui::App;
use eframe::egui::*;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub struct Script {
    lines: VecDeque<String>,
    until: Instant,
    release: Option<Pos2>,
    ctrl: bool,
}

impl Default for Script {
    fn default() -> Self {
        let s = std::env::var("UW_GUI_SCRIPT").ok().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        Script { lines: s.lines().map(String::from).collect(), until: Instant::now(), release: None, ctrl: false }
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

impl Script {
    /// Asks for the next frame only when a line is due, as the real program is idle in between.
    pub fn schedule(&self, ctx: &Context) {
        if self.release.is_some() {
            ctx.request_repaint();
        } else if !self.lines.is_empty() {
            ctx.request_repaint_after(self.until.saturating_duration_since(Instant::now()) + Duration::from_millis(5));
        }
    }

    pub fn step(&mut self, app: &mut App, ctx: &Context, raw: &mut RawInput) {
        use std::sync::Mutex;
        static LAST: Mutex<Option<(Instant, Instant)>> = Mutex::new(None);
        let now = Instant::now();
        let (start, last) = LAST.lock().unwrap().unwrap_or((now, now));
        *LAST.lock().unwrap() = Some((start, now));
        if now - last > Duration::from_millis(250) && now > self.until + Duration::from_millis(200) {
            eprintln!("stall: {:?} before {:?}, {} rows", now - last, now - start, app.m.rows.len());
        }
        for e in &raw.events {
            if !matches!(e, Event::PointerMoved(_)) {
                eprintln!("{:?} real input {e:?}", now - start);
            }
        }
        if self.ctrl {
            raw.events.push(Event::ModifiersChanged(Modifiers::CTRL | Modifiers::COMMAND));
        }
        if let Some(p) = self.release.take() {
            raw.events.push(button(p, false));
            eprintln!("{:?} released", now - start);
            return;
        }
        if Instant::now() < self.until {
            return;
        }
        let Some(l) = self.lines.pop_front() else { return };
        self.until = Instant::now() + Duration::from_millis(150);
        let (cmd, arg) = l.split_once(' ').unwrap_or((&l, ""));
        eprintln!("{:?} {l}", now - start);
        match cmd {
            "hover" => {
                let (x, y) = arg.split_once(' ').unwrap();
                raw.events.push(Event::PointerMoved(pos2(x.parse().unwrap(), y.parse().unwrap())));
            }
            "right" => {
                let (x, y) = arg.split_once(' ').unwrap();
                let pos = pos2(x.parse().unwrap(), y.parse().unwrap());
                let b = |pressed| Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
                raw.events.extend([Event::PointerMoved(pos), b(true), b(false)]);
            }
            "wheel" => raw.events.push(Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, arg.parse().unwrap()), phase: TouchPhase::Move, source: MouseWheelSource::Wheel, modifiers: Modifiers::NONE }),
            "wait" => self.until = Instant::now() + Duration::from_secs_f32(arg.parse().unwrap()),
            "click" | "double" | "ctrl" => {
                let (x, y) = arg.split_once(' ').unwrap();
                self.ctrl = cmd == "ctrl";
                if self.ctrl {
                    raw.events.push(Event::ModifiersChanged(Modifiers::CTRL | Modifiers::COMMAND));
                }
                let p = pos2(x.parse().unwrap(), y.parse().unwrap());
                raw.events.extend([Event::PointerMoved(p), button(p, true)]);
                if cmd == "double" {
                    raw.events.extend([button(p, false), button(p, true)]);
                }
                self.release = Some(p);
            }
            "key" => {
                let key = Key::from_name(arg).unwrap();
                raw.events.extend([true, false].map(|pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }));
            }
            "type" => raw.events.push(Event::Text(arg.into())),
            "folder" => app.m.prefs.folder = arg.into(),
            "shot" => {
                let path = arg.to_string();
                ctx.request_screenshot(move |i| {
                    let mut b = format!("P6 {} {} 255\n", i.size[0], i.size[1]).into_bytes();
                    b.extend(i.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]));
                    std::fs::write(path, b).unwrap();
                });
            }
            "size" => {
                let (w, h) = arg.split_once(' ').unwrap();
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(w.parse().unwrap(), h.parse().unwrap())));
            }
            "quit" => {
                app.m.stop();
                std::process::exit(0)
            }
            _ => {}
        }
    }
}
