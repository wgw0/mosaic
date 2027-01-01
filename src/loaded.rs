//! A finished scan, the lists worked out from it, and searching it.

use crate::kinds::{kind, TYPES};
use crate::scan::Node;
use crate::selection::At;
use crate::system;
use crate::task::Task;
use eframe::egui::Context;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::task::Poll;

/// The most rows in the largest files and search lists.
const LIMIT: usize = 500;

pub struct Loaded {
    pub path: PathBuf,
    /// Shared only with a running `Search`.
    pub root: Arc<Node>,
    pub largest: Vec<At>,
    /// (bytes, files) for each of `TYPES`.
    pub types: [(u64, u64); TYPES.len()],
    pub errors: u64,
    pub seconds: f32,
    pub space: Option<(u64, u64)>,
}

impl Loaded {
    pub fn new(path: PathBuf, root: Node, errors: u64) -> Loaded {
        let mut loaded = Loaded {
            path,
            root: Arc::new(root),
            largest: Vec::new(),
            types: Default::default(),
            errors,
            seconds: 0.0,
            space: None,
        };
        loaded.index();
        loaded
    }

    fn index(&mut self) {
        let mut types = [(0, 0); TYPES.len()];
        let mut top = Top::default();
        walk(&self.root, &mut Vec::new(), &mut |n, at| {
            if !n.dir {
                let t = &mut types[kind(Path::new(&n.name))];
                t.0 += n.size;
                t.1 += 1;
                top.offer(n.size, at);
            }
            true
        });
        self.largest = top.finish();
        self.types = types;
        self.space = system::drive_space(&self.path);
    }

    /// Brings the tree up to date. Drop any `Search` first, as it shares the tree.
    pub fn apply(&mut self, changes: Vec<(At, Option<Node>)>) {
        if let Some(root) = Arc::get_mut(&mut self.root) {
            root.apply(changes);
            self.index();
        }
    }

    pub fn path_of(&self, at: &[usize]) -> PathBuf {
        self.root.path(&self.path, at)
    }
}

/// Keeps the largest items offered, copying as few positions as it can.
#[derive(Default)]
struct Top(BinaryHeap<Reverse<(u64, At)>>);

impl Top {
    fn offer(&mut self, size: u64, at: &At) {
        if self.0.len() == LIMIT {
            if self.0.peek().is_some_and(|least| size <= least.0 .0) {
                return;
            }
            self.0.pop();
        }
        self.0.push(Reverse((size, at.clone())));
    }

    fn finish(self) -> Vec<At> {
        let sorted = self.0.into_sorted_vec();
        sorted.into_iter().map(|Reverse((_, at))| at).collect()
    }
}

/// Visits everything below `node` until `visit` returns false.
fn walk(node: &Node, at: &mut At, visit: &mut impl FnMut(&Node, &At) -> bool) -> bool {
    for (i, child) in node.children.iter().enumerate() {
        at.push(i);
        let go_on = visit(child, at) && walk(child, at, visit);
        at.pop();
        if !go_on {
            return false;
        }
    }
    true
}

/// A search by name on its own thread. Dropping it stops it and lets go of the tree.
pub struct Search {
    cancel: Arc<AtomicBool>,
    task: Option<Task<Vec<At>>>,
}

impl Search {
    pub fn start(ctx: &Context, root: &Arc<Node>, query: &str) -> Search {
        let needle = query.trim().to_lowercase();
        let cancel = Arc::new(AtomicBool::new(false));
        let (stop, tree) = (cancel.clone(), root.clone());
        let task = Task::start(ctx, move || {
            let mut top = Top::default();
            walk(&tree, &mut Vec::new(), &mut |n, at| {
                if n.name.to_string_lossy().to_lowercase().contains(&needle) {
                    top.offer(n.size, at);
                }
                !stop.load(Relaxed)
            });
            top.finish()
        });
        Search {
            cancel,
            task: Some(task),
        }
    }

    /// The matches, once, when it has finished.
    pub fn poll(&mut self) -> Option<Vec<At>> {
        match self.task.as_ref()?.poll() {
            Poll::Ready(found) => {
                self.task = None;
                Some(found.unwrap_or_default())
            }
            Poll::Pending => None,
        }
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
        if let Some(task) = self.task.take() {
            // Quick, as it checks `cancel` at every item.
            task.abandon();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded() -> Loaded {
        let many = (0..600).map(|i| Node::file(format!("Clip {i}.MP4"), i));
        let root = Node::folder(
            "x",
            vec![
                Node::folder("videos", many.collect()),
                Node::file("notes.txt", 5000),
            ],
        );
        Loaded::new("C:\\x".into(), root, 0)
    }

    #[test]
    fn lists_the_largest_first() {
        let l = loaded();
        assert_eq!(l.largest.len(), LIMIT);
        assert_eq!(l.path_of(&l.largest[0]), Path::new("C:\\x\\notes.txt"));
        assert_eq!(
            l.path_of(&l.largest[1]),
            Path::new("C:\\x\\videos\\Clip 599.MP4")
        );
        assert_eq!(l.types[kind(Path::new("a.mp4"))].1, 600);
    }

    #[test]
    fn searching_finds_names_and_frees_the_tree() {
        let mut l = loaded();
        let mut search = Search::start(&Context::default(), &l.root, " clip 599 ");
        let found = loop {
            if let Some(found) = search.poll() {
                break found;
            }
            std::thread::yield_now();
        };
        assert_eq!(found.len(), 1);
        assert!(l.path_of(&found[0]).ends_with("Clip 599.MP4"));

        // Dropped while it may still be running, it must not hold the tree.
        drop(Search::start(&Context::default(), &l.root, "clip"));
        let notes = l.largest[0].clone();
        l.apply(vec![(notes, None)]);
        assert_eq!(l.root.files, 600);
    }
}
