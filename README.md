<p align="center">
  <img src="docs/icon.png" width="96" alt="">
</p>
<h1 align="center">UnShiftDelete</h1>
<h3 align="center">The quiet guard beside your clock, for the moment you delete the wrong file.</h3>
<p align="center">It waits in the background and notes every file that gets deleted.<br>
Shift+Deleted something? Open it, press Restore. Working on something important? Protect its folder.</p>
<p align="center">🛡️ <b>Protects your folders on SSD and HDD</b></p>
<p align="center">↩️ <b>Easily un-Shift+Delete your files</b> · 🔎 <b>Deep scan</b> · 🕘 <b>Earlier versions of documents</b></p>
<p align="center">🦀 <b>Made in Rust</b> · 🪶 <b>5 MB</b> · 📦 <b>Setup or portable</b></p>
<p align="center"><a href="../../releases/latest"><b>⬇️ Download for Windows</b></a></p>

![The home page of UnShiftDelete](docs/home.png)

> 🚨 **Just lost something?** Stop using that drive. Download the **portable** version to another drive or a USB stick, and run it there.

## 🛡️ Protect a folder, and undo any delete in it

Choose the folders you work in. Delete anything there, even with **Shift+Delete**, and UnShiftDelete keeps it **whole**.
One click puts it back.

| Deleted with Shift+Delete | Without protection | 🛡️ In a protected folder |
| --- | --- | --- |
| ⚡ **On an SSD** | ❌ Almost always gone: the drive erases it within moments | ✅ **Whole** |
| 💽 **On an HDD** | ⚠️ Maybe, until something is saved over it | ✅ **Whole** |

![Protected folders](docs/protected.png)

Documents keep their **earlier versions** too. It works while the program runs, so let it start with Windows and forget
about it: it waits quietly beside the clock.

## 🔎 Not protected? It still finds what is left

### Know before you restore
Every deleted file with its real chance, checked against what is still on the drive. Press Space to look inside.

![The list of deleted files, with a preview](docs/deleted.png)

### Find what you lost long ago
Deep scan searches whole drives, USB sticks and camera cards, even for files deleted before you had this program.

![A deep scan of a camera card](docs/deep-scan.png)

**Also:** search inside deleted Word, Excel, PowerPoint, PDF and text files · see which program deleted a file · get
warned while lost files are being overwritten · restore from the Recycle Bin.

## ⚔️ Compared with others

| | **UnShiftDelete** | [Recuva](https://www.ccleaner.com/recuva) | [Disk Drill](https://www.cleverfiles.com/disk-drill-windows.html) | [PhotoRec](https://www.cgsecurity.org/wiki/PhotoRec) | [Windows File Recovery](https://support.microsoft.com/en-us/windows/experience/backup-recovery/windows-file-recovery) |
| --- | --- | --- | --- | --- | --- |
| 🪶 Download | **5 MB** | 26 MB | 51 MB | 27 MB | Store app |
| 💸 Free recovery | ✅ **No limit** | ✅ | ⚠️ Up to 100 MB | ✅ | ✅ |
| 🖱️ Easy window, no commands | ✅ | ✅ | ✅ | ⚠️ Basic | ❌ |
| 🛡️ Keeps deleted files **whole**, on SSD and HDD | ✅ | ➖ | ⚠️ Only notes about them | ➖ | ➖ |
| 🕘 Earlier versions of your documents | ✅ | ➖ | ➖ | ➖ | ➖ |
| 🕵️ Names the program that deleted a file | ✅ | ➖ | ➖ | ➖ | ➖ |
| 🚨 Warns while deleted files are being overwritten | ✅ | ➖ | ➖ | ➖ | ➖ |
| 💽 Formatted or damaged drives | ❌ | ✅ | ✅ | ✅ | ✅ |

✅ yes · ⚠️ partly · ❌ no · ➖ not mentioned on the maker's page

**Recovery usually starts after a file is gone. UnShiftDelete can be there before, and keep all of it.**

## ⬇️ Download

From [Releases](../../releases/latest), for 64-bit Windows 10 and 11 (tested on 11):

- 📦 **Setup:** for every day. It stays in one place, and updates itself.
- 🎒 **Portable:** one file, nothing to install. Best when you have just lost something: run it from a USB stick.

If Windows warns you, choose **More info**, then **Run anyway**: the program is not signed yet. It asks for administrator
rights, as Windows lets nobody else read deleted files.

This is an early version, and not a backup: keep a second copy of what matters. [All limits](docs/development.md#limits)

## 💬 Help and code

Found a problem or have an idea? Open an [issue](../../issues).
Want to build or change it? Start with [how it works](docs/development.md).
