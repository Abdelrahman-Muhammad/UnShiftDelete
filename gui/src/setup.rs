//! What the program leaves in Windows, and only when the user switches it on in Settings: a task that
//! starts it at sign-in, and an entry in the menu of folders. Both are taken away by the same switch.
use crate::NAME;
use std::os::windows::process::CommandExt;
use std::process::Command;
use undelete_watch::win::{user_sid, wide};

/// Test builds use names of their own.
const TASK: &str = if cfg!(feature = "selftest") { "UnShiftDelete-test" } else { NAME };
const MENU: &str = if cfg!(feature = "selftest") { "Software\\Classes\\Directory\\shell\\UnShiftDelete-test" } else { "Software\\Classes\\Directory\\shell\\UnShiftDelete" };

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Setup {
    pub start: bool,
    pub menu: bool,
}

fn exe() -> String {
    std::env::current_exe().unwrap_or_default().to_string_lossy().into_owned()
}

fn schtasks(args: &[&str]) -> Result<Vec<u8>, String> {
    const NO_WINDOW: u32 = 0x0800_0000;
    let out = Command::new("schtasks.exe").args(args).creation_flags(NO_WINDOW).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(out.stdout) } else { Err(crate::sys::from_ansi_page(1, &out.stderr).trim().to_string()) }
}

/// Starts with administrator rights, which a plain start-up entry cannot do without asking each time.
fn task(exe: &str, sid: &str) -> String {
    let safe = exe.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Watches for deleted files. Switch it off in UnShiftDelete, under Settings.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{sid}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>"{safe}"</Command><Arguments>--hidden</Arguments></Exec></Actions>
</Task>"#
    )
}

pub fn set_start(on: bool) -> Result<(), String> {
    if !on {
        return schtasks(&["/delete", "/tn", TASK, "/f"]).map(|_| ());
    }
    let sid = user_sid().ok_or("Windows did not say who you are")?;
    let dir = crate::prefs::file().and_then(|f| f.parent().map(|p| p.to_path_buf())).ok_or("There is no place for settings")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("start.xml");
    let text: Vec<u8> = std::iter::once(0xfeff).chain(task(&exe(), &sid).encode_utf16()).flat_map(u16::to_le_bytes).collect();
    std::fs::write(&file, text).map_err(|e| e.to_string())?;
    let done = schtasks(&["/create", "/tn", TASK, "/xml", &file.to_string_lossy(), "/f"]).map(|_| ());
    let _ = std::fs::remove_file(file);
    done
}

const HKCU: isize = 0x80000001u32 as i32 as isize;
#[link(name = "advapi32", kind = "raw-dylib")]
extern "system" {
    fn RegSetKeyValueW(key: isize, sub: *const u16, name: *const u16, kind: u32, data: *const u16, len: u32) -> i32;
    fn RegDeleteTreeW(key: isize, sub: *const u16) -> i32;
    fn RegGetValueW(key: isize, sub: *const u16, name: *const u16, flags: u32, kind: *mut u32, out: *mut u32, len: *mut u32) -> i32;
}

fn command() -> String {
    format!("\"{}\" --protect \"%1\"", exe())
}

fn read(sub: &str) -> Option<String> {
    let (mut b, mut len) = (vec![0u16; 2048], 4096u32);
    let ok = unsafe { RegGetValueW(HKCU, wide(sub).as_ptr(), std::ptr::null(), 2, std::ptr::null_mut(), b.as_mut_ptr().cast(), &mut len) } == 0;
    ok.then(|| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]))
}

pub fn set_menu(on: bool) -> Result<(), String> {
    let say = |code: i32| if code == 0 { Ok(()) } else { Err(std::io::Error::from_raw_os_error(code).to_string()) };
    if !on {
        return say(unsafe { RegDeleteTreeW(HKCU, wide(MENU).as_ptr()) });
    }
    let set = |sub: &str, name: &str, value: &str| {
        let v = wide(value);
        say(unsafe { RegSetKeyValueW(HKCU, wide(sub).as_ptr(), wide(name).as_ptr(), 1, v.as_ptr(), v.len() as u32 * 2) })
    };
    set(MENU, "", "Protect with UnShiftDelete")?;
    set(MENU, "Icon", &format!("\"{}\",0", exe()))?;
    set(MENU, "MultiSelectModel", "Single")?;
    set(&format!("{MENU}\\command"), "", &command())
}

/// What is switched on now. Slow, as Windows is asked. Also mends both after the program was moved.
pub fn look() -> Setup {
    let task = schtasks(&["/query", "/tn", TASK, "/xml"]).ok();
    if let Some(t) = &task {
        // Compared without the letters that this old tool may write differently.
        let plain = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
        let text = String::from_utf8_lossy(t);
        if !plain(&text).contains(&plain(&exe().replace('&', "&amp;"))) {
            let _ = set_start(true);
        }
    }
    let menu = read(&format!("{MENU}\\command"));
    if menu.as_ref().is_some_and(|m| *m != command()) {
        let _ = set_menu(true);
    }
    Setup { start: task.is_some(), menu: menu.is_some() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_names_the_program_safely() {
        let t = task("D:\\R&D\\UnShiftDelete.exe", "S-1-5-21");
        assert!(t.contains("<Command>\"D:\\R&amp;D\\UnShiftDelete.exe\"</Command>") && t.contains("<UserId>S-1-5-21</UserId>"));
    }
}
