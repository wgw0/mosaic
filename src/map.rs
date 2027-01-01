//! Drawing a folder as nested blocks.
//!
//! Only folders with room for a title get a frame, so a file deep inside many
//! folders still fills its share of the map.

use crate::kinds::{human, kind, TYPES};
use crate::scan::Node;
use crate::selection::At;
use crate::treemap;
use eframe::egui::{self, vec2, Align2, Color32, CornerRadius, FontId, Pos2, Rect};
use std::path::Path;

/// Room a folder's title takes above what is inside it.
const TITLE: f32 = 16.0;
/// Folders nested deeper than this need more space before they get a title.
const SHALLOW: usize = 3;

struct Block {
    rect: Rect,
    color: Color32,
    title: Option<String>,
}

/// Draws what is inside `node`. Returns the smallest item under the pointer.
pub fn draw(
    painter: &egui::Painter,
    node: &Node,
    at: &At,
    area: Rect,
    pointer: Option<Pos2>,
) -> Option<(At, Rect)> {
    let mut layout = Layout {
        pointer,
        ..Default::default()
    };
    layout.inside(node, area, &mut at.clone(), 0);
    for block in layout.blocks {
        painter.rect_filled(block.rect, CornerRadius::ZERO, block.color);
        if let Some(title) = block.title {
            let clip = block.rect.intersect(painter.clip_rect());
            painter.with_clip_rect(clip).text(
                block.rect.min + vec2(4.0, 2.0),
                Align2::LEFT_TOP,
                title,
                FontId::proportional(12.0),
                Color32::WHITE,
            );
        }
    }
    layout.hit
}

/// The folder inside this one, if it holds practically everything. The map shows
/// the two as one, and zooming passes through.
pub fn only_folder(node: &Node) -> Option<&Node> {
    let biggest = node.children.first().filter(|c| c.dir && c.size > 0)?;
    let others = node.size.saturating_sub(biggest.size);
    (others <= node.size / 1000).then_some(biggest)
}

/// The colour of the largest file, looking in the largest folder each time.
fn main_color(mut node: &Node) -> Color32 {
    while let (true, Some(biggest)) = (node.dir, node.children.first()) {
        node = biggest;
    }
    TYPES[kind(Path::new(&node.name))].1
}

#[derive(Default)]
struct Layout {
    /// In drawing order, so a folder comes before what is on top of it.
    blocks: Vec<Block>,
    pointer: Option<Pos2>,
    hit: Option<(At, Rect)>,
}

impl Layout {
    fn add(&mut self, rect: Rect, color: Color32, title: Option<String>) {
        self.blocks.push(Block { rect, color, title });
    }

    fn inside(&mut self, node: &Node, area: Rect, at: &mut At, depth: usize) {
        // Items too small to see are drawn as one block, which keeps frames cheap.
        let smallest = 9.0 * node.size.max(1) as f64 / (area.area() as f64).max(1.0);
        let sizes = node.children.iter().map(|c| c.size);
        let mut sizes: Vec<u64> = sizes.take_while(|&s| s as f64 >= smallest).collect();
        let count = sizes.len();
        sizes.push(node.size.saturating_sub(sizes.iter().sum()));
        let rects = treemap::layout(&sizes, area);

        for (i, (child, &rect)) in node.children.iter().zip(&rects).take(count).enumerate() {
            at.push(i);
            self.item(child, rect, at, depth);
            at.pop();
        }
        if let (Some(rest), Some(child)) = (rects.get(count), node.children.get(count)) {
            let rect = rest.shrink(1.0);
            if rect.is_positive() {
                // Dimmer, as it stands for many things rather than one.
                self.add(rect, main_color(child).gamma_multiply(0.5), None);
            }
        }
    }

    fn item(&mut self, node: &Node, rect: Rect, at: &mut At, depth: usize) {
        let inner = rect.shrink(1.0);
        if !inner.is_positive() {
            self.point_at(at, rect);
            return;
        }
        let (width, height) = (inner.width(), inner.height());
        if !node.dir {
            self.point_at(at, rect);
            let title = (width > 70.0 && height > 34.0).then(|| title(node, node));
            self.add(inner, main_color(node), title);
            return;
        }

        // Folders that only lead to another folder share one frame.
        let (mut last, outside) = (node, at.len());
        while let Some(next) = only_folder(last) {
            last = next;
            at.push(0);
        }
        self.point_at(at, rect);
        let roomy = match depth < SHALLOW {
            true => width > 60.0 && height > 34.0,
            false => width > 140.0 && height > 80.0,
        };
        if roomy {
            let shade = Color32::from_gray(30 + (depth as u8).min(6) * 7);
            self.add(inner, shade, Some(title(node, last)));
            let mut body = inner.shrink(2.0);
            body.min.y += TITLE;
            self.inside(last, body, at, depth + 1);
        } else if width > 4.0 && height > 4.0 {
            // `rect`, not `inner`, as each item inside leaves its own gap.
            self.inside(last, rect, at, depth + 1);
        } else {
            self.add(inner, main_color(last), None);
        }
        at.truncate(outside);
    }

    fn point_at(&mut self, at: &At, rect: Rect) {
        if self.pointer.is_some_and(|p| rect.contains(p)) {
            self.hit = Some((at.clone(), rect));
        }
    }
}

/// The name and size of an item, or of a run of folders drawn as one.
fn title(first: &Node, last: &Node) -> String {
    let (name, size) = (first.name.to_string_lossy(), human(first.size));
    if std::ptr::eq(first, last) {
        return format!("{name}  {size}");
    }
    let direct = first
        .children
        .first()
        .is_some_and(|c| std::ptr::eq(c, last));
    let between = if direct { "\\" } else { "\\...\\" };
    format!("{name}{between}{}  {size}", last.name.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    const MB: u64 = 1 << 20;

    fn area(width: f32, height: f32) -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(width, height))
    }

    fn layout(root: &Node, area: Rect, pointer: Option<Pos2>) -> Layout {
        let mut layout = Layout {
            pointer,
            ..Default::default()
        };
        layout.inside(root, area, &mut vec![], 0);
        layout
    }

    fn is_grey(color: Color32) -> bool {
        color.r() == color.g() && color.g() == color.b()
    }

    /// `node` inside this many folders, named f0 on the outside.
    fn buried(node: Node, levels: usize) -> Node {
        let names = (0..levels).rev();
        names.fold(node, |n, i| Node::folder(format!("f{i}"), vec![n]))
    }

    #[test]
    fn a_deep_file_fills_its_space_under_one_title() {
        let root = Node::folder("x", vec![buried(Node::file("big.pak", 500 * MB), 9)]);
        let blocks = layout(&root, area(400.0, 300.0), None).blocks;
        let titles: Vec<_> = blocks.iter().filter_map(|b| b.title.as_deref()).collect();
        assert_eq!(titles, [r"f0\...\f8  500 MB", "big.pak  500 MB"]);
        let file = blocks.last().unwrap().rect;
        assert!(file.width() > 390.0 && file.height() > 270.0, "{file:?}");
    }

    #[test]
    fn pointing_at_a_shared_frame_picks_the_innermost_folder() {
        let root = Node::folder("x", vec![buried(Node::file("big.pak", 500 * MB), 3)]);
        let hit = |p| layout(&root, area(400.0, 300.0), Some(p)).hit.unwrap().0;
        assert_eq!(hit(pos2(200.0, 8.0)), [0, 0, 0], "the title");
        assert_eq!(hit(pos2(200.0, 200.0)), [0, 0, 0, 0], "the file");
    }

    #[test]
    fn folders_with_company_keep_their_own_frame() {
        let pair = vec![Node::file("a.pak", 10 * MB), Node::file("b.pak", 9 * MB)];
        let mixed = vec![Node::folder("inner", pair), Node::file("c.mp4", 5 * MB)];
        let root = Node::folder("x", vec![Node::folder("outer", mixed)]);
        let blocks = layout(&root, area(600.0, 400.0), None).blocks;
        let titles: Vec<_> = blocks.iter().filter_map(|b| b.title.as_deref()).collect();
        assert!(titles.contains(&"outer  24.0 MB"));
        assert!(titles.contains(&"inner  19.0 MB"));
    }

    #[test]
    fn small_folders_are_coloured_and_never_blank() {
        let small = |i: u64| {
            let files = (1..200).map(|f| Node::file(format!("{f}.mp4"), i * 1000 + f));
            buried(Node::folder("many", files.collect()), 6)
        };
        let root = Node::folder("x", (1..60).map(small).collect());
        let blocks = layout(&root, area(300.0, 200.0), None).blocks;
        assert!(blocks.len() > 59);
        for b in blocks.iter().filter(|b| is_grey(b.color)) {
            assert!(b.title.is_some(), "blank grey block at {:?}", b.rect);
        }
    }
}
