//! Squarified treemap layout.

use eframe::egui::{pos2, vec2, Rect};

/// Worst aspect ratio of a row of areas laid along a side of the given length.
fn worst(sum: f32, min: f32, max: f32, side: f32) -> f32 {
    let (s2, w2) = (sum * sum, side * side);
    (w2 * max / s2).max(s2 / (w2 * min))
}

/// One rectangle per size, in order. `sizes` must be sorted largest first.
/// Zero sizes get no rectangle, so the result can be shorter than the input.
pub fn layout(sizes: &[u64], mut area: Rect) -> Vec<Rect> {
    let total: f64 = sizes.iter().map(|&s| s as f64).sum();
    let mut out = Vec::new();
    if total <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return out;
    }
    let scale = (area.width() * area.height()) as f64 / total;
    let areas: Vec<f32> = sizes
        .iter()
        .take_while(|&&s| s > 0)
        .map(|&s| (s as f64 * scale) as f32)
        .collect();

    let mut start = 0;
    while start < areas.len() {
        let side = area.width().min(area.height()).max(f32::EPSILON);
        let max = areas[start];
        let (mut end, mut sum) = (start + 1, max);
        while end < areas.len() {
            let next = areas[end];
            if worst(sum + next, next, max, side) > worst(sum, areas[end - 1], max, side) {
                break;
            }
            sum += next;
            end += 1;
        }

        let thickness = sum / side;
        let wide = area.width() >= area.height();
        let mut along = if wide { area.top() } else { area.left() };
        for &a in &areas[start..end] {
            let length = a / thickness.max(f32::EPSILON);
            out.push(if wide {
                Rect::from_min_size(pos2(area.left(), along), vec2(thickness, length))
            } else {
                Rect::from_min_size(pos2(along, area.top()), vec2(length, thickness))
            });
            along += length;
        }
        if wide {
            area.min.x += thickness;
        } else {
            area.min.y += thickness;
        }
        start = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_are_proportional_and_inside() {
        let space = Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 400.0));
        let sizes = [60, 60, 40, 30, 20, 20, 10, 0];
        let rects = layout(&sizes, space);
        assert_eq!(rects.len(), 7);
        for (r, s) in rects.iter().zip(sizes) {
            assert!((r.area() - s as f32 * 1000.0).abs() < 1.0);
            assert!(space.expand(0.5).contains_rect(*r));
        }
    }

    #[test]
    fn nothing_to_draw() {
        let space = Rect::from_min_size(pos2(0.0, 0.0), vec2(10.0, 10.0));
        assert!(layout(&[], space).is_empty());
        assert!(layout(&[0, 0], space).is_empty());
    }
}
