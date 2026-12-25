//! Runs against a real NTFS drive, as Administrator:
//!   UW_TEST_DIR=F:\some\folder cargo test -- --ignored --nocapture
use std::io::Write;
use std::time::{Duration, Instant};
use undelete_watch::chance::State;
use undelete_watch::volume::*;

fn pattern(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// Deletes files, then reads the clusters the tool points at and compares the bytes. Several, as other
/// programs may take the entry or the space of any of them at once. What it calls intact has to be.
#[test]
#[ignore]
fn deleted_clusters_hold_the_original_bytes() {
    const MANY: u32 = 20;
    let dir = std::env::var("UW_TEST_DIR").expect("set UW_TEST_DIR");
    let mut v = Volume::open(dir.chars().next().unwrap().to_ascii_uppercase()).unwrap();
    let name = |n: u32| format!("uw-bytes-{}-{n}.bin", std::process::id());
    let data = |n: u32| pattern(1_000_001, 42 + 2 * n as u64);
    for n in 0..MANY {
        let mut f = std::fs::File::create(format!("{dir}\\{}", name(n))).unwrap();
        f.write_all(&data(n)).unwrap();
        f.sync_all().unwrap();
    }
    v.poll().unwrap();
    for n in 0..MANY {
        std::fs::remove_file(format!("{dir}\\{}", name(n))).unwrap();
    }
    let start = Instant::now();
    let mut gone: Vec<(u32, Tracked)> = vec![];
    while gone.len() < MANY as usize {
        for r in v.poll().unwrap().0.into_iter().filter(|r| r.reason & FILE_DELETE != 0) {
            if let Some(n) = (0..MANY).find(|n| name(*n) == r.name) {
                gone.push((n, Tracked::new(r.file, r.time)));
            }
        }
        assert!(start.elapsed() < Duration::from_secs(5), "deletion not seen");
        std::thread::sleep(Duration::from_millis(20));
    }
    let whole = |s: State| matches!(s, State::Clusters { total, intact, .. } if total == intact);
    let mut compared = 0;
    for ms in [0u64, 250, 1000, 3000, 6000, 10000] {
        while start.elapsed() < Duration::from_millis(ms) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut good = 0;
        for (n, t) in &mut gone {
            if !whole(t.refresh(&mut v, false)) {
                continue;
            }
            let l = t.layout().unwrap();
            assert_eq!(l.size, 1_000_001);
            let same = v.read_layout(l).unwrap() == data(*n);
            // It may have been taken while it was read.
            if whole(t.refresh(&mut v, true)) {
                assert!(same, "clusters differ from the original contents");
                good += 1;
            }
        }
        println!("{ms:>5} ms  {good} of {MANY} intact, all with the original bytes");
        compared += good;
    }
    assert!(compared > 0, "nothing was left to compare");
}

/// A file deleted right after creation may never leave the write cache, so free
/// clusters prove nothing about it. The estimate must not call it a good chance.
#[test]
#[ignore]
fn instantly_deleted_file_is_not_rated_high() {
    let dir = std::env::var("UW_TEST_DIR").expect("set UW_TEST_DIR");
    let mut v = Volume::open(dir.chars().next().unwrap().to_ascii_uppercase()).unwrap();
    let name = format!("uw-instant-{}.bin", std::process::id());
    let path = format!("{dir}\\{name}");
    let data = pattern(500_000, 77);
    std::fs::write(&path, &data).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let r = v.poll().unwrap().0.into_iter().find(|r| r.name == name && r.reason & FILE_DELETE != 0).unwrap();
    let mut t = Tracked::new(r.file, r.time);
    t.refresh(&mut v, false);
    std::thread::sleep(Duration::from_secs(8));
    let state = t.refresh(&mut v, true);
    let on_disk = t.layout().and_then(|l| v.read_layout(l)).map(|b| b == data);
    let e = undelete_watch::chance::estimate(state, undelete_watch::chance::Media::Hdd, undelete_watch::check::Check::Unknown, true);
    println!("instant: {state:?}, bytes really on disk: {on_disk:?}, {e:?}");
    assert!(e.percent <= 40);
}
