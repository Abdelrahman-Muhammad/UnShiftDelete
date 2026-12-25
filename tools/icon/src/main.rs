//! Draws the program's icon files from `gui/assets/icon*.svg`. Run in the project's folder:
//! `cargo run --release --manifest-path tools/icon/Cargo.toml`
use resvg::{render, tiny_skia::{Pixmap, Transform}, usvg::{Options, Tree}};

const DIR: &str = "gui/assets/";

/// In blue, like the theme that the program starts with, but a little brighter.
fn draw(file: &str, size: u32) -> Pixmap {
    let svg = std::fs::read_to_string(format!("{DIR}{file}")).unwrap();
    let svg = [("{main}", "#2f74ff"), ("{light}", "#8dbbff"), ("{dark}", "#1a50d6"), ("{deep}", "#123a9e")].iter().fold(svg, |s, (a, b)| s.replace(a, b));
    let tree = Tree::from_str(&svg, &Options::default()).unwrap();
    let mut p = Pixmap::new(size, size).unwrap();
    let k = size as f32 / tree.size().width();
    render(&tree, Transform::from_scale(k, k), &mut p.as_mut());
    p
}

/// As icons hold pictures: a bitmap from the bottom up, then a mask that nothing reads any more.
fn bitmap(p: &Pixmap) -> Vec<u8> {
    let s = p.width();
    let mut out = vec![];
    for n in [40, s, s * 2] {
        out.extend(n.to_le_bytes());
    }
    out.extend([1, 0, 32, 0]);
    out.extend([0; 24]);
    for y in (0..s).rev() {
        for x in 0..s {
            let c = p.pixel(x, y).unwrap().demultiply();
            out.extend([c.blue(), c.green(), c.red(), c.alpha()]);
        }
    }
    out.extend(vec![0; (s.div_ceil(32) * 4 * s) as usize]);
    out
}

fn main() {
    let sizes = [16, 20, 24, 32, 40, 48, 64, 256u32];
    let pictures: Vec<Vec<u8>> = sizes.iter().map(|s| {
        let p = draw(if *s < 32 { "icon-small.svg" } else { "icon.svg" }, *s);
        if *s == 256 { p.encode_png().unwrap() } else { bitmap(&p) }
    }).collect();
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut at = 6 + 16 * sizes.len() as u32;
    for (s, p) in sizes.iter().zip(&pictures) {
        ico.extend([*s as u8, *s as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((p.len() as u32).to_le_bytes());
        ico.extend(at.to_le_bytes());
        at += p.len() as u32;
    }
    ico.extend(pictures.concat());
    std::fs::write(format!("{DIR}icon.ico"), ico).unwrap();
    // For the window, the README and beside the clock.
    draw("icon.svg", 64).save_png(format!("{DIR}icon-window.png")).unwrap();
    draw("icon.svg", 256).save_png("docs/icon.png").unwrap();
    draw("icon-small.svg", 32).save_png(format!("{DIR}icon-tray.png")).unwrap();
}
