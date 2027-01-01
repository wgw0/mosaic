# <img src="assets/icon.png" width="32" height="32" alt=""> Mosaic

Mosaic is a small Windows app that shows what is filling your drive. It is written in Rust and runs without an installer or admin rights.

I wanted a disk space viewer whose code I could check for myself, so this one is short and does only a few things. There's a folder tree next to a treemap, coloured by file type, and you can search by name or list the largest files and move things to the Recycle Bin. Drag down the list, or use Ctrl or Shift and click, to see what several items add up to or to recycle them together. The arrow keys, Enter and Delete work too. A Cleanup screen finds caches and old temporary files in your user profile.

![The Explore screen, with a folder tree on the left and a coloured treemap on the right](screenshots/explore.png)

## Deleting

**Cleanup deletes files permanently.** It only looks in a fixed list of folders, skips links and junctions, and leaves anything Windows won't let go of. Temporary files have to be more than a day old. Read the list before you confirm. If a browser, Discord or Visual Studio Code is open, its cache is left alone until you close it.

Moving something to the Recycle Bin from the other screens is blocked for Windows, installed programs, whole user profiles, and the parts of AppData where Windows keeps settings and saved passwords. Mosaic asks Windows where a path really leads before it deletes anything, and looks again afterwards to see what went.

![The Cleanup screen, listing caches and temporary files with their sizes](screenshots/cleanup.png)

The folders and sizes in both screenshots are made up.

## Security checks

The Security screen looks through Downloads and your temporary folder for programs without a trusted signature, scripts (though not plain `.js` files), and names dressed up as documents such as `invoice.pdf.exe`. A flag means the file is worth checking. Plenty of harmless files will get one. Identical files share a row. If a folder can't be opened, the screen and the report say so.

Mosaic has no malware detection of its own. **Scan with Defender** asks Microsoft Defender to look at one file or folder, and **Scan all with Defender** goes through every flagged file in turn. Defender reports what it finds without changing anything, so you deal with any threat in Windows Security. A clean result doesn't prove a file is safe. If another antivirus has taken over from Defender, the scan may not run.

**Save report** writes the flagged files and their scan results to a text file in Downloads. The file contains full paths, including your user name, so check it before sharing.

## Build it

You need [Rust](https://rustup.rs) and the Visual Studio Build Tools with the C++ workload.

```powershell
cargo build --release
```

The app lands in `target\release\mosaic.exe`. For a smaller copy to share, `cargo build --profile dist` takes longer and puts it in `target\dist`. If the link step fails with `LNK1104`, your folder path is probably too long for Windows, so set `CARGO_TARGET_DIR` to somewhere shorter.

## Limits

Sizes are the space files take on the drive, so they can differ from the length File Explorer shows first. A file with several names (a hard link) counts once, under the first name found, and deleting that name alone frees nothing. Cleanup shows file lengths. Cloud-only OneDrive files count as zero. Scanning reads one folder at a time across several threads, which is slower than tools that read the drive's file table directly.

The app's own code makes no network calls, though Defender may send samples to Microsoft if your Windows settings allow it. It is built on third-party Rust libraries (`eframe`, `rayon` and `windows-sys`, plus what they pull in), which I haven't reviewed.

## Licence

[MIT](LICENSE)
