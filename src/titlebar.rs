//! Our own title bar, replacing the Windows one: drag, window buttons, resizing.

use eframe::egui::{
    self, vec2, Color32, CornerRadius, CursorIcon, Id, Rect, ResizeDirection, Role, Sense, Stroke,
    StrokeKind, Ui, ViewportCommand, WidgetInfo,
};

pub const HEIGHT: f32 = 38.0;
const BUTTON: f32 = 46.0;
const EDGE: f32 = 5.0;

#[derive(Clone, Copy)]
enum Button {
    Minimise,
    Maximise,
    Close,
}

fn maximised(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// Draws the strip. `contents` sits on the left; empty space moves the window.
pub fn show(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let ctx = &ui.ctx().clone();
    let frame = egui::Frame::new().fill(Color32::from_rgb(10, 14, 20));
    egui::Panel::top("titlebar")
        .exact_size(HEIGHT)
        .frame(frame)
        .show(ui, |ui| {
            let bar = ui.max_rect();
            // Added first, so buttons and tabs drawn over it take priority.
            let drag = ui.interact(bar, Id::unique("titlebar-drag"), Sense::click_and_drag());
            if drag.double_clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximised(ctx)));
            } else if drag.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }

            let mut left = bar;
            left.max.x -= 3.0 * BUTTON;
            ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(12.0);
                    contents(ui);
                });
            });

            let buttons = [Button::Minimise, Button::Maximise, Button::Close];
            for (i, button) in buttons.into_iter().enumerate() {
                let x = left.max.x + i as f32 * BUTTON;
                let rect = Rect::from_min_size(egui::pos2(x, bar.top()), vec2(BUTTON, HEIGHT));
                window_button(ui, rect, button);
            }
        });
}

fn window_button(ui: &mut Ui, rect: Rect, button: Button) {
    let response = ui.interact(
        rect,
        Id::unique(("window-button", button as u8)),
        Sense::click(),
    );
    response.widget_info(|| {
        let name = match button {
            Button::Minimise => "Minimise",
            Button::Maximise => "Maximise or restore",
            Button::Close => "Close",
        };
        WidgetInfo::labeled(Role::Button, true, name)
    });
    let ctx = ui.ctx().clone();
    let mut color = Color32::from_gray(200);
    if response.hovered() {
        let fill = match button {
            Button::Close => Color32::from_rgb(196, 43, 28),
            _ => Color32::from_gray(45),
        };
        ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
        color = Color32::WHITE;
    }
    // Drawn as lines so no icon font is needed.
    let (painter, stroke) = (ui.painter(), Stroke::new(1.0_f32, color));
    let c = rect.center();
    let icon = Rect::from_center_size(c, vec2(10.0, 10.0));
    match button {
        Button::Minimise => {
            painter.hline(icon.x_range(), c.y, stroke);
        }
        Button::Maximise => {
            painter.rect_stroke(icon, CornerRadius::ZERO, stroke, StrokeKind::Middle);
        }
        Button::Close => {
            painter.line_segment([icon.left_top(), icon.right_bottom()], stroke);
            painter.line_segment([icon.right_top(), icon.left_bottom()], stroke);
        }
    }
    if response.clicked() {
        ctx.send_viewport_cmd(match button {
            Button::Minimise => ViewportCommand::Minimized(true),
            Button::Maximise => ViewportCommand::Maximized(!maximised(&ctx)),
            Button::Close => ViewportCommand::Close,
        });
    }
}

/// Without the Windows frame we watch the window edges ourselves. Call last.
pub fn resize_edges(ctx: &egui::Context) {
    if maximised(ctx) {
        return;
    }
    let area = ctx.viewport_rect();
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let (west, east) = (p.x < area.left() + EDGE, p.x > area.right() - EDGE);
    let (north, south) = (p.y < area.top() + EDGE, p.y > area.bottom() - EDGE);
    use ResizeDirection as D;
    let (direction, cursor) = match (north, south, west, east) {
        (true, _, true, _) => (D::NorthWest, CursorIcon::ResizeNorthWest),
        (true, _, _, true) => (D::NorthEast, CursorIcon::ResizeNorthEast),
        (_, true, true, _) => (D::SouthWest, CursorIcon::ResizeSouthWest),
        (_, true, _, true) => (D::SouthEast, CursorIcon::ResizeSouthEast),
        (true, ..) => (D::North, CursorIcon::ResizeNorth),
        (_, true, ..) => (D::South, CursorIcon::ResizeSouth),
        (_, _, true, _) => (D::West, CursorIcon::ResizeWest),
        (_, _, _, true) => (D::East, CursorIcon::ResizeEast),
        _ => return,
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}
