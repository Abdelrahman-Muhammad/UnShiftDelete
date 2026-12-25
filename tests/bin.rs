//! Puts files into the real Recycle Bin and takes them out again, as Administrator:
//!   UW_TEST_DIR=F:\some\folder cargo test -- --ignored
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use undelete_watch::watcher::*;

#[link(name = "shell32", kind = "raw-dylib")]
extern "system" {
    fn SHFileOperationW(op: *mut Op) -> i32;
}
#[repr(C)]
struct Op {
    window: usize,
    what: u32,
    from: *const u16,
    to: *const u16,
    flags: u16,
    aborted: i32,
    maps: usize,
    title: usize,
}
fn recycle(path: &str) {
    let from: Vec<u16> = path.encode_utf16().chain([0, 0]).collect();
    let flags = 0x40 | 0x10 | 0x4 | 0x400; // to the bin, no questions, silent
    let mut op = Op { window: 0, what: 3, from: from.as_ptr(), to: std::ptr::null(), flags, aborted: 0, maps: 0, title: 0 };
    assert_eq!(unsafe { SHFileOperationW(&mut op) }, 0);
}

fn wait<T>(rx: &Receiver<Event>, what: &str, mut want: impl FnMut(Event) -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < Duration::from_secs(20), "waited in vain: {what}");
        if let Some(t) = rx.recv_timeout(Duration::from_millis(200)).ok().and_then(&mut want) {
            return t;
        }
    }
}

#[test]
#[ignore]
fn the_bin_is_read_and_emptied_back() {
    let base = std::env::var("UW_TEST_DIR").expect("set UW_TEST_DIR");
    let dir = format!("{base}\\bin {}", std::process::id());
    fs::create_dir_all(format!("{dir}\\مجلد\\sub")).unwrap();
    let (a, folder) = (format!("{dir}\\صورة.txt"), format!("{dir}\\مجلد"));
    fs::write(&a, "hello bin").unwrap();
    fs::write(format!("{folder}\\sub\\inside.bin"), vec![7; 50_000]).unwrap();
    recycle(&a); // before watching

    let (tx, requests) = channel();
    let (out, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let (s, letter) = (stop.clone(), base.chars().next().unwrap());
    let thread = std::thread::spawn(move || watch(letter, Options::default(), requests, &s, &|e| _ = out.send(e)));
    let binned = |p: &str| wait(&rx, p, |e| match e {
        Event::Update { id, path, size, binned: true, .. } if path == p => Some((id, size)),
        _ => None,
    });
    let (id, size) = binned(&a);
    assert_eq!(size, Some(9));
    tx.send(Request::Read { id, limit: 5 }).unwrap();
    assert_eq!(wait(&rx, "contents", |e| if let Event::Contents { result, .. } = e { Some(result.unwrap()) } else { None }), b"hello");

    // Something new took its place meanwhile.
    fs::write(&a, "newer").unwrap();
    let restored = |id| {
        tx.send(Request::Restore { id, folder: String::new() }).unwrap();
        wait(&rx, "restored", |e| if let Event::Restored { result, .. } = e { Some(result.unwrap().path) } else { None })
    };
    let back = restored(id);
    assert_eq!(back.to_string_lossy(), format!("{dir}\\صورة (2).txt"));
    assert_eq!((fs::read(&back).unwrap().as_slice(), fs::read(&a).unwrap().as_slice()), (b"hello bin".as_slice(), b"newer".as_slice()));

    recycle(&folder);
    let (id, _) = binned(&folder);
    restored(id);
    assert_eq!(fs::read(format!("{folder}\\sub\\inside.bin")).unwrap().len(), 50_000);

    // Deleted from the bin for good: it goes, and the file inside is announced under its old path.
    recycle(&folder);
    let (id, _) = binned(&folder);
    let at = undelete_watch::bin::Bin::new(letter).poll_for(&folder).unwrap();
    fs::remove_dir_all(&at).unwrap();
    let (bin, key) = at.rsplit_once("\\$R").unwrap();
    fs::remove_file(format!("{bin}\\$I{key}")).unwrap();
    let (mut gone, mut inside) = (false, false);
    wait(&rx, "gone for good", |e| {
        match e {
            Event::Gone { id: i } => gone |= i == id,
            Event::Update { path, binned: false, first: true, .. } if path.ends_with("inside.bin") => {
                println!("reported as {path}");
                inside |= path == format!("{folder}\\sub\\inside.bin")
            }
            Event::Update { path, binned: false, .. } => inside |= path == format!("{folder}\\sub\\inside.bin"),
            _ => {}
        }
        (gone && inside).then_some(())
    });
    stop.store(true, Ordering::Relaxed);
    thread.join().unwrap();
    fs::remove_dir_all(&dir).unwrap();
}
