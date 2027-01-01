//! The folder tree and the other lists of files: drawing rows, and selecting them
//! with the mouse or the keyboard.

use crate::kinds::{human, kind, TYPES};
use crate::loaded::Loaded;
use crate::scan::Node;
use crate::selection::{At, Selection};
use eframe::egui::{
    self,
    containers::scroll_area::{DragScroll, ScrollSource},
    pos2, vec2, Align2, Color32, CornerRadius, EventFilter, FontId, Key, Modifiers, Pos2, Rect,
    Role, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo,
};
use std::collections::HashSet;
use std::path::Path;

pub const ROW: f32 = 24.0;

pub struct List<'a> {
    pub id: &'a str,
    pub loaded: &'a Loaded,
    pub rows: &'a [At],
    /// The open folders, if this is a tree rather than a flat list.
    pub open: Option<&'a HashSet<At>>,
    /// A row to scroll to.
    pub reveal: Option<&'a At>,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    /// Open or close a folder.
    Toggle(At),
    /// Delete what is selected, once confirmed.
    Delete,
}

/// The rows of a tree, given which folders are open.
pub fn visible(node: &Node, at: &mut At, open: &HashSet<At>, out: &mut Vec<At>) {
    out.push(at.clone());
    if open.contains(at) {
        for (i, child) in node.children.iter().enumerate() {
            at.push(i);
            visible(child, at, open, out);
            at.pop();
        }
    }
}

/// Column titles lined up with the rows of a `List`.
pub fn header(ui: &mut Ui, name: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let font = FontId::proportional(13.0);
    let color = ui.visuals().weak_text_color();
    for (x, align, text) in [
        (r.left() + 6.0, Align2::LEFT_CENTER, name),
        (r.right() - 72.0, Align2::RIGHT_CENTER, "Size"),
        (r.right() - 8.0, Align2::RIGHT_CENTER, "Share"),
    ] {
        let at = pos2(x, r.center().y);
        ui.painter().text(at, align, text, font.clone(), color);
    }
    let line = Stroke::new(1.0_f32, Color32::from_gray(50));
    ui.painter().hline(r.x_range(), r.bottom(), line);
}

impl List<'_> {
    fn is_open(&self, at: &At) -> bool {
        self.open.is_some_and(|open| open.contains(at))
    }

    /// A folder in a tree, so something to open and close.
    fn is_branch(&self, at: &At) -> bool {
        self.open.is_some() && self.loaded.root.get(at).is_some_and(|n| n.dir)
    }

    fn name(&self, at: &At, node: &Node) -> String {
        if self.open.is_some() {
            node.name.to_string_lossy().into_owned()
        } else {
            self.loaded.path_of(at).display().to_string()
        }
    }

    /// Draws only the rows on screen and handles selecting them.
    pub fn show(&self, ui: &mut Ui, selection: &mut Selection) -> Option<Action> {
        let mut action = None;
        let (ctrl, shift, down, pointer) = ui.input(|i| {
            (
                i.modifiers.command,
                i.modifiers.shift,
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
            )
        });
        if !down {
            selection.dragging = false;
        }

        // The whole list takes the keyboard as one thing, as in File Explorer.
        let area = ui.available_rect_before_wrap();
        let focus = ui.make_persistent_id((self.id, "keyboard"));
        let keys = ui.interact(area, focus, Sense::focusable_noninteractive());
        keys.widget_info(|| {
            let current = selection.cursor.as_ref();
            let row = current.and_then(|at| Some(self.describe(at, self.loaded.root.get(at)?)));
            let text = row.unwrap_or("Files. Use the arrow keys to choose one.".into());
            WidgetInfo::labeled(Role::ListBox, ui.is_enabled(), text)
        });
        let mut scroll_to = None;
        if keys.has_focus() {
            let filter = EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(focus, filter));
            let page = (area.height() / ROW) as usize;
            (action, scroll_to) = self.keyboard(ui, selection, page);
            let outline = Stroke::new(1.0_f32, Color32::from_rgb(90, 150, 210));
            ui.painter()
                .rect_stroke(area, CornerRadius::ZERO, outline, StrokeKind::Inside);
        }

        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(self.id)
            .auto_shrink(false)
            // Dragging selects here, so it must not scroll.
            .scroll_source(ScrollSource {
                drag: DragScroll::Never,
                ..Default::default()
            });
        let step = ROW + ui.spacing().item_spacing.y;
        let revealed = |at| self.rows.iter().position(|r| r == at);
        if let Some(i) = self.reveal.and_then(revealed) {
            // Puts the row in the middle of the list.
            let top = i as f32 * step - ui.available_height() / 2.0;
            scroll = scroll.vertical_scroll_offset(top.max(0.0));
            keys.request_focus();
        }
        scroll.show_rows(ui, ROW, self.rows.len(), |ui, range| {
            if let Some(i) = scroll_to {
                let top = ui.max_rect().top() + (i as f32 - range.start as f32) * step;
                let row = Rect::from_min_size(pos2(area.left(), top), vec2(1.0, ROW));
                ui.scroll_to_rect(row, None);
            }
            // Dragging past the top or bottom scrolls the list.
            if let (true, Some(p)) = (selection.dragging, pointer) {
                let view = ui.clip_rect();
                let past = (view.top() + ROW - p.y).max(0.0) - (p.y - view.bottom() + ROW).max(0.0);
                if past != 0.0 {
                    ui.scroll_with_delta(vec2(0.0, past.clamp(-ROW, ROW) * 0.5));
                    ui.ctx().request_repaint();
                }
            }
            for at in &self.rows[range] {
                let Some(node) = self.loaded.root.get(at) else {
                    continue;
                };
                let sense = Sense::CLICK | Sense::DRAG;
                let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), sense);
                if response.drag_started_by(egui::PointerButton::Primary) {
                    selection.start_drag(at, ctrl);
                }
                // Rows are matched by height, so the drag may stray sideways.
                if selection.dragging && pointer.is_some_and(|p| r.y_range().contains(p.y)) {
                    selection.drag_to(self.rows, at);
                }
                let picked = selection.picked.contains(at);
                response.widget_info(|| {
                    let text = self.describe(at, node);
                    WidgetInfo::selected(Role::ListBoxOption, ui.is_enabled(), picked, text)
                });
                self.draw_row(ui, r, at, node, picked);

                let branch = self.is_branch(at);
                if response.clicked() {
                    keys.request_focus();
                    let on_mark = response
                        .interact_pointer_pos()
                        .is_some_and(|p| p.x < r.left() + self.indent(at) + 24.0);
                    if branch && on_mark {
                        action = Some(Action::Toggle(at.clone()));
                    } else {
                        selection.click(self.rows, at, ctrl, shift);
                    }
                }
                if branch && response.double_clicked() && !ctrl && !shift {
                    action = Some(Action::Toggle(at.clone()));
                }
            }
        });
        action
    }

    /// Arrow keys, Home, End, Page Up and Page Down move; Shift extends. Left,
    /// Right and Enter close and open folders. Returns a row to scroll to as well.
    fn keyboard(
        &self,
        ui: &Ui,
        selection: &mut Selection,
        page: usize,
    ) -> (Option<Action>, Option<usize>) {
        let pressed = |key| {
            ui.input_mut(|i| {
                i.consume_key(Modifiers::SHIFT, key) || i.consume_key(Modifiers::NONE, key)
            })
        };
        let moves = [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::PageUp,
            Key::PageDown,
            Key::Home,
            Key::End,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::Enter,
            Key::Delete,
        ];
        let shift = ui.input(|i| i.modifiers.shift);
        let Some(key) = moves.into_iter().find(|&k| pressed(k)) else {
            return (None, None);
        };
        if key == Key::Delete {
            return (Some(Action::Delete), None);
        }
        let Some(last) = self.rows.len().checked_sub(1) else {
            return (None, None);
        };
        let cursor = selection.cursor.as_ref();
        let Some(now) = cursor.and_then(|at| self.rows.iter().position(|r| r == at)) else {
            // Nothing to move from yet, so start at the top.
            selection.click(self.rows, &self.rows[0], false, false);
            return (None, Some(0));
        };
        let at = &self.rows[now];
        let next = match key {
            Key::ArrowUp => now.saturating_sub(1),
            Key::ArrowDown => now + 1,
            Key::PageUp => now.saturating_sub(page),
            Key::PageDown => now + page,
            Key::Home => 0,
            Key::End => last,
            Key::Enter if self.is_branch(at) => {
                return (Some(Action::Toggle(at.clone())), Some(now));
            }
            Key::ArrowLeft if self.is_branch(at) && self.is_open(at) => {
                return (Some(Action::Toggle(at.clone())), Some(now));
            }
            Key::ArrowRight if self.is_branch(at) && !self.is_open(at) => {
                return (Some(Action::Toggle(at.clone())), Some(now));
            }
            Key::ArrowRight if self.is_branch(at) => now + 1,
            // Out to the folder this is in.
            Key::ArrowLeft if self.open.is_some() => {
                let parent = &at[..at.len().saturating_sub(1)];
                self.rows.iter().position(|r| r == parent).unwrap_or(now)
            }
            _ => now,
        };
        let next = next.min(last);
        selection.click(self.rows, &self.rows[next], false, shift);
        (None, Some(next))
    }

    fn indent(&self, at: &At) -> f32 {
        match self.open {
            Some(_) => at.len() as f32 * 16.0,
            None => 0.0,
        }
    }

    /// How big this is beside the folder it is in, from 0 to 1.
    fn share(&self, at: &At, node: &Node) -> f32 {
        let Some((_, parent)) = at.split_last() else {
            return 1.0;
        };
        let whole = self.loaded.root.get(parent).map_or(1, |p| p.size).max(1);
        node.size as f32 / whole as f32
    }

    /// A row in words, for screen readers.
    fn describe(&self, at: &At, node: &Node) -> String {
        let what = match (node.dir, self.is_branch(at), self.is_open(at)) {
            (true, true, true) => ", open folder",
            (true, true, false) => ", closed folder",
            (true, ..) => ", folder",
            _ => "",
        };
        let share = self.share(at, node) * 100.0;
        let (name, size) = (self.name(at, node), human(node.size));
        format!("{name}{what}, {size}, {share:.1}%")
    }

    fn draw_row(&self, ui: &Ui, r: Rect, at: &At, node: &Node, picked: bool) {
        let painter = ui.painter_at(r);
        if picked {
            painter.rect_filled(r, CornerRadius::ZERO, ui.visuals().selection.bg_fill);
        }
        let share = self.share(at, node);
        let bar = Rect::from_min_size(r.min, vec2(r.width() * 0.5 * share, r.height()));
        let c = match node.dir {
            true => Color32::from_rgb(46, 125, 209),
            false => TYPES[kind(Path::new(&node.name))].1,
        };
        let tint = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 150);
        painter.rect_filled(bar, CornerRadius::ZERO, tint);

        let text = ui.visuals().text_color();
        let font = FontId::proportional(14.0);
        let y = r.center().y;
        let mut left = r.left() + self.indent(at) + 10.0;
        if self.open.is_some() {
            if node.dir {
                draw_arrow(&painter, pos2(left + 2.0, y), self.is_open(at), text);
            }
            left += 12.0;
        }
        let clip = Rect::from_min_max(r.min, pos2(r.right() - 150.0, r.bottom()));
        let clipped = painter.with_clip_rect(clip.intersect(painter.clip_rect()));
        clipped.text(
            pos2(left, y),
            Align2::LEFT_CENTER,
            self.name(at, node),
            font.clone(),
            text,
        );
        for (x, words) in [
            (r.right() - 72.0, human(node.size)),
            (r.right() - 8.0, format!("{:.1}%", share * 100.0)),
        ] {
            painter.text(pos2(x, y), Align2::RIGHT_CENTER, words, font.clone(), text);
        }
    }
}

/// Points down for an open folder and right for a closed one. Drawn as a shape so
/// no icon font is needed.
fn draw_arrow(painter: &egui::Painter, middle: Pos2, open: bool, color: Color32) {
    let corners = match open {
        true => [vec2(-5.0, -3.0), vec2(5.0, -3.0), vec2(0.0, 4.0)],
        false => [vec2(-3.0, -5.0), vec2(4.0, 0.0), vec2(-3.0, 5.0)],
    };
    let points = corners.map(|c| middle + c).to_vec();
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Screen;

    /// A flat list of `count` files, or a tree holding them in one folder.
    struct Fixture {
        loaded: Loaded,
        open: Option<HashSet<At>>,
        selection: Selection,
        reveal: Option<At>,
        screen: Screen,
        last: Option<Action>,
    }

    impl Fixture {
        fn new(count: u64, tree: bool) -> Fixture {
            let files = (0..count).map(|i| Node::file(format!("f{i}"), 1000 - i));
            let folder = Node::folder("folder", files.collect());
            let root = match tree {
                true => Node::folder("x", vec![folder, Node::file("loose", 1)]),
                false => folder,
            };
            let mut fixture = Fixture {
                loaded: Loaded::new("C:\\x".into(), root, 0),
                open: tree.then(|| HashSet::from([vec![]])),
                selection: Selection::default(),
                reveal: None,
                screen: Screen::new(),
                last: None,
            };
            fixture.frame();
            fixture
        }

        fn rows(&self) -> Vec<At> {
            let mut rows = Vec::new();
            match &self.open {
                Some(open) => visible(&self.loaded.root, &mut vec![], open, &mut rows),
                None => {
                    rows = (0..self.loaded.root.children.len())
                        .map(|i| vec![i])
                        .collect()
                }
            }
            rows
        }

        fn frame(&mut self) {
            let mut screen = std::mem::replace(&mut self.screen, Screen::new());
            self.draw(&mut screen);
            self.screen = screen;
        }

        fn draw(&mut self, screen: &mut Screen) {
            let rows = self.rows();
            let reveal = self.reveal.take();
            let mut action = None;
            screen.frame(|ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let list = List {
                        id: "t",
                        loaded: &self.loaded,
                        rows: &rows,
                        open: self.open.as_ref(),
                        reveal: reveal.as_ref(),
                    };
                    action = list.show(ui, &mut self.selection);
                });
            });
            if let (Some(Action::Toggle(at)), Some(open)) = (&action, &mut self.open) {
                if !open.remove(at) {
                    open.insert(at.clone());
                }
            }
            self.last = action.or(self.last.take());
        }

        fn press(&mut self, key: Key) {
            let mut screen = std::mem::replace(&mut self.screen, Screen::new());
            screen.press(key, |screen| self.draw(screen));
            self.screen = screen;
        }

        fn click(&mut self, label: &str) {
            let mut screen = std::mem::replace(&mut self.screen, Screen::new());
            screen.click(label, |screen| self.draw(screen));
            self.screen = screen;
        }

        fn point(&mut self, label: &str, pressed: Option<bool>) {
            let at = self.screen.find(label).unwrap().center();
            self.screen.pointer(at, pressed);
            self.frame();
        }

        fn picked(&self) -> Vec<usize> {
            let picked = self.selection.picked.iter();
            picked.map(|a| *a.last().unwrap()).collect()
        }
    }

    #[test]
    fn revealing_scrolls_to_a_far_row() {
        let mut f = Fixture::new(200, false);
        assert!(!f.screen.shows("f150,"));
        f.reveal = Some(vec![150]);
        f.frame();
        f.frame();
        let row = f.screen.find("f150,").expect("the row is drawn");
        assert!((200.0..400.0).contains(&row.center().y), "near the middle");
    }

    /// Feeds real mouse events through the list, as the window would.
    #[test]
    fn dragging_and_ctrl_clicking_rows() {
        let mut f = Fixture::new(5, false);
        f.point("f1,", Some(true));
        for row in ["f2,", "f3,", "f2,", "f3,"] {
            f.point(row, None);
        }
        f.point("f3,", Some(false));
        f.frame();
        assert_eq!(f.picked(), [1, 2, 3]);

        f.screen.modifiers = Modifiers::COMMAND;
        f.click("f0,");
        f.click("f2,");
        assert_eq!(f.picked(), [0, 1, 3]);
        assert_eq!(f.selection.total(&f.loaded.root), (1000 + 999 + 997, 3));

        f.screen.modifiers = Modifiers::NONE;
        f.click("f4,");
        assert_eq!(f.picked(), [4]);
    }

    #[test]
    fn keyboard_moves_extends_and_scrolls() {
        let mut f = Fixture::new(200, false);
        f.click("f2,");
        f.press(Key::ArrowDown);
        assert_eq!(f.picked(), [3]);
        f.screen.modifiers = Modifiers::SHIFT;
        f.press(Key::ArrowDown);
        f.press(Key::ArrowDown);
        assert_eq!(f.picked(), [3, 4, 5]);
        f.press(Key::ArrowUp);
        assert_eq!(f.picked(), [3, 4]);

        f.screen.modifiers = Modifiers::NONE;
        f.press(Key::End);
        assert_eq!(f.picked(), [199]);
        f.frame();
        assert!(f.screen.shows("f199,"), "the list follows");
        f.press(Key::ArrowDown);
        assert_eq!(f.picked(), [199], "stays at the end");
        f.press(Key::Home);
        assert_eq!(f.picked(), [0]);
        f.press(Key::PageDown);
        assert!(f.picked()[0] > 10);
        f.press(Key::Delete);
        assert_eq!(f.last, Some(Action::Delete));
    }

    #[test]
    fn keyboard_opens_and_closes_folders() {
        let mut f = Fixture::new(3, true);
        f.click("loose");
        f.press(Key::ArrowUp);
        assert_eq!(f.selection.single(), Some(&vec![0]));
        assert!(f.screen.shows("folder, closed folder"));

        f.press(Key::ArrowRight);
        assert!(f.screen.shows("folder, open folder"));
        f.press(Key::ArrowRight);
        assert_eq!(f.selection.single(), Some(&vec![0, 0]));
        f.press(Key::ArrowLeft);
        assert_eq!(f.selection.single(), Some(&vec![0]));
        f.press(Key::ArrowLeft);
        assert!(f.screen.shows("folder, closed folder"));
        f.press(Key::Enter);
        assert!(f.screen.shows("folder, open folder"));
    }
}
