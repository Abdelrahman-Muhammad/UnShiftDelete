//! Made-up drives and files for the pictures in the README, so that nobody's own show up in them.
//! Only in builds for tests, and only when UW_GUI_DEMO names a folder with a `photo.jpg`.
//! Everything here stands in for the function of the same name in the engine.
use crate::ui::deep::Disk;
use std::io::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;
use undelete_watch::chance::{estimate, Media, State};
use undelete_watch::check::Check;
use undelete_watch::deep::{self, Progress, Stage};
use undelete_watch::vault::{self, Command, Notice, Status};
use undelete_watch::watcher::{self, new_id, Event, Options, Request};
use undelete_watch::win::{self, now};

const MINUTE: i64 = 60 * 10_000_000;
const DAY: i64 = 24 * 60 * MINUTE;

fn folder() -> Option<String> {
    std::env::var("UW_GUI_DEMO").ok()
}

pub fn ntfs_drives() -> Vec<char> {
    if folder().is_some() { vec!['C', 'D'] } else { win::ntfs_drives() }
}

pub fn disks() -> Option<Vec<Disk>> {
    folder()?;
    let d = |letter, label: &str, used, removable, system: &str| Disk { letter, label: label.into(), used, removable, system: system.into() };
    Some(vec![d('C', "Windows", 0.58, false, "NTFS"), d('D', "Files", 0.71, false, "NTFS"), d('E', "Camera", 0.34, true, "exFAT")])
}

pub fn deleted_by() -> Option<Arc<str>> {
    folder().map(|_| "explorer.exe".into())
}

/// Path, minutes ago, size, how much of it is left in percent, what its contents look like.
type File = (&'static str, i64, u64, u64, Check);
const DELETED: &[File] = &[
    ("D:\\Photos\\Lake trip\\Sunset at the lake.jpg", 3, 4_810_000, 100, Check::Whole),
    ("D:\\Work\\Budget 2027.xlsx", 14, 186_000, 100, Check::Whole),
    ("C:\\Users\\Sam\\Documents\\Letter to the landlord.docx", 41, 48_000, 100, Check::Whole),
    ("D:\\Videos\\Birthday.mp4", 65, 734_000_000, 62, Check::Start),
    ("D:\\Music\\Demo recording.wav", 130, 52_400_000, 100, Check::Start),
    ("C:\\Users\\Sam\\Desktop\\notes.txt", 190, 6_200, 100, Check::Text),
    ("D:\\Photos\\Lake trip\\Boat.jpg", 1500, 3_920_000, 100, Check::Whole),
    ("D:\\Projects\\Garden plan\\plan.pdf", 1700, 1_340_000, 100, Check::Whole),
    ("D:\\Work\\Old\\Invoices.zip", 3100, 21_700_000, 0, Check::Whole),
    ("D:\\Photos\\Scans\\Grandma 1962.png", 4500, 12_600_000, 100, Check::Whole),
    ("C:\\Users\\Sam\\Documents\\Recipe book.docx", 6100, 310_000, 41, Check::Start),
];
const BINNED: &[File] = &[
    ("D:\\Work\\Meeting notes.docx", 25, 39_000, 100, Check::Whole),
    ("D:\\Photos\\IMG_2041.jpg", 420, 3_300_000, 100, Check::Whole),
    ("C:\\Users\\Sam\\Downloads\\Ticket.pdf", 2900, 220_000, 100, Check::Whole),
];
const OLD: &[File] = &[
    ("E:\\DCIM\\100CAM\\DSC_0412.jpg", 40, 6_100_000, 100, Check::Whole),
    ("E:\\DCIM\\100CAM\\DSC_0413.jpg", 41, 5_870_000, 100, Check::Whole),
    ("E:\\DCIM\\100CAM\\DSC_0398.jpg", 55, 6_420_000, 100, Check::Whole),
    ("E:\\DCIM\\100CAM\\MOV_0021.mp4", 70, 412_000_000, 100, Check::Start),
    ("E:\\DCIM\\100CAM\\DSC_0377.jpg", 90, 5_990_000, 55, Check::Start),
    ("E:\\DCIM\\100CAM\\DSC_0361.jpg", 120, 6_050_000, 100, Check::Whole),
    ("E:\\DCIM\\100CAM\\DSC_0340.jpg", 160, 6_230_000, 0, Check::Whole),
];

fn update(f: &File, time: i64, binned: bool) -> Event {
    let (path, _, size, left, check) = *f;
    let state = if binned { State::RecycleBin } else { State::Clusters { total: 100, intact: left, fresh: false } };
    Event::Update { id: new_id(), drive: path.chars().next().unwrap(), path: path.into(), time, size: Some(size), binned, first: true, lost: (100 - left) as u8, estimate: estimate(state, Media::Hdd, check, true) }
}

/// The same picture for every file.
fn answer(r: Request, drive: char, sink: &dyn Fn(Event)) {
    match r {
        Request::Read { id, .. } => {
            sink(Event::Contents { id, result: std::fs::read(format!("{}\\photo.jpg", folder().unwrap())) })
        }
        Request::Refresh => sink(Event::Refreshed { drive }),
        Request::Restore { .. } => {}
    }
}

pub fn watch(drive: char, o: Options, requests: Receiver<Request>, stop: &Arc<AtomicBool>, sink: &dyn Fn(Event)) {
    if folder().is_none() {
        return watcher::watch(drive, o, requests, stop, sink);
    }
    sink(Event::Started { drive, media: Media::Hdd, cluster: 4096 });
    for (list, binned) in [(DELETED, false), (BINNED, true)] {
        list.iter().filter(|f| f.0.starts_with(drive)).for_each(|f| sink(update(f, now() - f.1 * MINUTE, binned)));
    }
    requests.iter().for_each(|r| answer(r, drive, sink));
}

pub fn protect(drive: char, store: &str, commands: Receiver<Command>, tell: &dyn Fn(Notice)) {
    let Some(from) = folder() else { return vault::protect(drive, store, commands, tell) };
    for c in commands {
        let Command::Folders(folders) = c else { continue };
        if folders.is_empty() {
            continue;
        }
        let kept = [("D:\\Photos\\Lake trip\\Morning fog.jpg", 9, 5_120_000, false), ("D:\\Work\\Report.docx", 200, 88_000, false), ("D:\\Work\\Contract.pdf", 5000, 410_000, false), ("D:\\Work\\Budget 2027.xlsx", 80, 184_000, true)];
        for (path, ago, size, version) in kept {
            tell(Notice::Kept { id: new_id(), drive, path: path.into(), time: now() - ago * MINUTE, size, source: format!("{from}\\photo.jpg"), version });
        }
        tell(Notice::Status(Status { drive, folders: folders.into_iter().zip([Some(1284), Some(362)]).collect(), kept: 4, kept_bytes: 5_802_000, spare_bytes: 21_000_000, ..Default::default() }));
    }
}

pub fn scan(drive: char, requests: Receiver<Request>, stop: &AtomicBool, sink: &dyn Fn(Event), tell: &dyn Fn(Progress)) -> Result<()> {
    if folder().is_none() {
        return deep::scan(drive, requests, stop, sink, tell);
    }
    for n in 0..30 {
        tell(Progress { stage: Stage::Reading(n * 100 / 30), found: 0, more: 0 });
        std::thread::sleep(Duration::from_millis(60));
    }
    OLD.iter().for_each(|f| sink(update(f, now() - f.1 * DAY, false)));
    tell(Progress { stage: Stage::Done, found: OLD.len(), more: 0 });
    while !stop.load(Ordering::Relaxed) {
        if let Ok(r) = requests.recv_timeout(Duration::from_millis(300)) {
            answer(r, drive, sink);
        }
    }
    Ok(())
}
