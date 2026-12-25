# How it works, and how to build it

This is for people who read the source. The [README](../README.md) says what the program does.
Copyright (c) 2026 Abdelrahman-Muhammad, under the [GPL-3.0](../LICENSE).

- `src/`: the engine and the command line tool `undelete-watch`. No dependencies.
- `gui/`: the window, `UnShiftDelete`.
- `tests/`: tests on real drives.

## The command line tool

Watches every deletion on NTFS drives and estimates whether each file can still be recovered.
It can restore them to another drive. The watched drive is only read. Run it as Administrator:

    undelete-watch                  all NTFS drives
    undelete-watch D F              only these
    undelete-watch --hide-system    without temp files, caches and Windows' own files
    undelete-watch --for 60         stop after a minute

    undelete-watch restore "D:\work\a.docx" G:\Recovered

    undelete-watch deep E                      what an old search of a whole drive finds
    undelete-watch deep E G:\Recovered report  restores what has "report" in its path

`restore` takes the file's old full path and also finds files deleted before the tool was started,
as far back as the drive's change journal goes. While watching, type `restore NUMBER FOLDER` instead;
that is more reliable, because the location was saved at the moment of deletion.
The folder must be on another drive. Existing files are never replaced. If some clusters were
overwritten, they are filled with zeros and the name starts with `DAMAGED`.
Files compressed or encrypted by Windows cannot be restored yet.

`DEL` is a permanent deletion, `BIN` went to the Recycle Bin, `->` means the chance changed.

The percentages are heuristics. What is measured is how many of the file's clusters have been
seen reallocated, checked every 10 seconds. A cluster reused and freed between two checks is missed.
The 10,000 most recent deletions per drive are followed. Only NTFS drives can be watched; `deep` also
reads exFAT, FAT32 and FAT16.

## The window (`gui/`)

`UnShiftDelete` (crate `undelete-gui`) shows the same information in a window: files deleted recently and from now on, their
chance, a search box and a restore button. Closing it keeps it watching in the tray; Quit is in the
tray icon's menu. It asks for Administrator rights by itself. It is a separate crate so that the
command-line tool stays free of dependencies. File icons and the main fonts are read
from Windows; egui's own fonts are inside the program, for when those are missing or lack a letter. The look follows rustyfiles (https://github.com/gelenmedya/rustyfiles, MIT)
without using its code. The line icons are Lucide's, under the ISC licence in
[`gui/assets/icons/LICENSE-LUCIDE`](../gui/assets/icons/LICENSE-LUCIDE). `THIRD-PARTY-LICENSES.txt` has all licences of what is inside the
program and has to accompany it. After changing dependencies, run `python tools/licences.py`.

Clean up keeps noise out of the list: system files, build output, dot folders, temporary files, empty
and broken ones, files that are back in their place, and repeated deletions of one file. The title
says how many are hidden. Right-click a file to hide its folder or type. View has layouts and columns,
Settings the themes, accents and text size. Choices are kept in `%APPDATA%\UnShiftDelete\settings.txt`,
and anything that goes wrong is written to `errors.txt` beside it.

Windows can take seconds to answer about icons, drives or files while the disks are busy, so such
questions are asked on other threads and never on the window's own.

Ctrl and Shift select several files, Ctrl+A all of them, Enter restores, Ctrl+F searches, F5 refreshes.

    cargo build --release --workspace

With the `windows-gnu` toolchain, some dependencies need `dlltool` on `PATH` and an assembler named
`as.exe` beside it. Rust ships the first (`lib/rustlib/x86_64-pc-windows-gnu/bin/self-contained`)
but not the second. LLVM's `dlltool` is no substitute: programs linked with it crashed at startup.

Feature `selftest` runs the window off-screen from a script, see `gui/src/selftest.rs`.
Do not release builds made with it.

## Home

The program opens on Home, which has a card for every page with what is going on there.

## Keys

Space looks inside the selected file, Up and Down move on, Enter restores, Ctrl+F searches, Esc clears
the selection. The first start asks for a theme, then shows how the program works; How it works, in the sidebar,
opens that second part again.

## Protected folders

The page Protected lists folders whose files get a second name (an NTFS hard link) in a hidden
folder, `.UnShiftDelete`, on the same drive. It takes no space. When such a file is deleted its
contents stay whole under that name, so nothing is freed that could be overwritten or trimmed, and
Restore puts it back at once.

- Deleted files are kept, and keep their space, until they are deleted on that page. Nothing is
  removed by age or because the drive fills up.
- At most five deleted versions of the same path are kept.
- A file is safe once the program has seen it, so the program must be running (it may be hidden).
- The second name guards against deleting and replacing, not against changes made inside a file.
  Earlier versions, below, do that for documents.
- Fixed NTFS drives only. Files that are only in the cloud are skipped and counted.

## Earlier versions

Documents and code in protected folders are also copied after each save, so that what was in them
before can be put back beside the file as it is now. These are real copies: files up to 50 MB, ten
versions of each, saves within two minutes count as one, 2 GB on each drive, and none while less than
5 GB is free. The oldest make way for new ones. Settings turns it off.

## Deep scan

Searches a whole drive for files deleted long before the program was installed (`src/deep.rs`). On NTFS
it goes through the drive's file table once; a 3 TB hard disk took about 50 seconds. On exFAT, FAT32 and
FAT16, as flash drives and camera cards use, it goes through all folders (`src/fat.rs`). It only reads.

- Dates say when a file was last changed. No drive notes when it was deleted.
- The names of its old folders may be gone, above all of a folder that was deleted as a whole: Windows
  gives it a number just before. The path then starts with `(deleted folder)`.
- At most 20,000 files are shown: photos, documents, video, music and archives first, then the newest.
  Files that are certainly lost, temporary files and what belongs to Windows or programs are left out.
- exFAT and FAT do not keep where the parts of a deleted file were, so it is taken to be in one piece.
  Large files that were written in parts can come back damaged although the chance looks good.
- FAT32 forgets half of the starting place. The place whose contents fit the type is taken.
- Drives that were formatted are not searched, as their file table is new.

## What did you lose?

The button on Home asks for the type, when, where and part of the name, and opens the page where the file
most likely is: protected files, the Recycle Bin, deleted files, or a deep scan.

## With Windows

Two switches in Settings, both off until the user turns them on (`gui/src/setup.rs`):

- **Start with Windows** makes a scheduled task, `UnShiftDelete`, that starts the program hidden at sign-in
  with administrator rights. As with any such task, whoever can replace the program file gets those rights,
  so keep it in a folder that others cannot write to. The installer has the same choice, not ticked.
- **Show in the right-click menu** adds "Protect with UnShiftDelete" for the current user, under
  `HKCU\Software\Classes\Directory\shell`. Windows asks for permission each time.

Turning a switch off removes what it made. Moving the program is noticed at its next start.

## Which program deleted a file

Windows reports deletions with the process that made them (event tracing, `src/who.rs`), so details can
say "Deleted by node.exe, run by Code.exe". Only for deletions made while this program is running, and nothing of
it is kept after it quits. It names programs, not people: something deleted in Explorer says explorer.exe.

## Overwriting

When three or more recently deleted files on a drive lose clusters within three minutes while others are
still whole, the window says so, names the program that writes the most (to any drive, Windows does not
count them apart) and offers to save the rest to another drive.

## Windows' own snapshots

If Windows has shadow copies of a drive (System Protection, point-in-time restore, backups), a deleted
file is looked for in them and copied from there when its own chance is below 85%. Changes made after
the snapshot are not in it. Snapshots are only read. Many PCs have none; Settings says how many there are.

**Not tried on real snapshots yet**, only with a plain folder in place of one.

## Search inside files

The button in the search field also searches the text of deleted documents: plain text, code, docx,
xlsx, pptx and odt, up to 16 MB each. PDF is searched too, Arabic
included, but not scanned pages, which are pictures, nor locked files. Files are read one after another
when someone first searches, newest first.

## How the chance is worked out

The clusters of a deleted file are followed, and its beginning, middle and end are read once:

| Found | Chance |
| --- | --- |
| beginning and end right for the type (jpg, png, pdf, docx, zip) | 96% |
| beginning right | 90% |
| still text | 88% |
| type cannot be checked: deletion seen / read from the journal | 80% / 60% |
| something else at the beginning | 10% |
| only zeros | 3% |
| place unknown, or all overwritten | Lost |

Overwritten parts lower it in proportion. The numbers are judgements, not statistics.

## Limits

- Files found on a drive are saved to another drive, so that restoring overwrites nothing. Protected files and
  those in the Recycle Bin go back where they were.
- If part of a file was lost, the restored copy's name starts with `DAMAGED`.
- Files that Windows compressed or encrypted cannot be restored yet, and formatted drives are not searched.
- Protection guards against deleting and replacing files. It does not help when the drive breaks, and do not
  count on it against ransomware.
- Restoring from Windows' snapshots has not been tried on real ones yet.

## Removing it

Turn off both switches under Settings, Windows, delete what is kept on the Protected page, and quit from the
icon beside the clock. Then delete the program, `%APPDATA%\UnShiftDelete`, and the hidden `.UnShiftDelete`
folder on each drive. `errors.txt` in the first of these helps with a problem, but can hold names of your files.

## Tests on a real drive

`UW_TEST_DIR=F:\some\folder cargo test --workspace -- --include-ignored`, as Administrator. They
use their own hidden folder and put a few small files through the Recycle Bin. The Recycle Bin test has
time limits, so it can fail while other programs keep the drive busy.

`UW_DEEP_DRIVE=X cargo test --test deep -- --ignored` makes `X:\uw-deep-test`, deletes files in
it and brings them back with a deep scan. FAT32 and exFAT are tested on made-up drives in `src/fat.rs`.

## Icon

`gui/assets/icon.svg` and `icon-small.svg` are the drawings. After changing one, run
`cargo run --release --manifest-path tools/icon/Cargo.toml` to make the icon files again.

## A release

`python tools/release.py FOLDER` builds the program without the names of folders on this PC in it, renews
`THIRD-PARTY-LICENSES.txt`, and puts the portable program and an installer into `FOLDER`. Both belong in the release, under
these names and with a tag like `v0.1.0`: the program asks GitHub for the newest one to learn of a new version. The installer needs
[Inno Setup](https://jrsoftware.org/isinfo.php): put `ISCC.exe` on the path, or its place in `ISCC`. It uploads
nothing. The version is in `gui/Cargo.toml`, the name of the copyright holder in `gui/build.rs`
and at the top of this page.

The pictures in `docs/` come from a `selftest` build with `UW_GUI_DEMO` set, which shows made-up drives and
files only, see `gui/src/demo.rs`.
