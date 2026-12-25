//! Puts the icon, the name and the version into the program file, where Windows looks for them. The tools that
//! usually do this do not come with Rust, so the object file is written here, byte by byte.
use std::{env, fs, path::Path};

const NAME: &str = "UnShiftDelete";
/// Who holds the copyright.
const HOLDER: &str = "Abdelrahman-Muhammad";

const ICON: u32 = 3;
const GROUP: u32 = 14;
const VERSION: u32 = 16;

/// One piece of the version information: a name, a value, and the pieces inside it.
fn piece(name: &str, text: bool, value: &[u8], inside: &[Vec<u8>]) -> Vec<u8> {
    let units = if text { value.len() / 2 } else { value.len() };
    let mut b = vec![0, 0];
    b.extend((units as u16).to_le_bytes());
    b.extend((text as u16).to_le_bytes());
    b.extend(utf16(name));
    b.resize(b.len().next_multiple_of(4), 0);
    b.extend(value);
    for i in inside {
        b.resize(b.len().next_multiple_of(4), 0);
        b.extend(i);
    }
    let n = b.len() as u16;
    b[..2].copy_from_slice(&n.to_le_bytes());
    b
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// What Properties, the task manager and the question about administrator rights show.
fn version() -> Vec<u8> {
    let v = env::var("CARGO_PKG_VERSION").unwrap();
    let n: Vec<u32> = v.split('.').map(|p| p.parse().unwrap()).collect();
    let mut fixed = vec![];
    for x in [0xfeef_04bd, 0x1_0000, n[0] << 16 | n[1], n[2] << 16, n[0] << 16 | n[1], n[2] << 16, 0x3f, 0, 0x4_0004, 1, 0, 0, 0u32] {
        fixed.extend(x.to_le_bytes());
    }
    let strings = [
        ("CompanyName", HOLDER),
        ("FileDescription", NAME),
        ("FileVersion", &v),
        ("InternalName", NAME),
        ("LegalCopyright", &format!("Copyright (c) 2026 {HOLDER}. GPL-3.0, see LICENSE.txt.")),
        ("OriginalFilename", &format!("{NAME}.exe")),
        ("ProductName", NAME),
        ("ProductVersion", &v),
    ]
    .map(|(k, v)| piece(k, true, &utf16(v), &[]));
    let table = piece("040904b0", true, &[], &strings);
    let language = piece("Translation", false, &[0x09, 0x04, 0xb0, 0x04], &[]);
    piece("VS_VERSION_INFO", false, &fixed, &[piece("StringFileInfo", true, &[], &[table]), piece("VarFileInfo", true, &[], &[language])])
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn u32_at(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize
}

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    // The licences travel inside the program, made small.
    let mut text = String::new();
    for f in ["../THIRD-PARTY-LICENSES.txt", "../LICENSE"] {
        println!("cargo:rerun-if-changed={f}");
        text += &fs::read_to_string(f).unwrap();
        text += "\n\n";
    }
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("licences"), miniz_oxide::deflate::compress_to_vec(text.as_bytes(), 10)).unwrap();
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" || env::var("CARGO_CFG_TARGET_ARCH").unwrap() != "x86_64" {
        return;
    }
    let ico = fs::read("assets/icon.ico").unwrap();
    let n = u16_at(&ico, 4) as usize;
    // The list of pictures names them by number here, not by their place in the file.
    let mut group = ico[..6].to_vec();
    let mut data = vec![];
    for i in 0..n {
        let e = &ico[6 + 16 * i..][..16];
        group.extend(&e[..12]);
        group.extend((i as u16 + 1).to_le_bytes());
        data.push((ICON, i as u32 + 1, &ico[u32_at(e, 12)..][..u32_at(e, 8)]));
    }
    data.push((GROUP, 1, &group));
    let version = version();
    data.push((VERSION, 1, &version));
    let all = data.len();

    // Three levels of folders: kind, number, language. Then where each piece is, then the pieces.
    let dir = |out: &mut Vec<u8>, entries: &[(u32, usize)]| {
        out.extend([0; 12]);
        out.extend(0u16.to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        for (id, to) in entries {
            out.extend(id.to_le_bytes());
            out.extend((*to as u32).to_le_bytes());
        }
    };
    const FOLDER: usize = 1 << 31;
    let size = |entries: usize| 16 + 8 * entries;
    let icons = size(3);
    let groups = icons + size(n);
    let versions = groups + size(1);
    let languages = versions + size(1);
    let places = languages + size(1) * all;
    let mut s = vec![];
    dir(&mut s, &[(ICON, icons | FOLDER), (GROUP, groups | FOLDER), (VERSION, versions | FOLDER)]);
    let language = |i: usize| (languages + size(1) * i) | FOLDER;
    dir(&mut s, &(0..n).map(|i| (data[i].1, language(i))).collect::<Vec<_>>());
    dir(&mut s, &[(1, language(n))]);
    dir(&mut s, &[(1, language(n + 1))]);
    for i in 0..all {
        dir(&mut s, &[(0x409, places + 16 * i)]);
    }
    let mut at = places + 16 * all;
    for (_, _, d) in &data {
        for v in [at, d.len(), 0, 0] {
            s.extend((v as u32).to_le_bytes());
        }
        at = (at + d.len()).next_multiple_of(8);
    }
    for (_, _, d) in &data {
        s.extend(*d);
        s.resize(s.len().next_multiple_of(8), 0);
    }

    // The object file: header, one section, its contents, what the linker has to adjust, one symbol.
    let mut o = vec![];
    let relocations = 60 + s.len();
    o.extend(0x8664u16.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend(0u32.to_le_bytes());
    o.extend(((relocations + 10 * all) as u32).to_le_bytes());
    o.extend(1u32.to_le_bytes());
    o.extend(0u32.to_le_bytes());
    o.extend(b".rsrc\0\0\0");
    for v in [0, 0, s.len(), 60, relocations, 0] {
        o.extend((v as u32).to_le_bytes());
    }
    o.extend((all as u16).to_le_bytes());
    o.extend(0u16.to_le_bytes());
    o.extend(0x4030_0040u32.to_le_bytes()); // data, readable, aligned to 4
    o.extend(&s);
    for i in 0..all {
        o.extend(((places + 16 * i) as u32).to_le_bytes());
        o.extend(0u32.to_le_bytes());
        o.extend(3u16.to_le_bytes()); // an address counted from the start of the program
    }
    o.extend(b".rsrc\0\0\0");
    o.extend(0u32.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend([0, 0, 3, 0]);
    o.extend(4u32.to_le_bytes()); // no long names
    let to = Path::new(&env::var("OUT_DIR").unwrap()).join("icon.o");
    fs::write(&to, o).unwrap();
    println!("cargo:rustc-link-arg-bins={}", to.display());
}
