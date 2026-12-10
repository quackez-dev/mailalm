//! The pieces the settings page is drawn with, as the validated mockups (JunkRules, McpSettings)
//! draw them: cards (rounded panels), headings, switch toggles, chips, account tabs, segmented
//! choices and the mockups' buttons (filled with the accent, outlined, or plain text). The account
//! dialog (`accounts.rs`) uses them too.

use egui::{Color32, CornerRadius, FontId, Frame, Margin, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::fonts;
use crate::icons::{self, Icon};
use crate::theme as t;

/// A card: a rounded panel with a thin line round it, 18 points inside (the mockups' sections).
pub(crate) fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(t::panel())
        .stroke(Stroke::new(1.0, t::line()))
        .corner_radius(12)
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui)
        })
        .inner
}

/// A card that asks for attention: a line in the accent around the selected folder's grey (a
/// rule's preview, what an agent waits for). Not the selection's blue: any text reads on it.
pub(crate) fn accent_card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(t::folder_sel())
        .stroke(Stroke::new(1.0, t::accent()))
        .corner_radius(10)
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui)
        })
        .inner
}

/// A box inside a card: a slightly different background, a thin line, 8 points round.
pub(crate) fn inset<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(t::panel2())
        .stroke(Stroke::new(1.0, t::line()))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A box that warns (the mockups' `--warn-bg`).
pub(crate) fn warn_box(ui: &mut Ui, text: &str) {
    Frame::new().fill(t::warn_bg()).corner_radius(8).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new(text).size(12.0).color(t::warn()));
    });
}

/// A page's title and its one-line explanation.
pub(crate) fn page_header(ui: &mut Ui, title: &str, lead: &str) {
    ui.label(RichText::new(title).font(fonts::bold(22.0)).color(t::text()));
    ui.add_space(2.0);
    ui.label(RichText::new(lead).size(13.0).color(t::muted()));
}

/// A card's title.
pub(crate) fn card_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(fonts::bold(15.0)).color(t::text()));
}

/// Text in the muted colour, wrapped.
pub(crate) fn muted(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(13.0).color(t::muted()));
}

/// A small note in the faint colour, wrapped.
pub(crate) fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(t::faint()));
}

/// The line between two rows of a list.
pub(crate) fn row_line(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, t::line()));
}

/// The switch toggle of the mockups (36 x 20, its knob 16): the accent when on, the line's colour
/// when off. A click turns it over; `label` is what screen readers say.
pub(crate) fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    switch_sized(ui, on, label, vec2(36.0, 20.0))
}

/// [`switch`] at another size (the MCP page's header has a 44 x 24 one).
pub(crate) fn switch_sized(ui: &mut Ui, on: &mut bool, label: &str, size: Vec2) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let state = *on;
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, enabled, state, label));
    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool(response.id, state);
        let painter = ui.painter();
        let radius = rect.height() / 2.0;
        let track = if state { t::accent() } else { t::line() };
        painter.rect_filled(rect, radius, track);
        let knob = radius - 2.0;
        let x = egui::lerp((rect.left() + 2.0 + knob)..=(rect.right() - 2.0 - knob), how_on);
        // White in both themes, as the mockups draw it.
        painter.circle_filled(pos2(x, rect.center().y), knob, Color32::WHITE);
        if response.has_focus() {
            painter.rect_stroke(rect.expand(2.0), radius + 2.0, Stroke::new(1.0, t::accent_text()), StrokeKind::Outside);
        }
    }
    response
}

/// A setting on one line: its name (and below it, a detail in grey), its switch on the right.
/// Whether the switch was turned.
pub(crate) fn switch_row(ui: &mut Ui, on: &mut bool, label: &str, detail: &str) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 52.0).max(40.0);
        ui.vertical(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(label).size(13.0).color(t::text()));
            if !detail.is_empty() {
                ui.label(RichText::new(detail).size(12.0).color(t::faint()));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            changed = switch(ui, on, label).changed();
        });
    });
    changed
}

/// How a button of the mockups looks.
#[derive(Clone)]
pub(crate) struct Look {
    pub fg: Color32,
    pub bg: Color32,
    pub hover_bg: Color32,
    pub stroke: Option<Color32>,
    pub radius: u8,
    pub pad: Vec2,
    pub font: FontId,
    /// A round dot before the text (an account's colour).
    pub dot: Option<Color32>,
    /// An icon before the text, and its size.
    pub icon: Option<(Icon, f32)>,
}

impl Look {
    /// Filled with the accent: what the page is for ("Block", "Save rule").
    pub fn primary() -> Look {
        Look {
            fg: t::on_accent(),
            bg: t::accent(),
            hover_bg: t::accent_hover(),
            stroke: None,
            radius: 8,
            pad: vec2(14.0, 7.0),
            font: fonts::semibold(13.0),
            dot: None,
            icon: None,
        }
    }

    /// Outlined in the line's colour.
    pub fn secondary() -> Look {
        Look { fg: t::text(), bg: Color32::TRANSPARENT, hover_bg: t::raised(), stroke: Some(t::line()), font: fonts::regular(13.0), ..Look::primary() }
    }

    /// Outlined in the accent ("New rule").
    pub fn outline_accent() -> Look {
        Look { fg: t::accent_text(), bg: Color32::TRANSPARENT, hover_bg: t::folder_sel(), stroke: Some(t::accent()), pad: vec2(12.0, 5.0), ..Look::primary() }
    }

    /// Text alone, in a colour ("Show matches", "Refuse").
    pub fn plain(color: Color32) -> Look {
        Look { fg: color, bg: Color32::TRANSPARENT, hover_bg: t::panel2(), stroke: None, font: fonts::regular(13.0), pad: vec2(8.0, 7.0), ..Look::primary() }
    }

    /// A small outlined button in a list ("Unblock").
    pub fn small() -> Look {
        Look { radius: 6, pad: vec2(10.0, 3.0), font: fonts::regular(12.0), ..Look::secondary() }
    }

    pub fn icon(mut self, icon: Icon, size: f32) -> Look {
        self.icon = Some((icon, size));
        self
    }
}

/// A button drawn as `look` says.
pub(crate) fn button(ui: &mut Ui, text: &str, look: &Look) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), look.font.clone(), look.fg);
    let lead = match (look.dot, look.icon) {
        (_, Some((_, size))) => size + 6.0,
        (Some(_), None) => 8.0 + 8.0,
        (None, None) => 0.0,
    };
    let text_size = galley.size();
    let icon_height = look.icon.map_or(0.0, |(_, s)| s);
    let size = vec2(lead + text_size.x + look.pad.x * 2.0, text_size.y.max(icon_height) + look.pad.y * 2.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if response.hovered() && ui.is_enabled() { look.hover_bg } else { look.bg };
        let radius = CornerRadius::same(look.radius);
        painter.rect_filled(rect, radius, fill);
        if let Some(c) = look.stroke {
            painter.rect_stroke(rect, radius, Stroke::new(1.0, c), StrokeKind::Inside);
        }
        let mut x = rect.left() + look.pad.x;
        let y = rect.center().y;
        if let Some((icon, s)) = look.icon {
            icons::paint(painter, Rect::from_center_size(pos2(x + s / 2.0, y), Vec2::splat(s)), icon, look.fg);
            x += s + 6.0;
        } else if let Some(c) = look.dot {
            painter.circle_filled(pos2(x + 4.0, y), 4.0, c);
            x += 16.0;
        }
        painter.galley(pos2(x, y - text_size.y / 2.0), galley, look.fg);
        if response.has_focus() {
            painter.rect_stroke(rect.expand(2.0), radius, Stroke::new(1.0, t::accent_text()), StrokeKind::Outside);
        }
    }
    response
}

/// The accent-filled button.
pub(crate) fn primary(ui: &mut Ui, text: &str) -> Response {
    button(ui, text, &Look::primary())
}

/// The outlined button.
pub(crate) fn secondary(ui: &mut Ui, text: &str) -> Response {
    button(ui, text, &Look::secondary())
}

/// A small outlined button in a list.
pub(crate) fn small(ui: &mut Ui, text: &str) -> Response {
    button(ui, text, &Look::small())
}

/// A tab with an account's colour dot ("Outlook", "Gmail"…): the selected folder's grey and an
/// accent line when it is the one shown.
pub(crate) fn account_tab(ui: &mut Ui, color: Color32, text: &str, selected: bool) -> Response {
    let look = Look {
        fg: t::text(),
        bg: if selected { t::folder_sel() } else { Color32::TRANSPARENT },
        hover_bg: if selected { t::folder_sel() } else { t::panel2() },
        stroke: Some(if selected { t::accent() } else { t::line() }),
        radius: 8,
        pad: vec2(12.0, 6.0),
        font: if selected { fonts::semibold(13.0) } else { fonts::regular(13.0) },
        dot: Some(color),
        icon: None,
    };
    button(ui, text, &look)
}

/// A chip: a short status on a coloured background, with an optional icon.
pub(crate) fn chip(ui: &mut Ui, icon: Option<Icon>, text: &str, fg: Color32, bg: Color32) -> Response {
    let look = Look { fg, bg, hover_bg: bg, stroke: None, radius: 10, pad: vec2(8.0, 2.0), font: fonts::regular(11.5), dot: None, icon: icon.map(|i| (i, 11.0)) };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), look.font.clone(), fg);
    let lead = if look.icon.is_some() { 11.0 + 6.0 } else { 0.0 };
    let size = vec2(lead + galley.size().x + look.pad.x * 2.0, galley.size().y.max(11.0) + look.pad.y * 2.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(look.radius), bg);
        let mut x = rect.left() + look.pad.x;
        if let Some((i, s)) = look.icon {
            icons::paint_with(painter, Rect::from_center_size(pos2(x + s / 2.0, rect.center().y), Vec2::splat(s)), i, fg, 2.2);
            x += s + 6.0;
        }
        let h = galley.size().y;
        painter.galley(pos2(x, rect.center().y - h / 2.0), galley, fg);
    }
    response
}

/// A chip with a dot before its text ("On · listening").
pub(crate) fn dot_chip(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) -> Response {
    let font = fonts::regular(12.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, fg);
    let size = vec2(10.0 + 7.0 + 6.0 + galley.size().x + 10.0, galley.size().y + 8.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 10.0, bg);
        painter.circle_filled(pos2(rect.left() + 13.5, rect.center().y), 3.5, fg);
        let h = galley.size().y;
        painter.galley(pos2(rect.left() + 23.0, rect.center().y - h / 2.0), galley, fg);
    }
    response
}

/// A choice among a few, side by side in one outlined box (the mockups' access levels): the one
/// chosen in the accent on the selected folder's grey. The one clicked, if another.
pub(crate) fn segmented<T: Copy + PartialEq>(ui: &mut Ui, current: T, options: &[(T, &str)]) -> Option<T> {
    let mut picked = None;
    let font = fonts::regular(12.5);
    let bold = fonts::semibold(12.5);
    let galleys: Vec<_> = options
        .iter()
        .map(|(value, label)| {
            let on = *value == current;
            let color = if on { t::accent_text() } else { t::muted() };
            ui.painter().layout_no_wrap((*label).to_owned(), if on { bold.clone() } else { font.clone() }, color)
        })
        .collect();
    let height = galleys.iter().map(|g| g.size().y).fold(0.0, f32::max) + 10.0;
    let widths: Vec<f32> = galleys.iter().map(|g| g.size().x + 18.0).collect();
    let total: f32 = widths.iter().sum();
    let (outer, whole) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
    let mut x = outer.left();
    let last = options.len().saturating_sub(1);
    for (i, ((value, label), galley)) in options.iter().zip(galleys).enumerate() {
        let rect = Rect::from_min_size(pos2(x, outer.top()), vec2(widths[i], height));
        x += widths[i];
        let id = whole.id.with(("mailalm-segment", i));
        let response = ui.interact(rect, id, Sense::click());
        let on = *value == current;
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, *label));
        let radius = CornerRadius {
            nw: if i == 0 { 8 } else { 0 },
            sw: if i == 0 { 8 } else { 0 },
            ne: if i == last { 8 } else { 0 },
            se: if i == last { 8 } else { 0 },
        };
        let fill = if on {
            t::folder_sel()
        } else if response.hovered() {
            t::panel2()
        } else {
            Color32::TRANSPARENT
        };
        let painter = ui.painter();
        painter.rect_filled(rect, radius, fill);
        let color = if on { t::accent_text() } else { t::muted() };
        let size = galley.size();
        painter.galley(rect.center() - size / 2.0, galley, color);
        if response.clicked() && !on {
            picked = Some(*value);
        }
    }
    ui.painter().rect_stroke(outer, 8.0, Stroke::new(1.0, t::line()), StrokeKind::Inside);
    picked
}

/// Two columns side by side when the page is wide enough (`min` points), else one under the
/// other. `split` is the left column's share of the width. `add` draws column 0 (left), then
/// column 1.
pub(crate) fn two_columns(ui: &mut Ui, min: f32, split: f32, mut add: impl FnMut(&mut Ui, usize)) {
    let gap = 18.0;
    let width = ui.available_width();
    if width < min {
        for column in 0..2 {
            if column == 1 {
                ui.add_space(gap);
            }
            ui.vertical(|ui| {
                ui.set_width(width);
                add(ui, column);
            });
        }
        return;
    }
    let left_width = ((width - gap) * split).floor();
    let right_width = width - gap - left_width;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.vertical(|ui| {
            ui.set_width(left_width);
            ui.spacing_mut().item_spacing.x = 8.0;
            add(ui, 0);
        });
        ui.add_space(gap);
        ui.vertical(|ui| {
            ui.set_width(right_width);
            ui.spacing_mut().item_spacing.x = 8.0;
            add(ui, 1);
        });
    });
}
