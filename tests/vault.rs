//! Protects a folder on a real NTFS drive, as Administrator, in a store of its own:
//!   UW_TEST_DIR=F:\some\folder cargo test -- --ignored
use std::cell::RefCell;
use std::fs;
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};
use undelete_watch::files::{info, unlink};
use undelete_watch::vault::*;
use undelete_watch::watcher::Event;

struct Run {
    tx: Option<Sender<Command>>,
    rx: std::sync::mpsc::Receiver<Notice>,
    thread: Option<std::thread::JoinHandle<()>>,
    kept: RefCell<Vec<(usize, String, String)>>,
    last: RefCell<Status>,
    restored: RefCell<Vec<String>>,
}

impl Run {
    fn start(dir: &str, store: &str) -> Run {
        let (tx, commands) = channel();
        let (out, rx) = channel();
        let (letter, store) = (dir.chars().next().unwrap(), store.to_string());
        let thread = std::thread::spawn(move || protect(letter, &store, commands, &|n| _ = out.send(n)));
        tx.send(Command::Folders(vec![dir.into()])).unwrap();
        Run { tx: Some(tx), rx, thread: Some(thread), kept: Default::default(), last: Default::default(), restored: Default::default() }
    }
    fn send(&self, c: Command) {
        self.tx.as_ref().unwrap().send(c).unwrap();
    }
    fn until(&self, what: &str, done: impl Fn(&Run) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < Duration::from_secs(12), "waited in vain: {what}; {:?} {:?}", self.last, self.kept);
            match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Notice::Kept { id, path, source, .. }) => self.kept.borrow_mut().push((id, path, source)),
                Ok(Notice::Status(s)) => *self.last.borrow_mut() = s,
                Ok(Notice::Event(Event::Gone { id })) => self.kept.borrow_mut().retain(|k| k.0 != id),
                Ok(Notice::Event(Event::Restored { id, result })) => {
                    self.restored.borrow_mut().push(result.unwrap().path.to_string_lossy().into_owned());
                    self.kept.borrow_mut().retain(|k| k.0 != id);
                }
                _ => {}
            }
        }
    }
    fn safe(&self, n: usize) {
        self.until(&format!("{n} safe"), |r| {
            let s = r.last.borrow();
            !s.scanning && s.folders.first().is_some_and(|f| f.1 == Some(n))
        });
    }
    fn has(&self, name: &str) -> Option<(usize, String, String)> {
        self.kept.borrow().iter().rev().find(|k| k.1.ends_with(name)).cloned()
    }
    fn stop(mut self) {
        self.tx.take();
        self.thread.take().unwrap().join().unwrap();
    }
}

#[test]
#[ignore]
fn deleted_files_come_back_whole() {
    let base = std::env::var("UW_TEST_DIR").expect("set UW_TEST_DIR");
    let store = format!(".uw-vault-{}", std::process::id());
    let root = format!("{}\\{store}", &base[..2]);
    let dir = format!("{base}\\protected {}", std::process::id());
    let at = |n: &str| format!("{dir}\\{n}");
    fs::create_dir_all(at("صور\\deep")).unwrap();
    let data = |n: usize| (0..n).map(|i| (i * 31 % 251) as u8).collect::<Vec<u8>>();
    for (n, len) in [("a.bin", 700_000), ("صور\\العيد.jpg", 90_000), ("صور\\deep\\tiny.txt", 40), ("b.txt", 5000), ("empty.txt", 0), ("~$lock.docx", 9)] {
        fs::write(at(n), data(len)).unwrap();
    }
    let mut p = fs::metadata(at("b.txt")).unwrap().permissions();
    p.set_readonly(true);
    fs::set_permissions(at("b.txt"), p).unwrap();

    let r = Run::start(&dir, &store);
    r.safe(5); // all but the lock file
    // A whole folder goes at once, right after a new file appeared in it.
    fs::write(at("صور\\new.png"), data(1234)).unwrap();
    r.safe(6);
    fs::remove_dir_all(at("صور")).unwrap();
    r.until("three kept", |r| r.kept.borrow().len() == 3);
    for (n, len) in [("العيد.jpg", 90_000), ("tiny.txt", 40), ("new.png", 1234)] {
        let (id, path, source) = r.has(n).unwrap();
        assert!(fs::read(&source).unwrap() == data(len));
        r.send(Command::Restore(id));
        r.until("restored", |r| r.restored.borrow().contains(&path));
        assert!(fs::read(&path).unwrap() == data(len), "{path} differs");
    }
    r.safe(6);

    // Saved by replacing: the old version is kept, and coming back it does not replace the new one.
    fs::write(at("a.new"), data(10)).unwrap();
    fs::rename(at("a.new"), at("a.bin")).unwrap();
    r.until("old version", |r| r.has("a.bin").is_some());
    r.send(Command::Restore(r.has("a.bin").unwrap().0));
    r.until("restored beside", |r| r.restored.borrow().contains(&at("a (2).bin")));
    assert!(fs::read(at("a (2).bin")).unwrap() == data(700_000) && fs::read(at("a.bin")).unwrap() == data(10));

    // Renamed files stay safe under their new name; files moved out are let go.
    fs::rename(at("صور"), at("Pictures")).unwrap();
    let out = format!("{base}\\moved out {}.jpg", std::process::id());
    r.safe(7);
    fs::rename(at("Pictures\\العيد.jpg"), &out).unwrap();
    r.safe(6);
    assert_eq!(info(&out).unwrap().links, 1);
    fs::remove_file(&out).unwrap();
    fs::remove_file(at("Pictures\\new.png")).unwrap();
    r.until("kept under the new name", |r| r.has("Pictures\\new.png").is_some());

    // Deleted while the program is not running, and an index lost with it.
    r.stop();
    unlink(&at("b.txt")).unwrap(); // read-only
    let r = Run::start(&dir, &store);
    r.until("found at the next start", |r| r.has("b.txt").is_some() && r.has("Pictures\\new.png").is_some());
    r.stop();
    fs::remove_file(format!("{root}\\index.txt")).unwrap();
    let r = Run::start(&dir, &store);
    r.until("kept without an index", |r| r.kept.borrow().len() == 2);
    assert!(r.kept.borrow().iter().any(|k| fs::read(&k.2).unwrap() == data(5000)));

    // Deleting for good, then ending the protection, leaves nothing behind.
    r.send(Command::ForgetAll);
    r.until("nothing kept", |r| r.kept.borrow().is_empty());
    r.send(Command::Folders(vec![]));
    r.until("released", |r| r.last.borrow().folders.is_empty() && !r.last.borrow().scanning);
    r.stop();
    assert_eq!(info(&at("a.bin")).unwrap().links, 1);
    let left: Vec<_> = fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["index.txt"]);
    fs::remove_file(format!("{root}\\index.txt")).unwrap();
    fs::remove_dir(&root).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
#[ignore]
fn saving_over_a_document_keeps_the_earlier_one() {
    let base = std::env::var("UW_TEST_DIR").expect("set UW_TEST_DIR");
    let store = format!(".uw-versions-{}", std::process::id());
    let root = format!("{}\\{store}", &base[..2]);
    let dir = format!("{base}\\versions {}", std::process::id());
    let at = |n: &str| format!("{dir}\\{n}");
    fs::create_dir_all(&dir).unwrap();
    // Saves within two minutes count as one, so the first contents have to look old.
    let write = |n: &str, text: &str, minutes: u64| {
        let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).open(at(n)).unwrap();
        std::io::Write::write_all(&mut f, text.as_bytes()).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(60 * minutes)).unwrap();
    };
    write("خطة.txt", "first", 60);
    write("film.mp4", "not a document", 60);
    let r = Run::start(&dir, &store);
    r.send(Command::Versions(true));
    r.until("a copy of it", |r| r.last.borrow().spare_bytes == 5);
    write("خطة.txt", "second one", 30);
    r.until("the first is kept", |r| r.kept.borrow().len() == 1);
    let (id, path, source) = r.has("خطة.txt").unwrap();
    assert!(path == at("خطة.txt") && fs::read(source).unwrap() == b"first");
    // Two quick saves become one version.
    write("خطة.txt", "third", 1);
    r.until("the second is kept", |r| r.kept.borrow().len() == 2);
    write("خطة.txt", "third and more", 0);
    r.until("copied again", |r| r.last.borrow().spare_bytes == 14);
    assert_eq!(r.kept.borrow().len(), 2);

    r.send(Command::Restore(id));
    r.until("restored beside", |r| r.restored.borrow().contains(&at("خطة (2).txt")));
    assert!(fs::read(at("خطة (2).txt")).unwrap() == b"first" && fs::read(at("خطة.txt")).unwrap() == b"third and more");
    fs::remove_file(at("خطة (2).txt")).unwrap();

    // They are still there after a restart, and when versions are turned off.
    r.stop();
    let r = Run::start(&dir, &store);
    r.until("found again", |r| r.kept.borrow().iter().filter(|k| k.1 == at("خطة.txt")).count() == 2);
    r.until("current copies gone", |r| r.last.borrow().spare_bytes == 0 && !r.last.borrow().folders.is_empty());
    r.send(Command::ForgetAll);
    r.until("nothing kept", |r| r.last.borrow().kept == 0);
    r.send(Command::Folders(vec![]));
    r.until("released", |r| r.last.borrow().folders.is_empty() && !r.last.borrow().scanning);
    r.stop();
    fs::remove_dir_all(&root).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}
