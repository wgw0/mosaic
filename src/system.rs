//! Questions and requests to Windows: what may be deleted, moving things to the
//! Recycle Bin, drive space, known folders and running programs.

use std::collections::HashSet;
use std::io;
use std::path::{Component, Path, PathBuf};

const SYSTEM: &str = "This belongs to Windows or installed programs.";

/// Top-level names that belong to Windows or to programs, on any drive.
const TOP: &[&str] = &[
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "documents and settings",
    "$recycle.bin",
    "system volume information",
    "recovery",
    "boot",
    "bootmgr",
    "efi",
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
];

/// Inside AppData\Local or AppData\Roaming: these and everything in them.
const APPDATA: &[&[&str]] = &[
    &["programs"],
    &["microsoft", "windows"],
    &["microsoft", "windowsapps"],
    &["microsoft", "onedrive"],
    // Saved passwords and the keys that protect them.
    &["microsoft", "credentials"],
    &["microsoft", "crypto"],
    &["microsoft", "protect"],
    &["microsoft", "systemcertificates"],
    &["microsoft", "vault"],
];

/// Why a path must not be deleted from this app, or None if it may be. Goes by
/// the text alone, so use `refusal` before really deleting.
pub fn protected(path: &Path) -> Option<&'static str> {
    if path.components().any(|c| c == Component::ParentDir) {
        return Some("This path goes back on itself with \"..\".");
    }
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();

    // Windows drops trailing dots and spaces, which could point at a different item.
    if parts.iter().any(|p| p.ends_with(['.', ' '])) {
        return Some("This name ends in a dot or space. Remove it in File Explorer.");
    }
    match parts.as_slice() {
        [] => Some("A whole drive cannot be deleted."),
        [first, ..] if TOP.contains(first) => Some(SYSTEM),
        ["users"] | ["users", _] => Some("This is a whole user profile."),
        ["users", _, file] if file.starts_with("ntuser.") => Some(SYSTEM),
        ["users", _, "appdata"] | ["users", _, "appdata", _] => {
            Some("Programs keep their settings here. Choose something inside it.")
        }
        ["users", _, "appdata", _, rest @ ..] => {
            let whole = matches!(rest, ["microsoft"] | ["packages"]);
            (whole || APPDATA.iter().any(|p| rest.starts_with(p))).then_some(SYSTEM)
        }
        _ => None,
    }
}

/// As `protected`, but also asks Windows where the path really leads. Short names
/// such as `PROGRA~1`, mapped drives and links can all hide that.
pub fn refusal(path: &Path) -> Option<&'static str> {
    protected(path).or_else(|| match path.canonicalize() {
        Ok(real) => protected(&real),
        // Nothing there, so nothing to lose.
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some("Windows would not say where this really is."),
    })
}

/// Asks Windows to recycle these together, so one Undo brings them all back.
/// Windows shows its own progress and prompts, including a warning if something
/// cannot go to the Recycle Bin and would be lost for good.
#[cfg(windows)]
pub fn recycle(paths: &[PathBuf]) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW,
    };

    if paths.is_empty() || paths.iter().any(|p| !p.is_absolute()) {
        return Err("Not a full path.".into());
    }
    // Each path ends with a zero, and the list with one more.
    let mut from: Vec<u16> = Vec::new();
    for path in paths {
        from.extend(path.as_os_str().encode_wide().chain([0]));
    }
    from.push(0);
    // SAFETY: `op` is zeroed, then given a valid double-terminated buffer that
    // outlives the call. COM is closed only if it was opened here.
    let (code, aborted) = unsafe {
        let mode = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        let com = CoInitializeEx(std::ptr::null(), mode);
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_WANTNUKEWARNING) as u16;
        let code = SHFileOperationW(&mut op);
        if com >= 0 {
            CoUninitialize();
        }
        (code, op.fAnyOperationsAborted != 0)
    };
    match (code, aborted) {
        (0, false) => Ok(()),
        (0, true) => Err("Cancelled.".into()),
        (c, _) => Err(format!("Windows could not delete it (code {c:#x}).")),
    }
}

#[cfg(not(windows))]
pub fn recycle(_: &[PathBuf]) -> Result<(), String> {
    Err("Only supported on Windows.".into())
}

/// (used, total) bytes of the drive holding `path`.
#[cfg(windows)]
pub fn drive_space(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: terminated path and valid out pointers.
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), std::ptr::null_mut(), &mut total, &mut free) };
    (ok != 0).then(|| (total.saturating_sub(free), total))
}

#[cfg(not(windows))]
pub fn drive_space(_: &Path) -> Option<(u64, u64)> {
    None
}

/// The Downloads folder, wherever it has been moved to.
#[cfg(windows)]
pub fn downloads() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};

    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: on success `text` is a terminated string, which we copy. Windows
    // asks for it to be freed either way.
    let path = unsafe {
        let code = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut text);
        let path = (code >= 0 && !text.is_null()).then(|| {
            let length = (0..).take_while(|&i| *text.add(i) != 0).count();
            std::ffi::OsString::from_wide(std::slice::from_raw_parts(text, length))
        });
        CoTaskMemFree(text.cast());
        path
    };
    path.map(PathBuf::from).filter(|p| p.is_absolute())
}

#[cfg(not(windows))]
pub fn downloads() -> Option<PathBuf> {
    None
}

/// File names of every running program, in lower case.
#[cfg(windows)]
pub fn running() -> HashSet<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let mut names = HashSet::new();
    // SAFETY: `entry` is zeroed with its size set, as Windows requires, and the
    // snapshot is closed once.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return names;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let name = entry.szExeFile;
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            names.insert(String::from_utf16_lossy(&name[..end]).to_lowercase());
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    names
}

#[cfg(not(windows))]
pub fn running() -> HashSet<String> {
    HashSet::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Sandbox;

    #[test]
    fn protects_system_locations() {
        for p in [
            r"C:\",
            r"C:\Windows\System32",
            r"\\?\C:\Windows",
            r"\\server\c$\Windows",
            r"\\server\share",
            r"C:\Program Files\App",
            r"C:\Users",
            r"C:\Users\someone",
            r"C:\Users\..\Windows\System32",
            r"C:\Users\someone\NTUSER.DAT",
            r"C:\Users\someone\AppData",
            r"C:\Users\someone\AppData\Local",
            r"C:\Users\someone\AppData\Local\Programs\App",
            r"C:\Users\someone\AppData\Local\Packages",
            r"C:\Users\someone\AppData\Roaming\Microsoft",
            r"C:\Users\someone\AppData\Roaming\Microsoft\Protect\key",
            r"C:\Users\someone\AppData\Local\Microsoft\Windows\UsrClass.dat",
            r"C:\pagefile.sys",
            r"C:\Temp\folder ",
        ] {
            assert!(protected(Path::new(p)).is_some(), "{p}");
        }
        for p in [
            r"C:\Users\someone\Downloads\a.iso",
            r"C:\Users\someone\AppData\Local\OldGame",
            r"C:\Users\someone\AppData\Local\Temp\leftover",
            r"C:\Users\someone\AppData\Local\Microsoft\Teams",
            r"D:\Videos",
        ] {
            assert!(protected(Path::new(p)).is_none(), "{p}");
        }
    }

    #[test]
    fn sees_through_links_to_system_locations() {
        let dir = Sandbox::new("refusal");
        let windows = std::env::var_os("SystemRoot").unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(dir.join("innocent"))
            .arg(&windows)
            .output()
            .unwrap();
        assert!(made.status.success());
        let hidden = dir.join("innocent").join("System32");
        assert!(protected(&hidden).is_none(), "the text looks fine");
        assert!(refusal(&hidden).is_some(), "but it leads into Windows");
        // Removes only the junction, before the sandbox is cleared.
        std::fs::remove_dir(dir.join("innocent")).unwrap();

        assert!(refusal(&dir.file("mine.txt", 1)).is_none());
    }

    #[test]
    fn sees_through_short_names() {
        let short = Path::new(r"C:\PROGRA~1");
        // Short names can be switched off for a drive.
        if short.exists() {
            assert!(refusal(short).is_some());
        }
    }

    #[test]
    fn finds_this_program_running() {
        let own = std::env::current_exe().unwrap();
        let own = own.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(running().contains(&own));
    }

    /// Leaves two tiny files in the Recycle Bin, so it only runs when asked for.
    #[test]
    #[ignore]
    fn recycles_throwaway_files() {
        let dir = Sandbox::new("recycle");
        let files = [dir.file("one.txt", 1), dir.file("two.txt", 1)];
        recycle(&files).unwrap();
        assert!(files.iter().all(|f| !f.exists()));
    }
}
