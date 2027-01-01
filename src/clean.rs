//! Cleans a fixed list of cache and temporary folders in the user's own profile.
//!
//! Deletion here is permanent, so the rules are strict: only the folders listed
//! in `targets`, never through a link or junction, never the folder itself, and
//! anything Windows refuses to delete (usually because it is in use) stays.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, SystemTime};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone)]
pub struct Target {
    pub name: &'static str,
    pub why: &'static str,
    pub roots: Vec<PathBuf>,
    /// Anything created or changed more recently than this is left alone.
    pub min_age: Duration,
    /// If set, only files directly inside a root whose names start with this.
    pub prefix: Option<&'static str>,
    /// False for things that are safe to lose but slow to get back.
    pub suggested: bool,
}

#[derive(Default)]
pub struct Counter {
    pub bytes: AtomicU64,
    pub files: AtomicU64,
    pub skipped: AtomicU64,
    pub stop: AtomicBool,
}

/// The folders to offer, limited to those that exist. `var` reads an
/// environment variable.
pub fn targets(var: impl Fn(&str) -> Option<PathBuf>) -> Vec<Target> {
    // A missing or relative variable must never turn into a relative folder.
    let base = |key: &str| var(key).filter(|p| p.is_absolute());
    let local = base("LOCALAPPDATA");
    let roaming = base("APPDATA");
    let home = base("USERPROFILE");
    let under = |root: &Option<PathBuf>, paths: &[&str]| -> Vec<PathBuf> {
        root.iter()
            .flat_map(|r| {
                paths
                    .iter()
                    .map(move |p| p.split('/').fold(r.clone(), |a, b| a.join(b)))
            })
            .collect()
    };
    // Only cache folders inside each browser profile: no history or sign-ins.
    let browser = |user_data: &str| -> Vec<PathBuf> {
        let Some(dir) = under(&local, &[user_data]).pop() else {
            return Vec::new();
        };
        let Ok(entries) = fs::read_dir(dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n == "Default" || n.starts_with("Profile ")
            })
            .flat_map(|e| [e.path().join("Cache"), e.path().join("Code Cache")])
            .collect()
    };
    let target = |name, why, roots, suggested| Target {
        name,
        why,
        roots,
        min_age: Duration::ZERO,
        prefix: None,
        suggested,
    };

    let mut all = vec![
        Target {
            min_age: DAY,
            ..target(
                "Temporary files",
                "Working files programs left behind. Only those over a day old.",
                under(&local, &["Temp"]),
                true,
            )
        },
        target(
            "Crash dumps",
            "Memory snapshots from crashed programs. Useful only for debugging.",
            under(&local, &["CrashDumps"]),
            true,
        ),
        Target {
            prefix: Some("thumbcache_"),
            ..target(
                "Thumbnail cache",
                "Picture previews. Windows makes them again.",
                under(&local, &["Microsoft/Windows/Explorer"]),
                true,
            )
        },
        target(
            "Graphics shader caches",
            "Rebuilt by games and apps, which may start slower once.",
            under(&local, &["D3DSCache", "NVIDIA/DXCache", "NVIDIA/GLCache"]),
            true,
        ),
        target(
            "Google Chrome cache",
            "Saved copies of web content. Close Chrome first.",
            browser("Google/Chrome/User Data"),
            true,
        ),
        target(
            "Microsoft Edge cache",
            "Saved copies of web content. Close Edge first.",
            browser("Microsoft/Edge/User Data"),
            true,
        ),
        target(
            "Discord cache",
            "Downloaded images and media. Close Discord first.",
            under(&roaming, &["discord/Cache", "discord/Code Cache"]),
            true,
        ),
        target(
            "Visual Studio Code cache",
            "Rebuilt when Code next starts. Close it first.",
            under(&roaming, &["Code/Cache", "Code/CachedData"]),
            true,
        ),
        target(
            "npm download cache",
            "Packages npm downloads again when needed.",
            under(&local, &["npm-cache/_cacache"]),
            false,
        ),
        target(
            "pip download cache",
            "Packages pip downloads again when needed.",
            under(&local, &["pip/cache"]),
            false,
        ),
        target(
            "NuGet packages",
            ".NET projects must restore these again before building.",
            under(&home, &[".nuget/packages"]),
            false,
        ),
        target(
            "Rust download cache",
            "Crates Cargo downloads again when needed.",
            under(&home, &[".cargo/registry/cache"]),
            false,
        ),
    ];
    for t in &mut all {
        t.roots.retain(|r| is_real_dir(r));
    }
    all.retain(|t| !t.roots.is_empty());
    all
}

/// A folder that is not a link or junction.
fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

fn old_enough(m: &fs::Metadata, min_age: Duration) -> bool {
    if min_age.is_zero() {
        return true;
    }
    // Unpacked files can keep an old change date, so check creation too.
    let newest = m.modified().ok().max(m.created().ok());
    newest
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age >= min_age)
}

/// Adds up what cleaning would remove, or removes it when `delete` is true.
pub fn run(target: &Target, delete: bool, counter: &Counter) {
    for root in &target.roots {
        // Checked again here in case it changed since the list was made.
        if is_real_dir(root) {
            walk(root, target, delete, counter);
        }
    }
}

fn walk(dir: &Path, target: &Target, delete: bool, counter: &Counter) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if counter.stop.load(Relaxed) {
            return;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            if target.prefix.is_none() {
                // Decide before deleting inside it, which changes its date.
                let removable = old_enough(&meta, target.min_age);
                walk(&path, target, delete, counter);
                if delete && removable {
                    // Only succeeds if the folder is now empty.
                    let _ = fs::remove_dir(&path);
                }
            }
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if target.prefix.is_some_and(|p| !name.starts_with(p)) || !old_enough(&meta, target.min_age)
        {
            continue;
        }
        if delete && fs::remove_file(&path).is_err() {
            counter.skipped.fetch_add(1, Relaxed);
            continue;
        }
        counter
            .bytes
            .fetch_add(crate::scan::local_size(&meta), Relaxed);
        counter.files.fetch_add(1, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mosaic-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn target(root: PathBuf) -> Target {
        Target {
            name: "test",
            why: "",
            roots: vec![root],
            min_age: Duration::ZERO,
            prefix: None,
            suggested: true,
        }
    }

    #[test]
    fn cleans_inside_the_folder_only() {
        let dir = sandbox("clean");
        let (cache, keep) = (dir.join("cache"), dir.join("keep"));
        fs::create_dir_all(cache.join("sub")).unwrap();
        fs::create_dir_all(&keep).unwrap();
        fs::write(cache.join("sub").join("a"), [0u8; 5]).unwrap();
        fs::write(keep.join("precious"), "x").unwrap();
        // A junction inside the cache that points outside it.
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(cache.join("way-out"))
            .arg(&keep)
            .output()
            .unwrap()
            .status
            .success());

        let measured = Counter::default();
        run(&target(cache.clone()), false, &measured);
        assert_eq!(measured.bytes.load(Relaxed), 5);
        assert!(cache.join("sub").join("a").exists());

        run(&target(cache.clone()), true, &Counter::default());
        assert!(cache.exists(), "the folder itself stays");
        assert!(!cache.join("sub").exists());
        assert!(keep.join("precious").exists(), "never follows a junction");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn leaves_recent_and_unmatched_files() {
        let dir = sandbox("age");
        fs::write(dir.join("new.tmp"), "x").unwrap();
        fs::write(dir.join("thumbcache_1.db"), "x").unwrap();

        let recent = Target {
            min_age: DAY,
            ..target(dir.clone())
        };
        run(&recent, true, &Counter::default());
        assert!(dir.join("new.tmp").exists());

        let thumbs = Target {
            prefix: Some("thumbcache_"),
            ..target(dir.clone())
        };
        run(&thumbs, true, &Counter::default());
        assert!(dir.join("new.tmp").exists());
        assert!(!dir.join("thumbcache_1.db").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_or_relative_variables_offer_nothing() {
        assert!(targets(|_| None).is_empty());
        assert!(targets(|_| Some(PathBuf::from("relative"))).is_empty());
    }
}
