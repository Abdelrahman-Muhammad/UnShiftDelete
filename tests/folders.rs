//! Deletes many folders while watching, as Administrator:
//!   UW_TEST_DIR=F:\some\folder cargo test -- --ignored
use std::collections::HashSet;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use undelete_watch::watcher::*;

/// Windows renames a folder just before it is gone, at any moment between two looks at the journal.
#[test]
#[ignore]
fn files_keep_the_names_of_their_deleted_folders() {
    const MANY: usize = 150;
    let base = std::env::var("UW_TEST_DIR").expect("set UW_TEST_DIR");
    let dir = format!("{base}\\folders {}", std::process::id());
    let file = |n: usize| format!("{dir}\\رحلة {n}\\day\\{}-{n}.txt", std::process::id());
    for n in 0..MANY {
        fs::create_dir_all(format!("{dir}\\رحلة {n}\\day")).unwrap();
        fs::write(file(n), "x".repeat(5000)).unwrap();
    }
    let (tx, requests) = channel();
    let (out, rx) = channel();
    let stop = AtomicBool::new(false);
    let mut refreshed = None;
    let mut wrong: Vec<String> = vec![];
    let mut left: HashSet<String> = (0..MANY).map(file).collect();
    std::thread::scope(|s| {
        s.spawn(|| watch(base.chars().next().unwrap(), Options::default(), requests, &stop, &|e| _ = out.send(e)));
        while !matches!(rx.recv_timeout(Duration::from_secs(20)), Ok(Event::Started { .. }) | Err(_)) {}
        std::thread::sleep(Duration::from_secs(3));
        for n in 0..MANY {
            fs::remove_dir_all(format!("{dir}\\رحلة {n}")).unwrap();
            std::thread::sleep(Duration::from_millis(7));
        }
        let start = Instant::now();
        while left.len() > wrong.len() && start.elapsed() < Duration::from_secs(30) {
            if let Ok(Event::Update { path, first: true, binned: false, .. }) = rx.recv_timeout(Duration::from_millis(200)) {
                if !left.remove(&path) && path.contains(&format!("\\{}-", std::process::id())) {
                    wrong.push(path);
                }
            }
        }
        // Looking again answers, and reports nothing twice.
        tx.send(Request::Refresh).unwrap();
        let start = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Event::Refreshed { .. }) => break refreshed = Some(start.elapsed()),
                Ok(Event::Update { path, first: true, binned: false, .. }) if path.contains(&format!("\\{}-", std::process::id())) => wrong.push(path),
                _ if start.elapsed() > Duration::from_secs(20) => break,
                _ => {}
            }
        }
        stop.store(true, Ordering::Relaxed);
    });
    println!("refreshed after {refreshed:?}");
    assert!(refreshed.is_some());
    fs::remove_dir_all(&dir).unwrap();
    println!("{} right, {} wrong", MANY - left.len(), wrong.len());
    assert!(wrong.is_empty(), "{} of {MANY}, as {}", wrong.len(), wrong[0]);
    assert!(left.is_empty(), "{} were not reported", left.len());
}
