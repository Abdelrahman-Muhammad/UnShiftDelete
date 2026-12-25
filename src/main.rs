use std::collections::HashMap;
use std::io::Error;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use undelete_watch::restore::summary;
use undelete_watch::watcher::*;
use undelete_watch::win::{local_date_time, local_time, ntfs_drives};

const HELP: &str = "undelete-watch [DRIVE...] [--hide-system] [--for SECONDS]
undelete-watch restore FILE FOLDER
undelete-watch deep DRIVE [FOLDER TEXT]

Watches every deletion on NTFS drives (all of them by default) and estimates
whether each file can still be recovered. Needs Administrator.

restore brings FILE (its old full path) back into FOLDER, which must be on
another drive. While watching, type: restore NUMBER FOLDER

  --hide-system   hide temp files, caches and Windows' own files
  --for SECONDS   stop after this long (default: until Ctrl+C)";

fn explain(e: &Error) -> String {
    let hint = if e.raw_os_error() == Some(5) { " (run as Administrator)" } else { "" };
    format!("{e}{hint}")
}

fn size_text(n: Option<u64>) -> String {
    match n {
        None => "? size".into(),
        Some(n) if n < 1024 => format!("{n} B"),
        Some(n) if n < 1 << 20 => format!("{:.1} KB", n as f64 / 1024.0),
        Some(n) if n < 1 << 30 => format!("{:.1} MB", n as f64 / 1048576.0),
        Some(n) => format!("{:.2} GB", n as f64 / 1073741824.0),
    }
}

fn print(e: Event) {
    match e {
        Event::Refreshed { .. } => {}
        Event::Started { drive, media, cluster } => println!("watching {drive}:  drive type {media:?}, {cluster} byte clusters"),
        Event::Failed { drive, error } => eprintln!("{drive}: {}", explain(&error)),
        Event::Gap { drive } => println!("{drive}: some deletions were missed, the change journal overflowed"),
        Event::Update { id, path, time, size, binned, first, estimate: e, .. } => {
            let tag = match (binned, first) {
                (true, _) => "BIN       ".into(),
                (_, true) => format!("DEL  #{id:<4}"),
                _ => format!("  -> #{id:<4}"),
            };
            let size = if binned { String::new() } else { size_text(size) + "; " };
            println!("{} {tag} {:>7} {:>2}%  {path}  ({size}{})", local_time(time), e.label, e.percent, e.why);
        }
        Event::Gone { .. } => {}
        Event::Contents { .. } => {}
        Event::Restoring { id } => println!("restoring #{id} ..."),
        Event::Restored { result: Ok(r), .. } => println!("{}", summary(&r)),
        Event::Restored { result: Err(e), .. } => println!("not restored: {e}"),
    }
}

/// Reads `restore NUMBER FOLDER` lines typed while watching.
fn read_commands(drives: HashMap<char, Sender<Request>>, owners: Arc<Mutex<HashMap<usize, char>>>) {
    for line in std::io::stdin().lines().map_while(Result::ok) {
        let mut p = line.trim().splitn(3, ' ');
        let (cmd, id, folder) = (p.next().unwrap_or(""), p.next(), p.next());
        if cmd.is_empty() {
            continue;
        }
        let id = id.and_then(|s| s.trim_start_matches('#').parse::<usize>().ok());
        let (true, Some(id), Some(folder)) = (cmd == "restore", id, folder) else {
            println!("type: restore NUMBER FOLDER");
            continue;
        };
        let owner = owners.lock().unwrap().get(&id).and_then(|d| drives.get(d));
        match owner {
            Some(d) => _ = d.send(Request::Restore { id, folder: folder.trim().trim_matches('"').to_string() }),
            None => println!("#{id} is not being followed"),
        }
    }
}

fn restore_command(file: &str, folder: &str) -> bool {
    match restore_path(file, folder) {
        Err(e) => eprintln!("{}", explain(&e)),
        Ok(Search::InRecycleBin) => println!("it is in the Recycle Bin, restore it from there"),
        Ok(Search::NotFound { oldest }) => {
            println!("no deletion of that path found; the drive's journal goes back to {}", oldest.map_or("now".into(), local_date_time))
        }
        Ok(Search::Found { count, time, result }) => {
            if count > 1 {
                println!("this path was deleted {count} times, using the latest");
            }
            println!("deleted {}", local_date_time(time));
            match result {
                Ok(r) => {
                    println!("{}", summary(&r));
                    return true;
                }
                Err(e) => println!("not restored: {e}"),
            }
        }
    }
    false
}

/// `deep DRIVE` lists everything found, `deep DRIVE FOLDER TEXT` restores what has TEXT in its path.
fn deep_command(args: &[String]) {
    use undelete_watch::deep::{scan, Stage};
    let Some(drive) = args.first().and_then(|a| a.chars().next()).filter(|c| c.is_ascii_alphabetic() && args.len() != 2) else { return println!("{HELP}") };
    let (tx, rx) = channel();
    let stop = AtomicBool::new(false);
    let rows = Mutex::new(std::collections::BTreeMap::new());
    let left = Mutex::new(0);
    let end = || stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let result = scan(drive.to_ascii_uppercase(), rx, &stop, &|e| match e {
        Event::Update { id, path, size, estimate, .. } => _ = rows.lock().unwrap().insert(id, (path, size, estimate)),
        Event::Restored { result, .. } => {
            match result {
                Ok(r) => println!("{}", summary(&r)),
                Err(e) => println!("not restored: {e}"),
            }
            *left.lock().unwrap() -= 1;
            if *left.lock().unwrap() == 0 {
                end();
            }
        }
        _ => {}
    }, &|p| {
        eprint!("\r{:?}, {} found    ", p.stage, p.found);
        if p.stage != Stage::Done {
            return;
        }
        eprintln!();
        let rows = rows.lock().unwrap();
        if args.len() < 3 {
            for (path, size, e) in rows.values() {
                println!("{:>3}%  {:>12}  {path}  ({})", e.percent, size.unwrap_or(0), e.why);
            }
            println!("{} files, {} more left out", rows.len(), p.more);
            return end();
        }
        let wanted: Vec<usize> = rows.iter().filter(|r| r.1.0.to_lowercase().contains(&args[2].to_lowercase())).map(|r| *r.0).collect();
        *left.lock().unwrap() = wanted.len();
        if wanted.is_empty() {
            println!("nothing like that was found");
            end();
        }
        for id in wanted {
            let _ = tx.send(Request::Restore { id, folder: args[1].clone() });
        }
    });
    if let Err(e) = result {
        eprintln!("{drive}: {e}");
    }
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().is_some_and(|a| a == "restore") {
        let [_, file, folder] = raw.as_slice() else { return println!("{HELP}") };
        std::process::exit(if restore_command(file, folder) { 0 } else { 1 });
    }
    if raw.first().is_some_and(|a| a == "deep") {
        return deep_command(&raw[1..]);
    }
    let (mut drives, mut o) = (Vec::new(), Options::default());
    let mut args = raw.iter();
    while let Some(a) = args.next() {
        let drive = a.trim_end_matches(['\\', ':']);
        match a.as_str() {
            "--hide-system" => o.hide_system = true,
            "--for" => match args.next().and_then(|s| s.parse().ok()) {
                Some(s) => o.until = Some(Instant::now() + Duration::from_secs(s)),
                None => return eprintln!("--for needs a number of seconds"),
            },
            _ if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() => drives.push(drive.as_bytes()[0].to_ascii_uppercase() as char),
            _ => return println!("{HELP}"),
        }
    }
    if drives.is_empty() {
        drives = ntfs_drives();
    }
    let owners = Arc::new(Mutex::new(HashMap::new()));
    let mut senders = HashMap::new();
    let mut threads = Vec::new();
    for d in drives {
        let (tx, rx) = channel();
        senders.insert(d, tx);
        let owners = owners.clone();
        threads.push(std::thread::spawn(move || {
            watch(d, o, rx, &AtomicBool::new(false), &|e| {
                if let Event::Update { id, binned: false, .. } = e {
                    owners.lock().unwrap().insert(id, d);
                }
                print(e);
            })
        }));
    }
    std::thread::spawn(move || read_commands(senders, owners));
    for t in threads {
        let _ = t.join();
    }
}
