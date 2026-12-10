//! The look of the confirmations the validated mockups draw as dialogs (`AttachmentSave.dc.html`,
//! `AppDialogs.dc.html`): a rounded panel over a dark backdrop, its heading (an icon and a title)
//! above a line, its text 22 points from the edges, a list on the second panel colour, and its
//! answers at the bottom right on a band of their own. Closing MailALM (`ui/quit.rs`), removing an
//! account (`ui.rs`) and changing a message's sender (`compose.rs`) are drawn with it.

use egui::epaint::Shadow;
use egui::{Align, Button, Color32, CornerRadius, Frame, Id, Layout, Margin, Response, RichText, Sense, Stroke, Ui, Vec2, vec2};

use crate::agenda::look;
use crate::fonts;
use crate::icons::{self, Icon};
use crate::theme as t;

/// The dialog's width, as the mockup's `max-width: 440px`.
pub(crate) const WIDTH: f32 = 440.0;

/// A modal dialog with the mockups' panel, shadow and backdrop.
pub(crate) fn modal(id: Id) -> egui::Modal {
    let frame = Frame::new()
        .fill(t::panel())
        .stroke(Stroke::new(1.0, t::line()))
        .corner_radius(14)
        .inner_margin(Margin::ZERO)
        .shadow(Shadow { offset: [0, 16], blur: 48, spread: 0, color: Color32::from_black_alpha(120) });
    egui::Modal::new(id).frame(frame).backdrop_color(Color32::from_black_alpha(158))
}

/// The heading: the icon in its colour, the title, and the line under them.
pub(crate) fn heading(ui: &mut Ui, icon: Icon, color: Color32, title: &str) {
    Frame::new().inner_margin(Margin::symmetric(22, 16)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
            icons::paint(ui.painter(), r, icon, color);
            ui.add(egui::Label::new(RichText::new(title).font(fonts::bold(17.0)).color(t::text())).wrap());
        });
    });
    rule(ui);
}

/// A line across the dialog (or across its list).
pub(crate) fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t::line());
}

/// A paragraph, `top` and `bottom` points from what is around it.
pub(crate) fn paragraph(ui: &mut Ui, text: &str, size: f32, color: Color32, top: i8, bottom: i8) {
    Frame::new().inner_margin(Margin { left: 22, right: 22, top, bottom }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(text).size(size).color(color)).wrap());
    });
}

/// The list of what the dialog is about: rounded, on the second panel colour.
pub(crate) fn list(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .outer_margin(Margin { left: 22, right: 22, top: 0, bottom: 0 })
        .fill(t::panel2())
        .stroke(Stroke::new(1.0, t::line()))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(14, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// A warning in the dialog: the alert on the warning colours.
pub(crate) fn warning(ui: &mut Ui, text: &str) {
    Frame::new().outer_margin(Margin { left: 22, right: 22, top: 16, bottom: 0 }).fill(t::warn_bg()).corner_radius(8).inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            icons::paint(ui.painter(), r, Icon::Alert, t::warn());
            ui.add(egui::Label::new(RichText::new(text).size(13.0).color(t::warn())).wrap());
        });
    });
}

/// The answers, right to left (the first one added is the rightmost), on their band at the
/// bottom, `space` points under what is above.
pub(crate) fn footer(ui: &mut Ui, space: f32, add: impl FnOnce(&mut Ui)) {
    ui.add_space(space);
    rule(ui);
    Frame::new().fill(t::panel2()).corner_radius(CornerRadius { nw: 0, ne: 0, sw: 14, se: 14 }).inner_margin(Margin::symmetric(22, 16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            add(ui);
        });
    });
}

/// An answer outlined in the line colour: Cancel, Back to MailALM.
pub(crate) fn quiet(ui: &mut Ui, text: &str) -> Response {
    let b = Button::new(RichText::new(text).font(fonts::regular(13.0)).color(t::text())).fill(Color32::TRANSPARENT).stroke(Stroke::new(1.0, t::line())).corner_radius(8);
    look::add(ui, true, vec2(14.0, 8.0), b)
}

/// The safe answer, outlined in the accent on the selected folder's grey: Keep as drafts, Keep
/// Work.
pub(crate) fn safe(ui: &mut Ui, text: &str) -> Response {
    let b = Button::new(RichText::new(text).font(fonts::semibold(13.0)).color(t::accent_text())).fill(t::folder_sel()).stroke(Stroke::new(1.0, t::accent())).corner_radius(8);
    look::add(ui, true, vec2(14.0, 8.0), b)
}

/// The main answer, filled with the accent: Send now and close.
pub(crate) fn strong(ui: &mut Ui, text: &str) -> Response {
    let b = Button::new(RichText::new(text).font(fonts::semibold(13.0)).color(t::on_accent())).fill(t::accent()).corner_radius(8);
    look::add(ui, true, vec2(14.0, 8.0), b)
}

/// An answer that deletes, filled with the danger colour: Remove the account.
pub(crate) fn danger(ui: &mut Ui, text: &str) -> Response {
    let b = Button::new(RichText::new(text).font(fonts::semibold(13.0)).color(Color32::from_rgb(0x1a, 0x05, 0x05))).fill(t::danger()).corner_radius(8);
    look::add(ui, true, vec2(14.0, 8.0), b)
}
