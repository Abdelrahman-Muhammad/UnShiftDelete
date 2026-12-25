//! The user's choices, kept in a small text file.
use std::path::PathBuf;

pub trait Choice: Copy + PartialEq + 'static {
    const ALL: &'static [Self];
    fn label(self) -> &'static str;
}

macro_rules! choice {
    ($($name:ident { $($v:ident = $label:literal),* $(,)? })*) => {$(
        #[derive(Clone, Copy, PartialEq, Debug)]
        pub enum $name { $($v),* }
        impl Choice for $name {
            const ALL: &'static [$name] = &[$($name::$v),*];
            fn label(self) -> &'static str {
                match self { $($name::$v => $label),* }
            }
        }
    )*};
}
choice! {
    Theme { Petrol = "Petrol", Midnight = "Midnight", Plum = "Plum", Graphite = "Graphite", Black = "Black", Light = "Light", Sand = "Sand", System = "Windows" }
    Accent { Own = "From the theme", Blue = "Blue", Purple = "Purple", Teal = "Teal", Green = "Green", Orange = "Orange", Red = "Red", Pink = "Pink", System = "Windows" }
    Background { Glow = "Glow", Plain = "Plain" }
    Corners { Sharp = "Sharp", Soft = "Soft", Round = "Round" }
    Sidebar { Full = "Full", Icons = "Icons only" }
    TextSize { Small = "Small", Normal = "Normal", Large = "Large", Larger = "Larger" }
    Layout { List = "List", Table = "Table", Cards = "Cards" }
    RowSize { Compact = "Compact", Normal = "Normal", Relaxed = "Relaxed" }
    FileIcons { Windows = "Windows", Coloured = "Coloured" }
    OnClose { Keep = "Keep watching", Quit = "Quit" }
    Dates { Relative = "Relative", Exact = "Exact" }
    Sort { Name = "Name", Folder = "Original folder", Kind = "Type", Time = "Date deleted", Size = "Size", Chance = "Chance" }
    Group { None = "None", Date = "Date deleted", Kind = "Type", Chance = "Chance", Folder = "Original folder", Drive = "Drive", Size = "Size" }
}

trait Stored: Sized {
    fn write(&self) -> String;
    fn read(s: &str) -> Option<Self>;
}
impl<T: Choice> Stored for T {
    fn write(&self) -> String {
        self.label().into()
    }
    fn read(s: &str) -> Option<T> {
        T::ALL.iter().copied().find(|c| c.label() == s)
    }
}
impl Stored for bool {
    fn write(&self) -> String {
        self.to_string()
    }
    fn read(s: &str) -> Option<bool> {
        s.parse().ok()
    }
}
impl Stored for String {
    fn write(&self) -> String {
        self.clone()
    }
    fn read(s: &str) -> Option<String> {
        Some(s.into())
    }
}

macro_rules! prefs {
    ($($(#[$doc:meta])* $name:ident: $t:ty = $default:expr,)*) => {
        #[derive(Clone, PartialEq, Debug)]
        pub struct Prefs {
            $($(#[$doc])* pub $name: $t,)*
            /// What the user chose never to see: a folder in lower case, or ".ext".
            pub hide: Vec<String>,
            /// Folders whose files are kept safe before they are deleted.
            pub protect: Vec<String>,
        }
        impl Default for Prefs {
            fn default() -> Self {
                Prefs { $($name: $default,)* hide: vec![], protect: vec![] }
            }
        }
        impl Prefs {
            fn to_text(&self) -> String {
                let mut s = String::new();
                $(s += &format!("{}={}\n", stringify!($name), self.$name.write());)*
                for h in &self.hide {
                    s += &format!("hide={h}\n");
                }
                for f in &self.protect {
                    s += &format!("protect={f}\n");
                }
                s
            }
            /// Anything missing or unknown keeps its default.
            fn from_text(s: &str) -> Prefs {
                let mut p = Prefs::default();
                for (k, v) in s.lines().filter_map(|l| l.split_once('=')) {
                    match k {
                        $(stringify!($name) => if let Some(v) = Stored::read(v) { p.$name = v },)*
                        "hide" => p.hide.push(v.into()),
                        "protect" => p.protect.push(v.into()),
                        _ => {}
                    }
                }
                p
            }
        }
    };
}
prefs! {
    theme: Theme = Theme::Light,
    tint: Accent = Accent::Own,
    background: Background = Background::Glow,
    corners: Corners = Corners::Soft,
    sidebar: Sidebar = Sidebar::Full,
    /// The introduction has been seen.
    introduced: bool = false,
    text_size: TextSize = TextSize::Normal,
    layout: Layout = Layout::List,
    rows: RowSize = RowSize::Normal,
    icons: FileIcons = FileIcons::Windows,
    dates: Dates = Dates::Relative,
    on_close: OnClose = OnClose::Keep,
    striped: bool = false,
    details: bool = true,
    drive_bars: bool = true,
    column_folder: bool = true,
    column_kind: bool = false,
    column_time: bool = true,
    column_size: bool = true,
    sort: Sort = Sort::Time,
    descending: bool = true,
    group: Group = Group::None,
    show_system: bool = false,
    show_build: bool = false,
    show_dot: bool = false,
    show_temporary: bool = false,
    show_empty: bool = false,
    show_replaced: bool = false,
    show_repeats: bool = false,
    show_unlikely: bool = true,
    /// Search the contents of documents too.
    inside: bool = false,
    /// Say so when deleted files are being overwritten.
    rescue: bool = true,
    /// Keep earlier versions of protected documents.
    versions: bool = true,
    /// Look for a newer version once a day.
    updates: bool = false,
    folder: String = String::new(),
}

impl Prefs {
    pub fn show_everything(&mut self) {
        for on in [
            &mut self.show_system,
            &mut self.show_build,
            &mut self.show_dot,
            &mut self.show_temporary,
            &mut self.show_empty,
            &mut self.show_replaced,
            &mut self.show_repeats,
            &mut self.show_unlikely,
        ] {
            *on = true;
        }
        self.hide.clear();
    }

    pub fn load() -> Prefs {
        let read = |f: PathBuf| std::fs::read_to_string(f).ok();
        // The program was first called Undelete.
        let old = || read(file()?.parent()?.parent()?.join("Undelete").join("settings.txt"));
        file().and_then(read).or_else(old).map_or_else(Prefs::default, |s| Prefs::from_text(&s))
    }

    pub fn save(&self) {
        if let Some(f) = file() {
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            let _ = std::fs::write(f, self.to_text());
        }
    }
}

#[cfg(not(feature = "selftest"))]
pub fn file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(crate::NAME).join("settings.txt"))
}
/// Tests never touch the real settings.
#[cfg(feature = "selftest")]
pub fn file() -> Option<PathBuf> {
    std::env::var_os("UW_GUI_SETTINGS").map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survive_a_round_trip() {
        let p = Prefs { theme: Theme::Sand, sort: Sort::Size, striped: true, folder: "D:\\a=b".into(), protect: vec!["D:\\شغل".into()], hide: vec!["c:\\صور".into(), ".tmp".into()], ..Default::default() };
        assert_eq!(Prefs::from_text(&p.to_text()), p);
    }

    #[test]
    fn damaged_lines_keep_the_defaults() {
        assert_eq!(Prefs::from_text("theme=Purple\nstriped=maybe\nnonsense\nnew=1\n"), Prefs::default());
    }
}
