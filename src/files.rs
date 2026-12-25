//! Calls on existing files: ids, hard links, and moves that never replace anything.
use crate::win::wide;
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{Error, Result};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;

#[link(name = "kernel32")]
extern "system" {
    fn GetFileInformationByHandle(h: *mut c_void, out: *mut [u32; 13]) -> i32;
    fn GetFileInformationByHandleEx(h: *mut c_void, class: i32, out: *mut c_void, len: u32) -> i32;
    fn SetFileInformationByHandle(h: *mut c_void, class: i32, data: *const c_void, len: u32) -> i32;
    fn CreateHardLinkW(new: *const u16, existing: *const u16, sec: *const c_void) -> i32;
    fn FindFirstFileNameW(path: *const u16, flags: u32, len: *mut u32, out: *mut u16) -> *mut c_void;
    fn FindNextFileNameW(h: *mut c_void, len: *mut u32, out: *mut u16) -> i32;
    fn FindClose(h: *mut c_void) -> i32;
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    fn GetDiskFreeSpaceExW(root: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    fn CreateDirectoryW(path: *const u16, sec: *const Security) -> i32;
    fn SetFileAttributesW(path: *const u16, attributes: u32) -> i32;
    fn LocalFree(p: *mut c_void) -> *mut c_void;
}
#[link(name = "advapi32", kind = "raw-dylib")]
extern "system" {
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text: *const u16, revision: u32, out: *mut *mut c_void, len: *mut u32) -> i32;
}

#[repr(C)]
struct Security {
    len: u32,
    descriptor: *mut c_void,
    inherit: i32,
}

pub const DIRECTORY: u32 = 0x10;
/// Links, and cloud files that are not on this disk.
pub const ELSEWHERE: u32 = 0x400 | 0x1000 | 0x4_0000 | 0x40_0000;

const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// With the prefix that lifts the 260 character limit.
fn long(path: &str) -> Vec<u16> {
    wide(&if path.starts_with("\\\\") { path.to_string() } else { format!("\\\\?\\{path}") })
}

fn ok(r: i32) -> Result<()> {
    if r == 0 { Err(Error::last_os_error()) } else { Ok(()) }
}

fn open(path: &str, access: u32) -> Result<File> {
    OpenOptions::new().access_mode(access).share_mode(7).custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT).open(format!("\\\\?\\{path}"))
}

#[derive(Debug)]
pub struct Info {
    pub id: u64,
    pub links: u32,
    pub size: u64,
    pub attributes: u32,
    /// When anything about the file last changed, its number of names included.
    pub changed: i64,
}

pub fn info(path: &str) -> Result<Info> {
    let f = open(path, 0x80)?;
    let (mut a, mut b) = ([0u32; 13], [0i64; 5]);
    unsafe {
        ok(GetFileInformationByHandle(f.as_raw_handle(), &mut a))?;
        ok(GetFileInformationByHandleEx(f.as_raw_handle(), 0, b.as_mut_ptr().cast(), 40))?;
    }
    let join = |hi: usize, lo: usize| (a[hi] as u64) << 32 | a[lo] as u64;
    Ok(Info { id: join(11, 12), links: a[10], size: join(8, 9), attributes: a[0], changed: b[3] })
}

pub struct Entry {
    pub name: String,
    pub id: u64,
    pub attributes: u32,
    pub modified: i64,
    pub size: u64,
}

/// A folder's contents with their ids, without opening each file.
pub fn list_dir(path: &str) -> Result<Vec<Entry>> {
    let f = open(path, 1)?;
    let mut out = Vec::new();
    let mut buf = vec![0u64; 8192];
    let bytes = buf.len() * 8;
    loop {
        // FileIdBothDirectoryInfo
        if unsafe { GetFileInformationByHandleEx(f.as_raw_handle(), 10, buf.as_mut_ptr().cast(), bytes as u32) } == 0 {
            let e = Error::last_os_error();
            return if e.raw_os_error() == Some(18) { Ok(out) } else { Err(e) }; // no more files
        }
        let b = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), bytes) };
        let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let i64_at = |o: usize| i64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        let mut at = 0;
        loop {
            let len = u32_at(at + 60) as usize;
            let name: Vec<u16> = b[at + 104..at + 104 + len].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let name = String::from_utf16_lossy(&name);
            if name != "." && name != ".." {
                out.push(Entry { name, id: u64::from_le_bytes(b[at + 96..at + 104].try_into().unwrap()), attributes: u32_at(at + 56), modified: i64_at(at + 24), size: i64_at(at + 40) as u64 });
            }
            match u32_at(at) as usize {
                0 => break,
                next => at += next,
            }
        }
    }
}

/// Every name the file has, as paths without the drive letter.
pub fn names(path: &str) -> Result<Vec<String>> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    let h = unsafe { FindFirstFileNameW(long(path).as_ptr(), 0, &mut len, buf.as_mut_ptr()) };
    if h as isize == -1 {
        return Err(Error::last_os_error());
    }
    let mut out = Vec::new();
    loop {
        out.push(String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(0)]));
        len = buf.len() as u32;
        if unsafe { FindNextFileNameW(h, &mut len, buf.as_mut_ptr()) } == 0 {
            break;
        }
    }
    unsafe { FindClose(h) };
    Ok(out)
}

/// Gives a file a second name. Fails if `new` exists.
pub fn link(existing: &str, new: &str) -> Result<()> {
    ok(unsafe { CreateHardLinkW(long(new).as_ptr(), long(existing).as_ptr(), std::ptr::null()) })
}

/// Removes one name of a file, even if it is read-only. The other names keep working.
pub fn unlink(path: &str) -> Result<()> {
    let f = open(path, 0x1_0000)?;
    let flags = 1u32 | 2 | 0x10; // delete, at once, ignoring read-only
    ok(unsafe { SetFileInformationByHandle(f.as_raw_handle(), 21, (&flags as *const u32).cast(), 4) })
}

/// Calls `make` with `path`, or with "name (2).ext" and so on while that name is taken.
pub fn free_name(path: &str, make: impl Fn(&str) -> Result<()>) -> Result<String> {
    let (dir, name) = path.rsplit_once('\\').ok_or_else(|| Error::other("not a full path"))?;
    std::fs::create_dir_all(format!("\\\\?\\{dir}"))?;
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    for i in 1..1000 {
        let p = if i == 1 { path.to_string() } else { format!("{dir}\\{stem} ({i}){ext}") };
        match make(&p) {
            Err(e) if matches!(e.raw_os_error(), Some(80 | 183)) => continue,
            r => return r.map(|_| p),
        }
    }
    Err(Error::other("too many files with that name"))
}

/// Moves within a drive. Fails if `to` exists.
pub fn rename(from: &str, to: &str) -> Result<()> {
    ok(unsafe { MoveFileExW(long(from).as_ptr(), long(to).as_ptr(), 0) })
}

pub fn free_space(letter: char) -> Option<u64> {
    let (mut a, mut t, mut f) = (0, 0, 0);
    (unsafe { GetDiskFreeSpaceExW(wide(&format!("{letter}:\\")).as_ptr(), &mut a, &mut t, &mut f) } != 0).then_some(f)
}

/// A hidden folder only administrators can open.
pub fn private_dir(path: &str) -> Result<()> {
    if std::path::Path::new(path).is_dir() {
        return Ok(());
    }
    let mut d = std::ptr::null_mut();
    unsafe {
        ok(ConvertStringSecurityDescriptorToSecurityDescriptorW(wide("D:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)").as_ptr(), 1, &mut d, std::ptr::null_mut()))?;
        let made = ok(CreateDirectoryW(long(path).as_ptr(), &Security { len: std::mem::size_of::<Security>() as u32, descriptor: d, inherit: 0 }));
        LocalFree(d);
        made?;
        ok(SetFileAttributesW(long(path).as_ptr(), 2 | 4))
    }
}
