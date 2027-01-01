//! The only calls into Windows: drive space, and moving things to the Recycle Bin.

use std::path::{Component, Path};

/// Why a path must not be deleted from this app, or None if it may be.
pub fn protected(path: &Path) -> Option<&'static str> {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect();

    // Windows drops trailing dots and spaces, which could point at a different item.
    if parts.iter().any(|p| p.ends_with('.') || p.ends_with(' ')) {
        return Some("This name ends in a dot or space. Remove it in File Explorer.");
    }
    let Some(first) = parts.first() else {
        return Some("A whole drive cannot be deleted.");
    };
    let system = [
        "windows",
        "program files",
        "program files (x86)",
        "programdata",
        "$recycle.bin",
        "system volume information",
        "recovery",
        "boot",
        "pagefile.sys",
        "hiberfil.sys",
        "swapfile.sys",
    ];
    if system.contains(&first.as_str()) {
        return Some("This belongs to Windows or installed programs.");
    }
    if first == "users" && parts.len() <= 2 {
        return Some("This is a whole user profile.");
    }
    None
}

/// Asks Windows to recycle one item. Windows shows its own prompt, including a
/// warning if the item cannot go to the Recycle Bin and would be lost for good.
#[cfg(windows)]
pub fn recycle(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW,
    };

    if !path.is_absolute() {
        return Err("Not a full path.".into());
    }
    // The list of paths ends with two zeros.
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    // SAFETY: `op` is zeroed, then given a valid double-terminated buffer that
    // outlives the call.
    let (code, aborted) = unsafe {
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_WANTNUKEWARNING) as u16;
        let code = SHFileOperationW(&mut op);
        (code, op.fAnyOperationsAborted != 0)
    };
    match (code, aborted) {
        (0, false) => Ok(()),
        (0, true) => Err("Cancelled.".into()),
        (c, _) => Err(format!("Windows could not delete it (code {c:#x}).")),
    }
}

#[cfg(not(windows))]
pub fn recycle(_: &Path) -> Result<(), String> {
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
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide.as_ptr(), std::ptr::null_mut(), &mut total, &mut free)
    };
    (ok != 0).then(|| (total - free, total))
}

#[cfg(not(windows))]
pub fn drive_space(_: &Path) -> Option<(u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_system_locations() {
        for p in [
            r"C:\",
            r"C:\Windows\System32",
            r"C:\Program Files\App",
            r"C:\Users",
            r"C:\Users\someone",
            r"C:\pagefile.sys",
            r"C:\Temp\folder ",
        ] {
            assert!(protected(Path::new(p)).is_some(), "{p}");
        }
        for p in [r"C:\Users\someone\Downloads\a.iso", r"D:\Videos"] {
            assert!(protected(Path::new(p)).is_none(), "{p}");
        }
    }
}

#[cfg(test)]
mod recycle_tests {
    /// Leaves one tiny file in the Recycle Bin, so it only runs when asked for.
    #[test]
    #[ignore]
    fn recycles_a_throwaway_file() {
        let file = std::env::temp_dir().join("mosaic-recycle-test.txt");
        std::fs::write(&file, "safe to delete").unwrap();
        super::recycle(&file).unwrap();
        assert!(!file.exists());
    }
}
