#![windows_subsystem = "windows"]
#![allow(non_snake_case)] // the program file carries the product's name
mod asks;
#[cfg(feature = "selftest")]
mod demo;
mod icons;
mod inside;
mod intro;
mod mascot;
mod model;
mod pdf;
mod prefs;
mod preview;
#[cfg(feature = "selftest")]
mod selftest;
mod setup;
mod sys;
mod text;
mod theme;
mod ui;
mod update;
mod widgets;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::io::Write;
use std::sync::Arc;

/// Drawn by `tools/icon`.
fn picture(png: &[u8]) -> Vec<u8> {
    image::load_from_memory(png).expect("our own picture").into_rgba8().into_raw()
}

fn fonts() -> egui::FontDefinitions {
    let mut f = egui::FontDefinitions::default();
    // Windows' own fonts, read from the system and never shipped. The Windows 11 interface
    // font comes first; it has no Arabic, which the older ones then provide.
    let dir = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into()) + "\\Fonts\\";
    let fallback = f.families[&egui::FontFamily::Proportional].clone();
    let (plain, new) = (egui::FontFamily::Proportional, "SegUIVar.ttf");
    for (family, weight, files) in [
        (text::arabic(&plain), 400.0, ["segoeui.ttf", new]),
        (text::arabic(&ui::bold()), 600.0, ["seguisb.ttf", new]),
        (plain, 400.0, [new, "segoeui.ttf"]),
        (ui::bold(), 600.0, [new, "seguisb.ttf"]),
    ] {
        let mut list = Vec::new();
        for file in files {
            let Ok(b) = std::fs::read(format!("{dir}{file}")) else { continue };
            let mut data = egui::FontData::from_owned(b);
            if file == new {
                data.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight), (b"opsz", 10.5)]);
            }
            let key = format!("{file} {weight}");
            f.font_data.insert(key.clone(), Arc::new(data));
            list.push(key);
        }
        list.extend(fallback.clone());
        f.families.insert(family, list);
    }
    f
}

pub const NAME: &str = "UnShiftDelete";

/// There is no console to print to, so what went wrong is kept beside the settings.
fn log_error(text: &str) {
    eprintln!("{text}");
    let Some(dir) = prefs::file().and_then(|f| f.parent().map(|p| p.to_path_buf())) else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("errors.txt")) {
        let _ = writeln!(f, "{} version {}: {text}\n", undelete_watch::win::local_date_time(undelete_watch::win::now()), env!("CARGO_PKG_VERSION"));
    }
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !sys::ensure_admin(&args) {
        return Ok(());
    }
    // The uninstaller asks for this. Neither may be there, which is fine.
    if args.iter().any(|a| a == "--clean") {
        let _ = (setup::set_start(false), setup::set_menu(false));
        return Ok(());
    }
    // The installer asks for this when its box is ticked.
    if args.iter().any(|a| a == "--start") {
        if let Err(e) = setup::set_start(true) {
            log_error(&format!("Start with Windows: {e}"));
        }
        return Ok(());
    }
    if let [ask, folder, ..] = &args[..] {
        if ask == "--protect" {
            asks::leave(folder);
        }
    }
    let hidden = args.iter().any(|a| a == "--hidden");
    if cfg!(not(feature = "selftest")) && sys::is_running(NAME) {
        if !hidden {
            sys::show_running(NAME);
        }
        return Ok(());
    }
    std::panic::set_hook(Box::new(|p| log_error(&format!("{p}\n{}", std::backtrace::Backtrace::force_capture()))));
    let result = run(hidden);
    if let Err(e) = &result {
        log_error(&format!("{e:?}"));
    }
    result
}

fn run(hidden: bool) -> eframe::Result {
    let icon_data = egui::IconData { rgba: picture(include_bytes!("../assets/icon-window.png")), width: 64, height: 64 };
    let viewport = egui::ViewportBuilder::default()
        .with_title(NAME)
        .with_inner_size([1180.0, 720.0])
        .with_min_inner_size([860.0, 480.0])
        .with_decorations(false)
        .with_icon(icon_data);
    // Tests run out of sight, without taking the focus from whoever is using the PC.
    #[cfg(feature = "selftest")]
    let viewport = viewport.with_position([-6000.0, 100.0]).with_active(false).with_taskbar(false);
    // Started by Windows: it goes beside the clock without being seen, once it has drawn itself.
    let viewport = if hidden { viewport.with_position([sys::AWAY, 100.0]).with_active(false).with_taskbar(false) } else { viewport };
    let options = eframe::NativeOptions { viewport, centered: !hidden && cfg!(not(feature = "selftest")), ..Default::default() };
    eframe::run_native(
        NAME,
        options,
        Box::new(|cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            cc.egui_ctx.set_fonts(fonts());
            let window = match cc.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(h)) => sys::Window::new(h.hwnd.get()),
                _ => return Err("no window".into()),
            };
            Ok(Box::new(ui::App::new(&cc.egui_ctx, window, picture(include_bytes!("../assets/icon-tray.png")), hidden)?))
        }),
    )
}
