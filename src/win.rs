//! Minimal hand-written Win32 bindings. Every handle here is opened without write access.
use std::ffi::c_void;
use std::io::{Error, Result};

pub type RawHandle = *mut c_void;

#[link(name = "kernel32")]
extern "system" {
    fn CreateFileW(name: *const u16, access: u32, share: u32, sec: *const c_void, disp: u32, flags: u32, tmpl: RawHandle) -> RawHandle;
    fn CloseHandle(h: RawHandle) -> i32;
    fn DeviceIoControl(h: RawHandle, code: u32, inp: *const c_void, inlen: u32, out: *mut c_void, outlen: u32, ret: *mut u32, ov: *mut c_void) -> i32;
    fn ReadFile(h: RawHandle, buf: *mut c_void, len: u32, read: *mut u32, ov: *mut c_void) -> i32;
    fn SetFilePointerEx(h: RawHandle, dist: i64, new: *mut i64, method: u32) -> i32;
    fn OpenFileById(hint: RawHandle, id: *const FileIdDescriptor, access: u32, share: u32, sec: *const c_void, flags: u32) -> RawHandle;
    fn GetFinalPathNameByHandleW(h: RawHandle, buf: *mut u16, len: u32, flags: u32) -> u32;
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetVolumeInformationW(root: *const u16, name: *mut u16, nlen: u32, serial: *mut u32, maxc: *mut u32, flags: *mut u32, fs: *mut u16, fslen: u32) -> i32;
    fn FileTimeToLocalFileTime(i: *const i64, o: *mut i64) -> i32;
    fn LocalFileTimeToFileTime(i: *const i64, o: *mut i64) -> i32;
    fn SystemTimeToFileTime(i: *const [u16; 8], o: *mut i64) -> i32;
    fn FileTimeToSystemTime(i: *const i64, o: *mut [u16; 8]) -> i32;
}

#[repr(C)]
struct FileIdDescriptor {
    size: u32,
    kind: u32,
    id: [u64; 2],
}

const SHARE_ALL: u32 = 7;
const OPEN_EXISTING: u32 = 3;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const NO_BUFFERING: u32 = 0x2000_0000;
const GENERIC_READ: u32 = 0x8000_0000;
const READ_ATTRIBUTES: u32 = 0x80;
pub const ERROR_MORE_DATA: i32 = 234;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub struct Handle(RawHandle);
// A kernel handle may be used from any thread.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn check(h: RawHandle) -> Result<Handle> {
    if h as isize == -1 { Err(Error::last_os_error()) } else { Ok(Handle(h)) }
}

impl Handle {
    fn open(path: &str, access: u32, flags: u32) -> Result<Handle> {
        check(unsafe { CreateFileW(wide(path).as_ptr(), access, SHARE_ALL, std::ptr::null(), OPEN_EXISTING, flags, std::ptr::null_mut()) })
    }
    pub fn volume(letter: char) -> Result<Handle> {
        Self::open(&format!("\\\\.\\{letter}:"), GENERIC_READ, NO_BUFFERING)
    }
    pub fn root_dir(letter: char) -> Result<Handle> {
        Self::open(&format!("{letter}:\\"), READ_ATTRIBUTES, BACKUP_SEMANTICS)
    }

    /// Returns the bytes written and whether the driver had more to give.
    pub fn ioctl(&self, code: u32, input: &[u8], out: &mut [u8]) -> Result<(usize, bool)> {
        let mut n = 0u32;
        let ok = unsafe {
            DeviceIoControl(self.0, code, input.as_ptr().cast(), input.len() as u32, out.as_mut_ptr().cast(), out.len() as u32, &mut n, std::ptr::null_mut())
        };
        if ok != 0 {
            return Ok((n as usize, false));
        }
        let e = Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_MORE_DATA) { Ok((n as usize, true)) } else { Err(e) }
    }

    /// Unbuffered read at any offset; widened to 4 KiB boundaries internally.
    pub fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        const A: usize = 4096;
        let start = offset / A as u64 * A as u64;
        let skip = (offset - start) as usize;
        let total = (skip + len).div_ceil(A) * A;
        let mut raw = vec![0u8; total + A];
        let pad = raw.as_ptr().align_offset(A);
        let mut n = 0u32;
        unsafe {
            if SetFilePointerEx(self.0, start as i64, std::ptr::null_mut(), 0) == 0
                || ReadFile(self.0, raw.as_mut_ptr().add(pad).cast(), total as u32, &mut n, std::ptr::null_mut()) == 0
            {
                return Err(Error::last_os_error());
            }
        }
        if (n as usize) < skip + len {
            return Err(Error::other("short read"));
        }
        Ok(raw[pad + skip..pad + skip + len].to_vec())
    }

    pub fn path_by_id(&self, id: u64) -> Option<String> {
        let d = FileIdDescriptor { size: 24, kind: 0, id: [id, 0] };
        let h = check(unsafe { OpenFileById(self.0, &d, READ_ATTRIBUTES, SHARE_ALL, std::ptr::null(), BACKUP_SEMANTICS) }).ok()?;
        h.final_path()
    }

    fn final_path(&self) -> Option<String> {
        let mut buf = vec![0u16; 32768];
        let n = unsafe { GetFinalPathNameByHandleW(self.0, buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
        if n == 0 || n > buf.len() {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..n]).trim_start_matches("\\\\?\\").trim_end_matches('\\').to_string())
    }
}

#[link(name = "advapi32", kind = "raw-dylib")]
extern "system" {
    fn OpenProcessToken(process: RawHandle, access: u32, token: *mut RawHandle) -> i32;
    fn GetTokenInformation(token: RawHandle, class: i32, out: *mut c_void, len: u32, needed: *mut u32) -> i32;
    fn ConvertSidToStringSidW(sid: *const c_void, out: *mut *mut u16) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> RawHandle;
    fn LocalFree(p: *mut c_void) -> *mut c_void;
}

/// Who is running this, the way Windows names their Recycle Bin.
pub fn user_sid() -> Option<String> {
    let (mut token, mut buf, mut n, mut text) = (std::ptr::null_mut(), [0u64; 32], 0, std::ptr::null_mut());
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), 8, &mut token) == 0 {
            return None;
        }
        let token = Handle(token);
        // TokenUser: starts with a pointer to the id.
        if GetTokenInformation(token.0, 1, buf.as_mut_ptr().cast(), 256, &mut n) == 0 || ConvertSidToStringSidW(buf[0] as *const c_void, &mut text) == 0 {
            return None;
        }
        let len = (0..200).take_while(|i| *text.add(*i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Some(s)
    }
}

/// The real location of an existing path, with junctions and `subst` drives resolved.
pub fn real_path(path: &str) -> Result<String> {
    let h = Handle::open(path, READ_ATTRIBUTES, BACKUP_SEMANTICS)?;
    h.final_path().ok_or_else(Error::last_os_error)
}

/// The name of a drive's file system, as "NTFS" or "exFAT". None without a card in the reader.
pub fn file_system(letter: char) -> Option<String> {
    let (root, mut fs, null) = (wide(&format!("{letter}:\\")), [0u16; 32], std::ptr::null_mut());
    let ok = unsafe { GetVolumeInformationW(root.as_ptr(), null, 0, null.cast(), null.cast(), null.cast(), fs.as_mut_ptr(), 32) };
    (ok != 0).then(|| String::from_utf16_lossy(&fs[..fs.iter().position(|c| *c == 0).unwrap_or(32)]))
}

/// Drives a deep scan can search, and whether each can be taken out. An empty card reader can take
/// a moment to say so.
pub fn searchable_drives() -> Vec<(char, bool)> {
    let mask = unsafe { GetLogicalDrives() };
    let kind = |c: char| unsafe { GetDriveTypeW(wide(&format!("{c}:\\")).as_ptr()) };
    (0..26u8)
        .filter(|i| mask >> i & 1 == 1)
        .map(|i| ((b'A' + i) as char, kind((b'A' + i) as char)))
        .filter(|(c, k)| matches!(k, 2 | 3) && file_system(*c).is_some_and(|f| matches!(f.as_str(), "NTFS" | "exFAT" | "FAT32" | "FAT")))
        .map(|(c, k)| (c, k == 2))
        .collect()
}

/// Year, month, -, day, hour, minute, second, thousandths on this PC's clock. 0 if there is no such time.
pub fn from_local(parts: [u16; 8]) -> i64 {
    let (mut l, mut t) = (0, 0);
    let ok = unsafe { SystemTimeToFileTime(&parts, &mut l) != 0 && LocalFileTimeToFileTime(&l, &mut t) != 0 };
    if ok { t } else { 0 }
}

/// Date and time as FAT packs them, taken as they are.
pub fn from_utc_parts(t: u32) -> i64 {
    let mut out = 0;
    let p = [(1980 + (t >> 25)) as u16, (t >> 21 & 15) as u16, 0, (t >> 16 & 31) as u16, (t >> 11 & 31) as u16, (t >> 5 & 63) as u16, ((t & 31) * 2) as u16, 0];
    unsafe { SystemTimeToFileTime(&p, &mut out) };
    out
}

pub fn ntfs_drives() -> Vec<char> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask >> i & 1 == 1)
        .map(|i| (b'A' + i) as char)
        .filter(|c| {
            let root = wide(&format!("{c}:\\"));
            let mut fs = [0u16; 32];
            let null = std::ptr::null_mut();
            unsafe {
                GetDriveTypeW(root.as_ptr()) == 3
                    && GetVolumeInformationW(root.as_ptr(), null, 0, null.cast(), null.cast(), null.cast(), fs.as_mut_ptr(), 32) != 0
            }
            .then(|| String::from_utf16_lossy(&fs).starts_with("NTFS"))
            .unwrap_or(false)
        })
        .collect()
}

fn local_parts(filetime: i64) -> [u16; 8] {
    let (mut l, mut s) = (0i64, [0u16; 8]);
    unsafe {
        FileTimeToLocalFileTime(&filetime, &mut l);
        FileTimeToSystemTime(&l, &mut s);
    }
    s
}

/// The current time as a FILETIME.
pub fn now() -> i64 {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    (d.as_nanos() / 100) as i64 + 116_444_736_000_000_000
}

pub fn local_time(filetime: i64) -> String {
    let s = local_parts(filetime);
    format!("{:02}:{:02}:{:02}", s[4], s[5], s[6])
}

pub fn local_date_time(filetime: i64) -> String {
    let s = local_parts(filetime);
    format!("{}-{:02}-{:02} {}", s[0], s[1], s[3], local_time(filetime))
}
