//! What kind of file something is, by its name, and how sizes read.

use eframe::egui::Color32;
use std::path::Path;

pub const TYPES: [(&str, Color32); 11] = [
    ("Programs", Color32::from_rgb(46, 125, 209)),
    ("Video", Color32::from_rgb(201, 82, 72)),
    ("Images", Color32::from_rgb(200, 102, 160)),
    ("Audio", Color32::from_rgb(110, 178, 218)),
    ("Archives", Color32::from_rgb(124, 110, 204)),
    ("Documents", Color32::from_rgb(140, 170, 52)),
    ("Code", Color32::from_rgb(204, 160, 92)),
    ("Data", Color32::from_rgb(38, 158, 128)),
    ("Games", Color32::from_rgb(230, 126, 34)),
    ("System", Color32::from_rgb(156, 106, 82)),
    ("Other", Color32::from_rgb(96, 106, 118)),
];

/// A position in `TYPES`.
pub fn kind(name: &Path) -> usize {
    let ext = name
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "exe" | "dll" | "msi" | "msix" | "appx" | "jar" | "lib" | "pyd" | "pdb" => 0,
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" => 1,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "raw" | "psd" | "bmp" => 2,
        "mp3" | "flac" | "wav" | "m4a" | "ogg" | "aac" => 3,
        "zip" | "7z" | "rar" | "gz" | "tar" | "iso" | "cab" | "vhdx" | "vsix" | "nupkg" => 4,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "mbox" => 5,
        "rs" | "cs" | "c" | "cpp" | "h" | "js" | "ts" | "py" | "java" | "html" | "css" => 6,
        "dat" | "db" | "sqlite" | "bin" | "json" | "jsonl" | "ldb" | "xml" | "log" => 7,
        // Game data packs: Unreal, Source, Unity, Arma, Riot and Minecraft among them.
        "pak" | "ucas" | "utoc" | "vpk" | "arc" | "pbo" | "client" | "tfc" | "gma" => 8,
        "upk" | "wad" | "ewem" | "wem" | "bnk" | "bundle" | "assets" | "mca" => 8,
        "forge" | "rpf" => 8,
        "sys" => 9,
        // Call of Duty splits its data into .vfs0, .vfs1 and so on.
        v if v.starts_with("vfs") => 8,
        _ => 10,
    }
}

pub fn human(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut u) = (bytes as f64, 0);
    while v >= 1024.0 && u + 1 < units.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 || v >= 100.0 {
        format!("{v:.0} {}", units[u])
    } else {
        format!("{v:.1} {}", units[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_kind_of_common_files() {
        let of = |n: &str| TYPES[kind(Path::new(n))].0;
        assert_eq!(of("pakchunk10-Windows.ucas"), "Games");
        assert_eq!(of("data.VFS3"), "Games");
        assert_eq!(of("pagefile.sys"), "System");
        assert_eq!(of("app.jar"), "Programs");
        assert_eq!(of("mystery"), "Other");
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1023), "1023 B");
        assert_eq!(human(1536), "1.5 KB");
        assert_eq!(human(200 << 30), "200 GB");
    }
}
