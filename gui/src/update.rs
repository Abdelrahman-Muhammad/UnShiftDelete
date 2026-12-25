//! Looks for a newer version among the releases on GitHub, and installs it when the user says so.
//! Windows' own curl does the downloading, so nothing here speaks to the network by itself.
use crate::sys::{self, GITHUB};
use std::os::windows::{fs::OpenOptionsExt, process::CommandExt};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often it looks, if the user lets it.
const EVERY: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, PartialEq, Debug)]
pub struct New {
    pub version: String,
    sha256: String,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub enum State {
    #[default]
    Unknown,
    Looking,
    Newest,
    Found(New),
    Loading(New),
    Failed(String),
    /// The installer runs and waits for this program to end.
    Installing,
}

#[derive(Default)]
pub struct Update {
    state: Arc<Mutex<State>>,
    looked: Option<Instant>,
}

fn numbers(v: &str) -> Option<[u32; 3]> {
    let n: Vec<u32> = v.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    n.try_into().ok()
}

/// The text that follows a key, from there on. Quotes inside a text are escaped, so a release's own words
/// cannot pass for a key.
fn after<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let rest = &json[json.find(&format!("\"{key}\":"))? + key.len() + 3..];
    rest.trim_start().strip_prefix('"')?.split('"').next()
}

/// The innermost `{...}` around a place, as the order of what is in it is not promised.
fn around(json: &str, at: usize) -> Option<&str> {
    let (mut open, mut text, mut escaped, mut close) = (vec![], false, false, None);
    for (i, b) in json.bytes().enumerate() {
        if i == at {
            close = Some(open.len());
        }
        match b {
            _ if escaped => escaped = false,
            b'\\' if text => escaped = true,
            b'"' => text = !text,
            b'{' if !text => open.push(i),
            b'}' if !text => {
                let start = open.pop()?;
                if close == Some(open.len() + 1) {
                    return Some(&json[start..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// GitHub's description of the newest release: its version, and the SHA-256 of its installer.
fn read(json: &str, own: &str) -> Result<Option<New>, String> {
    let odd = || "GitHub's answer made no sense".to_string();
    let theirs = after(json, "tag_name").and_then(|t| numbers(t.strip_prefix('v')?)).ok_or_else(odd)?;
    if Some(theirs) <= numbers(own) {
        return Ok(None);
    }
    // Written anew from the numbers, as it becomes part of an address and a file name.
    let version = theirs.map(|n| n.to_string()).join(".");
    let at = json.find(&format!("\"{}\"", installer(&version))).ok_or("The new version has no installer yet")?;
    let file = around(json, at).unwrap_or("");
    let sha256 = after(file, "digest").and_then(|d| d.strip_prefix("sha256:")).unwrap_or("").to_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(odd());
    }
    Ok(Some(New { version, sha256 }))
}

fn installer(version: &str) -> String {
    format!("UnShiftDelete-{version}-setup.exe")
}

/// Where to ask, and where the files are.
fn places() -> (String, String) {
    #[cfg(feature = "selftest")]
    if let Ok(u) = std::env::var("UW_GUI_UPDATE") {
        return (format!("{u}/latest"), format!("{u}/download"));
    }
    (GITHUB.replace("https://github.com/", "https://api.github.com/repos/") + "/releases/latest", format!("{GITHUB}/releases/download"))
}

fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    const NO_WINDOW: u32 = 0x0800_0000;
    let program = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into()) + "\\System32\\curl.exe";
    let kinds = if cfg!(feature = "selftest") { "=http,https" } else { "=https" };
    // `-q` first: settings that a user keeps for curl do not count here.
    let out = Command::new(program).args(["-q", "-fsSL", "--proto", kinds, "--proto-redir", kinds]).args(args).creation_flags(NO_WINDOW).output().map_err(|e| e.to_string())?;
    match out.status.code() {
        Some(0) => Ok(out.stdout),
        Some(22) => Err("GitHub has no answer now. Try again later".into()),
        Some(5..=7 | 28 | 35) => Err("GitHub could not be reached".into()),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

fn sha256(data: &[u8]) -> String {
    #[link(name = "bcrypt", kind = "raw-dylib")]
    extern "system" {
        fn BCryptHash(kind: isize, key: *const u8, key_len: u32, data: *const u8, len: u32, out: *mut u8, out_len: u32) -> i32;
    }
    const SHA256: isize = 0x41;
    let mut out = [0u8; 32];
    let bad = unsafe { BCryptHash(SHA256, std::ptr::null(), 0, data.as_ptr(), data.len() as u32, out.as_mut_ptr(), 32) } != 0;
    if bad { String::new() } else { out.iter().map(|b| format!("{b:02x}")).collect() }
}

/// Where the installer put the program, if it did. Only administrators can write there.
fn installed() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    dir.join("unins000.exe").exists().then_some(dir)
}

fn install(new: &New) -> Result<(), String> {
    let Some(dir) = installed().map(|d| d.join("update")) else {
        // The portable program may be on a stick, or beside a lost file. The user decides where it goes.
        sys::open_page(&format!("{GITHUB}/releases/latest"));
        return Ok(());
    };
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = installer(&new.version);
    let file = dir.join(&name);
    curl(&["-m", "600", "-o", &file.to_string_lossy(), &format!("{}/v{}/{name}", places().1, new.version)])?;
    // Nobody else may write to it from the check until it runs.
    const SHARE_READ: u32 = 1;
    let mut open = std::fs::OpenOptions::new().read(true).share_mode(SHARE_READ).open(&file).map_err(|e| e.to_string())?;
    let mut data = vec![];
    std::io::Read::read_to_end(&mut open, &mut data).map_err(|e| e.to_string())?;
    if sha256(&data) != new.sha256 {
        drop(open);
        let _ = std::fs::remove_file(&file);
        return Err("The download was damaged, so it was not installed".into());
    }
    Command::new(&file).args(["/SILENT", "/NORESTART", "/update=yes"]).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

impl Update {
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    fn work(&self, now: State, wake: impl Fn() + Send + 'static, f: impl FnOnce() -> State + Send + 'static) {
        *self.state.lock().unwrap() = now;
        let state = self.state.clone();
        std::thread::spawn(move || {
            let then = f();
            *state.lock().unwrap() = then;
            wake();
        });
    }

    pub fn look(&mut self, wake: impl Fn() + Send + 'static) {
        self.looked = Some(Instant::now());
        self.work(State::Looking, wake, || {
            if let Some(d) = installed() {
                let _ = std::fs::remove_dir_all(d.join("update")); // left by the last one
            }
            match curl(&["-m", "30", &places().0]).and_then(|b| read(&String::from_utf8_lossy(&b), env!("CARGO_PKG_VERSION"))) {
                Ok(Some(new)) => State::Found(new),
                Ok(None) => State::Newest,
                Err(e) => State::Failed(e),
            }
        });
    }

    /// Looks once a day, if allowed.
    pub fn poll(&mut self, allowed: bool, wake: impl Fn() + Send + 'static) {
        let due = self.looked.is_none_or(|t| t.elapsed() > EVERY);
        if allowed && due && matches!(self.state(), State::Unknown | State::Newest | State::Failed(_)) {
            self.look(wake);
        }
    }

    pub fn install(&self, wake: impl Fn() + Send + 'static) {
        let State::Found(new) = self.state() else { return };
        self.work(State::Loading(new.clone()), wake, move || match install(&new) {
            Ok(()) if installed().is_some() => State::Installing,
            Ok(()) => State::Found(new),
            Err(e) => State::Failed(e),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_newer_version_counts() {
        let sum = "AB".repeat(32);
        let file = |name: &str, sum: &str| format!(r#"{{"name": "{name}","label":null,"digest":"sha256:{sum}","browser_download_url":"x"}}"#);
        let json = |tag: &str, files: &str| format!(r#"{{"tag_name": "{tag}","name":"UnShiftDelete","assets":[{files}],"body":"\"tag_name\":\"v99.0.0\""}}"#);
        let both = |v: &str| file(&format!("UnShiftDelete-{v}-portable.exe"), &"0".repeat(64)) + "," + &file(&installer(v), &sum);
        let ask = |v: &str| read(&json(&format!("v{v}"), &both(v)), "0.9.1");
        assert_eq!(ask("0.10.0").unwrap().unwrap(), New { version: "0.10.0".into(), sha256: "ab".repeat(32) });
        assert_eq!((ask("0.9.1"), ask("0.9.0")), (Ok(None), Ok(None)));
        for bad in ["", "1", "1.2.3/../x", "1.2.3.4"] {
            assert!(ask(bad).is_err(), "{bad}");
        }
        assert!(read("<html>", "0.9.1").is_err());
        // The sum has to be the installer's own.
        assert!(read(&json("v1.0.0", &file("UnShiftDelete-1.0.0-portable.exe", &sum)), "0.9.1").is_err());
        // Whatever the order, and with something else inside.
        let turned = format!(r#"{{"digest":"sha256:{sum}","uploader":{{"login":"a}}\"b"}},"name":"{}"}}"#, installer("1.0.0"));
        let both = file("other", &"0".repeat(64)) + "," + &turned + "," + &file("another", &"1".repeat(64));
        assert_eq!(read(&json("v1.0.0", &both), "0.9.1").unwrap().unwrap().sha256, "ab".repeat(32));
        let none = r#"{"name":"UnShiftDelete-1.0.0-setup.exe","digest":null,"browser_download_url":"x"},"#.to_string() + &file("other", &sum);
        assert!(read(&json("v1.0.0", &none), "0.9.1").is_err());
    }

    #[test]
    fn sums_are_right() {
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
