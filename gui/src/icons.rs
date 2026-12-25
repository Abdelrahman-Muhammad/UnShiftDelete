//! Line icons (Lucide, ISC licence in assets/icons) and Windows' own file icons.
use crate::{model::Kind, sys, theme};
use eframe::egui::{emath::GuiRounding, *};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};

#[derive(Clone, Copy)]
pub struct Icon(&'static str, &'static [u8]);

macro_rules! icons {
    ($($name:ident = $file:literal),* $(,)?) => {
        $(pub const $name: Icon = Icon(concat!("bytes://", $file, ".svg"), include_bytes!(concat!("../assets/icons/", $file, ".svg")));)*
    };
}
icons! {
    HOME = "house", RESTORE = "undo-2", TRASH = "trash", SHIELD = "shield-check", CLOCK = "clock", FOLDER_OPEN = "folder-open",
    FOLDER_IN = "folder-input", DRIVE = "hard-drive", WARN = "triangle-alert", EYE = "eye", EYE_OFF = "eye-off", SEARCH = "search",
    CLOSE = "x", MINIMIZE = "minus", MAXIMIZE = "square", UNMAXIMIZE = "copy", RIGHT = "chevron-right", UP = "chevron-up",
    DOWN = "chevron-down", PANEL = "panel-right", DONE = "circle-check", FAILED = "circle-alert", NOTHING = "file-search", SETTINGS = "settings", FILTER = "list-filter", SORT = "arrow-up-down", GROUP = "layout-list",
    CHECK = "check", HIDE = "folder-x", PALETTE = "palette", SCAN = "radar", USB = "usb", REFRESH = "refresh-cw",
    FILE = "file", DOCUMENT = "file-text", MUSIC = "file-music", IMAGE = "file-image", VIDEO = "file-video-camera",
    SHEET = "file-spreadsheet", ARCHIVE = "file-archive", CODE = "file-code", PROGRAM = "app-window",
}

impl Icon {
    pub fn paint(&self, ui: &Ui, center: Pos2, size: f32, color: Color32) {
        self.paint_turned(ui, center, size, color, 0.0);
    }
    pub fn paint_turned(&self, ui: &Ui, center: Pos2, size: f32, color: Color32, angle: f32) {
        Image::from_bytes(self.0, self.1).tint(color).rotate(angle, Vec2::splat(0.5)).paint_at(ui, Rect::from_center_size(center, Vec2::splat(size)));
    }
}

type Pixels = Option<(usize, Vec<u8>)>;

/// What Windows shows for each file type. Windows can take seconds to answer while the disks are
/// busy, so another thread asks, and our own icon stands in until then.
pub struct FileKinds {
    known: HashMap<String, Shown>,
    ask: Sender<String>,
    answers: Receiver<(String, Pixels, Pixels, String)>,
}

pub struct Shown {
    small: Option<TextureHandle>,
    large: Option<TextureHandle>,
    pub name: String,
    /// Also drawn when Windows has nothing better than a blank page.
    own: (Icon, Color32),
}

fn own_icon(ext: &str) -> (Icon, Color32) {
    let c = Color32::from_rgb;
    if matches!(ext, "xls" | "xlsx" | "csv" | "ods") {
        return (SHEET, c(104, 206, 140));
    }
    match Kind::of(ext) {
        Kind::Document => (DOCUMENT, c(112, 170, 246)),
        Kind::Picture => (IMAGE, c(96, 204, 214)),
        Kind::Video => (VIDEO, c(176, 142, 250)),
        Kind::Music => (MUSIC, c(240, 130, 176)),
        Kind::Archive => (ARCHIVE, c(232, 190, 96)),
        Kind::Code => (CODE, c(240, 158, 104)),
        Kind::Program => (PROGRAM, c(168, 178, 196)),
        Kind::Other => (FILE, c(150, 150, 160)),
    }
}

impl FileKinds {
    pub fn new(ctx: &Context) -> FileKinds {
        let (ask, asked) = channel::<String>();
        let (tell, answers) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            sys::init_shell_thread();
            for ext in asked {
                let (small, large, name) = (sys::file_icon(&ext, false), sys::file_icon(&ext, true), sys::file_kind(&ext));
                if tell.send((ext, small, large, name)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        FileKinds { known: HashMap::new(), ask, answers }
    }

    pub fn poll(&mut self, ctx: &Context) {
        while let Ok((ext, small, large, name)) = self.answers.try_recv() {
            let load = |id: &str, px: Pixels| {
                let (size, rgba) = px?;
                let image = ColorImage::from_rgba_unmultiplied([size, size], &rgba);
                Some(ctx.load_texture(format!("{ext} {id}"), image, TextureOptions::LINEAR))
            };
            let (small, large) = (load("small", small), load("large", large));
            if let Some(k) = self.known.get_mut(&ext) {
                (k.small, k.large, k.name) = (small, large, name);
            }
        }
    }

    pub fn get(&mut self, file: &str) -> &Shown {
        let ext = file.rsplit_once('.').map_or(String::new(), |p| p.1.to_lowercase());
        self.known.entry(ext).or_insert_with_key(|ext| {
            let _ = self.ask.send(ext.clone());
            Shown { small: None, large: None, name: Kind::of(ext).label().into(), own: own_icon(ext) }
        })
    }
}

impl Shown {
    /// `own` asks for the coloured line icons even where Windows has one.
    pub fn paint(&self, ui: &Ui, center: Pos2, size: f32, own: bool) {
        let Some(t) = (if size * ui.pixels_per_point() > 20.0 { &self.large } else { &self.small }).as_ref().filter(|_| !own) else {
            return self.own.0.paint(ui, center, size, theme::tone(self.own.1));
        };
        let r = Rect::from_center_size(center, Vec2::splat(size)).round_to_pixels(ui.pixels_per_point());
        ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
}
