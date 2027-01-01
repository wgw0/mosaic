//! Simple warning signs, plus a hand-off to Microsoft Defender for real detection.
//! A flag means "worth checking", never "this is malware".

use rayon::prelude::*;
use std::collections::HashMap;
use std::fs;
use std::hash::Hasher;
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
/// A ceiling for a folder gone mad. Reaching it is always reported.
const MAX_FLAGS: usize = 10_000;

pub struct Flag {
    pub path: PathBuf,
    pub reason: &'static str,
    /// Other files with exactly the same contents and reason.
    pub copies: Vec<PathBuf>,
}

#[derive(Default)]
pub struct Findings {
    pub flags: Vec<Flag>,
    /// What could not be checked. Never leave these out of what people see.
    pub gaps: Vec<String>,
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

/// A file whose name needs a closer look.
struct Candidate {
    path: PathBuf,
    /// None until its signature has been checked.
    reason: Option<&'static str>,
}

/// Looks through folders where downloads and droppers tend to land.
pub fn check(folders: &[PathBuf]) -> Findings {
    check_up_to(MAX_FLAGS, folders)
}

fn check_up_to(limit: usize, folders: &[PathBuf]) -> Findings {
    let (candidates, unreadable) = candidates(folders);
    // Checking signatures is the slow part, so every core helps.
    let mut flags: Vec<Flag> = candidates
        .into_par_iter()
        .filter_map(|c| {
            let unsigned = || (!signed(&c.path)).then_some("Program without a trusted signature");
            let reason = c.reason.or_else(unsigned)?;
            Some(Flag {
                path: c.path,
                reason,
                copies: Vec::new(),
            })
        })
        .collect();

    let mut gaps: Vec<String> = unreadable
        .iter()
        .take(5)
        .map(|p| format!("Could not look inside {}", p.display()))
        .collect();
    if unreadable.len() > 5 {
        gaps.push(format!("and {} more folders", unreadable.len() - 5));
    }
    if flags.len() > limit {
        gaps.push(format!(
            "Only the first {limit} of {} flagged files are listed",
            flags.len()
        ));
        flags.truncate(limit);
    }
    // Mosaic is unsigned too, and flagging itself helps nobody.
    if let Ok(own) = std::env::current_exe() {
        flags.retain(|f| !identical(&f.path, &own));
    }
    Findings {
        flags: merge(flags),
        gaps,
    }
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

/// Size on this drive, or None if reading it would download it.
fn readable_size(path: &Path) -> Option<u64> {
    let m = fs::metadata(path).ok()?;
    let here = m.len() == 0 || crate::scan::local_size(&m) > 0;
    here.then_some(m.len())
}

fn fingerprint(path: &Path) -> Option<u64> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut block = vec![0; 1 << 16];
    loop {
        match file.read(&mut block).ok()? {
            0 => return Some(hasher.finish()),
            n => hasher.write(&block[..n]),
        }
    }
}

/// Puts identical files in one row. Only files of the same size are read, and a
/// matching fingerprint is always confirmed byte by byte.
fn merge(found: Vec<Flag>) -> Vec<Flag> {
    let sizes: Vec<Option<u64>> = found.par_iter().map(|f| readable_size(&f.path)).collect();
    let mut same_size: HashMap<u64, usize> = HashMap::new();
    for size in sizes.iter().flatten() {
        *same_size.entry(*size).or_default() += 1;
    }
    let prints: Vec<Option<u64>> = found
        .par_iter()
        .zip(&sizes)
        .map(|(f, size)| {
            let shared = size.is_some_and(|s| same_size[&s] > 1);
            shared.then(|| fingerprint(&f.path)).flatten()
        })
        .collect();

    let mut rows: Vec<Flag> = Vec::new();
    let mut first: HashMap<(&str, Option<u64>, u64), usize> = HashMap::new();
    for ((flag, size), print) in found.into_iter().zip(sizes).zip(prints) {
        if let Some(print) = print {
            let row = *first
                .entry((flag.reason, size, print))
                .or_insert(rows.len());
            if row < rows.len() && identical(&rows[row].path, &flag.path) {
                rows[row].copies.push(flag.path);
                continue;
            }
        }
        rows.push(flag);
    }
    rows
}

/// Every file worth a closer look, and every folder that would not open.
fn candidates(folders: &[PathBuf]) -> (Vec<Candidate>, Vec<PathBuf>) {
    let (mut found, mut unreadable) = (Vec::new(), Vec::new());
    let mut waiting: Vec<PathBuf> = folders.iter().rev().cloned().collect();
    while let Some(dir) = waiting.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            unreadable.push(dir);
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            if kind.is_dir() {
                waiting.push(path);
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let ext = extension(&name);
            let reason = disguised(&name).or_else(|| {
                let script = SCRIPTS.contains(&ext.as_str());
                script.then_some("Script in a downloads or temporary folder")
            });
            // Reading a cloud-only file would download it.
            let local = || {
                let m = entry.metadata();
                m.is_ok_and(|m| crate::scan::local_size(&m) > 0)
            };
            if reason.is_some() || (SIGNABLE.contains(&ext.as_str()) && local()) {
                found.push(Candidate { path, reason });
            }
        }
    }
    (found, unreadable)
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
    use crate::testing::Sandbox;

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
        let dir = Sandbox::new("merge");
        for (name, text) in [
            ("a.bat", "same"),
            ("b.bat", "same"),
            ("c.bat", "diff"),
            ("e.bat", "longer"),
            ("d.js", "x"),
        ] {
            fs::write(dir.join(name), text).unwrap();
        }
        let found = check(&[dir.to_path_buf()]);
        assert!(found.gaps.is_empty());
        assert_eq!(found.flags.len(), 3);
        assert_eq!(found.flags.iter().map(|r| r.copies.len()).sum::<usize>(), 1);
    }

    #[test]
    fn says_when_a_folder_could_not_be_checked() {
        let found = check(&[PathBuf::from(r"C:\no\such\Downloads")]);
        assert!(found.flags.is_empty());
        assert_eq!(found.gaps, [r"Could not look inside C:\no\such\Downloads"]);
    }

    #[test]
    fn says_when_the_list_is_cut_short() {
        let dir = Sandbox::new("limit");
        for i in 0..4 {
            dir.file(&format!("{i}.bat"), i + 1);
        }
        let found = check_up_to(3, &[dir.to_path_buf()]);
        assert_eq!(found.flags.len(), 3);
        assert_eq!(
            found.gaps,
            ["Only the first 3 of 4 flagged files are listed"]
        );
    }

    #[test]
    fn looks_in_deep_folders() {
        let dir = Sandbox::new("deep");
        dir.file(&format!("{}x.bat", "d/".repeat(30)), 1);
        assert_eq!(check(&[dir.to_path_buf()]).flags.len(), 1);
    }

    /// Checking used to take 45 seconds here, as each file was compared with every other.
    #[test]
    fn many_different_files_stay_quick() {
        let dir = Sandbox::new("many");
        for i in 0..1000 {
            dir.file(&format!("{i}.bat"), i + 1);
        }
        let start = std::time::Instant::now();
        let found = check(&[dir.to_path_buf()]);
        assert_eq!(found.flags.len(), 1000);
        assert!(start.elapsed().as_secs() < 15, "{:?}", start.elapsed());
    }

    /// Only counts what the rules find in the real folders.
    #[test]
    #[ignore]
    fn count_real_flags() {
        let start = std::time::Instant::now();
        let found = check(&[crate::system::downloads().unwrap(), std::env::temp_dir()]);
        let (rows, time) = (found.flags, start.elapsed());
        let copies: usize = rows.iter().map(|r| r.copies.len()).sum();
        println!(
            "{} rows, {copies} identical copies merged, {time:?}",
            rows.len()
        );
        println!("{} gaps", found.gaps.len());
        let reasons: std::collections::BTreeSet<_> = rows.iter().map(|r| r.reason).collect();
        for reason in reasons {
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
