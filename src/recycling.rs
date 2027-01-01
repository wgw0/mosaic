//! Moving items to the Recycle Bin, then finding out what really went.

use crate::scan::{self, Node, Progress};
use crate::selection::At;
use std::io;
use std::path::PathBuf;

/// `system::recycle`, or a stand-in for tests.
pub type Recycler = fn(&[PathBuf]) -> Result<(), String>;

pub struct Outcome {
    /// For `Loaded::apply`: None for what has gone, or a fresh look at what is left.
    pub changes: Vec<(At, Option<Node>)>,
    pub message: String,
}

pub fn run(items: Vec<(At, PathBuf)>, recycler: Recycler) -> Outcome {
    let paths: Vec<PathBuf> = items.iter().map(|i| i.1.clone()).collect();
    let result = recycler(&paths);

    // Windows can stop half way, so believe the drive and not the answer.
    let mut changes = Vec::new();
    let mut gone = Vec::new();
    for (at, path) in items {
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                changes.push((at, None));
                gone.push(path);
            }
            // Part of a folder may have gone.
            Ok(m) if m.is_dir() => {
                let name = path.file_name().unwrap_or_default().to_owned();
                let progress = Progress::default();
                let fresh = rayon::scope(|_| scan::scan(&path, name, &progress));
                changes.push((at, Some(fresh)));
            }
            _ => {}
        }
    }

    let mut message = match (gone.as_slice(), paths.len()) {
        ([], _) => String::new(),
        ([one], 1) => format!("Deleted {}", one.display()),
        (all, total) if all.len() == total => format!("Deleted {total} items."),
        (some, total) => format!("Deleted {} of {total} items.", some.len()),
    };
    if gone.len() < paths.len() {
        let why = result
            .err()
            .unwrap_or("Windows left something behind.".into());
        message = format!("{message} {why}").trim().into();
    }
    Outcome { changes, message }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Sandbox;
    use std::fs;

    #[test]
    fn reports_what_really_happened() {
        let dir = Sandbox::new("recycling");
        let items = || {
            vec![
                (vec![0], dir.file("folder/a.bin", 4 << 20)),
                (vec![1], dir.file("b.bin", 1)),
            ]
        };
        let all = run(items(), |paths| {
            paths.iter().for_each(|p| fs::remove_file(p).unwrap());
            Ok(())
        });
        assert_eq!(all.message, "Deleted 2 items.");
        assert!(all.changes.iter().all(|c| c.1.is_none()));

        let some = run(items(), |paths| {
            fs::remove_file(&paths[1]).unwrap();
            Err("Cancelled.".into())
        });
        assert_eq!(some.message, "Deleted 1 of 2 items. Cancelled.");
        assert_eq!(some.changes.len(), 1);

        let none = run(items(), |_| Err("Cancelled.".into()));
        assert_eq!(none.message, "Cancelled.");
        assert!(none.changes.is_empty());
    }

    #[test]
    fn looks_again_at_a_half_deleted_folder() {
        let dir = Sandbox::new("half");
        dir.file("folder/a.bin", 4 << 20);
        dir.file("folder/b.bin", 1 << 20);
        let outcome = run(vec![(vec![3], dir.join("folder"))], |paths| {
            fs::remove_file(paths[0].join("a.bin")).unwrap();
            Err("Cancelled.".into())
        });
        let (at, fresh) = &outcome.changes[0];
        assert_eq!(at, &vec![3]);
        let fresh = fresh.as_ref().unwrap();
        assert_eq!((fresh.size, fresh.files), (1 << 20, 1));
        assert_eq!(fresh.name, "folder");
    }
}
