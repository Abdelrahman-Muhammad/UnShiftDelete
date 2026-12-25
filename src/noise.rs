//! Tells files that programs make and delete on their own from the user's.

/// Reasons a file is probably not one the user cares about.
pub const SYSTEM: u8 = 1;
pub const BUILD: u8 = 2;
pub const DOT: u8 = 4;
pub const TEMPORARY: u8 = 8;

/// Of a path or a name, without its dot.
pub fn extension(path: &str) -> &str {
    path[path.rfind('\\').map_or(0, |i| i + 1)..].rsplit_once('.').map_or("", |p| p.1)
}

pub fn is_system(path: &str) -> bool {
    let p = path.to_lowercase();
    ["\\appdata\\", "\\program files\\", "\\program files (x86)\\", "\\windows\\", "\\programdata\\", "\\temp\\", "\\tmp\\", "\\$extend\\", "\\.unshiftdelete\\", "\\system volume information\\"]
        .iter()
        .any(|s| p.contains(s))
}

/// `path` in lower case.
pub fn noise(path: &str) -> u8 {
    let mut n = if is_system(path) { SYSTEM } else { 0 };
    let parts: Vec<&str> = path.split('\\').collect();
    let name = parts[parts.len() - 1];
    let ext = name.rsplit_once('.').map_or("", |p| p.1);
    // Windows' own notes about what is in the Recycle Bin, one beside each file.
    if name.starts_with("$i") && path.contains(":\\$recycle.bin\\") {
        n |= SYSTEM;
    }
    if parts.iter().any(|p| p.starts_with('.')) {
        n |= DOT;
    }
    let made = parts.windows(2).any(|w| {
        matches!(w[0], "node_modules" | "__pycache__" | ".git" | ".venv" | ".gradle") || w[0].starts_with("target") && matches!(w[1], "debug" | "release")
    });
    if made || matches!(ext, "o" | "obj" | "pdb" | "ilk" | "rlib" | "rmeta" | "pyc" | "class" | "tlog" | "d") {
        n |= BUILD;
    }
    if matches!(ext, "tmp" | "temp" | "crdownload" | "part" | "partial" | "lock" | "swp" | "etl")
        || name.contains(".tmp.")
        || name.starts_with('~')
        || matches!(name, "thumbs.db" | "desktop.ini")
    {
        n |= TEMPORARY;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_told_from_real_files() {
        for (path, want) in [
            ("d:\\work\\report.docx", 0),
            ("d:\\target\\plan.txt", 0),
            ("d:\\my.photos\\a.jpg", 0),
            ("d:\\app\\target-gui\\debug\\x", BUILD),
            ("d:\\site\\node_modules\\a\\b.js", BUILD),
            ("c:\\users\\u\\.claude\\x.json", DOT),
            ("d:\\work\\~$report.docx", TEMPORARY),
            ("c:\\windows\\a.txt", SYSTEM),
            ("d:\\$recycle.bin\\s-1-5\\$izyh1xz.opus", SYSTEM),
            ("d:\\$recycle.bin\\s-1-5\\$rzyh1xz.opus", 0),
        ] {
            assert_eq!(noise(path), want, "{path}");
        }
    }
}
