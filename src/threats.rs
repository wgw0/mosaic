//! Simple warning signs, plus a hand-off to Microsoft Defender for real detection.
//! A flag means "worth checking", never "this is malware".

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const RUNNABLE: &[&str] = &[
    "exe", "scr", "com", "msi", "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "wsf", "hta",
    "jar", "lnk", "pif",
];
/// Programs Windows can carry a signature inside.
const SIGNABLE: &[&str] = &["exe", "scr", "com", "msi"];
/// Plain `.js` is left out: temporary folders fill with app code of that kind.
const SCRIPTS: &[&str] = &["bat", "cmd", "ps1", "vbs", "vbe", "jse", "wsf", "hta"];
const LOOKS_HARMLESS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "jpg", "jpeg", "png", "gif", "mp3",
    "mp4", "zip",
];
const MAX_FLAGS: usize = 200;
/// Looked at before identical files are merged.
const MAX_FOUND: usize = 2000;
const MAX_DEPTH: usize = 8;

pub struct Flag {
    pub path: PathBuf,
    pub reason: &'static str,
    /// Other files with exactly the same contents and reason.
    pub copies: Vec<PathBuf>,
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default()
}

/// Names built to look like something else.
pub fn disguised(name: &str) -> Option<&'static str> {
    // Characters that make text display backwards, hiding the real ending.
    if name
        .chars()
        .any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return Some("Name contains hidden characters that reverse how it reads");
    }
    let ext = extension(name);
    if !RUNNABLE.contains(&ext.as_str()) {
        return None;
    }
    let (stem, _) = name.rsplit_once('.')?;
    if stem.contains("     ") {
        return Some("Long run of spaces hides that this can run");
    }
    if LOOKS_HARMLESS.contains(&extension(stem.trim_end()).as_str()) {
        return Some("Looks like a document or picture but can run");
    }
    None
}

/// Checks the signature inside a file, without going online.
#[cfg(windows)]
pub fn signed(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::WinTrust::*;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: both structures are zeroed then filled in, and they and the path
    // outlive the two calls.
    unsafe {
        let mut file: WINTRUST_FILE_INFO = std::mem::zeroed();
        file.cbStruct = std::mem::size_of::<WINTRUST_FILE_INFO>() as u32;
        file.pcwszFilePath = wide.as_ptr();

        let mut data: WINTRUST_DATA = std::mem::zeroed();
        data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
        data.dwUIChoice = WTD_UI_NONE;
        data.fdwRevocationChecks = WTD_REVOKE_NONE;
        data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL;
        data.dwUnionChoice = WTD_CHOICE_FILE;
        data.Anonymous.pFile = &mut file;
        data.dwStateAction = WTD_STATEACTION_VERIFY;

        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let no_window = -1isize as _;
        let result = WinVerifyTrust(no_window, &mut action, &mut data as *mut _ as *mut _);
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(no_window, &mut action, &mut data as *mut _ as *mut _);
        result == 0
    }
}

#[cfg(not(windows))]
pub fn signed(_: &Path) -> bool {
    false
}

/// Looks through folders where downloads and droppers tend to land.
pub fn check(folders: &[PathBuf]) -> Vec<Flag> {
    let mut found = Vec::new();
    for folder in folders {
        walk(folder, 0, &mut found);
    }
    // Mosaic is unsigned too, and flagging itself helps nobody.
    if let Ok(own) = std::env::current_exe() {
        found.retain(|f| !identical(&f.path, &own));
    }
    merge(found)
}

/// Same length and same bytes.
fn identical(a: &Path, b: &Path) -> bool {
    let size = |p: &Path| fs::metadata(p).map(|m| m.len()).ok();
    if size(a).is_none() || size(a) != size(b) {
        return false;
    }
    let (Ok(mut a), Ok(mut b)) = (fs::File::open(a), fs::File::open(b)) else {
        return false;
    };
    let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let Ok(n) = a.read(&mut x) else { return false };
        if n == 0 {
            return true;
        }
        if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return false;
        }
    }
}

fn merge(found: Vec<Flag>) -> Vec<Flag> {
    let mut rows: Vec<Flag> = Vec::new();
    for flag in found {
        match rows
            .iter_mut()
            .find(|r| r.reason == flag.reason && identical(&r.path, &flag.path))
        {
            Some(row) => row.copies.push(flag.path),
            None => rows.push(flag),
        }
    }
    rows.truncate(MAX_FLAGS);
    rows
}

fn walk(dir: &Path, depth: usize, flags: &mut Vec<Flag>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if flags.len() >= MAX_FOUND {
            return;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        let path = entry.path();
        if kind.is_dir() {
            if depth < MAX_DEPTH {
                walk(&path, depth + 1, flags);
            }
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let ext = extension(&name);
        // Reading a cloud-only file would download it.
        let local = entry
            .metadata()
            .is_ok_and(|m| crate::scan::local_size(&m) > 0);
        let reason = disguised(&name).or_else(|| {
            if SCRIPTS.contains(&ext.as_str()) {
                Some("Script in a downloads or temporary folder")
            } else if SIGNABLE.contains(&ext.as_str()) && local && !signed(&path) {
                Some("Program without a trusted signature")
            } else {
                None
            }
        });
        if let Some(reason) = reason {
            flags.push(Flag {
                path,
                reason,
                copies: Vec::new(),
            });
        }
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Verdict {
    Clean,
    Threat,
    Failed,
}

/// Reads the result of `MpCmdRun.exe`. Exit code 2 covers both a threat and a
/// failed scan, so the output decides between them.
pub fn verdict(code: Option<i32>, output: &str) -> Verdict {
    if output.contains("LIST OF DETECTED THREATS") {
        Verdict::Threat
    } else if code == Some(0) {
        Verdict::Clean
    } else {
        Verdict::Failed
    }
}

fn defender_exe() -> Option<PathBuf> {
    // Defender updates itself into versioned folders; the newest one wins.
    let updated = std::env::var_os("ProgramData").and_then(|d| {
        let platform = PathBuf::from(d).join("Microsoft/Windows Defender/Platform");
        fs::read_dir(platform)
            .ok()?
            .flatten()
            .map(|e| e.path().join("MpCmdRun.exe"))
            .filter(|p| p.is_file())
            .max()
    });
    updated.or_else(|| {
        let p =
            PathBuf::from(std::env::var_os("ProgramFiles")?).join("Windows Defender/MpCmdRun.exe");
        p.is_file().then_some(p)
    })
}

/// Asks Defender to scan one file or folder and only report, changing nothing.
pub fn defender_scan(path: &Path) -> (Verdict, String) {
    let Some(exe) = defender_exe() else {
        return (Verdict::Failed, "Microsoft Defender was not found.".into());
    };
    let mut command = std::process::Command::new(exe);
    command
        .args(["-Scan", "-ScanType", "3", "-DisableRemediation", "-File"])
        .arg(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
    match command.output() {
        Ok(o) => {
            let text = String::from_utf8_lossy(&o.stdout).into_owned();
            (verdict(o.status.code(), &text), text)
        }
        Err(e) => (Verdict::Failed, e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_disguised_names() {
        for n in [
            "invoice.pdf.exe",
            "photo.JPG .scr",
            "a\u{202e}fdp.exe",
            "a.txt          .exe",
        ] {
            assert!(disguised(n).is_some(), "{n:?}");
        }
        for n in [
            "setup.exe",
            "report.pdf",
            "my.app.v1.2.exe",
            "notes.exe.txt",
        ] {
            assert!(disguised(n).is_none(), "{n:?}");
        }
    }

    #[test]
    fn reads_defender_results() {
        assert_eq!(verdict(Some(0), "found no threats."), Verdict::Clean);
        assert_eq!(
            verdict(Some(2), "<===LIST OF DETECTED THREATS===>"),
            Verdict::Threat
        );
        assert_eq!(
            verdict(Some(2), "CmdTool: Failed with hr = 0x80508023"),
            Verdict::Failed
        );
        assert_eq!(verdict(None, ""), Verdict::Failed);
    }

    #[test]
    fn unsigned_files_are_not_trusted() {
        let file = std::env::temp_dir().join(format!("mosaic-unsigned-{}.exe", std::process::id()));
        fs::write(&file, "not a program").unwrap();
        assert!(!signed(&file));
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn merges_identical_files_and_ignores_plain_js() {
        let dir = std::env::temp_dir().join(format!("mosaic-merge-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (name, text) in [
            ("a.bat", "same"),
            ("b.bat", "same"),
            ("c.bat", "diff"),
            ("d.js", "x"),
        ] {
            fs::write(dir.join(name), text).unwrap();
        }
        let rows = check(std::slice::from_ref(&dir));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.iter().map(|r| r.copies.len()).sum::<usize>(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Only counts what the rules find in the real folders.
    #[test]
    #[ignore]
    fn count_real_flags() {
        let var = |k: &str| PathBuf::from(std::env::var_os(k).unwrap());
        let rows = check(&[
            var("USERPROFILE").join("Downloads"),
            var("LOCALAPPDATA").join("Temp"),
        ]);
        let copies: usize = rows.iter().map(|r| r.copies.len()).sum();
        println!("{} rows, {copies} identical copies merged", rows.len());
        for reason in rows
            .iter()
            .map(|r| r.reason)
            .collect::<std::collections::BTreeSet<_>>()
        {
            println!(
                "  {}: {reason}",
                rows.iter().filter(|r| r.reason == reason).count()
            );
        }
    }

    /// Uses the Defender installed on this PC, so only when asked for.
    #[test]
    #[ignore]
    fn defender_passes_a_harmless_file() {
        let file = std::env::temp_dir().join("mosaic-defender-test.txt");
        fs::write(&file, "hello").unwrap();
        let (result, output) = defender_scan(&file);
        fs::remove_file(&file).unwrap();
        assert_eq!(result, Verdict::Clean, "{output}");
        assert!(
            signed(&defender_exe().unwrap()),
            "Microsoft signs its own program"
        );
    }
}
