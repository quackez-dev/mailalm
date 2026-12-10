//! The colours of the validated design, dark and light (Settings, Appearance: dark, light, or as
//! Windows is set). Each colour is a function: it gives the colour of the theme shown now, which
//! [`sync`] reads from egui at the start of every frame.

use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Color32, Theme, ThemePreference};
use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// The theme the user chose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
    /// As Windows is set (dark or light apps).
    System,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::Dark, ThemeChoice::Light, ThemeChoice::System];

    /// Its name, in the interface's language.
    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::Dark => tr("Dark"),
            ThemeChoice::Light => tr("Light"),
            ThemeChoice::System => tr("As Windows is set"),
        }
    }
}

/// Every colour of one theme.
struct Palette {
    /// The command bar and the folder pane.
    panel: Color32,
    /// The message list and the reading pane.
    panel2: Color32,
    /// Under the pointer, chips, menus.
    raised: Color32,
    line: Color32,
    text: Color32,
    muted: Color32,
    faint: Color32,
    /// Tabs' underline, check boxes, badges, focus.
    accent: Color32,
    /// Links, what is not read yet, counts.
    accent_text: Color32,
    on_accent: Color32,
    title: Color32,
    title_text: Color32,
    /// The selected message: solid blue, as eM Client's.
    sel: Color32,
    /// Text on [`Palette::sel`], and what is secondary on it (subject, time, icons). The dark
    /// theme's blue is saturated: the accent or the faint grey would not read on it.
    sel_text: Color32,
    sel_muted: Color32,
    /// The selected folder (grey, as eM Client's), with the usual text on it. Also what is chosen
    /// among a few (a chip, a tab) and what the pointer is over on a raised surface: a step above
    /// [`Palette::raised`].
    folder_sel: Color32,
    /// The "New mail" button alone (orange), and its ink.
    new_fill: Color32,
    on_new: Color32,
    ok: Color32,
    /// Behind good news (the sender verified, the mockups' `--ok-bg`).
    ok_bg: Color32,
    warn: Color32,
    warn_bg: Color32,
    danger: Color32,
    /// Behind an alert (a sender failing DMARC).
    danger_bg: Color32,
    /// Time taken as "out of office".
    away: Color32,
    /// Behind the panels and cards of a page (the mockups' `--bg`: the settings page).
    bg: Color32,
}

// The redesign of 2026-12-10 (the user's "Redesign" mockup, as eM Client): neutral greys, a light
// title bar instead of the teal band, blue for the accent and the selected message, orange for
// "New mail" alone. ok, warn, danger, away and the accounts' colours are unchanged.
const DARK: Palette = Palette {
    panel: Color32::from_rgb(0x26, 0x26, 0x26),
    panel2: Color32::from_rgb(0x1f, 0x1f, 0x1f),
    raised: Color32::from_rgb(0x33, 0x33, 0x33),
    line: Color32::from_rgb(0x3a, 0x3a, 0x3a),
    text: Color32::from_rgb(0xe6, 0xe6, 0xe6),
    muted: Color32::from_rgb(0xb4, 0xb4, 0xb4),
    faint: Color32::from_rgb(0x8e, 0x8e, 0x8e),
    accent: Color32::from_rgb(0x2a, 0x74, 0xd5),
    accent_text: Color32::from_rgb(0x6c, 0xb0, 0xff),
    on_accent: Color32::WHITE,
    title: Color32::from_rgb(0x2b, 0x2b, 0x2b),
    title_text: Color32::from_rgb(0xe6, 0xe6, 0xe6),
    sel: Color32::from_rgb(0x1f, 0x5f, 0xae),
    sel_text: Color32::WHITE,
    sel_muted: Color32::from_rgb(0xd6, 0xe6, 0xf8),
    folder_sel: Color32::from_rgb(0x38, 0x38, 0x38),
    new_fill: Color32::from_rgb(0xf5, 0xa0, 0x1e),
    on_new: Color32::from_rgb(0x1a, 0x12, 0x03),
    ok: Color32::from_rgb(0x7d, 0xd7, 0xa1),
    ok_bg: Color32::from_rgb(0x16, 0x31, 0x26),
    warn: Color32::from_rgb(0xf4, 0xc4, 0x6a),
    warn_bg: Color32::from_rgb(0x3b, 0x2c, 0x10),
    danger: Color32::from_rgb(0xff, 0x9d, 0x96),
    danger_bg: Color32::from_rgb(0x3b, 0x16, 0x16),
    away: Color32::from_rgb(0xb8, 0x93, 0xff),
    bg: Color32::from_rgb(0x16, 0x16, 0x16),
};

const LIGHT: Palette = Palette {
    panel: Color32::from_rgb(0xf3, 0xf3, 0xf3),
    panel2: Color32::from_rgb(0xff, 0xff, 0xff),
    raised: Color32::from_rgb(0xeb, 0xeb, 0xeb),
    line: Color32::from_rgb(0xd9, 0xd9, 0xd9),
    text: Color32::from_rgb(0x1f, 0x1f, 0x1f),
    muted: Color32::from_rgb(0x50, 0x50, 0x50),
    faint: Color32::from_rgb(0x66, 0x66, 0x66),
    accent: Color32::from_rgb(0x0f, 0x6c, 0xbd),
    accent_text: Color32::from_rgb(0x0b, 0x5c, 0xad),
    on_accent: Color32::WHITE,
    title: Color32::from_rgb(0xf3, 0xf3, 0xf3),
    title_text: Color32::from_rgb(0x1f, 0x1f, 0x1f),
    sel: Color32::from_rgb(0xcc, 0xe4, 0xf7),
    sel_text: Color32::from_rgb(0x1f, 0x1f, 0x1f),
    sel_muted: Color32::from_rgb(0x3d, 0x4f, 0x63),
    folder_sel: Color32::from_rgb(0xe0, 0xe0, 0xe0),
    new_fill: Color32::from_rgb(0xf5, 0xa0, 0x1e),
    on_new: Color32::from_rgb(0x1a, 0x12, 0x03),
    ok: Color32::from_rgb(0x1e, 0x7d, 0x45),
    ok_bg: Color32::from_rgb(0xe2, 0xf5, 0xea),
    warn: Color32::from_rgb(0x8f, 0x5b, 0x00),
    warn_bg: Color32::from_rgb(0xfb, 0xef, 0xd2),
    danger: Color32::from_rgb(0xb8, 0x32, 0x27),
    danger_bg: Color32::from_rgb(0xfb, 0xe4, 0xe1),
    away: Color32::from_rgb(0x6b, 0x3f, 0xc0),
    bg: Color32::from_rgb(0xe4, 0xe4, 0xe4),
};

/// The light theme is shown now.
static LIGHT_SHOWN: AtomicBool = AtomicBool::new(false);

fn palette() -> &'static Palette {
    if LIGHT_SHOWN.load(Ordering::Relaxed) { &LIGHT } else { &DARK }
}

pub fn panel() -> Color32 {
    palette().panel
}
pub fn panel2() -> Color32 {
    palette().panel2
}
pub fn raised() -> Color32 {
    palette().raised
}
pub fn line() -> Color32 {
    palette().line
}
pub fn text() -> Color32 {
    palette().text
}
pub fn muted() -> Color32 {
    palette().muted
}
pub fn faint() -> Color32 {
    palette().faint
}
pub fn accent() -> Color32 {
    palette().accent
}
pub fn accent_text() -> Color32 {
    palette().accent_text
}
/// A button filled with the accent, under the pointer: the accent a little darker, so its white
/// ink still reads (the light `accent_text` the teal theme used there would not take white).
pub fn accent_hover() -> Color32 {
    palette().accent.lerp_to_gamma(Color32::BLACK, 0.15)
}
pub fn on_accent() -> Color32 {
    palette().on_accent
}
pub fn title() -> Color32 {
    palette().title
}
pub fn title_text() -> Color32 {
    palette().title_text
}
pub fn sel() -> Color32 {
    palette().sel
}
pub fn sel_text() -> Color32 {
    palette().sel_text
}
pub fn sel_muted() -> Color32 {
    palette().sel_muted
}
pub fn folder_sel() -> Color32 {
    palette().folder_sel
}
pub fn new_fill() -> Color32 {
    palette().new_fill
}
pub fn on_new() -> Color32 {
    palette().on_new
}
pub fn ok() -> Color32 {
    palette().ok
}
pub fn ok_bg() -> Color32 {
    palette().ok_bg
}
pub fn warn() -> Color32 {
    palette().warn
}
pub fn warn_bg() -> Color32 {
    palette().warn_bg
}
pub fn danger() -> Color32 {
    palette().danger
}
pub fn danger_bg() -> Color32 {
    palette().danger_bg
}
pub fn away() -> Color32 {
    palette().away
}
pub fn bg() -> Color32 {
    palette().bg
}

/// An account's colour.
pub fn account(c: mailalm_model::Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

/// egui's look for one palette.
fn visuals(p: &Palette, mut v: egui::Visuals) -> egui::Visuals {
    use egui::Stroke;
    v.panel_fill = p.panel;
    v.window_fill = p.raised;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.extreme_bg_color = p.panel2;
    v.faint_bg_color = p.panel2;
    v.override_text_color = Some(p.text);
    v.hyperlink_color = p.accent_text;
    // The selection's colour is behind selected text and selectable buttons; egui writes selected
    // text in the stroke's colour, and outlines the text field being typed in with it. On the dark
    // theme's saturated blue only white reads; on the light theme's pale blue the accent does,
    // and it makes the focus blue.
    v.selection.bg_fill = p.sel;
    v.selection.stroke = Stroke::new(1.0, if v.dark_mode { p.sel_text } else { p.accent });
    v.text_cursor.stroke.color = p.text;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    v.widgets.inactive.weak_bg_fill = p.raised;
    v.widgets.inactive.bg_fill = p.raised;
    v.widgets.inactive.fg_stroke.color = p.text;
    // Hovered: a grey a step above `raised`, so a raised button still changes under the pointer
    // and a flat one shows its frame (no more blue on hover: blue is the selection). egui's own
    // outline on hover is a bright grey; the line's colour keeps it quiet.
    v.widgets.hovered.weak_bg_fill = p.folder_sel;
    v.widgets.hovered.bg_fill = p.folder_sel;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.line);
    v.widgets.hovered.fg_stroke.color = p.text;
    // Pressed, or focused from the keyboard: the line's grey, outlined in the accent (egui's is
    // white).
    v.widgets.active.weak_bg_fill = p.line;
    v.widgets.active.bg_fill = p.line;
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.active.fg_stroke.color = p.text;
    // A menu button while its menu is open.
    v.widgets.open.weak_bg_fill = p.folder_sel;
    v.widgets.open.bg_fill = p.raised;
    v.widgets.open.bg_stroke = Stroke::new(1.0, p.line);
    v.widgets.open.fg_stroke.color = p.text;
    v
}

/// MailALM's look on egui's dark and light themes, and the theme chosen.
pub fn apply(ctx: &egui::Context, choice: ThemeChoice) {
    ctx.set_visuals_of(Theme::Dark, visuals(&DARK, egui::Visuals::dark()));
    ctx.set_visuals_of(Theme::Light, visuals(&LIGHT, egui::Visuals::light()));
    ctx.set_theme(match choice {
        ThemeChoice::Dark => ThemePreference::Dark,
        ThemeChoice::Light => ThemePreference::Light,
        ThemeChoice::System => ThemePreference::System,
    });
    sync(ctx);
}

/// Which theme egui shows now (it follows Windows under [`ThemeChoice::System`]): the colours
/// follow it. Called at the start of every frame.
pub fn sync(ctx: &egui::Context) {
    LIGHT_SHOWN.store(ctx.theme() == Theme::Light, Ordering::Relaxed);
}
