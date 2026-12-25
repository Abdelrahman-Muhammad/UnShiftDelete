//! Needs Administrator, and a drive to write a few small files to: UW_DEEP_DRIVE=X. See docs/development.md.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;
use undelete_watch::deep::{scan, Stage};
use undelete_watch::watcher::{Event, Request};

#[test]
#[ignore]
fn deleted_files_come_back_without_the_journal() {
    let Some(d) = std::env::var("UW_DEEP_DRIVE").ok().and_then(|d| d.chars().next()) else { return println!("UW_DEEP_DRIVE is not set") };
    let base = format!("{d}:\\uw-deep-test");
    assert!(!std::path::Path::new(&base).exists(), "{base} is there already");
    // Restored to another drive.
    let back = std::env::temp_dir().join(format!("uw-deep-{}", std::process::id()));
    let flush = || fs::OpenOptions::new().read(true).write(true).open(format!("\\\\.\\{d}:")).unwrap().sync_all().unwrap();
    let text = |n: usize| format!("سطر رقم {n} of a story\r\n").repeat(3000 + n);
    // Other programs may take the entries of deleted files at any moment, so there are many.
    const MANY: usize = 60;
    let tag = format!("uw{}", std::process::id());
    let dir = format!("{base}\\رحلة\\day 1");
    fs::create_dir_all(&dir).unwrap();
    let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[7u8; 90_000], b"IEND\xaeB`\x82"].concat();
    fs::write(format!("{dir}\\{tag} a photo with a long name.png"), &png).unwrap();
    for n in 0..MANY {
        fs::write(format!("{dir}\\{tag} story {n}.txt"), text(n)).unwrap();
    }
    fs::write(format!("{base}\\{tag} keep.txt"), "still here").unwrap();
    fs::write(format!("{base}\\{tag} tiny.md"), "a few words").unwrap();
    flush();
    std::thread::sleep(Duration::from_secs(2));
    fs::remove_dir_all(format!("{base}\\رحلة")).unwrap();
    fs::remove_file(format!("{base}\\{tag} tiny.md")).unwrap();
    // Windows writes the file table a moment later.
    flush();
    std::thread::sleep(Duration::from_secs(6));

    let (ask, requests) = channel();
    let stop = AtomicBool::new(false);
    let (rows, restored, left) = (RefCell::new(HashMap::new()), RefCell::new(0), Cell::new(0));
    let sink = |e: Event| match e {
        Event::Update { id, path, estimate, .. } if path.contains(&tag) => _ = rows.borrow_mut().insert(id, (path, estimate.percent)),
        Event::Restored { result, .. } => {
            *restored.borrow_mut() += result.is_ok() as usize;
            left.set(left.get() - 1);
            if left.get() == 0 {
                stop.store(true, Ordering::Relaxed);
            }
        }
        _ => {}
    };
    scan(d, requests, &stop, &sink, &|p| {
        if p.stage != Stage::Done {
            return;
        }
        for id in rows.borrow().keys() {
            ask.send(Request::Restore { id: *id, folder: back.to_string_lossy().into_owned() }).unwrap();
            left.set(left.get() + 1);
        }
        stop.store(left.get() == 0, Ordering::Relaxed);
    })
    .unwrap();
    fs::remove_dir_all(&base).unwrap();
    let rows = rows.into_inner();
    assert!(!rows.values().any(|r| r.0.contains("keep")));
    let mut whole = 0;
    for (path, percent) in rows.values() {
        let name = path.rsplit('\\').next().unwrap();
        let Ok(b) = fs::read(back.join(name)) else { continue };
        let (want, likely) = match name.split(' ').collect::<Vec<_>>()[..] {
            [_, "story", n] => (text(n.trim_end_matches(".txt").parse().unwrap()).into_bytes(), 88),
            [_, "tiny.md"] => (b"a few words".to_vec(), 97),
            _ => (png.clone(), 96),
        };
        // Whole when it is said to be likely.
        assert!(*percent < likely || b == want, "{path}: {percent}%, but it differs");
        whole += (b == want) as usize;
    }
    let placed = rows.values().filter(|r| r.0.starts_with(&dir)).count();
    println!("{} of {} found, {whole} whole, {placed} with their folder", rows.len(), MANY + 2);
    assert!(whole > MANY / 2);
    fs::remove_dir_all(&back).unwrap();
}
