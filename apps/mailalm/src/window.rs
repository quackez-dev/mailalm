//! The window without the system's frame: moving it from the title bar, and resizing it from its
//! edges.

use egui::viewport::ResizeDirection;
use egui::{Context, CursorIcon, Id, Pos2, Rect, Sense, Ui, Vec2, ViewportCommand, ViewportId, pos2, vec2};

/// Width of the band along each edge that resizes the window.
const EDGE: f32 = 5.0;
/// Room left under a window put in the screen's bottom-right corner (Windows' taskbar), and at
/// its right.
const TASKBAR: f32 = 60.0;
const SIDE: f32 = 12.0;

/// Where a window of `size` (its outer size) goes in the bottom-right corner of the screen
/// MailALM's window is on: the new-mail popup, the reminders. egui knows that screen's size but
/// not where it starts: it is found from the main window's centre the last time it was on screen
/// (a minimized window is far off), the screens taken as side by side and of one size; the
/// primary screen until then. `None` while the screen's size is unknown.
pub fn bottom_right(ctx: &Context, size: Vec2) -> Option<Pos2> {
    let home = Id::unique("mailalm-screen-home");
    let (monitor, minimized, outer) = ctx.input_for(ViewportId::ROOT, |i| {
        let v = i.viewport();
        (v.monitor_size, v.minimized.unwrap_or(false), v.outer_rect)
    });
    let monitor = monitor.filter(|m| m.x > 1.0 && m.y > 1.0)?;
    if !minimized
        && let Some(r) = outer
        && r.center().x > -10_000.0
        && r.center().y > -10_000.0
    {
        ctx.data_mut(|d| d.insert_temp(home, r.center()));
    }
    let centre: Option<Pos2> = ctx.data(|d| d.get_temp(home));
    let origin = centre.map_or(Pos2::ZERO, |c| pos2((c.x / monitor.x).floor() * monitor.x, (c.y / monitor.y).floor() * monitor.y));
    Some(origin + vec2(monitor.x - size.x - SIDE, monitor.y - size.y - TASKBAR))
}

/// Lets the user resize the window from its edges and corners. Call it last in the frame, so the
/// bands are above everything else.
pub fn resize_edges(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    if maximized {
        return;
    }
    let r = ctx.content_rect();
    let (l, t, rt, b) = (r.left(), r.top(), r.right(), r.bottom());
    let bands = [
        (ResizeDirection::North, Rect::from_min_max(egui::pos2(l + EDGE, t), egui::pos2(rt - EDGE, t + EDGE)), CursorIcon::ResizeVertical),
        (ResizeDirection::South, Rect::from_min_max(egui::pos2(l + EDGE, b - EDGE), egui::pos2(rt - EDGE, b)), CursorIcon::ResizeVertical),
        (ResizeDirection::West, Rect::from_min_max(egui::pos2(l, t + EDGE), egui::pos2(l + EDGE, b - EDGE)), CursorIcon::ResizeHorizontal),
        (ResizeDirection::East, Rect::from_min_max(egui::pos2(rt - EDGE, t + EDGE), egui::pos2(rt, b - EDGE)), CursorIcon::ResizeHorizontal),
        (ResizeDirection::NorthWest, Rect::from_min_max(egui::pos2(l, t), egui::pos2(l + EDGE, t + EDGE)), CursorIcon::ResizeNwSe),
        (ResizeDirection::SouthEast, Rect::from_min_max(egui::pos2(rt - EDGE, b - EDGE), egui::pos2(rt, b)), CursorIcon::ResizeNwSe),
        (ResizeDirection::NorthEast, Rect::from_min_max(egui::pos2(rt - EDGE, t), egui::pos2(rt, t + EDGE)), CursorIcon::ResizeNeSw),
        (ResizeDirection::SouthWest, Rect::from_min_max(egui::pos2(l, b - EDGE), egui::pos2(l + EDGE, b)), CursorIcon::ResizeNeSw),
    ];
    for (n, (dir, rect, cursor)) in bands.into_iter().enumerate() {
        let response = ui.interact(rect, Id::unique(("mailalm-resize", n)), Sense::drag());
        if response.hovered() || response.dragged() {
            ctx.set_cursor_icon(cursor);
        }
        if response.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
}

/// Moves the window when the title bar is dragged; a double click maximizes or restores it.
pub fn title_bar_drag(ui: &mut Ui, rect: Rect) {
    let response = ui.interact(rect, Id::unique("mailalm-title-drag"), Sense::click_and_drag());
    let ctx = ui.ctx();
    if response.drag_started() {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        toggle_maximized(ctx);
    }
}

pub fn toggle_maximized(ctx: &egui::Context) {
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
}
