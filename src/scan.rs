//! Parallel folder scanner. Read-only: it lists folders and never opens file contents.
//!
//! Sizes are the space a file takes on the drive. A file with several names
//! (hard links) is counted once, under the first name in listing order.

use crate::selection::At;
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::{fs, io};

pub struct Node {
    pub name: OsString,
    pub size: u64,
    pub files: u64,
    pub dir: bool,
    /// The drive's own number for a file, the same for every hard link to it.
    /// Zero if unknown.
    id: u64,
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

/// One line of a folder listing. Links and junctions are never listed, so
/// nothing is counted twice or loops.
struct Entry {
    name: OsString,
    size: u64,
    id: u64,
    dir: bool,
}

/// File length, or zero for cloud-only files (OneDrive and similar), which take
/// no local space.
#[cfg(windows)]
pub fn local_size(m: &fs::Metadata) -> u64 {
    use std::os::windows::fs::MetadataExt;
    if windows::cloud_only(m.file_attributes()) {
        0
    } else {
        m.len()
    }
}

#[cfg(not(windows))]
pub fn local_size(m: &fs::Metadata) -> u64 {
    m.len()
}

#[cfg(windows)]
mod windows {
    use super::Entry;
    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdBothDirectoryInfo, GetCompressedFileSizeW, GetFileInformationByHandleEx,
        GetVolumeInformationByHandleW, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_BOTH_DIR_INFO,
        FILE_LIST_DIRECTORY,
    };

    const DIRECTORY: u32 = 0x10;
    const REPARSE_POINT: u32 = 0x400;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    /// Set in the tag of every reparse point that stands for another place.
    const NAME_SURROGATE: u32 = 0x2000_0000;
    const SUPPORTS_HARD_LINKS: u32 = 0x40_0000;

    pub fn cloud_only(attributes: u32) -> bool {
        attributes & (OFFLINE | RECALL_ON_DATA_ACCESS) != 0
    }

    fn open(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    }

    /// Whether file numbers on this drive can be trusted to spot hard links.
    pub fn supports_hard_links(path: &Path) -> bool {
        let Ok(folder) = open(path) else { return false };
        let mut flags = 0u32;
        let none = std::ptr::null_mut();
        // SAFETY: the handle is open, `flags` is valid, and the rest may be null.
        let ok = unsafe {
            GetVolumeInformationByHandleW(
                folder.as_raw_handle() as _,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut flags,
                none,
                0,
            )
        };
        ok != 0 && flags & SUPPORTS_HARD_LINKS != 0
    }

    /// Files that Windows itself compressed are listed as taking no space, so ask
    /// about those one by one. This reads no contents.
    fn compact_size(folder: &Path, name: &[u16]) -> Option<u64> {
        let path = folder.join(OsString::from_wide(name));
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut high = 0u32;
        // SAFETY: a terminated path and a valid out pointer.
        let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &mut high) };
        // All ones means it failed, as it can for a very long path.
        (low != u32::MAX).then_some((high as u64) << 32 | low as u64)
    }

    /// Lists a folder in blocks, with the space each file takes and its number.
    pub fn entries(path: &Path) -> io::Result<Vec<Entry>> {
        const HEADER: usize = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
        let folder = open(path)?;
        // u64 keeps the block aligned for the structures Windows writes into it.
        let mut block = vec![0u64; 8 * 1024];
        let bytes = std::mem::size_of_val(block.as_slice());
        let mut out = Vec::new();
        loop {
            // SAFETY: the handle is open and the block is `bytes` long.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    folder.as_raw_handle() as _,
                    FileIdBothDirectoryInfo,
                    block.as_mut_ptr().cast(),
                    bytes as u32,
                )
            };
            if ok == 0 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    return Ok(out);
                }
                return Err(e);
            }
            let mut at = 0;
            loop {
                // SAFETY: Windows filled the block with a chain of these, each
                // aligned and followed by its name; `at` only moves along it.
                let (info, name) = unsafe {
                    let start = block.as_ptr().cast::<u8>().add(at);
                    let info = start.cast::<FILE_ID_BOTH_DIR_INFO>();
                    let length = (*info).FileNameLength as usize / 2;
                    let name = std::slice::from_raw_parts(start.add(HEADER).cast::<u16>(), length);
                    (&*info, name)
                };
                let attributes = info.FileAttributes;
                // For a reparse point this field holds its tag.
                let link = attributes & REPARSE_POINT != 0 && info.EaSize & NAME_SURROGATE != 0;
                let itself = name == [b'.' as u16] || name == [b'.' as u16; 2];
                if !link && !itself {
                    let dir = attributes & DIRECTORY != 0;
                    out.push(Entry {
                        name: OsString::from_wide(name),
                        size: match info.AllocationSize as u64 {
                            _ if dir || cloud_only(attributes) => 0,
                            0 if info.EndOfFile > 0 => {
                                compact_size(path, name).unwrap_or(info.EndOfFile as u64)
                            }
                            size => size,
                        },
                        // All ones means the drive cannot give a number.
                        id: if dir || info.FileId == -1 {
                            0
                        } else {
                            info.FileId as u64
                        },
                        dir,
                    });
                }
                if info.NextEntryOffset == 0 {
                    break;
                }
                at += info.NextEntryOffset as usize;
            }
        }
    }
}

/// For drives that cannot list folders the faster way. Gives file lengths.
fn plain_entries(path: &Path, progress: &Progress) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(path)? {
        let Ok((entry, kind)) = entry.and_then(|e| e.file_type().map(|k| (e, k))) else {
            progress.errors.fetch_add(1, Relaxed);
            continue;
        };
        if !kind.is_symlink() {
            out.push(Entry {
                name: entry.file_name(),
                size: match kind.is_dir() {
                    true => 0,
                    false => entry.metadata().map_or(0, |m| local_size(&m)),
                },
                id: 0,
                dir: kind.is_dir(),
            });
        }
    }
    Ok(out)
}

fn entries(path: &Path, progress: &Progress) -> io::Result<Vec<Entry>> {
    #[cfg(windows)]
    match windows::entries(path) {
        Err(e) if e.kind() != io::ErrorKind::PermissionDenied => {}
        done => return done,
    }
    plain_entries(path, progress)
}

pub fn scan(path: &Path, name: OsString, progress: &Progress) -> Node {
    let mut root = list(path, name, progress);
    #[cfg(windows)]
    if !progress.cancel.load(Relaxed) && windows::supports_hard_links(path) {
        count_links_once(&mut root);
    }
    root.tally();
    root
}

/// Lists everything, leaving sizes of folders and the sorting to `tally`.
fn list(path: &Path, name: OsString, progress: &Progress) -> Node {
    let mut node = Node::folder(name, Vec::new());
    if progress.cancel.load(Relaxed) {
        return node;
    }
    let Ok(entries) = entries(path, progress) else {
        progress.errors.fetch_add(1, Relaxed);
        return node;
    };
    let (dirs, files): (Vec<Entry>, Vec<Entry>) = entries.into_iter().partition(|e| e.dir);
    progress.files.fetch_add(files.len() as u64, Relaxed);
    progress
        .bytes
        .fetch_add(files.iter().map(|f| f.size).sum(), Relaxed);
    node.children.reserve_exact(files.len() + dirs.len());
    node.children.extend(files.into_iter().map(|f| Node {
        id: f.id,
        ..Node::file(f.name, f.size)
    }));
    node.children.par_extend(
        dirs.into_par_iter()
            .map(|d| list(&path.join(&d.name), d.name, progress)),
    );
    node
}

/// Gives a file's space to the first of its names and zero to the others.
fn count_links_once(root: &mut Node) {
    fn gather(node: &Node, ids: &mut Vec<u64>) {
        for child in &node.children {
            if child.id != 0 {
                ids.push(child.id);
            }
            gather(child, ids);
        }
    }
    /// Windows can leave an old size beside all but one name, so look for the largest.
    fn largest(node: &Node, sizes: &mut HashMap<u64, u64>) {
        for child in &node.children {
            if let Some(size) = sizes.get_mut(&child.id) {
                *size = child.size.max(*size);
            }
            largest(child, sizes);
        }
    }
    fn assign(node: &mut Node, sizes: &mut HashMap<u64, u64>) {
        for child in &mut node.children {
            if let Some(size) = sizes.get_mut(&child.id) {
                child.size = std::mem::take(size);
            }
            assign(child, sizes);
        }
    }
    let mut ids = Vec::new();
    gather(root, &mut ids);
    ids.par_sort_unstable();
    let repeated = ids.windows(2).filter(|w| w[0] == w[1]);
    let mut sizes: HashMap<u64, u64> = repeated.map(|w| (w[0], 0)).collect();
    if !sizes.is_empty() {
        largest(root, &mut sizes);
        assign(root, &mut sizes);
    }
}

impl Node {
    pub fn file(name: impl Into<OsString>, size: u64) -> Node {
        Node {
            name: name.into(),
            size,
            files: 1,
            dir: false,
            id: 0,
            children: Vec::new(),
        }
    }

    pub fn folder(name: impl Into<OsString>, children: Vec<Node>) -> Node {
        let mut node = Node {
            dir: true,
            children,
            ..Node::file(name, 0)
        };
        node.total();
        node
    }

    fn total(&mut self) {
        self.size = self.children.iter().map(|c| c.size).sum();
        self.files = self.children.iter().map(|c| c.files).sum();
        self.children.sort_by_key(|c| Reverse(c.size));
    }

    /// Works out every folder's totals again and sorts what is inside it.
    fn tally(&mut self) {
        if self.dir {
            self.children.par_iter_mut().for_each(Node::tally);
            self.total();
        }
    }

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

    /// Swaps in a fresh copy of each item, or drops it if there is none. No item
    /// may be inside another. Positions in the tree mean something else afterwards.
    pub fn apply(&mut self, mut changes: Vec<(At, Option<Node>)>) {
        // Last first, so dropping one does not move the next.
        changes.sort_by(|a, b| b.0.cmp(&a.0));
        for (at, fresh) in changes {
            let Some((&i, parents)) = at.split_last() else {
                continue;
            };
            let parent = parents
                .iter()
                .try_fold(&mut *self, |n, &p| n.children.get_mut(p));
            let Some(siblings) = parent.map(|p| &mut p.children).filter(|c| i < c.len()) else {
                continue;
            };
            match fresh {
                Some(node) => siblings[i] = node,
                None => drop(siblings.remove(i)),
            }
        }
        self.tally();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Sandbox;

    const MB: u64 = 1 << 20;

    fn scan_all(dir: &Path) -> Node {
        scan(dir, "root".into(), &Progress::default())
    }

    #[test]
    fn totals_order_and_changes() {
        let dir = Sandbox::new("scan");
        dir.file("small.bin", MB as usize);
        dir.file("sub/big.bin", 3 * MB as usize);
        dir.file("sub/other.bin", 2 * MB as usize);

        let mut root = scan_all(&dir);
        assert_eq!((root.size, root.files), (6 * MB, 3));
        assert_eq!(root.children[0].name, "sub");
        assert_eq!(root.path(&dir, &[0, 0]), dir.join("sub").join("big.bin"));

        // Dropping both items in one folder must not mix up their positions.
        root.apply(vec![(vec![0, 0], None), (vec![0, 1], None)]);
        assert_eq!((root.size, root.files), (MB, 1));
        assert_eq!(root.children[0].name, "small.bin");

        let fresh = Node::folder("sub", vec![Node::file("new", 9 * MB)]);
        root.apply(vec![(vec![1], Some(fresh)), (vec![7, 7], None)]);
        assert_eq!((root.size, root.files), (10 * MB, 2));
        assert_eq!(root.children[0].name, "sub");
    }

    #[test]
    fn hard_links_count_once() {
        let dir = Sandbox::new("links");
        dir.file("a/one.bin", MB as usize);
        std::fs::create_dir(dir.join("b")).unwrap();
        for name in ["two.bin", "three.bin"] {
            std::fs::hard_link(dir.join("a/one.bin"), dir.join("b").join(name)).unwrap();
        }
        let root = scan_all(&dir);
        assert_eq!((root.size, root.files), (MB, 3));
        assert_eq!(root.children[0].name, "a", "the first name gets the size");
    }

    /// Shrinks a file the way `compact` does with these options.
    fn compacted(options: &[&str]) -> u64 {
        let dir = Sandbox::new(&format!("compact-{}", options.len()));
        let file = dir.file("a.bin", 4 * MB as usize);
        let ran = std::process::Command::new("compact")
            .args(options)
            .arg(&file)
            .output();
        assert!(ran.unwrap().status.success());
        scan_all(&dir).size
    }

    #[test]
    fn compressed_files_count_what_they_take() {
        for options in [&["/c"][..], &["/c", "/exe:lzx"][..]] {
            let size = compacted(options);
            assert!((1..MB).contains(&size), "{options:?}: {size}");
        }
    }

    #[test]
    fn junctions_are_not_followed() {
        let dir = Sandbox::new("scan-junction");
        dir.file("real/file.bin", MB as usize);
        dir.junction("way-in", "real");
        let root = scan_all(&dir);
        assert_eq!((root.size, root.files), (MB, 1));
        assert_eq!(root.children.len(), 1);
    }

    #[test]
    fn unreadable_folders_are_counted() {
        let progress = Progress::default();
        scan(Path::new(r"C:\no\such\folder"), "x".into(), &progress);
        assert_eq!(progress.errors.load(Relaxed), 1);
    }

    /// Prints what a folder named in MOSAIC_FOLDER looks like to the scanner.
    #[test]
    #[ignore]
    fn show_folder() {
        let path = PathBuf::from(std::env::var_os("MOSAIC_FOLDER").unwrap());
        let start = std::time::Instant::now();
        let root = scan_all(&path);
        println!(
            "{} bytes, {} files, {:?}",
            root.size,
            root.files,
            start.elapsed()
        );
        for c in root.children.iter().take(20) {
            println!("  {:>14}  {}", c.size, c.name.to_string_lossy());
        }
    }
}
