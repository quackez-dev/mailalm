//! The window without the system's frame: moving it from the title bar, and resizing it from its
//! edges.

use egui::viewport::ResizeDirection;
use egui::{Context, CursorIcon, Id, Pos2, Rect, Sense, Ui, Vec2, ViewportCommand, pos2};

/// Width of the band along each edge that resizes the window.
const EDGE: f32 = 5.0;
/// Room left under a window put in the screen's bottom-right corner (Windows' taskbar), and at
/// its right.
const TASKBAR: f32 = 60.0;
const SIDE: f32 = 12.0;

/// Where the primary screen's size is kept (in points), once a corner window has seen it.
fn primary_id() -> Id {
    Id::unique("mailalm-primary-screen")
}

/// Where a window of `size` (its outer size) goes: the bottom-right corner of Windows' primary
/// screen, as Windows' own notifications (the new-mail popup, the reminders). egui tells a
/// window's screen size but not where that screen starts, and screens may differ in size and be
/// placed anywhere; Windows always puts the primary screen's top-left corner at (0, 0). So the
/// window is first put there, hidden; its own screen, then, is the primary one, whose size
/// [`learn_primary`] keeps. The second value says whether the window may be shown: `false` until
/// that size is known.
pub fn corner(ctx: &Context, size: Vec2) -> (Pos2, bool) {
    match ctx.data(|d| d.get_temp::<Vec2>(primary_id())) {
        Some(screen) => (corner_of(screen, size), true),
        None => (Pos2::ZERO, false),
    }
}

/// Called inside a window placed by [`corner`]: keeps its screen's size as the primary screen's
/// while the window is on it (a window the user moved to another screen tells nothing).
pub fn learn_primary(ctx: &Context) {
    let (monitor, outer) = ctx.input(|i| (i.viewport().monitor_size, i.viewport().outer_rect));
    let Some(screen) = monitor.filter(|m| m.x > 1.0 && m.y > 1.0) else { return };
    if outer.is_none_or(|r| on_primary(r.min, screen)) {
        ctx.data_mut(|d| d.insert_temp(primary_id(), screen));
    }
}

/// The top-left corner of a window of `size` in the bottom-right corner of a `screen` that
/// starts at (0, 0).
fn corner_of(screen: Vec2, size: Vec2) -> Pos2 {
    pos2((screen.x - size.x - SIDE).max(0.0), (screen.y - size.y - TASKBAR).max(0.0))
}

/// Whether a window whose top-left corner is `at` is on the screen of size `screen` that starts
/// at (0, 0) (the primary one).
fn on_primary(at: Pos2, screen: Vec2) -> bool {
    at.x > -2.0 && at.y > -2.0 && at.x < screen.x && at.y < screen.y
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    #[test]
    fn the_corner_is_the_primary_screens() {
        // The popup on a 2560 x 1440 primary screen: in its bottom-right corner, above the taskbar.
        assert_eq!(corner_of(vec2(2560.0, 1440.0), vec2(364.0, 182.0)), pos2(2560.0 - 364.0 - SIDE, 1440.0 - 182.0 - TASKBAR));
        // Never off the screen's top-left corner.
        assert_eq!(corner_of(vec2(300.0, 200.0), vec2(364.0, 546.0)), Pos2::ZERO);
    }

    #[test]
    fn a_window_on_another_screen_says_nothing_of_the_primary() {
        let primary = vec2(2560.0, 1440.0);
        assert!(on_primary(Pos2::ZERO, primary));
        assert!(on_primary(pos2(2184.0, 1198.0), primary));
        // Moved to a 1920 x 1080 screen on the right (from x = 2560), or on the left.
        assert!(!on_primary(pos2(2900.0, 500.0), vec2(1920.0, 1080.0)));
        assert!(!on_primary(pos2(-1500.0, 200.0), vec2(1920.0, 1080.0)));
    }
}
