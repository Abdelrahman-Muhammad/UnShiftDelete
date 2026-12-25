//! The few Windows calls the window needs.
use std::ffi::c_void;

type Hwnd = *mut c_void;

#[link(name = "user32")]
extern "system" {
    fn ShowWindow(h: Hwnd, cmd: i32) -> i32;
    fn SetForegroundWindow(h: Hwnd) -> i32;
    fn MessageBoxW(h: Hwnd, text: *const u16, title: *const u16, kind: u32) -> i32;
}
#[link(name = "shell32")]
extern "system" {
    fn IsUserAnAdmin() -> i32;
    fn ShellExecuteW(h: Hwnd, verb: *const u16, file: *const u16, args: *const u16, dir: *const u16, show: i32) -> isize;
}
#[link(name = "dwmapi", kind = "raw-dylib")]
extern "system" {
    fn DwmSetWindowAttribute(h: Hwnd, attr: u32, value: *const c_void, len: u32) -> i32;
}

use undelete_watch::win::wide;

/// Text in the PC's old one-byte alphabet, such as Arabic Windows-1256.
pub fn from_ansi(b: &[u8]) -> String {
    from_ansi_page(0, b)
}

pub fn from_ansi_page(page: u32, b: &[u8]) -> String {
    #[link(name = "kernel32")]
    extern "system" {
        fn MultiByteToWideChar(page: u32, flags: u32, b: *const u8, len: i32, out: *mut u16, room: i32) -> i32;
    }
    let mut out = vec![0u16; b.len()];
    let n = unsafe { MultiByteToWideChar(page, 0, b.as_ptr(), b.len() as i32, out.as_mut_ptr(), out.len() as i32) };
    String::from_utf16_lossy(&out[..n.max(0) as usize])
}

/// Reading a drive needs Administrator. Returns false if this process should exit,
/// either because an elevated copy was started or because the user declined.
pub fn ensure_admin(args: &[String]) -> bool {
    if unsafe { IsUserAnAdmin() } != 0 {
        return true;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    // A path never has a quotation mark in it, but one that ends in \\ would take ours for its own.
    let args: Vec<String> = args.iter().map(|a| format!("\"{}\"", if a.ends_with('\\') { format!("{a}\\") } else { a.clone() })).collect();
    let args = wide(&args.join(" "));
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), wide("runas").as_ptr(), wide(&exe.to_string_lossy()).as_ptr(), args.as_ptr(), std::ptr::null(), 1) };
    if r <= 32 {
        let (t, c) = (wide("Reading deleted files needs Administrator rights."), wide(crate::NAME));
        unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), 0x30) };
    }
    false
}

#[derive(Clone, Copy)]
pub struct Window(isize);

/// Where the window waits when Windows starts the program.
pub const AWAY: f32 = -20000.0;

#[link(name = "user32", kind = "raw-dylib")]
extern "system" {
    fn GetWindowRect(h: Hwnd, r: *mut [i32; 4]) -> i32;
    fn SetWindowPos(h: Hwnd, after: Hwnd, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn SystemParametersInfoW(what: u32, n: u32, out: *mut [i32; 4], save: u32) -> i32;
    fn GetWindowLongPtrW(h: Hwnd, what: i32) -> isize;
    fn SetWindowLongPtrW(h: Hwnd, what: i32, value: isize) -> isize;
}

impl Window {
    /// Puts a window that waited outside the screen in the middle of it, and on the taskbar.
    unsafe fn bring_in(self) {
        let (h, mut r, mut screen) = (self.0 as Hwnd, [0; 4], [0; 4]);
        if GetWindowRect(h, &mut r) == 0 || r[0] > AWAY as i32 / 2 || r[0] == -32000 {
            return; // in place already, or minimized
        }
        const WORK_AREA: u32 = 0x30;
        SystemParametersInfoW(WORK_AREA, 0, &mut screen, 0);
        let (w, t) = (r[2] - r[0], r[3] - r[1]);
        let (x, y) = ((screen[0] + screen[2] - w) / 2, (screen[1] + screen[3] - t) / 2);
        const EX_STYLE: i32 = -20;
        const TOOL_WINDOW: isize = 0x80;
        const APP_WINDOW: isize = 0x40000;
        SetWindowLongPtrW(h, EX_STYLE, GetWindowLongPtrW(h, EX_STYLE) & !TOOL_WINDOW | APP_WINDOW);
        const NO_SIZE_NO_ORDER: u32 = 0x5;
        SetWindowPos(h, std::ptr::null_mut(), x, y.max(screen[1]), 0, 0, NO_SIZE_NO_ORDER);
    }

    pub fn new(hwnd: isize) -> Self {
        // Windows 11 rounded corners; older versions ignore this.
        let round = 2u32;
        unsafe { DwmSetWindowAttribute(hwnd as Hwnd, 33, (&round as *const u32).cast(), 4) };
        Window(hwnd)
    }
    pub fn hide(self) {
        #[cfg(feature = "selftest")]
        eprintln!("window hidden");
        unsafe { ShowWindow(self.0 as Hwnd, 0) };
    }
    pub fn show(self) {
        // Tests stay out of sight.
        if cfg!(feature = "selftest") {
            eprintln!("window shown");
            return;
        }
        unsafe {
            self.bring_in();
            ShowWindow(self.0 as Hwnd, 5);
            SetForegroundWindow(self.0 as Hwnd);
        }
    }
}

pub const GITHUB: &str = "https://github.com/Abdelrahman-Muhammad/UnShiftDelete";

/// In the user's own browser. Explorer opens it, so that the browser does not get administrator rights.
pub fn open_page(url: &str) {
    let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
}

/// The licences travel inside the program, as it is a single file. They are written out to be read.
pub fn open_licences() {
    let Some(f) = crate::prefs::file().map(|f| f.with_file_name("licences.txt")) else { return };
    let _ = std::fs::create_dir_all(f.parent().unwrap());
    let Ok(text) = miniz_oxide::inflate::decompress_to_vec(include_bytes!(concat!(env!("OUT_DIR"), "/licences"))) else { return };
    if std::fs::write(&f, text).is_ok() {
        let _ = std::process::Command::new("explorer.exe").arg(f).spawn();
    }
}

pub fn open_recycle_bin() {
    let _ = std::process::Command::new("explorer.exe").arg("shell:RecycleBinFolder").spawn();
}

pub fn show_in_folder(p: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", p.display())).spawn();
}

#[repr(C)]
struct FileInfo {
    icon: *mut c_void,
    index: i32,
    attributes: u32,
    display: [u16; 260],
    kind: [u16; 80],
}
#[repr(C)]
struct IconInfo {
    is_icon: i32,
    x: u32,
    y: u32,
    mask: *mut c_void,
    color: *mut c_void,
}
#[repr(C)]
struct BitmapHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    rest: [u32; 6],
    colors: [u32; 4],
}

#[link(name = "shell32", kind = "raw-dylib")]
extern "system" {
    fn SHGetFileInfoW(path: *const u16, attributes: u32, info: *mut FileInfo, len: u32, flags: u32) -> usize;
    fn SHGetImageList(which: i32, iid: *const [u8; 16], out: *mut *mut *const usize) -> i32;
}
#[link(name = "user32", kind = "raw-dylib")]
extern "system" {
    fn GetIconInfo(icon: *mut c_void, info: *mut IconInfo) -> i32;
    fn DestroyIcon(icon: *mut c_void) -> i32;
    fn GetDC(h: Hwnd) -> *mut c_void;
    fn ReleaseDC(h: Hwnd, dc: *mut c_void) -> i32;
}
#[link(name = "gdi32", kind = "raw-dylib")]
extern "system" {
    fn GetDIBits(dc: *mut c_void, bmp: *mut c_void, start: u32, lines: u32, out: *mut c_void, info: *mut BitmapHeader, usage: u32) -> i32;
    fn DeleteObject(o: *mut c_void) -> i32;
}
#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn GetDiskFreeSpaceExW(root: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    fn GetVolumeInformationW(root: *const u16, name: *mut u16, len: u32, a: *mut u32, b: *mut u32, c: *mut u32, d: *mut u16, e: u32) -> i32;
}

/// Asks about a file type by name only; no file is touched.
fn file_info(ext: &str, flags: u32) -> Option<FileInfo> {
    const USE_ATTRIBUTES: u32 = 0x10;
    let mut i: FileInfo = unsafe { std::mem::zeroed() };
    let name = wide(&if ext.is_empty() { "file".to_string() } else { format!("file.{ext}") });
    let ok = unsafe { SHGetFileInfoW(name.as_ptr(), 0x80, &mut i, std::mem::size_of::<FileInfo>() as u32, flags | USE_ATTRIBUTES) };
    (ok != 0).then_some(i)
}

fn text(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())])
}

/// "Text Document" and the like, in the language of Windows.
pub fn file_kind(ext: &str) -> String {
    file_info(ext, 0x400).map(|i| text(&i.kind)).unwrap_or_default()
}

/// A square RGBA icon, 16 or 48 pixels wide at 100% scale. None if Windows only has the blank page.
pub fn file_icon(ext: &str, large: bool) -> Option<(usize, Vec<u8>)> {
    let index = |ext| file_info(ext, 0x4000).map(|i| i.index);
    if index(ext) == index("no-such-type") {
        return None;
    }
    let icon = if large {
        const IID_IIMAGELIST: [u8; 16] = [0x26, 0x59, 0xEB, 0x46, 0x2E, 0x58, 0x17, 0x40, 0x9F, 0xDF, 0xE8, 0x99, 0x8D, 0xAA, 0x09, 0x50];
        const GET_ICON: usize = 10; // position in the IImageList vtable
        const RELEASE: usize = 2;
        let index = file_info(ext, 0x4000)?.index;
        let (mut list, mut icon) = (std::ptr::null_mut::<*const usize>(), std::ptr::null_mut::<c_void>());
        unsafe {
            if SHGetImageList(2, &IID_IIMAGELIST, &mut list) < 0 || list.is_null() {
                return None;
            }
            let get: extern "system" fn(*mut *const usize, i32, u32, *mut *mut c_void) -> i32 = std::mem::transmute(*(*list).add(GET_ICON));
            let release: extern "system" fn(*mut *const usize) -> u32 = std::mem::transmute(*(*list).add(RELEASE));
            get(list, index, 1, &mut icon);
            release(list);
        }
        icon
    } else {
        file_info(ext, 0x101)?.icon
    };
    if icon.is_null() {
        return None;
    }
    unsafe {
        let mut info: IconInfo = std::mem::zeroed();
        let ok = GetIconInfo(icon, &mut info);
        DestroyIcon(icon);
        if ok == 0 {
            return None;
        }
        let dc = GetDC(std::ptr::null_mut());
        let mut h: BitmapHeader = std::mem::zeroed();
        h.size = 40;
        let mut out = None;
        // The first call only fills in the size.
        if !info.color.is_null() && GetDIBits(dc, info.color, 0, 0, std::ptr::null_mut(), &mut h, 0) != 0 && h.width == h.height.abs() && h.width <= 256 {
            let n = h.width as usize;
            let mut px = vec![0u8; n * n * 4];
            (h.size, h.height, h.planes, h.bits, h.rest) = (40, -(n as i32), 1, 32, [0; 6]);
            if GetDIBits(dc, info.color, 0, n as u32, px.as_mut_ptr().cast(), &mut h, 0) != 0 {
                let opaque = px.chunks_exact(4).all(|p| p[3] == 0); // very old icons have no alpha
                for p in px.chunks_exact_mut(4) {
                    p.swap(0, 2);
                    if opaque {
                        p[3] = 255;
                    }
                }
                out = Some((n, px));
            }
        }
        ReleaseDC(std::ptr::null_mut(), dc);
        DeleteObject(info.color);
        DeleteObject(info.mask);
        out
    }
}

/// A drive's label, and how full it is from 0 to 1.
pub fn drive_info(letter: char) -> (String, f32) {
    let root = wide(&format!("{letter}:\\"));
    let (mut avail, mut total, mut free, mut name) = (0u64, 0u64, 0u64, [0u16; 64]);
    let n = std::ptr::null_mut();
    unsafe {
        GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free);
        GetVolumeInformationW(root.as_ptr(), name.as_mut_ptr(), 64, n, n, n, std::ptr::null_mut(), 0);
    }
    let label = text(&name);
    let used = if total == 0 { 0.0 } else { 1.0 - free as f32 / total as f32 };
    (if label.is_empty() { "Local Disk".into() } else { label }, used)
}

#[link(name = "advapi32", kind = "raw-dylib")]
extern "system" {
    fn RegGetValueW(key: isize, sub: *const u16, name: *const u16, flags: u32, kind: *mut u32, out: *mut u32, len: *mut u32) -> i32;
}

/// The accent colour chosen in Windows, as red, green, blue.
pub fn accent() -> Option<[u8; 3]> {
    const HKCU: isize = 0x80000001u32 as i32 as isize;
    let (sub, name) = (wide("Software\\Microsoft\\Windows\\DWM"), wide("AccentColor"));
    let (mut v, mut len) = (0u32, 4u32);
    let ok = unsafe { RegGetValueW(HKCU, sub.as_ptr(), name.as_ptr(), 0x10, std::ptr::null_mut(), &mut v, &mut len) } == 0;
    ok.then(|| [v as u8, (v >> 8) as u8, (v >> 16) as u8])
}

#[link(name = "ole32", kind = "raw-dylib")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, model: u32) -> i32;
}
#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn CreateMutexW(attributes: *mut c_void, owner: i32, name: *const u16) -> *mut c_void;
}
#[link(name = "user32", kind = "raw-dylib")]
extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> Hwnd;
}

/// Shell functions need COM on the thread that calls them.
pub fn init_shell_thread() {
    unsafe { CoInitializeEx(std::ptr::null_mut(), 2) };
}

/// Whether the program already runs. If not, this is now the one that does.
pub fn is_running(title: &str) -> bool {
    const ALREADY_EXISTS: i32 = 183;
    let name = wide(&format!("Local\\{title}"));
    // Never closed: Windows frees it when the program ends.
    let h = unsafe { CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr()) };
    !h.is_null() && std::io::Error::last_os_error().raw_os_error() == Some(ALREADY_EXISTS)
}

/// Brings the window of the running program back.
pub fn show_running(title: &str) {
    let window = unsafe { FindWindowW(wide("Window Class").as_ptr(), wide(title).as_ptr()) };
    if !window.is_null() {
        Window(window as isize).show();
    }
}
