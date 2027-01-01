//! Selecting rows the way File Explorer does: click, Ctrl, Shift and drag.

use crate::scan::Node;
use std::collections::BTreeSet;

/// Child indices from the scanned root.
pub type At = Vec<usize>;

#[derive(Default)]
pub struct Selection {
    pub picked: BTreeSet<At>,
    /// Where a Shift-click or drag range starts.
    anchor: Option<At>,
    /// What was already picked when a Ctrl-drag began.
    base: BTreeSet<At>,
    pub dragging: bool,
    /// The row the keyboard moves from.
    pub cursor: Option<At>,
}

/// The rows between two entries, both included. Empty if either is not shown.
fn range(rows: &[At], a: &At, b: &At) -> Vec<At> {
    let find = |x: &At| rows.iter().position(|r| r == x);
    match (find(a), find(b)) {
        (Some(i), Some(j)) => rows[i.min(j)..=i.max(j)].to_vec(),
        _ => Vec::new(),
    }
}

impl Selection {
    pub fn click(&mut self, rows: &[At], at: &At, ctrl: bool, shift: bool) {
        self.cursor = Some(at.clone());
        let span = match (&self.anchor, shift) {
            (Some(anchor), true) => range(rows, anchor, at),
            _ => Vec::new(),
        };
        if !span.is_empty() {
            if !ctrl {
                self.picked.clear();
            }
            self.picked.extend(span);
            return;
        }
        if ctrl {
            if !self.picked.remove(at) {
                self.picked.insert(at.clone());
            }
        } else {
            self.picked = BTreeSet::from([at.clone()]);
        }
        self.anchor = Some(at.clone());
    }

    pub fn start_drag(&mut self, at: &At, ctrl: bool) {
        self.base = if ctrl {
            self.picked.clone()
        } else {
            BTreeSet::new()
        };
        self.anchor = Some(at.clone());
        self.cursor = Some(at.clone());
        self.dragging = true;
        self.picked = self.base.clone();
        self.picked.insert(at.clone());
    }

    pub fn drag_to(&mut self, rows: &[At], at: &At) {
        let Some(anchor) = &self.anchor else { return };
        let span = range(rows, anchor, at);
        if !span.is_empty() {
            self.picked = self.base.clone();
            self.picked.extend(span);
        }
    }

    /// The one selected item, if exactly one is.
    pub fn single(&self) -> Option<&At> {
        self.picked.first().filter(|_| self.picked.len() == 1)
    }

    /// Forgets anything hidden by closing this folder.
    pub fn close(&mut self, folder: &At) {
        self.picked
            .retain(|p| p == folder || !p.starts_with(folder));
    }

    /// What is selected, leaving out anything inside a selected folder.
    pub fn tops(&self) -> Vec<&At> {
        let mut tops: Vec<&At> = Vec::new();
        // Sorted order puts every folder directly before what is inside it.
        for at in &self.picked {
            if !tops.last().is_some_and(|folder| at.starts_with(folder)) {
                tops.push(at);
            }
        }
        tops
    }

    /// (bytes, files) selected. Something inside a selected folder counts once.
    pub fn total(&self, root: &Node) -> (u64, u64) {
        let tops = self.tops();
        let nodes = tops.iter().filter_map(|at| root.get(at));
        nodes.fold((0, 0), |sum, n| (sum.0 + n.size, sum.1 + n.files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<At> {
        vec![vec![], vec![0], vec![0, 0], vec![1], vec![2]]
    }

    fn picked(s: &Selection) -> Vec<At> {
        s.picked.iter().cloned().collect()
    }

    #[test]
    fn click_ctrl_shift_and_drag() {
        let (rows, mut s) = (rows(), Selection::default());
        s.click(&rows, &vec![0], false, false);
        s.click(&rows, &vec![2], true, false);
        assert_eq!(picked(&s), [vec![0], vec![2]]);
        s.click(&rows, &vec![2], true, false);
        assert_eq!(picked(&s), [vec![0]]);
        s.click(&rows, &vec![0], false, false);
        s.click(&rows, &vec![1], false, true);
        assert_eq!(picked(&s), [vec![0], vec![0, 0], vec![1]]);
        // Dragging upwards, then back, shrinks the range again.
        s.start_drag(&vec![2], false);
        s.drag_to(&rows, &vec![0, 0]);
        assert_eq!(picked(&s), [vec![0, 0], vec![1], vec![2]]);
        s.drag_to(&rows, &vec![1]);
        assert_eq!(picked(&s), [vec![1], vec![2]]);
        // Ctrl-drag keeps what was there.
        s.click(&rows, &vec![0], false, false);
        s.start_drag(&vec![1], true);
        s.drag_to(&rows, &vec![2]);
        assert_eq!(picked(&s), [vec![0], vec![1], vec![2]]);
    }

    #[test]
    fn nested_items_count_once() {
        let root = Node::folder(
            "x",
            vec![
                Node::folder("big", vec![Node::file("inside", 10)]),
                Node::file("small", 5),
            ],
        );
        let mut s = Selection {
            picked: BTreeSet::from([vec![0], vec![0, 0], vec![1]]),
            ..Default::default()
        };
        assert_eq!(s.tops(), [&vec![0], &vec![1]]);
        assert_eq!(s.total(&root).0, 15);
        s.picked.insert(vec![]);
        assert_eq!(s.total(&root).0, 15);
    }
}
