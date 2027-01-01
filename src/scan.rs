//! Parallel folder scanner. Read-only: it lists folders and never opens file contents.

use rayon::prelude::*;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

pub struct Node {
    pub name: OsString,
    pub size: u64,
    pub files: u64,
    pub dir: bool,
    /// Sorted largest first.
    pub children: Vec<Node>,
}

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    pub cancel: AtomicBool,
}

/// Cloud-only files (OneDrive and similar) take no local space.
#[cfg(windows)]
pub fn local_size(m: &fs::Metadata) -> u64 {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    if m.file_attributes() & (OFFLINE | RECALL_ON_DATA_ACCESS) != 0 {
        0
    } else {
        m.len()
    }
}

#[cfg(not(windows))]
pub fn local_size(m: &fs::Metadata) -> u64 {
    m.len()
}

pub fn scan(path: &Path, name: OsString, progress: &Progress) -> Node {
    let mut children = Vec::new();
    let mut dirs: Vec<(PathBuf, OsString)> = Vec::new();

    if !progress.cancel.load(Relaxed) {
        match fs::read_dir(path) {
            Ok(entries) => {
                for entry in entries {
                    let Ok(entry) = entry else {
                        progress.errors.fetch_add(1, Relaxed);
                        continue;
                    };
                    let Ok(kind) = entry.file_type() else {
                        progress.errors.fetch_add(1, Relaxed);
                        continue;
                    };
                    // Links and junctions are skipped so nothing is counted twice or loops.
                    if kind.is_symlink() {
                        continue;
                    }
                    if kind.is_dir() {
                        dirs.push((entry.path(), entry.file_name()));
                    } else {
                        let size = entry.metadata().map(|m| local_size(&m)).unwrap_or(0);
                        progress.files.fetch_add(1, Relaxed);
                        progress.bytes.fetch_add(size, Relaxed);
                        children.push(Node {
                            name: entry.file_name(),
                            size,
                            files: 1,
                            dir: false,
                            children: Vec::new(),
                        });
                    }
                }
            }
            Err(_) => {
                progress.errors.fetch_add(1, Relaxed);
            }
        }
    }

    children.par_extend(dirs.into_par_iter().map(|(p, n)| scan(&p, n, progress)));
    children.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    Node {
        name,
        size: children.iter().map(|c| c.size).sum(),
        files: children.iter().map(|c| c.files).sum(),
        dir: true,
        children,
    }
}

impl Node {
    pub fn get(&self, at: &[usize]) -> Option<&Node> {
        at.iter().try_fold(self, |n, &i| n.children.get(i))
    }

    pub fn path(&self, root: &Path, at: &[usize]) -> PathBuf {
        let mut path = root.to_path_buf();
        let mut node = self;
        for &i in at {
            node = &node.children[i];
            path.push(&node.name);
        }
        path
    }

    /// Drops one descendant and takes its totals off every parent.
    pub fn remove(&mut self, at: &[usize]) -> (u64, u64) {
        let Some((&i, rest)) = at.split_first() else {
            return (0, 0);
        };
        let gone = if rest.is_empty() {
            let c = self.children.remove(i);
            (c.size, c.files)
        } else {
            self.children[i].remove(rest)
        };
        self.size -= gone.0;
        self.files -= gone.1;
        self.children.sort_by(|a, b| b.size.cmp(&a.size));
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_order_and_removal() {
        let dir = std::env::temp_dir().join(format!("mosaic-scan-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("small.txt"), [0u8; 10]).unwrap();
        fs::write(dir.join("sub").join("big.bin"), [0u8; 100]).unwrap();

        let mut root = scan(&dir, "root".into(), &Progress::default());
        assert_eq!((root.size, root.files), (110, 2));
        assert_eq!(root.children[0].name, "sub");
        assert_eq!(root.path(&dir, &[0, 0]), dir.join("sub").join("big.bin"));

        root.remove(&[0, 0]);
        assert_eq!((root.size, root.files), (10, 1));
        assert_eq!(root.children[0].name, "small.txt");
        fs::remove_dir_all(&dir).unwrap();
    }
}
