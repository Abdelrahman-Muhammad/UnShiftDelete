//! Which program deleted a file. Windows reports that as it happens (event tracing), so this only
//! knows about deletions made while it is running.
use crate::win::{now, wide};
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::{Error, Result};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Guid = [u8; 16];
/// Microsoft-Windows-Kernel-File, {edd08927-9cc4-4e65-b970-c2560fb5c289}
const FILES: Guid = [0x27, 0x89, 0xd0, 0xed, 0xc4, 0x9c, 0x65, 0x4e, 0xb9, 0x70, 0xc2, 0x56, 0x0f, 0xb5, 0xc2, 0x89];
const DELETE_PATH: u64 = 0x400;
const DELETE_EVENT: u16 = 26;
/// `del` opens the file so that closing it deletes it, which shows only as an opening.
const CREATE: u64 = 0x80;
const CREATE_EVENT: u16 = 12;
const DELETE_ON_CLOSE: u32 = 0x1000;
/// Microsoft-Windows-Kernel-Process, {22fb2cd6-0e7b-422b-a0c7-2fad1fd0e716}
const PROCESSES: Guid = [0xd6, 0x2c, 0xfb, 0x22, 0x7b, 0x0e, 0x2b, 0x42, 0xa0, 0xc7, 0x2f, 0xad, 0x1f, 0xd0, 0xe7, 0x16];
const PROCESS: u64 = 0x10;
const START_EVENT: u16 = 1;

const MAX_PATHS: usize = 60_000;
/// The journal and the trace see one deletion at slightly different times.
const NEAR: i64 = 15 * 10_000_000;

#[link(name = "advapi32", kind = "raw-dylib")]
extern "system" {
    fn StartTraceW(handle: *mut u64, name: *const u16, props: *mut u32) -> u32;
    fn ControlTraceW(handle: u64, name: *const u16, props: *mut u32, code: u32) -> u32;
    fn EnableTraceEx2(handle: u64, provider: *const Guid, code: u32, level: u8, any: u64, all: u64, timeout: u32, params: *const c_void) -> u32;
    fn OpenTraceW(log: *mut LogFile) -> u64;
    fn ProcessTrace(handles: *const u64, count: u32, start: *const c_void, end: *const c_void) -> u32;
}
#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn QueryDosDeviceW(name: *const u16, out: *mut u16, len: u32) -> u32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
    fn Process32FirstW(h: *mut c_void, e: *mut ProcessEntry) -> i32;
    fn Process32NextW(h: *mut c_void, e: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn GetProcessIoCounters(h: *mut c_void, out: *mut [u64; 6]) -> i32;
    fn CloseHandle(h: *mut c_void) -> i32;
}

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    exe: [u16; 260],
}

/// EVENT_TRACE_LOGFILEW, with the parts not needed here as plain space.
#[repr(C)]
struct LogFile {
    file: *const u16,
    logger: *const u16,
    time: i64,
    read: u32,
    mode: u32,
    _event_and_header: [u64; 46],
    buffer_callback: usize,
    _sizes: [u32; 4],
    callback: Option<unsafe extern "system" fn(*const EventRecord)>,
    _kernel: u64,
    context: *const c_void,
}

#[repr(C)]
struct EventRecord {
    _head: [u16; 4],
    _thread: u32,
    pid: u32,
    time: i64,
    provider: Guid,
    id: u16,
    version: u8,
    _rest: [u8; 5],
    _keyword: u64,
    _times: u64,
    _activity: Guid,
    _buffer: u32,
    _extended: u16,
    len: u16,
    _extended_data: usize,
    data: *const u8,
    context: *const c_void,
}

struct Process {
    parent: u32,
    name: String,
}

#[derive(Default)]
struct Known {
    /// What was deleted, by its path in lower case: when, and by whom.
    paths: HashMap<String, (i64, Arc<str>)>,
    processes: HashMap<u32, Process>,
    /// How the kernel calls each drive, in lower case.
    devices: Vec<(String, char)>,
}

/// Cheap to clone; all of them share what is known.
#[derive(Clone)]
pub struct Who {
    known: Arc<Mutex<Known>>,
    session: String,
}

fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

fn text(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())])
}

/// Every running process: its id, its parent's and its name.
fn running() -> Vec<(u32, u32, String)> {
    let mut out = vec![];
    unsafe {
        let h = CreateToolhelp32Snapshot(2, 0);
        if h as isize == -1 {
            return out;
        }
        let mut e: ProcessEntry = std::mem::zeroed();
        e.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut more = Process32FirstW(h, &mut e);
        while more != 0 {
            out.push((e.pid, e.parent, text(&e.exe)));
            more = Process32NextW(h, &mut e);
        }
        CloseHandle(h);
    }
    out
}

impl Known {
    fn path(&self, device: &str) -> Option<String> {
        let l = device.to_lowercase();
        self.devices.iter().find_map(|(d, c)| Some(format!("{}:{}", c.to_ascii_lowercase(), l.strip_prefix(d.as_str()).filter(|r| r.starts_with('\\'))?)))
    }

    /// The program, and what started it: "cmd.exe, run by node.exe".
    fn describe(&self, pid: u32) -> Option<String> {
        let first = self.processes.get(&pid)?;
        let (mut names, mut at) = (vec![first.name.as_str()], first.parent);
        for _ in 0..8 {
            let Some(p) = self.processes.get(&at) else { break };
            // From here on it is only Windows and the desktop.
            if ["explorer.exe", "services.exe", "svchost.exe", "wininit.exe", "winlogon.exe", "userinit.exe"].iter().any(|n| p.name.eq_ignore_ascii_case(n)) {
                break;
            }
            if !names.contains(&p.name.as_str()) && names.len() < 3 {
                names.push(&p.name);
            }
            at = p.parent;
        }
        Some(match names[..] {
            [one] => one.into(),
            [one, ref rest @ ..] => format!("{one}, run by {}", rest.join(", by ")),
            [] => return None,
        })
    }

    fn take(&mut self, r: &EventRecord, data: &[u8]) {
        let wide: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        // Both events carry one path as the kernel writes it. Where it starts differs by version.
        let mark: Vec<u16> = "\\Device\\".encode_utf16().collect();
        let Some(at) = wide.windows(mark.len()).position(|w| w == mark) else { return };
        let path = text(&wide[at..]);
        if r.provider == FILES && r.pid != std::process::id() {
            let (Some(path), Some(by)) = (self.path(&path), self.describe(r.pid)) else { return };
            if self.paths.len() >= MAX_PATHS {
                let old = now() - 24 * 3600 * 10_000_000;
                self.paths.retain(|_, p| p.0 > old);
                if self.paths.len() >= MAX_PATHS {
                    self.paths.clear();
                }
            }
            self.paths.insert(path, (r.time, by.into()));
        } else if r.provider == PROCESSES {
            let u32_at = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
            if let (Some(pid), Some(parent)) = (u32_at(0), u32_at(if r.version >= 3 { 20 } else { 12 })) {
                self.processes.insert(pid, Process { parent, name: file_name(&path).into() });
            }
        }
    }
}

unsafe extern "system" fn on_event(r: *const EventRecord) {
    let r = &*r;
    if r.data.is_null() || r.context.is_null() {
        return;
    }
    let known = &*(r.context as *const Mutex<Known>);
    let data = std::slice::from_raw_parts(r.data, r.len as usize);
    // Files are opened all the time, so those events are let go of before anything else.
    let options = || data.get(20..24).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
    if !match r.id {
        DELETE_EVENT => r.provider == FILES,
        CREATE_EVENT => r.provider == FILES && options() & DELETE_ON_CLOSE != 0,
        START_EVENT => r.provider == PROCESSES,
        _ => false,
    } {
        return;
    }
    if let Ok(mut k) = known.lock() {
        k.take(r, data);
    }
}

/// EVENT_TRACE_PROPERTIES and room for the session's name.
fn properties() -> [u32; 400] {
    let mut p = [0u32; 400];
    p[0] = 1600; // bytes in all
    p[10] = 1; // clock
    p[11] = 0x2_0000; // WNODE_FLAG_TRACED_GUID
    p[12] = 256; // KB per buffer
    (p[13], p[14]) = (8, 64); // of them, at least and at most. With fewer, a busy moment loses events.
    p[16] = 0x100; // real time, no file
    p[17] = 1; // seconds until a buffer is handed over
    p[29] = 120; // where the name goes
    p
}

impl Who {
    /// Starts listening on a thread of its own. The session has to be given back with `stop`;
    /// one left over from a crash is replaced.
    pub fn start(session: &str) -> Result<Who> {
        let mut k = Known::default();
        for c in b'A'..=b'Z' {
            let mut out = [0u16; 512];
            if unsafe { QueryDosDeviceW(wide(&format!("{}:", c as char)).as_ptr(), out.as_mut_ptr(), 512) } != 0 {
                k.devices.push((text(&out).to_lowercase(), c as char));
            }
        }
        let who = Who { known: Arc::new(Mutex::new(k)), session: session.into() };
        who.stop();
        let (mut handle, name) = (0u64, wide(session));
        let ok = |e: u32| if e == 0 { Ok(()) } else { Err(Error::from_raw_os_error(e as i32)) };
        unsafe {
            ok(StartTraceW(&mut handle, name.as_ptr(), properties().as_mut_ptr()))?;
            let on = |p: &Guid, any| ok(EnableTraceEx2(handle, p, 1, 5, any, 0, 0, std::ptr::null()));
            if let Err(e) = on(&PROCESSES, PROCESS).and_then(|_| on(&FILES, DELETE_PATH | CREATE)) {
                who.stop();
                return Err(e);
            }
        }
        for (pid, parent, name) in running() {
            who.known.lock().unwrap().processes.entry(pid).or_insert(Process { parent, name });
        }
        let known = who.known.clone();
        std::thread::spawn(move || unsafe {
            let mut log: LogFile = std::mem::zeroed();
            log.logger = name.as_ptr();
            log.mode = 0x100 | 0x1000_0000; // real time, new kind of record
            log.callback = Some(on_event);
            log.context = Arc::as_ptr(&known).cast();
            let h = OpenTraceW(&mut log);
            if h != u64::MAX {
                ProcessTrace(&h, 1, std::ptr::null(), std::ptr::null()); // until the session stops
            }
        });
        Ok(who)
    }

    pub fn stop(&self) {
        let name = wide(&self.session);
        unsafe { ControlTraceW(0, name.as_ptr(), properties().as_mut_ptr(), 1) };
    }

    /// `path` in lower case, and when the journal says that it was deleted.
    pub fn find(&self, path: &str, time: i64) -> Option<Arc<str>> {
        let k = self.known.lock().ok()?;
        k.paths.get(path).filter(|p| (p.0 - time).abs() < NEAR).map(|p| p.1.clone())
    }
}

/// The program that writes the most during `time`, unless hardly anything does. To any drive, as
/// Windows does not count them apart.
pub fn busiest_writer(time: Duration) -> Option<String> {
    let look = || -> HashMap<u32, (String, u64)> {
        let written = |pid| unsafe {
            let h = OpenProcess(0x1000, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut c = [0u64; 6];
            let ok = GetProcessIoCounters(h, &mut c);
            CloseHandle(h);
            (ok != 0).then_some(c[4])
        };
        running().into_iter().filter(|p| p.0 != std::process::id()).filter_map(|(pid, _, name)| Some((pid, (name, written(pid)?)))).collect()
    };
    let before = look();
    std::thread::sleep(time);
    let (name, n) = look().into_iter().filter_map(|(pid, (name, n))| Some((name, n.checked_sub(before.get(&pid)?.1)?))).max_by_key(|p| p.1)?;
    (n as f64 / time.as_secs_f64() > 500_000.0).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_have_windows_sizes() {
        assert_eq!(std::mem::size_of::<LogFile>(), 448);
        assert_eq!(std::mem::offset_of!(LogFile, callback), 424);
        assert_eq!(std::mem::size_of::<EventRecord>(), 112);
        assert_eq!(std::mem::offset_of!(EventRecord, data), 96);
    }

    #[test]
    fn the_chain_of_programs_ends_at_the_desktop() {
        let mut k = Known { devices: vec![("\\device\\harddiskvolume3".into(), 'D')], ..Default::default() };
        for (pid, parent, name) in [(1, 0, "explorer.exe"), (2, 1, "Code.exe"), (3, 2, "Code.exe"), (4, 3, "cmd.exe"), (5, 5, "loop.exe")] {
            k.processes.insert(pid, Process { parent, name: name.into() });
        }
        assert_eq!(k.describe(4).unwrap(), "cmd.exe, run by Code.exe");
        assert_eq!(k.describe(2).unwrap(), "Code.exe");
        assert_eq!(k.describe(5).unwrap(), "loop.exe");
        assert_eq!(k.describe(1).unwrap(), "explorer.exe");
        assert_eq!(k.path("\\Device\\HarddiskVolume3\\A\\b.txt").unwrap(), "d:\\a\\b.txt");
        assert_eq!(k.path("\\Device\\HarddiskVolume33\\A"), None);
    }

    /// Needs Administrator and a real deletion.
    #[test]
    #[ignore]
    fn a_short_lived_program_is_named() {
        let f = std::env::temp_dir().join(format!("uw-who-{}.txt", std::process::id()));
        let who = Who::start(&format!("uw-who-{}", std::process::id())).unwrap();
        std::thread::sleep(Duration::from_millis(500)); // Windows turns it on in its own time
        std::fs::write(&f, "x").unwrap();
        let path = crate::win::real_path(&f.to_string_lossy()).unwrap().to_lowercase();
        std::process::Command::new("cmd").args(["/c", "del", &path]).status().unwrap();
        let time = now();
        let start = std::time::Instant::now();
        let by = loop {
            if let Some(by) = who.find(&path, time) {
                break by;
            }
            if start.elapsed() > Duration::from_secs(8) {
                who.stop();
                panic!("not seen");
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        who.stop();
        assert!(by.to_lowercase().starts_with("cmd.exe, run by "), "{by}");
    }
}
