//! Drawing a folder as nested blocks.

use crate::kinds::{human, kind, TYPES};
use crate::scan::Node;
use crate::selection::At;
use crate::treemap;
use eframe::egui::{self, vec2, Align2, Color32, CornerRadius, FontId, Pos2, Rect};
use std::path::Path;

/// Draws the children of `node` into `area`, recursing while there is room.
/// `hit` becomes the smallest block under the pointer.
pub fn draw(
    painter: &egui::Painter,
    node: &Node,
    area: Rect,
    at: &mut At,
    depth: usize,
    pointer: Option<Pos2>,
    hit: &mut Option<(At, Rect)>,
) {
    // Too-small items are left as background, which keeps each frame cheap.
    let smallest = 9.0 * node.size.max(1) as f64 / (area.area() as f64).max(1.0);
    let sizes: Vec<u64> = node
        .children
        .iter()
        .map(|c| c.size)
        .take_while(|&s| s as f64 >= smallest)
        .collect();
    let shown: u64 = sizes.iter().sum();
    let mut all = sizes.clone();
    all.push(node.size.saturating_sub(shown));
    let rects = treemap::layout(&all, area);

    for (i, (child, rect)) in node
        .children
        .iter()
        .zip(rects)
        .take(sizes.len())
        .enumerate()
    {
        at.push(i);
        if pointer.is_some_and(|p| rect.contains(p)) {
            *hit = Some((at.clone(), rect));
        }
        let inner = rect.shrink(1.0);
        if inner.is_positive() {
            let titled = inner.width() > 60.0 && inner.height() > 34.0 && depth < 3;
            if child.dir {
                let shade = 30 + (depth as u8).min(6) * 7;
                painter.rect_filled(inner, CornerRadius::ZERO, Color32::from_gray(shade));
                let mut body = inner.shrink(2.0);
                if titled {
                    label(painter, inner, child);
                    body.min.y += 16.0;
                }
                if body.width() > 4.0 && body.height() > 4.0 {
                    draw(painter, child, body, at, depth + 1, pointer, hit);
                }
            } else {
                let color = TYPES[kind(Path::new(&child.name))].1;
                painter.rect_filled(inner, CornerRadius::ZERO, color);
                if inner.width() > 70.0 && inner.height() > 34.0 {
                    label(painter, inner, child);
                }
            }
        }
        at.pop();
    }
}

fn label(painter: &egui::Painter, rect: Rect, node: &Node) {
    painter
        .with_clip_rect(rect.intersect(painter.clip_rect()))
        .text(
            rect.min + vec2(4.0, 2.0),
            Align2::LEFT_TOP,
            format!("{}  {}", node.name.to_string_lossy(), human(node.size)),
            FontId::proportional(12.0),
            Color32::WHITE,
        );
}
