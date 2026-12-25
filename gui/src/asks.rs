//! Folders to protect that were chosen in Explorer. Each choice starts the program again, which leaves
//! the folder here for the one that already runs.
use std::io::Write;
use std::path::PathBuf;
use undelete_watch::win::wide;

fn file() -> Option<PathBuf> {
    Some(crate::prefs::file()?.with_file_name("asked.txt"))
}

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn CreateEventW(attributes: *mut u8, manual: i32, set: i32, name: *const u16) -> isize;
    fn SetEvent(h: isize) -> i32;
    fn WaitForSingleObject(h: isize, ms: u32) -> u32;
}

/// The same bell in every copy of the program. It lives as long as this one.
fn bell() -> isize {
    static BELL: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    let name = if cfg!(feature = "selftest") { "Local\\UnShiftDelete-test-asked" } else { "Local\\UnShiftDelete-asked" };
    *BELL.get_or_init(|| unsafe { CreateEventW(std::ptr::null_mut(), 0, 0, wide(name).as_ptr()) })
}

/// Until something is left here.
pub fn wait() {
    if unsafe { WaitForSingleObject(bell(), u32::MAX) } != 0 {
        std::thread::sleep(std::time::Duration::from_secs(60)); // no bell, so it looks now and then
    }
}

pub fn leave(folder: &str) {
    let Some(f) = file() else { return };
    let _ = std::fs::create_dir_all(f.parent().unwrap());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(f) {
        let _ = writeln!(f, "{folder}");
    }
    unsafe { SetEvent(bell()) };
}

/// Takes what was left, once.
pub fn take() -> Vec<String> {
    let Some(f) = file() else { return vec![] };
    // Away first, so that a folder left in this moment is not lost.
    let mine = f.with_file_name("asked-now.txt");
    if std::fs::rename(&f, &mine).is_err() {
        return vec![];
    }
    let text = std::fs::read_to_string(&mine).unwrap_or_default();
    let _ = std::fs::remove_file(mine);
    text.lines().filter(|l| !l.trim().is_empty()).map(String::from).collect()
}
