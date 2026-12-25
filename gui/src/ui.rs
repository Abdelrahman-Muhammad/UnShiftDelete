//! The window. Its look follows rustyfiles (https://github.com/gelenmedya/rustyfiles, MIT):
//! near-black glass, hairline borders, one inset card with toolbar, table and details.
use crate::icons::{self, FileKinds, Icon};
use crate::inside::Inside;
use crate::intro::{self, Intro};
use crate::mascot::{self, Mascot};
use crate::model::{self, Job, Kind, List, Model, Row, View};
use crate::prefs::{Layout, Theme, *};
use crate::preview::Preview;
use crate::setup::{self, Setup};
use crate::sys::{self, Window};
use crate::text::{line, width};
use crate::theme::{self, pal, round, veil};
pub use crate::widgets::bold;
use crate::update::{self, Update};
use crate::widgets::*;
use eframe::egui::{self, *};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
#[cfg(feature = "selftest")]
use std::time::Instant;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use undelete_watch::chance::Media;
use undelete_watch::win::{local_date_time, now};

#[path = "alert.rs"]
mod alert;
#[path = "deep.rs"]
pub(crate) mod deep;
#[path = "home.rs"]
mod home;
#[path = "lost.rs"]
mod lost;

const SIDE: f32 = 222.0;
const CAPTION: f32 = 54.0;
const TOOLS: f32 = 62.0;
/// Between the panels, and around them.
const GAP: f32 = 10.0;
const HEAD: f32 = 30.0;
const CHIPS: f32 = 40.0;
/// The bar that floats over the list.
const BAR: f32 = 54.0;
const DETAILS: f32 = 288.0;

fn chance_color(percent: u8) -> Color32 {
    match percent {
        85.. => pal().good,
        30.. => pal().fair,
        _ => pal().poor,
    }
}

fn size_text(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1048575 => format!("{:.1} KB", n as f64 / 1024.0),
        1048576..=1073741823 => format!("{:.1} MB", n as f64 / 1048576.0),
        _ => format!("{:.2} GB", n as f64 / 1073741824.0),
    }
}

fn ago(t: i64) -> String {
    match (now() - t) / 10_000_000 {
        ..=9 => "just now".into(),
        s @ 10..=59 => format!("{s} s ago"),
        s @ 60..=3599 => format!("{} min ago", s / 60),
        s @ 3600..=86399 => format!("{} h ago", s / 3600),
        s @ 86400..=604799 => format!("{} d ago", s / 86400),
        _ => local_date_time(t)[..10].into(),
    }
}

/// How the protection of one folder is doing.
fn guard_state(m: &Model, folder: &str) -> intro::State {
    let s = folder.chars().next().and_then(|c| m.drives.get(&c)).map(|d| &d.guarding);
    let files = |n: usize| if n == 1 { "1 file".to_string() } else { format!("{n} files") };
    match s.map(|s| (s, s.folders.iter().find(|x| x.0 == folder))) {
        Some((s, _)) if s.error.is_some() => (&icons::WARN, pal().poor, format!("Not protected: {}", s.error.as_ref().unwrap())),
        Some((_, Some((_, None)))) => (&icons::WARN, pal().fair, "The folder is not there".into()),
        Some((s, Some((_, Some(n))))) if s.scanning => (&icons::CLOCK, pal().accent, format!("Protecting, {} so far", files(*n))),
        Some((s, Some((_, Some(n))))) if s.skipped > 0 => (&icons::SHIELD, pal().good, format!("{} safe, {} on this drive could not be", files(*n), s.skipped)),
        Some((_, Some((_, Some(n))))) => (&icons::SHIELD, pal().good, format!("{} safe", files(*n))),
        _ => (&icons::CLOCK, pal().accent, "Starting".into()),
    }
}

pub struct App {
    pub m: Model,
    window: Window,
    settings: bool,
    /// The choices last written to disk.
    saved: Option<Prefs>,
    /// Whether Windows was light when the colours were worked out.
    system: Option<egui::Theme>,
    /// Answers to the dialogs, which run on threads of their own.
    picked: (Sender<Picked>, Receiver<Picked>),
    preview: Preview,
    inside: Inside,
    alerts: alert::Alerts,
    update: Update,
    mascot: Mascot,
    /// The introduction, while it is open.
    intro: Option<Intro>,
    /// A file to scroll to.
    reveal: Option<usize>,
    /// Where a Shift selection starts.
    anchor: Option<usize>,
    kinds: FileKinds,
    drives: Vec<(char, String, f32)>,
    /// Every drive that a deep scan can search.
    disks: Vec<deep::Disk>,
    drive_info: Receiver<Vec<deep::Disk>>,
    /// What Windows does with the program, once known.
    setup: Option<Setup>,
    /// The questions about a lost file, while they are open.
    lost: Option<lost::Lost>,
    /// Started by Windows, so the window goes away after this many frames.
    hide: u8,
    save: Sender<Prefs>,
    picking: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    _tray: TrayIcon,
    #[cfg(feature = "selftest")]
    test: crate::selftest::Script,
}

impl App {
    pub fn new(ctx: &Context, window: Window, icon: Vec<u8>, hidden: bool) -> Result<App, Box<dyn std::error::Error + Send + Sync>> {
        let quit = Arc::new(AtomicBool::new(false));
        let menu = Menu::new();
        let (open, exit) = (MenuItem::new("Open", true, None), MenuItem::new("Quit", true, None));
        menu.append_items(&[&open, &exit])?;
        let tray = TrayIconBuilder::new()
            .with_tooltip(format!("{} is watching for deleted files", crate::NAME))
            .with_icon(tray_icon::Icon::from_rgba(icon, 32, 32)?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        // A hidden window gets no frames, so the tray shows it directly.
        let c = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                window.show();
                c.request_repaint();
            }
        }));
        let (c, q, exit) = (ctx.clone(), quit.clone(), exit.id().clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            q.store(*e.id() == exit, Ordering::Relaxed);
            window.show();
            c.request_repaint();
        })));
        let c = ctx.clone();
        let mut m = Model::start(move || c.request_repaint());
        m.view = View::Home;
        // Anything that touches a disk happens off this thread, so the window never waits for one.
        let (tell, drive_info) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || loop {
            let read = undelete_watch::win::searchable_drives()
                .into_iter()
                .map(|(letter, removable)| {
                    let (label, used) = sys::drive_info(letter);
                    deep::Disk { letter, label, used, removable, system: undelete_watch::win::file_system(letter).unwrap_or_default() }
                })
                .collect();
            #[cfg(feature = "selftest")]
            let read = crate::demo::disks().unwrap_or(read);
            if tell.send(read).is_err() {
                return;
            }
            c.request_repaint();
            // Soon enough for a card that was just put in.
            std::thread::sleep(Duration::from_secs(8));
        });
        let picked = channel::<Picked>();
        let (tell, c) = (picked.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tell.send(Picked::Setup(setup::look(), None));
            // Folders chosen in Explorer, which another copy of the program leaves for this one.
            loop {
                for f in crate::asks::take() {
                    let _ = tell.send(Picked::Asked(f));
                }
                c.request_repaint();
                crate::asks::wait();
            }
        });
        let (save, saves) = channel::<Prefs>();
        std::thread::spawn(move || saves.iter().for_each(|p| p.save()));
        Ok(App {
            m,
            window,
            settings: false,
            saved: None,
            system: None,
            picked,
            preview: Preview::new(ctx),
            inside: Inside::new(ctx),
            alerts: Default::default(),
            update: Default::default(),
            intro: None,
            mascot: Mascot::default(),
            reveal: None,
            anchor: None,
            kinds: FileKinds::new(ctx),
            drives: Vec::new(),
            disks: Vec::new(),
            drive_info,
            setup: None,
            lost: None,
            hide: if hidden { 2 } else { 0 },
            save,
            picking: Default::default(),
            quit,
            _tray: tray,
            #[cfg(feature = "selftest")]
            test: Default::default(),
        })
    }

    /// Asks for the target folder, then restores `then` into it.
    fn pick(&self, ctx: &Context, then: Vec<usize>) {
        if self.picking.swap(true, Ordering::Relaxed) {
            return;
        }
        let (tx, ctx, picking) = (self.picked.0.clone(), ctx.clone(), self.picking.clone());
        std::thread::spawn(move || {
            if let Some(p) = rfd::FileDialog::new().set_title("Save restored files to (another drive)").pick_folder() {
                let _ = tx.send(Picked::Save(then, p.to_string_lossy().into_owned()));
            }
            picking.store(false, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }

    /// Protects `folder`, or one to be chosen, if that is possible.
    fn protect(&self, ctx: &Context, folder: Option<String>) {
        if self.picking.swap(true, Ordering::Relaxed) {
            return;
        }
        let (tx, ctx, picking) = (self.picked.0.clone(), ctx.clone(), self.picking.clone());
        std::thread::spawn(move || {
            let choose = || Some(rfd::FileDialog::new().set_title("Choose a folder to protect").pick_folder()?.to_string_lossy().into_owned());
            if let Some(f) = folder.or_else(choose) {
                match undelete_watch::vault::check_folder(&f) {
                    Ok(f) => _ = tx.send(Picked::Protect(f)),
                    Err(why) => _ = rfd::MessageDialog::new().set_level(rfd::MessageLevel::Info).set_title(crate::NAME).set_description(format!("{why}.\n\n{f}")).show(),
                }
            }
            picking.store(false, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }

    /// Deletes kept files for good, once the user agrees.
    fn forget(&self, ctx: &Context, ids: Vec<usize>) {
        if ids.is_empty() || self.picking.swap(true, Ordering::Relaxed) {
            return;
        }
        let what = match ids[..] {
            [id] => self.m.row(id).map_or(String::new(), |r| r.name().to_string()),
            _ => format!("{} kept files", ids.len()),
        };
        let (tx, ctx, picking) = (self.picked.0.clone(), ctx.clone(), self.picking.clone());
        std::thread::spawn(move || {
            let ask = rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title("Delete for good?")
                .set_description(format!("{what}\n\nThe kept contents are deleted and their space is freed. They may not come back after this."))
                .set_buttons(rfd::MessageButtons::YesNo);
            if ask.show() == rfd::MessageDialogResult::Yes {
                let _ = tx.send(Picked::Forget(ids));
            }
            picking.store(false, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }

    fn restore(&mut self, ctx: &Context, ids: Vec<usize>) {
        let ids: Vec<usize> = ids.into_iter().filter(|id| self.m.row(*id).is_some_and(can_restore)).collect();
        let (here, ids): (Vec<usize>, Vec<usize>) = ids.into_iter().partition(|id| self.m.row(*id).is_some_and(|r| r.in_place()));
        here.iter().for_each(|id| self.m.restore(*id, ""));
        if ids.is_empty() {
            return;
        }
        // Saving onto the same drive is refused by the engine, so ask for a better folder first.
        let clash = |f: &String| ids.iter().any(|id| self.m.row(*id).is_some_and(|r| f.to_uppercase().starts_with(r.drive)));
        match Some(self.m.prefs.folder.clone()).filter(|f| !f.is_empty() && !clash(f)) {
            Some(f) => self.m.restore_all(&ids, &f),
            None => self.pick(ctx, ids),
        }
    }

    fn caption(&mut self, ui: &mut Ui, r: Rect, good: usize) {
        let ctx = ui.ctx().clone();
        // Behind everything else, so controls on top still get their clicks.
        let drag = ui.interact(r, Id::unique("drag"), Sense::click_and_drag());
        let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        if drag.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        } else if drag.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let p = ui.painter().clone();
        let cy = r.center().y;
        mascot::logo().paint_at(ui, Rect::from_center_size(pos2(r.left() + 30.0, cy), Vec2::splat(32.0)));
        line(&p, pos2(r.left() + 51.0, cy + 1.0), 160.0, crate::NAME, strong(14.5), pal().text);

        let (left, right) = (r.left() + 168.0, r.right() - 156.0);
        // Beside the search, as both narrow the list down.
        let offer = (self.m.view == View::Deleted || self.m.view == View::Deep && !self.deep_waits()) && !self.settings;
        let (name, n, on) = ("Good chance", good.to_string(), self.m.good);
        let (a, b) = (if right - left > 380.0 { width(&p, name, &strong(13.0)) + 7.0 } else { 0.0 }, width(&p, &n, &body(12.0)));
        let w = a + b + 45.0;
        // In the middle of the window, and in the same place on every page. Only a narrow window
        // pushes it aside.
        let end = right - w - 8.0;
        let wide = (end - left).min(440.0);
        let field = Rect::from_min_size(pos2((r.center().x - wide / 2.0).clamp(left, end - wide), cy - 18.0), vec2(wide, 36.0));
        if offer {
            let c = Rect::from_min_size(pos2(field.right() + 8.0, field.top()), vec2(w, field.height()));
            let resp = tip(ui.interact(c, Id::unique("good chance"), Sense::click()), if on { "Showing only files with 85% or more. Click to show all." } else { "Good chance: show only files with 85% or more" });
            let ink = if on { pal().ink } else { pal().text };
            p.rect_filled(c, round(11.0), if on { pal().accent } else { pal().card });
            if resp.hovered() && !on {
                p.rect_filled(c, round(11.0), veil(12));
            }
            icons::DONE.paint(ui, pos2(c.left() + 20.0, cy), 16.0, if on { ink } else { pal().good });
            if a > 0.0 {
                line(&p, pos2(c.left() + 34.0, cy), a, name, strong(13.0), ink);
            }
            line(&p, pos2(c.right() - 12.0 - b, cy), b + 1.0, &n, body(12.0), if on { ink } else { pal().dim });
            if resp.clicked() {
                self.m.good = !on;
            }
        }
        let focused = ui.memory(|m| m.has_focus(Id::unique("search")));
        p.rect_filled(field, round(11.0), pal().card);
        if focused {
            p.rect_stroke(field, round(11.0), Stroke::new(1.5, pal().accent.gamma_multiply(0.8)), StrokeKind::Inside);
        }
        icons::SEARCH.paint(ui, pos2(field.left() + 18.0, cy), 14.0, pal().dim);
        let edit = Rect::from_min_max(pos2(field.left() + 34.0, cy - 9.0), pos2(field.right() - 62.0, cy + 10.0));
        let e = TextEdit::singleline(&mut self.m.search).id(Id::unique("search")).hint_text(if self.m.prefs.inside { "Search names and contents" } else { "Search names and folders" }).font(body(13.0)).frame(Frame::NONE);
        let typed = ui.put(edit, e);
        if typed.changed() {
            self.settings = false; // the results are in the list
            if self.m.view == View::Home {
                self.m.view = View::Deleted;
            }
            ctx.request_repaint();
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            typed.request_focus();
        }
        let c = Rect::from_center_size(pos2(field.right() - 20.0, cy), vec2(26.0, 26.0));
        let deep = self.m.prefs.inside;
        if deep {
            p.rect_filled(c, round(7.0), pal().accent.gamma_multiply(0.18));
        }
        let about = "Search inside documents too: text, code, PDF, Word, Excel and PowerPoint.\nReads them from the drive, so the first search takes a while.";
        if tip(button(ui, c, "search inside", &icons::NOTHING, "", true, if deep { pal().accent } else { pal().dim }), about).clicked() {
            self.m.prefs.inside = !deep;
        }
        if !self.m.search.is_empty() {
            let c = Rect::from_center_size(pos2(field.right() - 48.0, cy), vec2(24.0, 24.0));
            if button(ui, c, "clear", &icons::CLOSE, "", true, pal().dim).clicked() {
                self.m.search.clear();
            }
        }
        let buttons = [(&icons::CLOSE, if self.m.prefs.on_close == OnClose::Keep { "Close. Keeps watching beside the clock." } else { "Quit" }), (if max { &icons::UNMAXIMIZE } else { &icons::MAXIMIZE }, "Maximize"), (&icons::MINIMIZE, "Minimize")];
        for (i, (icon, name)) in buttons.into_iter().enumerate() {
            let b = Rect::from_center_size(pos2(r.right() - 26.0 - 42.0 * i as f32, cy), vec2(36.0, 30.0));
            let resp = tip(ui.interact(b, Id::unique(("win", i)), Sense::click()), name);
            if resp.hovered() {
                p.rect_filled(b, round(6.0), if i == 0 { Color32::from_rgb(196, 43, 28) } else { veil(20) });
            }
            icon.paint(ui, b.center(), if i == 1 { 12.0 } else { 15.0 }, if i == 0 && resp.hovered() { Color32::WHITE } else { pal().text });
            if resp.clicked() {
                match i {
                    0 => ctx.send_viewport_cmd(ViewportCommand::Close),
                    1 => ctx.send_viewport_cmd(ViewportCommand::Maximized(!max)),
                    _ => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                }
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, r: Rect, list: &List) {
        let p = ui.painter().clone();
        let item = |y: f32, h: f32| Rect::from_min_size(pos2(r.left() + 10.0, y), vec2(r.width() - 20.0, h));
        let slim = self.m.prefs.sidebar == Sidebar::Icons;
        let low = r.height() < 600.0; // everything closer together, so that all drives fit
        let heading = |y: f32, s: &str| _ = !slim && line(&p, pos2(r.left() + 22.0, y), 150.0, s, strong(12.0), pal().dim) > 0.0;
        let mut y = r.top() + 2.0;
        for (i, view) in View::ALL.into_iter().enumerate() {
            let (name, icon) = view_name(view);
            let b = item(y, if low { 31.0 } else { 38.0 });
            let mut resp = ui.interact(b, Id::unique(("view", name)), Sense::click());
            if slim {
                resp = tip(resp, name);
            }
            let on = self.m.view == view && !self.settings;
            if on {
                chosen(&p, b, 10.0);
            } else if resp.hovered() {
                p.rect_filled(b, round(8.0), veil(10));
            }
            icon.paint(ui, pos2(b.left() + 22.0, b.center().y), 17.0, if on { pal().accent } else { pal().soft });
            let n = list.views[i];
            if !slim {
                line(&p, pos2(b.left() + 44.0, b.center().y), 116.0, name, if on { strong(13.5) } else { body(13.5) }, if on { pal().text } else { pal().soft });
            }
            if n > 0 && !slim && view != View::Home {
                p.text(pos2(b.right() - 12.0, b.center().y), Align2::RIGHT_CENTER, n, body(12.0), pal().dim);
            }
            if resp.clicked() {
                self.end_quest();
                self.m.view = view;
                self.settings = false;
                if view == View::Home {
                    (self.m.only, self.m.good) = (None, false);
                    self.m.search.clear();
                }
                self.m.kind = None;
                self.m.selected.clear();
            }
            y += if low { 33.0 } else { 41.0 };
        }
        y += 18.0;
        heading(y, "Drives");
        // Whether all is well with watching them.
        let (say, c) = match () {
            _ if self.m.gap => ("Some deletions were missed while the PC was busy", pal().fair),
            _ if self.m.drives.values().any(|d| d.state.is_none()) => ("Reading the drives", pal().fair),
            _ => ("Watching for deleted files", pal().good),
        };
        let dot = pos2(if slim { r.center().x } else { r.right() - 22.0 }, y);
        p.circle_filled(dot, 3.5, c);
        tip(ui.interact(Rect::from_center_size(dot, Vec2::splat(20.0)), Id::unique("health"), Sense::hover()), say);
        y += 14.0;
        for (d, label, used) in &self.drives {
            if y > r.bottom() - if low { 116.0 } else { 132.0 } {
                break;
            }
            let state = self.m.drives.get(d).and_then(|d| d.state.as_ref());
            let (kind, note) = match state {
                None => ("", "Reading the drive's journal".to_string()),
                Some(Ok(Media::Hdd)) => ("HDD", "Deleted files stay until something overwrites them".into()),
                Some(Ok(Media::Trim)) => ("SSD", "This drive erases deleted files itself, so chances are low".into()),
                Some(Ok(Media::Unknown)) => ("", "Could not tell what kind of drive this is".into()),
                Some(Err(e)) => ("", format!("Not being watched: {e}")),
            };
            let b = item(y, if low { 32.0 } else { 42.0 });
            let resp = tip(ui.interact(b, Id::unique(("drive", *d)), Sense::click()), &format!("{label} ({d}:), {:.0}% full\n{note}", used * 100.0));
            let on = self.m.only == Some(*d);
            if on {
                chosen(&p, b, 10.0);
            } else if resp.hovered() {
                p.rect_filled(b, round(8.0), veil(10));
            }
            let failed = matches!(state, Some(Err(_)));
            let icon = if failed { &icons::WARN } else { &icons::DRIVE };
            icon.paint(ui, pos2(b.left() + 22.0, b.top() + 18.0), 16.0, if failed { pal().fair } else { pal().soft });
            if slim {
                p.text(pos2(b.center().x, b.bottom() - 7.0), Align2::CENTER_CENTER, format!("{d}:"), body(10.5), pal().dim);
            } else {
            line(&p, pos2(b.left() + 44.0, b.top() + 17.0), b.width() - 90.0, &format!("{label} ({d}:)"), body(13.0), pal().text);
            p.text(pos2(b.right() - 12.0, b.top() + 17.0), Align2::RIGHT_CENTER, kind, body(11.0), pal().dim);
            }
            if self.m.prefs.drive_bars && !slim && !low {
            let track = Rect::from_min_max(pos2(b.left() + 44.0, b.bottom() - 10.0), pos2(b.right() - 12.0, b.bottom() - 8.0));
            p.rect_filled(track, 1.0, veil(24));
            p.rect_filled(track.with_max_x(track.left() + track.width() * used), 1.0, if *used > 0.95 { pal().poor.gamma_multiply(0.75) } else { pal().soft.gamma_multiply(0.8) });
            }
            if resp.clicked() {
                self.m.only = if on { None } else { Some(*d) };
                self.settings = false;
                if matches!(self.m.view, View::Home | View::Deep) {
                    self.m.view = View::Deleted;
                }
                self.m.selected.clear();
            }
            y += if low { 33.0 } else { 44.0 };
        }
        if let update::State::Found(new) = self.update.state() {
            let b = item(r.bottom() - 124.0, 36.0);
            let label = format!("Update to {}", new.version);
            p.rect_filled(b, round(10.0), pal().accent.gamma_multiply(0.16));
            if tip(button(ui, b, "update", &icons::REFRESH, if slim { "" } else { &label }, true, pal().accent), &label).clicked() {
                let c = ui.ctx().clone();
                self.update.install(move || c.request_repaint());
            }
        }
        for (up, name, icon) in [(84.0, "How it works", &icons::EYE), (44.0, "Settings", &icons::SETTINGS)] {
            let b = item(r.bottom() - up, 38.0);
            let settings = up < 50.0;
            let mut resp = ui.interact(b, Id::unique(("page", name)), Sense::click());
            if slim {
                resp = tip(resp, name);
            }
            let on = settings && self.settings;
            if on {
                chosen(&p, b, 10.0);
            } else if resp.hovered() {
                p.rect_filled(b, round(10.0), veil(10));
            }
            icon.paint(ui, pos2(b.left() + 22.0, b.center().y), 17.0, if on { pal().accent } else { pal().soft });
            if !slim {
                line(&p, pos2(b.left() + 44.0, b.center().y), 140.0, name, body(13.5), if on { pal().text } else { pal().soft });
            }
            if resp.clicked() && settings {
                self.settings = !self.settings;
            } else if resp.clicked() {
                self.intro = Some(Intro::new(false));
            }
        }
    }

    fn card(&mut self, ui: &mut Ui, r: Rect, list: &List) {
        let p = ui.painter().clone();
        if self.settings || self.m.view != View::Home {
            self.mascot.left();
        }
        if self.settings {
            p.rect_filled(r, round(14.0), pal().card);
            return self.settings_page(ui, r);
        }
        if self.m.view == View::Home {
            self.m.selected.clear();
            return self.home(ui, r, list);
        }
        if self.deep_waits() {
            self.m.selected.clear();
            return self.deep_page(ui, r);
        }
        // Never act on a file that is out of sight.
        let ids: std::collections::HashSet<usize> = list.sections.iter().flat_map(|s| &s.items).map(|i| self.m.rows[*i].id).collect();
        self.m.selected.retain(|id| ids.contains(id));
        let mut main = r;
        // File names need the room more than the details do.
        if self.m.prefs.details && r.width() > 760.0 {
            main.max.x -= DETAILS + GAP;
            let d = r.with_min_x(main.right() + GAP);
            p.rect_filled(d, round(14.0), pal().card);
            self.details_panel(ui, d, list);
        }
        p.rect_filled(main, round(14.0), pal().card);
        let (tools, middle) = main.split_top_bottom_at_y(main.top() + TOOLS);
        self.toolbar(ui, tools, list, r.width() > 760.0);
        let mut middle = middle;
        if self.m.view == View::Deep || self.m.quest.is_some() {
            let (row, rest) = middle.split_top_bottom_at_y(middle.top() + deep::ROW);
            self.above(ui, row);
            middle = rest;
        }
        let guard = self.m.view == View::Protected;
        let folders = self.m.prefs.protect.len().clamp(1, 4) as f32;
        let (chips, table) = middle.split_top_bottom_at_y(middle.top() + if guard { 74.0 + folders * 34.0 } else { CHIPS });
        if guard {
            self.folders(ui, chips, list);
        } else {
            self.chips(ui, chips, list);
        }
        self.table(ui, table, list);
        if !self.m.selected.is_empty() || self.m.view == View::Bin {
            let w = (main.width() - 28.0).min(720.0);
            self.actions(ui, Rect::from_center_size(pos2(main.center().x, main.bottom() - 14.0 - BAR / 2.0), vec2(w, BAR)));
        }
    }

    fn selection(&self) -> Vec<usize> {
        self.m.rows.iter().filter(|r| self.m.selected.contains(&r.id)).map(|r| r.id).collect()
    }

    /// What the list shows on the left, how it is arranged on the right.
    fn toolbar(&mut self, ui: &mut Ui, r: Rect, list: &List, room: bool) {
        let p = ui.painter().clone();
        let cy = r.center().y + 2.0;
        // From the right. Labels go when there is little room.
        let wide = r.width() > 700.0;
        let mut x = r.right() - 10.0;
        let mut slot = |w: f32| {
            x -= w;
            let b = Rect::from_min_size(pos2(x, cy - 15.0), vec2(w, 30.0));
            x -= 4.0;
            b
        };
        let details = self.m.prefs.details;
        if room {
            let b = slot(34.0);
            if details {
                p.rect_filled(b, round(6.0), pal().accent.gamma_multiply(0.14));
            }
            if tip(button(ui, b, "details", &icons::PANEL, "", true, if details { pal().accent } else { pal().soft }), "Details").clicked() {
                self.m.prefs.details = !details;
            }
        }
        let mut tool = |ui: &Ui, icon: &Icon, name: &str, about: &str| {
            let b = slot(if wide { width(&p, name, &body(13.0)) + 42.0 } else { 34.0 });
            tip(button(ui, b, name, icon, if wide { name } else { "" }, true, pal().soft), about)
        };
        let m = &mut self.m;
        let resp = tool(ui, &icons::PALETTE, "View", "Layout, row height and columns");
        menu(&resp, 210.0, |ui| view_menu(ui, &mut m.prefs));
        let resp = tool(ui, &icons::GROUP, "Group", "Group the list");
        menu(&resp, 210.0, |ui| {
            if menu_choice(ui, &mut m.prefs.group) {
                m.folded.clear();
            }
        });
        let resp = tool(ui, &icons::SORT, "Sort", "Sort the list");
        let prefs = &mut m.prefs;
        menu(&resp, 210.0, |ui| {
            if menu_choice(ui, &mut prefs.sort) {
                prefs.descending = best_first(prefs.sort);
            }
            menu_line(ui);
            for (down, name) in [(false, "Ascending"), (true, "Descending")] {
                if menu_item(ui, (prefs.descending == down).then_some(&icons::CHECK), name, "").clicked() {
                    prefs.descending = down;
                }
            }
        });
        let resp = tool(ui, &icons::FILTER, "Clean up", "Choose what to keep out of the list");
        menu(&resp, 330.0, |ui| cleanup(ui, m));

        if matches!(self.m.view, View::Deleted | View::Bin) {
            let b = slot(34.0);
            let turning = self.m.refreshing();
            // The icon is painted here, as it turns while the drives are looked at.
            let resp = tip(button(ui, b, "refresh", &icons::REFRESH, "", true, Color32::TRANSPARENT), "Look at everything again now (F5).\nThe list also keeps itself up to date.");
            let angle = if turning { (ui.input(|i| i.time) * 6.0 % std::f64::consts::TAU) as f32 } else { 0.0 };
            // A tick for a moment when it is done.
            match self.m.refreshed.and_then(|t| Duration::from_secs(3).checked_sub(t.elapsed())) {
                Some(left) if !turning => {
                    icons::DONE.paint(ui, b.center(), 16.0, pal().good);
                    ui.ctx().request_repaint_after(left);
                }
                _ => icons::REFRESH.paint_turned(ui, b.center(), 15.0, if turning { pal().accent } else { pal().soft }, angle),
            }
            if turning {
                ui.ctx().request_repaint();
            } else if resp.clicked() {
                self.m.refresh();
                ui.ctx().request_repaint();
            }
        }

        let mut title = view_name(self.m.view).0.to_string();
        if let Some(d) = self.m.only.filter(|_| self.m.view != View::Deep) {
            title += &format!(" on {d}:");
        }
        let left = r.left() + 16.0;
        let w = line(&p, pos2(left, cy), (x - left - 20.0).max(40.0), &title, strong(21.0), pal().text);
        let shown: usize = list.sections.iter().map(|s| s.items.len()).sum();
        let mut note = format!("{shown} shown");
        if list.hidden > 0 {
            note += &format!("  ·  {} hidden", list.hidden);
        }
        let (read, all) = self.inside.progress;
        if read < all {
            note = format!("{shown} shown  ·  looking inside, {read} of {all}");
        }
        if x - left - w > width(&p, &note, &body(12.5)) + 30.0 {
            line(&p, pos2(left + w + 12.0, cy + 2.0), 300.0, &note, body(12.5), pal().dim);
        }
    }

    /// The bar at the bottom: what is selected, and what to do with it.
    fn actions(&mut self, ui: &mut Ui, r: Rect) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        ui.interact(r, Id::unique("bar"), Sense::click()); // so that clicks do not reach the rows below
        floating(&p, r, 15.0);
        let cy = r.center().y;
        let ids = self.selection();
        let rows: Vec<&Row> = ids.iter().filter_map(|id| self.m.row(*id)).collect();
        let ready = rows.iter().filter(|r| can_restore(r)).count();
        let bin = self.m.view == View::Bin;
        let done = match rows[..] {
            [Row { job: Job::Done { path, .. }, .. }] => Some(path.clone()),
            _ => None,
        };
        let size: u64 = rows.iter().filter_map(|r| r.size).sum();
        let running = rows.iter().any(|r| r.job == Job::Running);
        let in_place = !rows.is_empty() && rows.iter().all(|r| r.in_place());

        let (label, icon, on) = match () {
            _ if done.is_some() => ("Show in folder".to_string(), &icons::FOLDER_OPEN, true),
            _ if bin && ids.is_empty() => ("Open Recycle Bin".into(), &icons::TRASH, true),
            _ if running && ready == 0 => ("Restoring".into(), &icons::RESTORE, false),
            _ if ready > 1 => (format!("Restore {ready} files"), &icons::RESTORE, true),
            _ => ("Restore".into(), &icons::RESTORE, ready > 0),
        };
        let w = width(&p, &label, &strong(13.5)) + 58.0;
        let go = Rect::from_min_size(pos2(r.right() - 10.0 - w, cy - 17.0), vec2(w, 34.0));
        let clicked = primary(ui, go, &label, icon, on).clicked();

        // Left: the selection, or that all is well.
        let x = r.left() + 16.0;
        let used = if ids.is_empty() {
            let live = self.m.drives.values().filter(|d| matches!(d.state, Some(Ok(_)))).count();
            let (text, c) = match () {
                _ if self.m.gap => ("Some deletions were missed while the PC was busy".to_string(), pal().fair),
                _ if self.m.drives.values().any(|d| d.state.is_none()) => ("Reading the drives".into(), pal().fair),
                _ => (format!("Watching {live} {}", if live == 1 { "drive" } else { "drives" }), pal().good),
            };
            p.circle_filled(pos2(x + 3.0, cy), 3.0, c);
            14.0 + line(&p, pos2(x + 14.0, cy), r.width() * 0.4, &text, body(12.5), pal().dim)
        } else {
            let w = line(&p, pos2(x, cy), 200.0, &format!("{} selected", ids.len()), strong(13.0), pal().text);
            let more = if size > 0 { line(&p, pos2(x + w + 10.0, cy), 90.0, &size_text(size), body(12.5), pal().dim) + 10.0 } else { 0.0 };
            let b = Rect::from_min_size(pos2(x + w + more + 8.0, cy - 13.0), vec2(26.0, 26.0));
            if tip(button(ui, b, "clear selection", &icons::CLOSE, "", true, pal().dim), "Clear the selection (Esc)").clicked() {
                self.m.selected.clear();
            }
            w + more + 34.0
        };
        if bin || self.m.view == View::Protected || in_place {
            if ready > 0 && done.is_none() {
                let text = if ready > 1 { "They go back to their folders" } else { "It goes back to its folder" };
                let w = width(&p, text, &body(12.5));
                if go.left() - x - used > w + 30.0 {
                    line(&p, pos2(go.left() - 14.0 - w, cy), w + 1.0, text, body(12.5), pal().dim);
                }
            }
        } else {
            let folder = &self.m.prefs.folder;
            let text = if folder.is_empty() { "Choose where to save".to_string() } else { format!("Save to {folder}") };
            let w = (width(&p, &text, &body(13.0)) + 42.0).min(go.left() - x - used - 24.0);
            if w > 60.0 {
                let b = Rect::from_min_size(pos2(go.left() - 8.0 - w, cy - 16.0), vec2(w, 32.0));
                p.rect_filled(b, round(9.0), veil(10));
                let about = format!("Restored files are saved here. It must be on another drive.\n{folder}");
                if tip(button(ui, b, "folder", &icons::FOLDER_IN, &text, true, pal().soft), &about).clicked() {
                    self.pick(&ctx, vec![]);
                }
            }
        }
        if clicked {
            match done {
                Some(path) => sys::show_in_folder(&path),
                None if bin && ids.is_empty() => sys::open_recycle_bin(),
                None => self.restore(&ctx, ids),
            }
        }
    }

    /// What covers the window: a file shown large, or the introduction.
    fn overlays(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let one = match self.selection()[..] {
            [id] => self.m.rows.iter().find(|r| r.id == id),
            _ => None,
        };
        let Some(row) = one else {
            self.preview.open = false;
            self.introduce(&ctx);
            return self.ask_lost(&ctx);
        };
        let c = chance_color(row.est.percent);
        let note = if row.binned { "In the Recycle Bin".to_string() } else if row.earlier() { "Earlier version".into() } else if row.kept.is_some() { "Kept whole".into() } else if row.from_snapshot() { "Whole, in a Windows snapshot".into() } else { format!("{}% chance", row.est.percent) };
        let size = row.size.map_or(String::new(), size_text);
        let own = self.m.prefs.icons == FileIcons::Coloured;
        let kind = self.kinds.get(row.name());
        if self.preview.large(&ctx, row, &self.m, kind, own, (&size, &note, c), can_restore(row)) {
            let id = row.id;
            self.restore(&ctx, vec![id]);
        }
        self.introduce(&ctx);
        self.ask_lost(&ctx);
    }

    fn introduce(&mut self, ctx: &Context) {
        let Some(i) = &mut self.intro else { return };
        let drives: Vec<(char, Option<bool>)> = self.m.drives.iter().map(|(c, d)| (*c, match d.state { Some(Ok(Media::Trim)) => Some(true), Some(Ok(Media::Hdd)) => Some(false), _ => None })).collect();
        let folders: Vec<_> = self.m.prefs.protect.iter().map(|f| (f.clone(), guard_state(&self.m, f))).collect();
        match i.show(ctx, &drives, &folders, &mut self.m.prefs.theme, self.setup.map(|s| s.start), &mut self.m.prefs.updates) {
            intro::Say::Nothing => {}
            intro::Say::Close => (self.intro, self.m.prefs.introduced) = (None, true),
            intro::Say::Start(on) => self.set_up(ctx, true, on),
            intro::Say::Add => self.protect(ctx, None),
            intro::Say::Remove(f) => self.m.prefs.protect.retain(|x| *x != f),
        }
    }

    /// The protected folders and how each is doing.
    fn folders(&mut self, ui: &mut Ui, r: Rect, list: &List) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let cy = r.top() + 20.0;
        let add = Rect::from_min_size(pos2(r.right() - 122.0, cy - 15.0), vec2(112.0, 30.0));
        p.rect_filled(add, round(7.0), pal().accent.gamma_multiply(0.18));
        if button(ui, add, "add folder", &icons::SHIELD, "Add folder", true, pal().accent).clicked() {
            self.protect(&ctx, None);
        }
        let kept: Vec<usize> = self.m.rows.iter().filter(|r| r.kept.is_some() && matches!(r.job, Job::Idle | Job::Failed(_))).map(|r| r.id).collect();
        let bytes: u64 = self.m.drives.values().map(|d| d.guarding.kept_bytes).sum();
        let (mut clear, mut end) = (false, add.left());
        if !kept.is_empty() {
            let label = format!("Delete all kept, {}", size_text(bytes));
            let w = width(&p, &label, &body(13.0)) + 44.0;
            let b = Rect::from_min_size(pos2(add.left() - 6.0 - w, cy - 15.0), vec2(w, 30.0));
            clear = tip(button(ui, b, "delete kept", &icons::TRASH, &label, true, pal().soft), "Kept files stay until you delete them, and take up their space until then.").clicked();
            end = b.left();
        }
        if clear {
            self.forget(&ctx, kept);
        }
        // Which of the kept files the list shows.
        let mut x = r.left() + 10.0;
        for (earlier, name, about) in [(false, "Deleted", "Files deleted from your folders"), (true, "Earlier versions", "What was in a document before it was saved again")] {
            let n = list.kept[earlier as usize].to_string();
            let (a, b) = (width(&p, name, &body(12.5)), width(&p, &n, &body(11.5)));
            let c = Rect::from_min_size(pos2(x, cy - 13.0), vec2(a + b + 28.0, 26.0));
            if c.right() > end {
                break;
            }
            let on = self.m.earlier == earlier;
            let resp = tip(ui.interact(c, Id::unique(("kept", name)), Sense::click()), about);
            p.rect_filled(c, round(13.0), if on { pal().text } else { veil(if resp.hovered() { 20 } else { 9 }) });
            line(&p, pos2(x + 11.0, cy), a + 1.0, name, body(12.5), if on { pal().card } else { pal().soft });
            line(&p, pos2(x + 17.0 + a, cy), b + 1.0, &n, body(11.5), if on { pal().card.gamma_multiply(0.75) } else { pal().dim });
            if resp.clicked() {
                self.m.earlier = earlier;
                self.m.selected.clear();
            }
            x = c.right() + 6.0;
        }

        let note = "Deleted files still take up space, so a mistake can be undone. To free it, delete them here.";
        line(&p, pos2(r.left() + 16.0, r.bottom() - 18.0), r.width() - 32.0, note, body(12.5), pal().dim);

        let area = Rect::from_min_max(pos2(r.left() + 10.0, r.top() + 40.0), pos2(r.right() - 8.0, r.bottom() - 32.0));
        if self.m.prefs.protect.is_empty() {
            line(&p, pos2(area.left() + 6.0, area.top() + 17.0), area.width(), "No folders yet. Start with the ones you would miss most.", body(13.0), pal().soft);
            return;
        }
        let mut gone = None;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical().id_salt("folders").auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for f in &self.m.prefs.protect {
                    let (b, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
                    let b = b.shrink2(vec2(0.0, 2.0));
                    let p = ui.painter().clone();
                    p.rect_filled(b, round(7.0), veil(9));
                    let (icon, c, text) = guard_state(&self.m, f);
                    icon.paint(ui, pos2(b.left() + 17.0, b.center().y), 15.0, c);
                    let w = width(&p, &text, &body(12.5)).min(b.width() * 0.5);
                    line(&p, pos2(b.left() + 34.0, b.center().y), b.width() - w - 90.0, f, body(13.0), pal().text);
                    line(&p, pos2(b.right() - 38.0 - w, b.center().y), w + 1.0, &text, body(12.5), c);
                    let x = Rect::from_center_size(pos2(b.right() - 17.0, b.center().y), vec2(24.0, 24.0));
                    if tip(button(ui, x, &format!("unprotect {f}"), &icons::CLOSE, "", true, pal().dim), "Stop protecting. What was already kept stays.").clicked() {
                        gone = Some(f.clone());
                    }
                }
            });
        });
        if let Some(f) = gone {
            self.m.prefs.protect.retain(|x| *x != f);
        }
    }

    /// Kinds of file, to show only one of them.
    fn chips(&mut self, ui: &mut Ui, r: Rect, list: &List) {
        let p = ui.painter().clone();
        let cy = r.center().y;
        let mut chips: Vec<(Option<Kind>, &str, usize)> = vec![(None, "All", list.kinds.iter().sum())];
        chips.extend(Kind::ALL.iter().map(|(k, name)| (Some(*k), *name, list.kinds[*k as usize])).filter(|c| c.2 > 0 || self.m.kind == c.0));
        let size = |name: &str, n: usize| (width(&p, name, &body(12.5)), width(&p, &n.to_string(), &body(11.5)));
        let whole: f32 = chips.iter().map(|c| (c.0, size(c.1, c.2))).map(|(k, (a, b))| a + b + if k.is_some() { 54.0 } else { 32.0 }).sum();
        // Names go first when there is little room, then the last kinds move into a menu.
        let room = r.width() - 20.0;
        let named = whole < room;
        let mut rest = Vec::new();
        if !named {
            let wide = |c: &(Option<Kind>, &str, usize)| {
                let (a, b) = size(c.1, c.2);
                b + 32.0 + if c.0.is_none() { a } else { 16.0 }
            };
            while chips.iter().map(wide).sum::<f32>() + if rest.is_empty() { 0.0 } else { 40.0 } > room && chips.len() > 1 {
                // The chosen one stays in sight.
                let last = chips.iter().rposition(|c| c.0.is_some() && c.0 != self.m.kind);
                let Some(i) = last else { break };
                rest.insert(0, chips.remove(i));
            }
        }
        let mut x = r.left() + 10.0;
        for (kind, name, n) in chips {
            let (a, b) = size(name, n);
            // An icon, its name if there is room, and how many.
            let head = match kind {
                None => a,
                Some(_) if named => a + 22.0,
                Some(_) => 16.0,
            };
            let c = Rect::from_min_size(pos2(x, cy - 13.0), vec2(head + b + 26.0, 26.0));
            let on = self.m.kind == kind;
            let mut resp = ui.interact(c, Id::unique(("chip", name)), Sense::click());
            if on {
                p.rect_filled(c, round(13.0), pal().text);
            } else {
                p.rect_filled(c, round(13.0), veil(if resp.hovered() { 20 } else { 9 }));
            }
            let ink = if on { pal().card } else { pal().soft };
            if let Some(k) = kind {
                kind_icon(k).paint(ui, pos2(x + 17.0, cy), 14.0, ink);
            }
            if kind.is_none() || named {
                line(&p, pos2(x + 10.0 + head - a, cy), a + 1.0, name, body(12.5), ink);
            } else {
                resp = tip(resp, name);
            }
            line(&p, pos2(x + 16.0 + head, cy), b + 1.0, &n.to_string(), body(11.5), if on { pal().card.gamma_multiply(0.75) } else { pal().dim });
            if resp.clicked() {
                self.m.kind = if on { None } else { kind };
            }
            x = c.right() + 6.0;
        }
        if !rest.is_empty() {
            let c = Rect::from_min_size(pos2(x, cy - 13.0), vec2(34.0, 26.0));
            let resp = tip(ui.interact(c, Id::unique("more kinds"), Sense::click()), "More types");
            p.rect_filled(c, round(13.0), veil(if resp.hovered() { 20 } else { 9 }));
            icons::DOWN.paint(ui, c.center(), 14.0, pal().soft);
            menu(&resp, 190.0, |ui| {
                for (kind, name, n) in rest {
                    if menu_item(ui, kind.map(kind_icon), name, &n.to_string()).clicked() {
                        self.m.kind = kind;
                        Popup::close_all(ui.ctx());
                    }
                }
            });
        }
    }

    fn table(&mut self, ui: &mut Ui, r: Rect, list: &List) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let cards = self.m.prefs.layout == Layout::Cards;
        let tall = self.m.prefs.layout == Layout::List;
        let headed = !cards && !tall;
        // Columns, from the right. The folder gives way first when there is little room.
        let prefs = &mut self.m.prefs;
        let exact = prefs.dates == Dates::Exact;
        let mut edge = r.right() - 104.0;
        let mut columns = vec![(Sort::Chance, "Chance", edge, r.right())];
        for (on, sort, name, w) in [
            (prefs.column_size, Sort::Size, "Size", 88.0),
            (prefs.column_time, Sort::Time, if self.m.view == View::Deep { "Changed" } else { "Deleted" }, if exact { 136.0 } else { 104.0 }),
            (prefs.column_kind, Sort::Kind, "Type", 96.0),
        ] {
            if on && edge - w - r.left() > 180.0 {
                columns.push((sort, name, edge - w, edge));
                edge -= w;
            }
        }
        if prefs.column_folder && edge - r.left() > 340.0 {
            let x = r.left() + (edge - r.left()) * 0.52;
            columns.push((Sort::Folder, "Original folder", x, edge));
            edge = x;
        }
        columns.push((Sort::Name, "Name", r.left() + 14.0, edge));
        let head = r.with_max_y(r.top() + if headed { HEAD } else { 0.0 });
        for (sort, name, x, end) in columns.iter().copied().filter(|_| headed) {
            let b = Rect::from_min_max(pos2(x - 6.0, head.top() + 3.0), pos2(end - 8.0, head.bottom() - 3.0));
            let resp = ui.interact(b, Id::unique(("sort", name)), Sense::click());
            let on = prefs.sort == sort;
            let c = if on || resp.hovered() { pal().text } else { pal().soft };
            let w = line(&p, pos2(x, head.center().y), end - x - 20.0, name, body(12.5), c);
            if on {
                let icon = if prefs.descending { &icons::DOWN } else { &icons::UP };
                icon.paint(ui, pos2(x + w + 10.0, head.center().y), 12.0, pal().soft);
            }
            if resp.clicked() {
                prefs.descending = if on { !prefs.descending } else { best_first(sort) };
                prefs.sort = sort;
            }
        }
        if headed {
            p.hline(r.x_range().shrink(1.0), head.bottom(), hairline());
        }
        let area = Rect::from_min_max(pos2(r.left() + 5.0, head.bottom() + 4.0), r.max - vec2(3.0, 1.0));
        if list.sections.is_empty() {
            return self.nothing(ui, area, list.hidden);
        }

        // Lay everything out by height, then draw only what is on screen.
        let row_h = match (cards, prefs.rows) {
            (true, RowSize::Compact) => 58.0,
            (true, RowSize::Normal) => 68.0,
            (true, RowSize::Relaxed) => 78.0,
            _ if tall => match prefs.rows {
                RowSize::Compact => 46.0,
                RowSize::Normal => 56.0,
                RowSize::Relaxed => 66.0,
            },
            (_, RowSize::Compact) => 26.0,
            (_, RowSize::Normal) => 32.0,
            (_, RowSize::Relaxed) => 40.0,
        };
        let across = if cards { ((area.width() / 250.0) as usize).max(1) } else { 1 };
        let grouped = prefs.group != Group::None;
        let (mut lines, mut y) = (Vec::new(), 0.0);
        let mut shown: Vec<usize> = Vec::new(); // ids, in the order on screen
        for s in &list.sections {
            if grouped {
                lines.push((y, 34.0, Some(s), &s.items[..0], 0));
                y += 34.0;
                if self.m.folded.contains(&s.title) {
                    continue;
                }
            }
            for chunk in s.items.chunks(across) {
                lines.push((y, row_h, None, chunk, shown.len()));
                shown.extend(chunk.iter().map(|i| self.m.rows[*i].id));
                y += row_h;
            }
            if grouped {
                y += 6.0;
            }
        }
        if !self.m.selected.is_empty() || self.m.view == View::Bin {
            y += BAR + 24.0; // the last rows can be scrolled out from under the bar
        }
        let (height, prefs, mut act) = (y, self.m.prefs.clone(), None);
        let reveal = self.reveal.take();
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical().id_salt("table").auto_shrink(false).show_viewport(ui, |ui, view| {
                ui.set_height(height);
                ui.set_width(ui.available_width());
                let origin = ui.max_rect().min;
                if let Some(l) = reveal.and_then(|id| lines.iter().find(|l| l.3.iter().any(|i| self.m.rows[*i].id == id))) {
                    let r = Rect::from_min_size(origin + vec2(0.0, l.0), vec2(10.0, l.1)).expand2(vec2(0.0, 6.0));
                    ui.scroll_to_rect_animation(r.with_max_y(r.bottom() + BAR + 20.0), None, style::ScrollAnimation::none());
                }
                let first = lines.partition_point(|l| l.0 + l.1 < view.top());
                for (y, h, section, items, at) in lines[first..].iter().copied().take_while(|l| l.0 < view.bottom()) {
                    let whole = Rect::from_min_size(origin + vec2(0.0, y), vec2(area.width(), h));
                    if let Some(s) = section {
                        self.section(ui, whole, s, &mut act);
                        continue;
                    }
                    for (k, i) in items.iter().enumerate() {
                        let w = whole.width() / across as f32;
                        let rect = Rect::from_min_size(whole.min + vec2(w * k as f32, 0.0), vec2(w, h));
                        let row = &self.m.rows[*i];
                        let resp = ui.interact(rect, Id::unique(("row", row.id)), Sense::click());
                        let selected = self.m.selected.contains(&row.id);
                        let back = rect.shrink2(if cards { vec2(4.0, 4.0) } else { vec2(2.0, 1.0) });
                        let p = ui.painter().clone();
                        if cards {
                            p.rect_filled(back, round(8.0), veil(9));
                        } else if prefs.striped && (at + k) % 2 == 1 {
                            p.rect_filled(back, round(6.0), veil(6));
                        }
                        if selected {
                            chosen(&p, back, 10.0);
                        } else if resp.contains_pointer() {
                            p.rect_filled(back, round(10.0), veil(9));
                        }
                        let kind = self.kinds.get(row.name());
                        let own = prefs.icons == FileIcons::Coloured;
                        let copies = list.copies.get(&row.id).copied().unwrap_or(1);
                        let when = if exact { local_date_time(row.time)[..16].to_string() } else { ago(row.time) };
                        let size = row.size.map_or(String::new(), size_text);
                        let cy = rect.center().y;
                        if tall {
                            let side = (h - 18.0).min(40.0);
                            let tile = Rect::from_center_size(pos2(back.left() + 10.0 + side / 2.0, cy), Vec2::splat(side));
                            p.rect_filled(tile, round(9.0), veil(if selected { 18 } else { 11 }));
                            kind.paint(ui, tile.center(), (side * 0.55).round(), own);
                            let right = back.right() - 14.0;
                            badge(ui, row, pos2(right, cy));
                            let mut end = right - 104.0;
                            let note = |end: f32, s: &str, c| line(&p, pos2(end - width(&p, s, &body(12.5)), cy), 140.0, s, body(12.5), c);
                            note(end, &when, pal().soft);
                            end -= if exact { 128.0 } else { 88.0 };
                            if back.width() > 520.0 {
                                note(end, &size, pal().dim);
                                end -= 82.0;
                            }
                            let (x, gap) = (tile.right() + 14.0, if h < 50.0 { 8.0 } else { 9.5 });
                            named(&p, pos2(x, cy - gap), end - x, row.name(), copies);
                            line(&p, pos2(x, cy + gap), end - x, row.dir(), body(12.0), pal().dim);
                        } else if cards {
                            kind.paint(ui, pos2(back.left() + 28.0, cy), 32.0, own);
                            let (x, w) = (back.left() + 54.0, back.width() - 64.0);
                            named(&p, pos2(x, cy - 15.0), w, row.name(), copies);
                            let meta = if size.is_empty() { when } else { format!("{size}  ·  {when}") };
                            line(&p, pos2(x, cy + 1.0), w, &meta, body(12.0), pal().dim);
                            state(ui, row, pos2(x, cy + 17.0));
                        } else {
                            kind.paint(ui, pos2(r.left() + 22.0, cy), 16.0, own);
                            for &(sort, _, x, end) in &columns {
                                let (at, w) = (pos2(x, cy), end - x - 16.0);
                                match sort {
                                    Sort::Name => named(&p, at + vec2(24.0, 0.0), w - 24.0, row.name(), copies),
                                    Sort::Folder => _ = line(&p, at, w, row.dir(), body(12.5), pal().dim),
                                    Sort::Kind => _ = line(&p, at, w, row.kind.label(), body(12.5), pal().soft),
                                    Sort::Time => _ = line(&p, at, w, &when, body(12.5), pal().soft),
                                    Sort::Size => _ = line(&p, at, w, &size, body(12.5), pal().soft),
                                    Sort::Chance => state(ui, row, at),
                                }
                            }
                        }
                        if resp.clicked() {
                            act = Some(Act::Select(at + k));
                        }
                        if resp.double_clicked() {
                            act = Some(Act::Open(row.id));
                        }
                        if resp.secondary_clicked() && !selected {
                            act = Some(Act::Only(row.id));
                        }
                        Popup::context_menu(&resp).show(|ui| {
                            ui.set_width(250.0);
                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                            if can_restore(row) && menu_item(ui, Some(&icons::RESTORE), "Restore", "Enter").clicked() {
                                act = Some(Act::Restore);
                            }
                            if menu_item(ui, Some(&icons::EYE), "Quick look", "Space").clicked() {
                                act = Some(Act::Look(row.id));
                            }
                            if menu_item(ui, Some(&icons::UNMAXIMIZE), "Copy path", "").clicked() {
                                ui.ctx().copy_text(row.path.clone());
                            }
                            if menu_item(ui, Some(&icons::SEARCH), "Show only this folder", "").clicked() {
                                act = Some(Act::Search(row.dir().into()));
                            }
                            if row.kept.is_some() && menu_item(ui, Some(&icons::TRASH), "Delete for good", "").clicked() {
                                act = Some(Act::Forget);
                            }
                            if row.kept.is_none() && menu_item(ui, Some(&icons::SHIELD), "Protect this folder", "").clicked() {
                                act = Some(Act::Protect(row.dir().into()));
                            }
                            menu_line(ui);
                            if menu_item(ui, Some(&icons::HIDE), "Hide this folder", "").clicked() {
                                act = Some(Act::Hide(row.dir().to_lowercase()));
                            }
                            if !row.ext().is_empty() && menu_item(ui, Some(&icons::EYE_OFF), &format!("Hide all {} files", row.ext()), "").clicked() {
                                act = Some(Act::Hide(row.ext().into()));
                            }
                        });
                    }
                }
            });
        });
        match act {
            Some(Act::Select(at)) => {
                let (keys, this) = (ui.input(|i| i.modifiers), shown[at]);
                let from = self.anchor.and_then(|a| shown.iter().position(|id| *id == a));
                if let (true, Some(from)) = (keys.shift, from) {
                    self.m.selected = shown[from.min(at)..=from.max(at)].iter().copied().collect();
                } else {
                    if !keys.command {
                        self.m.selected.clear();
                    }
                    if !self.m.selected.remove(&this) {
                        self.m.selected.insert(this);
                    }
                    self.anchor = Some(this);
                }
            }
            Some(Act::Only(id)) => self.m.selected = [id].into(),
            Some(Act::Open(id)) => {
                self.m.selected = [id].into();
                self.restore(&ctx, vec![id]);
            }
            Some(Act::Restore) => self.restore(&ctx, self.selection()),
            Some(Act::Look(id)) => {
                (self.m.selected, self.anchor) = ([id].into(), Some(id));
                self.preview.open = true;
            }
            Some(Act::Forget) => self.forget(&ctx, self.selection()),
            Some(Act::Protect(folder)) => self.protect(&ctx, Some(folder)),
            Some(Act::Search(s)) => self.m.search = s,
            Some(Act::Hide(rule)) => {
                if !self.m.prefs.hide.contains(&rule) {
                    self.m.prefs.hide.push(rule);
                }
            }
            Some(Act::Fold(title)) => {
                if !self.m.folded.remove(&title) {
                    self.m.folded.insert(title);
                }
            }
            Some(Act::Section(ids)) => self.m.selected = ids.into_iter().collect(),
            None => {}
        }
        if ctx.memory(|m| m.focused().is_none()) && !Popup::is_any_open(&ctx) && self.intro.is_none() && self.lost.is_none() {
            // Moves through the list, also while a file is shown large.
            let step = ui.input_mut(|i| {
                let n = i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown) as isize - i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp) as isize;
                n * across as isize + i.count_and_consume_key(Modifiers::NONE, Key::ArrowRight) as isize - i.count_and_consume_key(Modifiers::NONE, Key::ArrowLeft) as isize
            });
            if step != 0 && !shown.is_empty() {
                let now = self.anchor.and_then(|a| shown.iter().position(|id| *id == a)).filter(|_| !self.m.selected.is_empty());
                let to = now.map_or(0, |n| (n as isize + step).clamp(0, shown.len() as isize - 1) as usize);
                self.m.selected = [shown[to]].into();
                (self.anchor, self.reveal) = (Some(shown[to]), Some(shown[to]));
                ctx.request_repaint();
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space)) {
                self.preview.open = !self.preview.open && self.m.selected.len() == 1;
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
                self.m.selected = shown.iter().copied().collect();
            }
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                self.restore(&ctx, self.selection());
            }
            if ui.input(|i| i.key_pressed(Key::Escape)) && !self.preview.open {
                self.m.selected.clear();
            }
        }
    }

    /// A group's title. Clicking it opens or closes the group.
    fn section(&self, ui: &Ui, r: Rect, s: &model::Section, act: &mut Option<Act>) {
        let p = ui.painter();
        let cy = r.center().y + 1.0;
        let resp = ui.interact(r, Id::unique(("section", &s.title)), Sense::click());
        let pick = Rect::from_min_size(pos2(r.right() - 82.0, cy - 12.0), vec2(74.0, 24.0));
        let hot = resp.contains_pointer();
        if hot {
            p.rect_filled(r.shrink2(vec2(2.0, 3.0)), round(6.0), veil(9));
        }
        let closed = self.m.folded.contains(&s.title);
        (if closed { &icons::RIGHT } else { &icons::DOWN }).paint(ui, pos2(r.left() + 16.0, cy), 13.0, pal().soft);
        let w = line(p, pos2(r.left() + 30.0, cy), r.width() - 270.0, &s.title, strong(13.0), pal().text);
        let mut note = s.items.len().to_string();
        if s.size > 0 {
            note += &format!("  ·  {}", size_text(s.size));
        }
        line(p, pos2(r.left() + 40.0 + w, cy), 150.0, &note, body(12.0), pal().dim);
        if hot {
            let resp = ui.interact(pick, Id::unique(("pick", &s.title)), Sense::click());
            p.rect_filled(pick, round(6.0), veil(if resp.hovered() { 30 } else { 14 }));
            p.text(pick.center(), Align2::CENTER_CENTER, "Select all", body(12.0), pal().text);
            if resp.clicked() {
                *act = Some(Act::Section(s.items.iter().map(|i| self.m.rows[*i].id).collect()));
            }
        }
        if resp.clicked() && act.is_none() {
            *act = Some(Act::Fold(s.title.clone()));
        }
    }

    fn nothing(&mut self, ui: &mut Ui, area: Rect, hidden: usize) {
        let p = ui.painter().clone();
        let msg = match self.m.view {
            _ if !self.m.search.trim().is_empty() => "No matches",
            View::Home => "",
            View::Deep => "Nothing was found that could come back",
            _ if self.m.quest.is_some() => "Nothing like that here",
            View::Deleted if self.m.good => "No deleted files with a good chance right now",
            View::Deleted => "Files you delete will appear here",
            View::Bin => "The Recycle Bin is empty",
            View::Restored => "Files you restore will appear here",
            View::Protected if self.m.prefs.protect.is_empty() => "Add a folder, and what is deleted from it can always come back whole",
            View::Protected if self.m.earlier && !self.m.prefs.versions => "Earlier versions are turned off in Settings",
            View::Protected if self.m.earlier => "Save a document in these folders, and what was in it before appears here",
            View::Protected => "What you delete from these folders will appear here",
        };
        icons::NOTHING.paint(ui, area.center() - vec2(0.0, 24.0), 34.0, veil(60));
        p.text(area.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, msg, body(13.5), pal().dim);
        if self.m.view == View::Deleted && hidden == 0 && (self.m.quest.is_some() || !self.m.search.trim().is_empty()) {
            let s = "Search the whole drive";
            let w = width(&p, s, &body(13.0)) + 44.0;
            if deep::soft(ui, area.center() + vec2(w / 2.0, 48.0), "nothing deep", &icons::SCAN, s, pal().accent).1.clicked() {
                self.go_deep();
            }
        }
        if hidden > 0 {
            let s = format!("Show {hidden} hidden");
            let w = width(&p, &s, &body(13.0)) + 44.0;
            let b = Rect::from_center_size(area.center() + vec2(0.0, 46.0), vec2(w, 30.0));
            p.rect_filled(b, round(6.0), veil(12));
            if button(ui, b, "everything", &icons::EYE, &s, true, pal().accent).clicked() {
                self.m.prefs.show_everything();
            }
        }
    }

    fn settings_page(&mut self, ui: &mut Ui, r: Rect) {
        let w = (r.width() - 40.0).min(760.0);
        let area = Rect::from_center_size(r.center(), vec2(w, r.height() - 2.0));
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical().id_salt("settings").auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let heading = |ui: &mut Ui, s: &str| {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
                    line(ui.painter(), pos2(r.left() + 2.0, r.bottom() - 16.0), 400.0, s, strong(15.0), pal().text);
                };
                let mut change = None;
                let p = &mut self.m.prefs;
                heading(ui, "Appearance");
                themes(ui, &mut p.theme);
                let row = setting(ui, "Accent colour", p.tint.label());
                let n = Accent::ALL.len() as f32;
                for (i, &a) in Accent::ALL.iter().enumerate() {
                    let c = pos2(row.right() - 12.0 - (n - 1.0 - i as f32) * 30.0, row.center().y);
                    let resp = ui.interact(Rect::from_center_size(c, vec2(28.0, 28.0)), Id::unique(("accent", a.label())), Sense::click());
                    let color = if a == Accent::Own { theme::palette(p.theme, pal().light).accent } else { theme::accent_color(a, pal().light) };
                    ui.painter().circle_filled(c, if resp.hovered() { 10.5 } else { 9.0 }, color);
                    if a == p.tint {
                        ui.painter().circle_stroke(c, 12.5, Stroke::new(1.5, color));
                    }
                    if tip(resp, a.label()).clicked() {
                        p.tint = a;
                    }
                }
                let row = setting(ui, "Background", "Glow adds a soft light in the accent colour");
                segments(ui, row, &mut p.background);
                let row = setting(ui, "Corners", "Of panels, buttons and rows");
                segments(ui, row, &mut p.corners);
                let row = setting(ui, "Sidebar", "Icons only leaves more room for the files");
                segments(ui, row, &mut p.sidebar);
                let row = setting(ui, "Text size", "Makes the whole window larger or smaller");
                segments(ui, row, &mut p.text_size);
                let row = setting(ui, "File icons", "Windows' own, or coloured by type");
                segments(ui, row, &mut p.icons);

                heading(ui, "List");
                let row = setting(ui, "Dates", "5 min ago, or the exact time");
                segments(ui, row, &mut p.dates);
                let row = setting(ui, "Striped rows", "Shades every second row");
                switch(ui, row, &mut p.striped, "striped");
                let row = setting(ui, "Drive space bars", "How full each drive is, in the sidebar");
                switch(ui, row, &mut p.drive_bars, "bars");

                heading(ui, "Safety");
                let row = setting(ui, "Warn about overwriting", "While other deleted files on that drive can still be saved");
                switch(ui, row, &mut p.rescue, "rescue");
                let row = setting(ui, "Keep earlier versions", "Of documents in protected folders, up to 2 GB on each drive");
                switch(ui, row, &mut p.versions, "versions");
                let shots = match &self.m.shots {
                    None => "Looking for them".to_string(),
                    Some(Err(_)) => "Not available on this PC".into(),
                    Some(Ok(s)) if s.is_empty() => "None now. Windows makes them if System Protection is on".into(),
                    Some(Ok(s)) => {
                        let mut d: Vec<String> = s.iter().map(|s| format!("{}:", s.drive)).collect();
                        d.sort();
                        d.dedup();
                        format!("{} on {}, the newest from {}", s.len(), d.join(" "), &local_date_time(s[0].time)[..16])
                    }
                };
                setting(ui, "Windows snapshots", &shots);

                heading(ui, "Windows");
                for (n, title, about) in [
                    (0, "Start with Windows", "Quietly, beside the clock. Files are only protected while the program runs"),
                    (1, "Show in the right-click menu", "To protect a folder. In Windows 11 it is under \"Show more options\""),
                ] {
                    let row = setting(ui, title, about);
                    let Some(s) = self.setup else {
                        ui.put(Rect::from_center_size(pos2(row.right() - 20.0, row.center().y), Vec2::splat(16.0)), Spinner::new().size(16.0).color(pal().dim));
                        continue;
                    };
                    let mut on = [s.start, s.menu][n];
                    let before = on;
                    switch(ui, row, &mut on, title);
                    if on != before {
                        change = Some((n, on));
                    }
                }

                heading(ui, "Program");
                let row = setting(ui, "When the window closes", "Keep watching beside the clock, or stop");
                segments(ui, row, &mut p.on_close);

                heading(ui, "About");
                let row = setting(ui, concat!("UnShiftDelete ", env!("CARGO_PKG_VERSION")), "Made by Abdelrahman Muhammad. Free and open source, GPL-3.0");
                let b = Rect::from_center_size(pos2(row.right() - 50.0, row.center().y), vec2(100.0, 30.0));
                ui.painter().rect_filled(b, round(6.0), veil(12));
                if tip(button(ui, b, "github", &icons::PROGRAM, "GitHub", true, pal().accent), sys::GITHUB).clicked() {
                    sys::open_page(sys::GITHUB);
                }
                let b = b.translate(vec2(-108.0, 0.0));
                ui.painter().rect_filled(b, round(6.0), veil(12));
                if button(ui, b, "licences", &icons::DOCUMENT, "Licences", true, pal().accent).clicked() {
                    sys::open_licences();
                }

                use update::State::*;
                let state = self.update.state();
                let (about, label) = match &state {
                    Unknown => ("Compares this version with the newest on GitHub".to_string(), "Check now"),
                    Looking => ("Looking on GitHub".into(), ""),
                    Newest => ("You have the newest version".into(), "Check again"),
                    Found(n) => (format!("Version {} is ready. Your settings and kept files stay", n.version), "Update"),
                    Loading(n) => (format!("Downloading version {}", n.version), ""),
                    Installing => ("Installing. The program opens again by itself".into(), ""),
                    Failed(e) => (e.clone(), "Try again"),
                };
                let row = setting(ui, "Updates", &about);
                if label.is_empty() {
                    ui.put(Rect::from_center_size(pos2(row.right() - 20.0, row.center().y), Vec2::splat(16.0)), Spinner::new().size(16.0).color(pal().dim));
                } else {
                    let b = Rect::from_center_size(pos2(row.right() - 63.0, row.center().y), vec2(126.0, 30.0));
                    ui.painter().rect_filled(b, round(6.0), veil(12));
                    if button(ui, b, "look for updates", &icons::REFRESH, label, true, pal().accent).clicked() {
                        let c = ui.ctx().clone();
                        let wake = move || c.request_repaint();
                        if matches!(state, Found(_)) { self.update.install(wake) } else { self.update.look(wake) }
                    }
                }
                let row = setting(ui, "Check for updates by itself", "Once a day. It asks before it installs anything");
                switch(ui, row, &mut p.updates, "updates");

                ui.add_space(14.0);
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                let b = row.with_max_x(row.left() + 168.0);
                ui.painter().rect_filled(b, round(6.0), veil(12));
                if button(ui, b, "reset", &icons::RESTORE, "Reset all settings", true, pal().soft).clicked() {
                    // Where to save and what to protect are not a matter of looks.
                    *p = Prefs { folder: std::mem::take(&mut p.folder), protect: std::mem::take(&mut p.protect), introduced: true, ..Default::default() };
                }
                ui.add_space(24.0);
                if let Some((n, on)) = change {
                    self.set_up(ui.ctx(), n == 0, on);
                }
            });
        });
    }

    /// Changes what Windows does with the program: starting it, or else showing it in the menu of folders.
    fn set_up(&mut self, ctx: &Context, start: bool, on: bool) {
        self.setup = None;
        let (tell, ctx) = (self.picked.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let done = if start { setup::set_start(on) } else { setup::set_menu(on) };
            let _ = tell.send(Picked::Setup(setup::look(), done.err()));
            ctx.request_repaint();
        });
    }

    fn details_panel(&mut self, ui: &mut Ui, r: Rect, list: &List) {
        let p = ui.painter().clone();
        let ids = self.selection();
        let inner = r.shrink(16.0);
        let mid = r.center().x;
        let centered = |y: f32, s: &str, f: FontId, c: Color32| {
            let w = width(&p, s, &f).min(inner.width());
            line(&p, pos2(mid - w / 2.0, y), inner.width(), s, f, c);
        };
        let [id] = ids[..] else {
            if !ids.is_empty() {
                let total: u64 = ids.iter().filter_map(|id| self.m.row(*id)?.size).sum();
                centered(r.center().y - 10.0, &format!("{} files selected", ids.len()), strong(14.0), pal().text);
                centered(r.center().y + 12.0, &size_text(total), body(12.5), pal().dim);
                return;
            }
            // Nothing selected: how the list looks as a whole.
            line(&p, pos2(inner.left(), inner.top() + 8.0), inner.width(), "Chance of return", strong(13.5), pal().text);
            let all = list.chances.iter().sum::<usize>().max(1);
            let mut y = inner.top() + 40.0;
            for (name, n, c) in [("Good", list.chances[0], pal().good), ("Some", list.chances[1], pal().fair), ("Little", list.chances[2], pal().poor)] {
                line(&p, pos2(inner.left(), y), 120.0, name, body(12.5), pal().soft);
                p.text(pos2(inner.right(), y), Align2::RIGHT_CENTER, n, body(12.5), pal().text);
                meter(&p, pos2(inner.left(), y + 14.0), inner.width(), (n * 100 / all) as u8, if n > 0 { c } else { Color32::TRANSPARENT });
                y += 38.0;
            }
            y += 2.0;
            p.hline(inner.x_range(), y, hairline());
            let tips = "Click a file for its details, then press Space to look inside. Ctrl or Shift selects several, a double click restores.";
            p.galley(pos2(inner.left(), y + 14.0), p.layout(tips.into(), body(12.5), pal().dim, inner.width()), pal().dim);
            return;
        };
        let Some(row) = self.m.rows.iter().find(|r| r.id == id) else { return };
        let tile = Rect::from_min_size(inner.min, vec2(inner.width(), (inner.height() * 0.42).clamp(96.0, 200.0)));
        p.rect_filled(tile, round(8.0), veil(9));
        let kind = self.kinds.get(row.name());
        if !self.preview.show(ui, tile, row, &self.m) {
            kind.paint(ui, tile.center() - vec2(0.0, 8.0), 48.0, self.m.prefs.icons == FileIcons::Coloured);
        }
        let mut y = tile.bottom() + 22.0;
        tip(ui.interact(Rect::from_center_size(pos2(mid, y), vec2(inner.width(), 22.0)), Id::unique("name"), Sense::hover()), row.name());
        line(&p, pos2(inner.left(), y), inner.width(), row.name(), strong(14.0), pal().text);
        y += 26.0;

        let (percent, color, text) = match (&row.job, row.binned) {
            (Job::Running, _) => (row.est.percent, pal().accent, "Restoring...".to_string()),
            (Job::Done { note, .. }, _) if note.is_empty() => (100, pal().good, "Restored".into()),
            (Job::Done { note, .. }, _) => (row.est.percent, pal().fair, note.clone()),
            (Job::Failed(e), _) => (row.est.percent, pal().poor, format!("Not restored: {e}")),
            (_, true) => (100, pal().accent, "Still in the Recycle Bin. Restore puts it back in its folder.".into()),
            _ => (row.est.percent, chance_color(row.est.percent), row.est.why.clone()),
        };
        if row.job == Job::Idle && !row.in_place() {
            y += 8.0;
            let w = line(&p, pos2(inner.left(), y), 120.0, &format!("{percent}%"), strong(26.0), color);
            line(&p, pos2(inner.left() + w + 8.0, y + 4.0), 140.0, "chance of return", body(12.5), pal().dim);
            y += 24.0;
        }
        meter(&p, pos2(inner.left(), y), inner.width(), percent, color);
        y += 11.0;
        let mut why = text;
        why[..1].make_ascii_uppercase();
        let g = p.layout(why, body(12.5), if row.job == Job::Idle { pal().soft } else { color }, inner.width());
        let h = g.size().y;
        p.galley(pos2(inner.left(), y), g, pal().soft);
        y += h + 14.0;
        p.hline(inner.x_range(), y, hairline());
        y += 18.0;
        // Nobody deleted an earlier version, it was saved over.
        let by = if row.earlier() || row.deep { None } else { Some(self.m.deleted_by(row)) };
        if let Some(Some(by)) = &by {
            let (name, from) = by.split_once(", run by ").unwrap_or((by, ""));
            let b = Rect::from_min_size(pos2(inner.left(), y - 6.0), vec2(inner.width(), if from.is_empty() { 50.0 } else { 68.0 }));
            p.rect_filled(b, round(10.0), pal().accent.gamma_multiply(0.12));
            let (x, w) = (b.left() + 12.0, b.width() - 24.0);
            line(&p, pos2(x, b.top() + 15.0), w, "Deleted by", body(12.0), pal().soft);
            line(&p, pos2(x, b.top() + 34.0), w, name, strong(15.0), pal().text);
            if !from.is_empty() {
                line(&p, pos2(x, b.top() + 53.0), w, &format!("run by {from}"), body(12.0), pal().soft);
            }
            tip(ui.interact(b, Id::unique("deleted by"), Sense::hover()), by);
            y = b.bottom() + 18.0;
        }
        let drive = self.drives.iter().find(|d| d.0 == row.drive).map_or(format!("{}:", row.drive), |d| format!("{} ({}:)", d.1, d.0));
        let size = row.size.map_or("Unknown".into(), size_text);
        let date = local_date_time(row.time);
        let mut facts = vec![("Type", kind.name.as_str()), ("Size", &size), (if row.earlier() { "Saved" } else if row.deep { "Changed" } else { "Deleted" }, &date), ("Drive", &drive), ("Folder", row.dir())];
        let copies = list.copies.get(&row.id).map_or(String::new(), |n| format!("{n} deletions, best one shown"));
        if !copies.is_empty() {
            facts.push(("Copies", &copies));
        }
        if by == Some(None) {
            facts.insert(3, ("Deleted by", "Not known"));
        }
        let around = if self.m.hits.contains(&row.id) { self.inside.around(row.id) } else { None };
        if let Some(t) = &around {
            facts.insert(0, ("Found", t));
        }
        let saved = if let Job::Done { path, .. } = &row.job { path.to_string_lossy().into_owned() } else { String::new() };
        if !saved.is_empty() {
            facts.push(("Saved to", &saved));
        }
        for (i, (name, value)) in facts.into_iter().enumerate() {
            if y > inner.bottom() {
                break;
            }
            line(&p, pos2(inner.left(), y), 74.0, name, body(12.5), pal().dim);
            let v = Rect::from_min_max(pos2(inner.left() + 78.0, y - 10.0), pos2(inner.right(), y + 10.0));
            line(&p, v.left_center(), v.width(), value, body(12.5), pal().text);
            tip(ui.interact(v, Id::unique(("fact", i)), Sense::hover()), value);
            y += 23.0;
        }

    }
}

enum Picked {
    /// Where to save, and what to restore there now.
    Save(Vec<usize>, String),
    Protect(String),
    Forget(Vec<usize>),
    /// To be protected, as chosen in Explorer.
    Asked(String),
    /// How things stand with Windows, and what went wrong when changing it.
    Setup(Setup, Option<String>),
}

enum Act {
    /// Clicked, at this place in the list.
    Select(usize),
    Only(usize),
    Open(usize),
    Restore,
    Look(usize),
    Forget,
    Protect(String),
    Search(String),
    Hide(String),
    Fold(String),
    Section(Vec<usize>),
}

/// Names read best from A, everything else from the most.
fn best_first(s: Sort) -> bool {
    !matches!(s, Sort::Name | Sort::Folder | Sort::Kind)
}

/// Title, explanation, whether they show, and which files are meant (0: repeats).
fn cleanup_choices(p: &mut Prefs) -> [(&'static str, &'static str, &mut bool, u8); 8] {
    [
        ("System and program files", "Windows, Program Files, AppData and Temp", &mut p.show_system, model::SYSTEM),
        ("Build files", "node_modules, target, .o, .pdb and the like", &mut p.show_build, model::BUILD),
        ("Dot files and folders", "Settings that programs keep, like .git", &mut p.show_dot, model::DOT),
        ("Temporary files", "Unfinished downloads, .tmp and lock files", &mut p.show_temporary, model::TEMPORARY),
        ("Empty and broken files", "No real contents to bring back", &mut p.show_empty, model::EMPTY),
        ("Files that are back", "Replaced while saving, still in their folder", &mut p.show_replaced, model::REPLACED),
        ("Repeated deletions", "Only the most recoverable one of each file shows", &mut p.show_repeats, 0),
        ("Files with little chance", "Under 30%", &mut p.show_unlikely, model::UNLIKELY),
    ]
}

fn cleanup(ui: &mut Ui, m: &mut Model) {
    menu_title(ui, "Hide from the list");
    let rows = &m.rows;
    for (title, about, show, bit) in cleanup_choices(&mut m.prefs) {
        let n = rows.iter().filter(|r| !r.binned && r.noise() & bit != 0).count();
        let note = if bit == 0 { String::new() } else { n.to_string() };
        if tip(menu_item(ui, (!*show).then_some(&icons::CHECK), title, &note), about).clicked() {
            *show = !*show;
        }
    }
    if !m.prefs.hide.is_empty() {
        menu_line(ui);
        menu_title(ui, "Hidden by you. Click to show again.");
        let mut gone = None;
        ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
            for (i, rule) in m.prefs.hide.iter().enumerate() {
                if menu_item(ui, Some(&icons::HIDE), rule, "").clicked() {
                    gone = Some(i);
                }
            }
        });
        if let Some(i) = gone {
            m.prefs.hide.remove(i);
        }
    }
    menu_line(ui);
    if menu_item(ui, Some(&icons::EYE), "Show everything", "").clicked() {
        m.prefs.show_everything();
    }
}

fn view_menu(ui: &mut Ui, p: &mut Prefs) {
    menu_title(ui, "Layout");
    menu_choice(ui, &mut p.layout);
    menu_title(ui, "Row height");
    menu_choice(ui, &mut p.rows);
    if p.layout != Layout::Table {
        return;
    }
    menu_title(ui, "Columns");
    for (name, on) in [("Original folder", &mut p.column_folder), ("Type", &mut p.column_kind), ("Deleted", &mut p.column_time), ("Size", &mut p.column_size)] {
        if menu_item(ui, on.then_some(&icons::CHECK), name, "").clicked() {
            *on = !*on;
        }
    }
}

/// Every theme as a small window in its own colours.
pub(crate) fn themes(ui: &mut Ui, now: &mut Theme) {
    let windows_light = ui.ctx().system_theme() == Some(egui::Theme::Light);
    let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), 2.0 * 112.0 + 6.0), Sense::hover());
    let w = (all.width() + 10.0) / 4.0;
    for (i, &t) in Theme::ALL.iter().enumerate() {
        let b = Rect::from_min_size(all.min + vec2((i % 4) as f32 * w, (i / 4) as f32 * 112.0), vec2(w - 10.0, 78.0));
        let resp = ui.interact(b.with_max_y(b.bottom() + 26.0), Id::unique(("theme", t.label())), Sense::click());
        let (c, p) = (theme::palette(t, windows_light), ui.painter().with_clip_rect(b.expand(5.0)));
        let k = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(b.min + vec2(x, y), vec2(w, h));
        p.rect_filled(b, round(10.0), c.ground);
        p.rect_filled(k(8.0, 10.0, 26.0, 6.0), 3.0, c.accent);
        for y in [24.0, 34.0, 44.0] {
            p.rect_filled(k(8.0, y, 20.0, 4.0), 2.0, c.dim.gamma_multiply(0.6));
        }
        p.rect_filled(Rect::from_min_max(b.min + vec2(42.0, 10.0), b.max - vec2(8.0, 8.0)), round(6.0), c.card);
        for (n, y) in [18.0, 32.0, 46.0].into_iter().enumerate() {
            p.rect_filled(k(50.0, y, 8.0, 8.0), 2.0, c.popup);
            p.rect_filled(k(63.0, y + 2.0, 34.0 - 6.0 * n as f32, 4.0), 2.0, c.text.gamma_multiply(0.85));
            p.rect_filled(k(b.width() - 32.0, y + 1.0, 14.0, 6.0), 3.0, [c.good, c.accent, c.fair][n]);
        }
        if t == *now {
            p.rect_stroke(b.expand(2.0), round(12.0), Stroke::new(2.0, pal().accent), StrokeKind::Outside);
        } else {
            p.rect_stroke(b, round(10.0), Stroke::new(1.0, veil(if resp.hovered() { 60 } else { 18 })), StrokeKind::Inside);
        }
        ui.painter().text(pos2(b.center().x, b.bottom() + 15.0), Align2::CENTER_CENTER, t.label(), if t == *now { strong(12.5) } else { body(12.5) }, if t == *now { pal().text } else { pal().soft });
        if resp.clicked() {
            *now = t;
        }
    }
}

fn kind_icon(k: Kind) -> &'static Icon {
    match k {
        Kind::Document => &icons::DOCUMENT,
        Kind::Picture => &icons::IMAGE,
        Kind::Video => &icons::VIDEO,
        Kind::Music => &icons::MUSIC,
        Kind::Archive => &icons::ARCHIVE,
        Kind::Code => &icons::CODE,
        Kind::Program => &icons::PROGRAM,
        Kind::Other => &icons::FILE,
    }
}

/// A file's name, and how many deletions of it the row stands for.
fn named(p: &Painter, at: Pos2, w: f32, name: &str, copies: usize) {
    if copies < 2 {
        line(p, at, w, name, body(13.0), pal().text);
        return;
    }
    let tag = format!("×{copies}");
    let t = width(p, &tag, &body(11.0));
    let used = line(p, at, w - t - 20.0, name, body(13.0), pal().text);
    let b = Rect::from_min_size(at + vec2(used + 8.0, -8.0), vec2(t + 10.0, 16.0));
    p.rect_filled(b, round(8.0), veil(20));
    line(p, pos2(b.left() + 5.0, at.y), t + 1.0, &tag, body(11.0), pal().soft);
}

/// The same as [`state`], in a list with room for it.
fn badge(ui: &Ui, row: &Row, right: Pos2) {
    let p = ui.painter();
    let (text, c, icon) = match &row.job {
        Job::Idle if row.earlier() => ("Earlier".into(), pal().soft, Some(&icons::CLOCK)),
        Job::Idle if row.from_snapshot() => ("Snapshot".into(), pal().good, Some(&icons::CLOCK)),
        Job::Idle if row.kept.is_some() => ("Kept".to_string(), pal().good, Some(&icons::SHIELD)),
        Job::Idle if row.binned => ("In the bin".into(), pal().soft, None),
        Job::Idle if row.est.percent == 0 => ("Lost".into(), pal().dim, None),
        Job::Idle if row.est.label == "BROKEN" => ("Broken".into(), pal().dim, None),
        Job::Idle => (format!("{}%", row.est.percent), chance_color(row.est.percent), None),
        Job::Running => ("Restoring".into(), pal().accent, None),
        Job::Done { warn: false, .. } => ("Restored".into(), pal().good, Some(&icons::CHECK)),
        Job::Done { .. } => ("Check it".into(), pal().fair, Some(&icons::WARN)),
        Job::Failed(_) => ("Failed".into(), pal().poor, Some(&icons::WARN)),
    };
    pill(p, right, &text, c, icon.map(|i| (ui, i)));
}

/// How likely the file is to come back, or what became of it.
fn state(ui: &mut Ui, row: &Row, at: Pos2) {
    let p = ui.painter().clone();
    let (icon, c, s) = match &row.job {
        Job::Idle if row.earlier() || row.from_snapshot() => {
            let (name, c) = if row.earlier() { ("Earlier", pal().soft) } else { ("Snapshot", pal().good) };
            icons::CLOCK.paint(ui, at + vec2(7.0, 0.0), 14.0, c);
            line(&p, at + vec2(20.0, 0.0), 76.0, name, body(12.5), c);
            return;
        }
        Job::Idle if row.kept.is_some() => {
            icons::SHIELD.paint(ui, at + vec2(7.0, 0.0), 14.0, pal().good);
            line(&p, at + vec2(20.0, 0.0), 76.0, "Kept", body(12.5), pal().good);
            return;
        }
        Job::Idle if row.est.percent == 0 || row.est.label == "BROKEN" => {
            line(&p, at, 90.0, if row.est.percent == 0 { "Lost" } else { "Broken" }, body(12.5), pal().dim);
            return;
        }
        Job::Idle if row.binned => {
            line(&p, at, 90.0, "In the bin", body(12.5), pal().soft);
            return;
        }
        Job::Idle => {
            let c = chance_color(row.est.percent);
            meter(&p, at, 40.0, row.est.percent, c);
            line(&p, at + vec2(48.0, 0.0), 44.0, &format!("{}%", row.est.percent), body(12.5), c);
            return;
        }
        Job::Running => {
            ui.put(Rect::from_center_size(at + vec2(7.0, 0.0), vec2(13.0, 13.0)), Spinner::new().size(13.0).color(pal().accent));
            line(&p, at + vec2(20.0, 0.0), 76.0, "Restoring", body(12.5), pal().accent);
            return;
        }
        Job::Done { warn: false, .. } => (&icons::DONE, pal().good, "Restored"),
        Job::Done { .. } => (&icons::WARN, pal().fair, "Check it"),
        Job::Failed(_) => (&icons::FAILED, pal().poor, "Failed"),
    };
    icon.paint(ui, at + vec2(7.0, 0.0), 14.0, c);
    line(&p, at + vec2(20.0, 0.0), 76.0, s, body(12.5), c);
}

fn can_restore(r: &Row) -> bool {
    r.est.percent > 0 && !matches!(r.job, Job::Running | Job::Done { .. })
}

fn view_name(v: View) -> (&'static str, &'static Icon) {
    match v {
        View::Home => ("Home", &icons::HOME),
        View::Deleted => ("Deleted files", &icons::CLOCK),
        View::Deep => ("Deep scan", &icons::SCAN),
        View::Bin => ("Recycle Bin", &icons::TRASH),
        View::Restored => ("Restored", &icons::FOLDER_OPEN),
        View::Protected => ("Protected", &icons::SHIELD),
    }
}

/// The ground, with a soft light in the accent colour behind the panels.
fn backdrop(p: &Painter, r: Rect) {
    p.rect_filled(r, 0.0, pal().ground);
    if !pal().glow {
        return;
    }
    let glow = |center: Pos2, size: Vec2, color: Color32| {
        const N: u32 = 48;
        let mut m = Mesh::default();
        m.colored_vertex(center, color);
        // Two rings, so the light falls off softly instead of in a cone.
        for (k, fade) in [(0.45, 0.38), (1.0, 0.0)] {
            for i in 0..N {
                let a = i as f32 / N as f32 * std::f32::consts::TAU;
                m.colored_vertex(center + vec2(a.cos() * size.x, a.sin() * size.y) * k, color.gamma_multiply(fade));
            }
        }
        for i in 0..N {
            let (a, b) = (1 + i, 1 + (i + 1) % N);
            m.add_triangle(0, a, b);
            m.add_triangle(a, a + N, b);
            m.add_triangle(b, a + N, b + N);
        }
        p.add(m);
    };
    let a = pal().accent;
    let k = if pal().light { 1.0 } else { 0.8 };
    glow(r.left_top() + vec2(90.0, -30.0), vec2(520.0, 340.0), a.gamma_multiply(0.20 * k));
    glow(r.right_top() + vec2(-120.0, -80.0), vec2(620.0, 260.0), a.gamma_multiply(0.09 * k));
    glow(r.left_bottom() + vec2(20.0, 60.0), vec2(420.0, 300.0), a.gamma_multiply(0.08 * k));
}

/// A window without a title bar has to offer its own resize edges.
fn resize_edges(ui: &Ui, r: Rect) {
    let Some(at) = ui.input(|i| i.pointer.latest_pos()) else { return };
    if ui.input(|i| i.viewport().maximized.unwrap_or(false)) || !r.contains(at) {
        return;
    }
    const E: f32 = 5.0;
    let (w, e, n, s) = (at.x < r.left() + E, at.x > r.right() - E, at.y < r.top() + E, at.y > r.bottom() - E);
    use viewport::ResizeDirection as D;
    let (d, c) = match (n, s, w, e) {
        (true, _, true, _) => (D::NorthWest, CursorIcon::ResizeNwSe),
        (true, _, _, true) => (D::NorthEast, CursorIcon::ResizeNeSw),
        (_, true, true, _) => (D::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (D::SouthEast, CursorIcon::ResizeNwSe),
        (true, ..) => (D::North, CursorIcon::ResizeVertical),
        (_, true, ..) => (D::South, CursorIcon::ResizeVertical),
        (_, _, true, _) => (D::West, CursorIcon::ResizeHorizontal),
        (_, _, _, true) => (D::East, CursorIcon::ResizeHorizontal),
        _ => return,
    };
    ui.ctx().set_cursor_icon(c);
    if ui.input(|i| i.pointer.primary_pressed()) {
        ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(d));
    }
}

impl eframe::App for App {
    #[cfg(feature = "selftest")]
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut RawInput) {
        let mut t = std::mem::take(&mut self.test);
        t.step(self, ctx, raw);
        self.test = t;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let _whole = Slow::new("whole frame");
        #[cfg(feature = "selftest")]
        self.test.schedule(&ctx);
        {
            let _t = Slow::new("poll");
            self.m.poll();
            self.kinds.poll(&ctx);
            if let Some(d) = self.drive_info.try_iter().last() {
                // The sidebar has the drives that are being watched.
                self.drives = d.iter().filter(|d| self.m.drives.contains_key(&d.letter)).map(|d| (d.letter, d.label.clone(), d.used)).collect();
                self.disks = d;
            }
        }
        // Colours follow the choices, and Windows if it switches between light and dark.
        if self.saved.as_ref() != Some(&self.m.prefs) || self.system != ctx.system_theme() {
            theme::apply(&ctx, &self.m.prefs);
            if self.saved.is_some() {
                let _ = self.save.send(self.m.prefs.clone());
            }
            self.saved = Some(self.m.prefs.clone());
            self.system = ctx.system_theme();
        }
        if !self.m.prefs.introduced && self.intro.is_none() && self.hide == 0 {
            self.intro = Some(Intro::new(true));
        }
        while let Ok(p) = self.picked.1.try_recv() {
            match p {
                Picked::Save(then, folder) => {
                    self.m.prefs.folder = folder.clone();
                    self.m.restore_all(&then, &folder);
                }
                Picked::Protect(folder) => self.m.protect(folder),
                Picked::Asked(folder) => {
                    (self.m.view, self.settings) = (View::Protected, false);
                    self.protect(&ctx, Some(folder));
                }
                Picked::Setup(s, error) => {
                    self.setup = Some(s);
                    if let Some(e) = error {
                        std::thread::spawn(move || rfd::MessageDialog::new().set_level(rfd::MessageLevel::Warning).set_title(crate::NAME).set_description(format!("Windows did not allow it.\n\n{e}")).show());
                    }
                }
                Picked::Forget(ids) => self.m.forget(&ids),
            }
        }
        if self.intro.is_none() && self.lost.is_none() && !self.settings && !self.preview.open && self.m.view != View::Home && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
            self.m.refresh();
        }
        self.m.tell_guards();
        let c = ctx.clone();
        self.update.poll(self.m.prefs.updates, move || c.request_repaint());
        if self.update.state() == update::State::Installing {
            self.quit.store(true, Ordering::Relaxed);
        }
        self.preview.poll(&mut self.m, ui.ctx(), &mut self.inside);
        self.inside.poll(&mut self.m);
        // Closing keeps watching in the tray, unless the user prefers to quit. Quitting waits for a
        // restore to finish.
        let closing = ui.input(|i| i.viewport().close_requested());
        if closing && self.m.prefs.on_close == OnClose::Quit {
            self.quit.store(true, Ordering::Relaxed);
        }
        let quit = self.quit.load(Ordering::Relaxed);
        if quit && !self.m.busy() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if closing {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !quit {
                self.window.hide();
            }
        }
        if self.hide > 0 {
            self.hide -= 1;
            if self.hide == 0 {
                self.window.hide();
            }
            ctx.request_repaint();
        }
        let r = ctx.viewport_rect();
        backdrop(ui.painter(), r);
        if r.width() < 600.0 || r.height() < 300.0 {
            return; // starting up or minimized
        }
        let (top, rest) = r.split_top_bottom_at_y(r.top() + CAPTION);
        let (side, main) = rest.split_left_right_at_x(r.left() + if self.m.prefs.sidebar == Sidebar::Icons { 64.0 } else { SIDE });
        let list = {
            let _t = Slow::new("list");
            self.m.list()
        };
        self.caption(ui, top, list.good);
        {
            let _t = Slow::new("sidebar");
            self.sidebar(ui, side, &list);
        }
        let _t = Slow::new("card");
        let mut main = Rect::from_min_max(main.min, main.max - vec2(GAP, GAP));
        if self.alert(&ctx) {
            let (strip, below) = main.split_top_bottom_at_y(main.top() + alert::STRIP);
            self.strip(ui, strip);
            main = below.with_min_y(below.top() + GAP);
        }
        self.card(ui, main, &list);
        self.overlays(ui);
        resize_edges(ui, r);
        ctx.request_repaint_after(Duration::from_secs(15)); // "5 min ago" moves on
    }
}

/// Test builds report whatever keeps the window waiting.
pub struct Slow(#[cfg(feature = "selftest")] (&'static str, Instant));
impl Slow {
    pub fn new(_name: &'static str) -> Slow {
        Slow(
            #[cfg(feature = "selftest")]
            (_name, Instant::now()),
        )
    }
}
#[cfg(feature = "selftest")]
impl Drop for Slow {
    fn drop(&mut self) {
        let ms = self.0 .1.elapsed().as_millis();
        if ms >= 40 {
            eprintln!("slow: {} {ms} ms", self.0 .0);
        }
    }
}
