//! The approval dialog of an attachment (PLAN.md, sections 10.1 and 12): a dialog over the main
//! window that shows what MailALM found before anything is done with the file, and the actions
//! allowed.
//!
//! - Nothing happens on its own: the attachment is decoded when the user clicks Review, and only
//!   that one. The preview is drawn only when they click Preview.
//! - **Preview** is MailALM's own (pictures and text: `preview.rs`); no program is started. A
//!   PDF is not previewed: it is saved, or opened with Windows.
//! - **Save as…** writes the file where the user chooses, with the Mark-of-the-Web.
//! - **Open with Windows** is offered only for what `mailalm_safety` allows (PDF, pictures, .txt,
//!   Office documents without macros, with no warning), after a second confirmation. A marked
//!   copy is written to MailALM's own folder, named with the allowed extension, and handed to
//!   Windows: `rundll32 shell32.dll,ShellExec_RunDLL <copy>`, started directly (no command
//!   shell, no command line built from the file's name).

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::epaint::Shadow;
use egui::{Align, Align2, Color32, Frame, Id, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};
use mailalm_engine::Reviewed;
use mailalm_mime::AttachmentInfo;
use mailalm_model::Person;
use mailalm_safety::files::{Mark, TempFolder, folder_name, save_marked};
use mailalm_safety::{Authentication, Check, RealType, Report, SenderCheck, Severity, Trust, Verdict, Warning};

use crate::agenda::look;
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::mailbox::MessageKey;
use crate::preview::{self, Rendered};
use crate::theme as t;

/// An attachment under review.
pub struct Review {
    pub key: MessageKey,
    pub index: usize,
    info: AttachmentInfo,
    sender: Person,
    auth: Authentication,
    /// What the checks say of the sender shown (a failure for a message naming several).
    check: SenderCheck,
    state: State,
}

enum State {
    /// Waiting for the account's worker to decode it.
    Loading,
    Failed(String),
    Ready(Box<Ready>),
}

struct Ready {
    bytes: Arc<Vec<u8>>,
    report: Report,
    preview: PreviewState,
    /// Asking "open it with Windows?" a second time.
    confirm_open: bool,
    /// What the last action did (and whether it went wrong).
    note: Option<(String, bool)>,
}

enum PreviewState {
    Off,
    Working(Receiver<Rendered>),
    Image(TextureHandle),
    Text(String),
    Failed(String),
}

pub enum ReviewAction {
    None,
    Close,
}

/// How a check came out, as the dialog marks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Good,
    Caution,
    Bad,
}

impl Review {
    /// A review of attachment `index` of the message `key`, waiting for its content.
    pub fn new(key: MessageKey, index: usize, info: AttachmentInfo, sender: Person, auth: Authentication, check: SenderCheck) -> Self {
        Review { key, index, info, sender, auth, check, state: State::Loading }
    }

    /// The worker's answer.
    pub fn loaded(&mut self, result: Result<Box<Reviewed>, String>) {
        self.state = match result {
            Ok(r) => {
                let Reviewed { data, report } = *r;
                self.info = data.info;
                State::Ready(Box::new(Ready { bytes: Arc::new(data.bytes), report, preview: PreviewState::Off, confirm_open: false, note: None }))
            }
            Err(e) => State::Failed(e),
        };
    }

    /// Shows the dialog. `temp` is the folder of copies opened with Windows.
    pub fn show(&mut self, ctx: &egui::Context, temp: &mut TempFolder) -> ReviewAction {
        if let State::Ready(r) = &mut self.state {
            poll_preview(ctx, r, &self.info.name);
        }
        let mut close = false;
        let frame = Frame::new()
            .fill(t::panel())
            .stroke(Stroke::new(1.0, t::line()))
            .corner_radius(14)
            .inner_margin(Margin::ZERO)
            .shadow(Shadow { offset: [0, 16], blur: 48, spread: 0, color: Color32::from_black_alpha(120) });
        let modal = egui::Modal::new(Id::unique("mailalm-attachment-review")).frame(frame).backdrop_color(Color32::from_black_alpha(158)).show(ctx, |ui| {
            ui.set_width(660.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            // The heading: a shield, the title, a close button; a line under it.
            Frame::new().inner_margin(Margin::symmetric(22, 16)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Shield, t::accent_text());
                    ui.label(RichText::new(tr("Review attachment before using it")).font(fonts::bold(17.0)).color(t::text()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if look::icon_button(ui, Icon::Close, 30.0, 16.0, tr("Close")).clicked() {
                            close = true;
                        }
                    });
                });
            });
            rule(ui);
            let max_body = (ctx.content_rect().height() - 220.0).max(240.0);
            ScrollArea::vertical().id_salt("mailalm-review-body").max_height(max_body).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if let State::Ready(r) = &self.state
                    && r.report.dangerous()
                {
                    danger_banner(ui, &r.report, r.report.policy.open.is_err());
                }
                self.file_row(ui);
                self.facts(ui);
                match &mut self.state {
                    State::Loading => {
                        Frame::new().inner_margin(Margin::symmetric(22, 14)).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(tr("Reading the attachment from the message…")).color(t::muted()));
                            });
                        });
                    }
                    State::Failed(e) => {
                        Frame::new().inner_margin(Margin::symmetric(22, 14)).show(ui, |ui| {
                            ui.label(RichText::new(e.as_str()).color(t::danger()));
                        });
                    }
                    State::Ready(r) => ready(ui, r, &self.info, &self.auth, self.check, temp),
                }
            });
            // The foot: what this window is, and Cancel.
            ui.add_space(18.0);
            rule(ui);
            Frame::new().fill(t::panel2()).corner_radius(egui::CornerRadius { nw: 0, ne: 0, sw: 14, se: 14 }).inner_margin(Margin::symmetric(22, 16)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let width = ui.available_width() - 110.0;
                    ui.add_sized(vec2(width, 32.0), egui::Label::new(RichText::new(tr("Each attachment is reviewed on its own. Nothing was decoded, previewed or scanned before this window.")).size(12.0).color(t::faint())).wrap());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if look::outline(ui, true, None, tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                });
            });
        });
        if close || modal.should_close() { ReviewAction::Close } else { ReviewAction::None }
    }

    /// The file: a tile with its kind's icon, its name (16, bold), its size.
    fn file_row(&self, ui: &mut Ui) {
        Frame::new().inner_margin(Margin::symmetric(22, 18)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                let (tile, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                let p = ui.painter();
                p.rect(tile, 10.0, t::raised(), Stroke::new(1.0, t::line()), StrokeKind::Inside);
                crate::file_kind::paint(p, tile.center(), 30.0, &self.info.name, &self.info.declared_type);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(RichText::new(&self.info.name).font(fonts::bold(16.0)).color(t::text())).wrap());
                    ui.label(RichText::new(size_text(self.info.size)).size(13.0).color(t::muted()));
                });
            });
        });
    }

    /// The facts, in a box: declared type, the type found from the content, the sender and its
    /// checks.
    fn facts(&self, ui: &mut Ui) {
        Frame::new()
            .outer_margin(Margin { left: 22, right: 22, top: 0, bottom: 0 })
            .fill(t::panel2())
            .stroke(Stroke::new(1.0, t::line()))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(16, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::Grid::new("mailalm-review-facts").num_columns(2).spacing([16.0, 8.0]).min_col_width(120.0).show(ui, |ui| {
                    fact(ui, tr("Declared type"), RichText::new(&self.info.declared_type));
                    if let State::Ready(r) = &self.state {
                        let matches = !mismatch(&r.report);
                        let (text, color) = if matches {
                            (trf!("{kind} — matches", kind = r.report.real.label()), t::ok())
                        } else {
                            (trf!("{kind} — does not match", kind = r.report.real.label()), t::danger())
                        };
                        fact(ui, tr("Detected from content"), RichText::new(text).font(fonts::semibold(13.0)).color(color));
                    }
                    let from = if self.sender.name.is_empty() { self.sender.address.clone() } else { format!("{} <{}>", self.sender.name, self.sender.address) };
                    fact(ui, tr("From"), RichText::new(from));
                    ui.label(RichText::new(tr("Sender checks")).size(13.0).color(t::muted()));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        auth_pills(ui, &self.auth);
                        let by = match (&self.auth.checked_by, self.auth.found, self.auth.trust) {
                            (_, false, _) => tr("The message has no Authentication-Results header: the sender was not checked.").to_owned(),
                            // Not the account's provider's (R-1): no result is shown.
                            (_, true, Trust::NotProvider | Trust::Imported) => tr("Its sender checks were not written by your provider: MailALM ignores them.").to_owned(),
                            (Some(by), true, Trust::Provider) => trf!("As checked by {server}, the server that received the message.", server = by),
                            (None, true, Trust::Provider) => tr("As checked by the server that received the message.").to_owned(),
                        };
                        ui.add(egui::Label::new(RichText::new(by).size(11.5).color(t::faint())).wrap());
                    });
                    ui.end_row();
                });
            });
    }
}

/// A line across the dialog.
fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t::line());
}

fn fact(ui: &mut Ui, label: &str, value: RichText) {
    ui.label(RichText::new(label).size(13.0).color(t::muted()));
    ui.add(egui::Label::new(value.size(13.0)).wrap());
    ui.end_row();
}

/// The content does not say what the name or the declared type say.
fn mismatch(report: &Report) -> bool {
    report.warnings.iter().any(|w| matches!(w, Warning::ExtensionMismatch { .. } | Warning::DeclaredMismatch { .. }))
}

/// What the dialog lists under the facts: each warning (danger or caution), then what was found
/// clear: the content matching its extension, not a program, the sender verified (the reading
/// pane's own rule: three passes for the From address shown, `check`).
fn checks(report: &Report, auth: &Authentication, check: SenderCheck) -> Vec<(Outcome, String)> {
    let mut out: Vec<(Outcome, String)> = report
        .warnings
        .iter()
        .map(|w| {
            let outcome = match w.severity() {
                Severity::Danger => Outcome::Bad,
                Severity::Caution => Outcome::Caution,
            };
            (outcome, w.text())
        })
        .collect();
    let named = report.extension.as_deref().is_some_and(|e| !matches!(mailalm_safety::ext_class(e), mailalm_safety::ExtClass::None | mailalm_safety::ExtClass::Other));
    let known = !matches!(report.real, RealType::Unknown | RealType::Empty);
    if named && known && !mismatch(report) {
        out.push((Outcome::Good, tr("Content matches the file extension").to_owned()));
    }
    let runs = report.warnings.iter().any(|w| {
        matches!(w, Warning::Program | Warning::Script(_) | Warning::Shortcut | Warning::Macros | Warning::DoubleExtension { .. } | Warning::ArchiveHoldsPrograms(_) | Warning::HiddenCharacters)
    });
    if !runs && !matches!(report.real, RealType::Program(_) | RealType::Shortcut) {
        out.push((Outcome::Good, tr("Not a program, script, shortcut or macro document").to_owned()));
    }
    let pass = |c: &Check| c.verdict == Verdict::Pass;
    if check == SenderCheck::Passed && auth.dmarc_domain.is_some() && pass(&auth.spf) && pass(&auth.dkim) && pass(&auth.dmarc) {
        out.push((Outcome::Good, tr("Sender verified: SPF, DKIM and DMARC pass").to_owned()));
    } else if auth.dmarc.verdict == Verdict::Fail {
        let text = match &auth.dmarc_domain {
            Some(d) => trf!("Sender not verified: DMARC fails for {domain}", domain = d),
            None => tr("Sender not verified: DMARC fails").to_owned(),
        };
        out.push((Outcome::Bad, text));
    } else if check == SenderCheck::Failed {
        // Not DMARC: the message names several senders (MSG-2).
        out.push((Outcome::Bad, tr("Sender not verified: the message names several senders").to_owned()));
    } else if !auth.found {
        out.push((Outcome::Caution, tr("Sender not checked: the message has no authentication results").to_owned()));
    } else if auth.trust != Trust::Provider {
        out.push((Outcome::Caution, tr("Sender not checked: its results are not your provider's").to_owned()));
    } else {
        out.push((Outcome::Caution, tr("Sender not fully verified: see its checks above").to_owned()));
    }
    out
}

/// The red band of a dangerous file: its worst warning, and what to do.
fn danger_banner(ui: &mut Ui, report: &Report, no_open: bool) {
    let Some(worst) = report.warnings.iter().find(|w| w.severity() == Severity::Danger) else { return };
    Frame::new().fill(t::danger_bg()).inner_margin(Margin::symmetric(22, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            icons::paint(ui.painter(), r, Icon::Alert, t::danger());
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(RichText::new(worst.text()).font(fonts::semibold(13.0)).color(t::danger())).wrap());
                let advice = if no_open {
                    tr("It cannot be opened from MailALM. Delete the message unless you were expecting this file from this sender.")
                } else {
                    tr("Delete the message unless you were expecting this file from this sender.")
                };
                ui.add(egui::Label::new(RichText::new(advice).size(13.0).color(t::danger())).wrap());
            });
        });
    });
}

/// The SPF, DKIM and DMARC results as three small pills (the reading pane shows them too).
pub fn auth_pills(ui: &mut Ui, a: &Authentication) {
    ui.horizontal_wrapped(|ui| {
        for (name, check) in [("SPF", &a.spf), ("DKIM", &a.dkim), ("DMARC", &a.dmarc)] {
            auth_pill(ui, name, check);
        }
    });
}

fn auth_pill(ui: &mut Ui, name: &str, c: &Check) {
    let (fg, bg) = match c.verdict {
        Verdict::Pass => (t::ok(), t::ok_bg()),
        Verdict::Fail => (t::danger(), t::danger_bg()),
        Verdict::Other => (t::warn(), t::warn_bg()),
        Verdict::Missing => (t::faint(), t::raised()),
    };
    Frame::new().fill(bg).corner_radius(10).inner_margin(Margin::symmetric(8, 2)).show(ui, |ui| {
        ui.label(RichText::new(format!("{name} {}", c.word)).size(12.0).color(fg));
    });
}

pub fn size_text(bytes: usize) -> String {
    match bytes {
        b if b >= 1024 * 1024 => trf!("{size} MB", size = format!("{:.1}", b as f64 / (1024.0 * 1024.0))),
        b if b >= 1024 => trf!("{size} KB", size = b / 1024),
        b => trf!("{count} bytes", count = b),
    }
}

/// One of the three actions, as a card: an icon and a name (600), a note under them.
struct Card {
    icon: Icon,
    label: String,
    note: String,
    note_color: Color32,
    enabled: bool,
    primary: bool,
    /// Said on hover when the action is not offered.
    why_not: Option<String>,
}

/// The actions side by side, as tall as the tallest; each card's response.
fn action_cards(ui: &mut Ui, cards: &[Card]) -> Vec<egui::Response> {
    let gap = 10.0;
    let n = cards.len().max(1) as f32;
    let width = ui.available_width();
    let w = ((width - gap * (n - 1.0)) / n).max(120.0);
    let notes: Vec<Arc<egui::Galley>> = cards.iter().map(|c| ui.painter().layout(c.note.clone(), fonts::regular(12.0), Color32::PLACEHOLDER, w - 24.0)).collect();
    let tallest = notes.iter().map(|g| g.size().y).fold(0.0, f32::max);
    let h = 12.0 + 18.0 + 6.0 + tallest + 12.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    let mut out = Vec::new();
    for (i, (c, note)) in cards.iter().zip(notes).enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (w + gap), rect.top()), vec2(w, h));
        let mut response = ui.interact(r, ui.scope_id().with(("mailalm-review-card", i)), if c.enabled { Sense::click() } else { Sense::hover() });
        let fade = |col: Color32| if c.enabled { col } else { col.gamma_multiply(0.55) };
        // The card advised outlined in the accent, on the selected folder's grey; the others
        // raised, that grey under the pointer.
        let (bg, border, fg) = if c.primary && c.enabled { (t::folder_sel(), t::accent(), t::accent_text()) } else { (t::raised(), t::line(), t::text()) };
        let bg = if c.enabled && response.hovered() && !c.primary { t::folder_sel() } else { bg };
        let p = ui.painter();
        p.rect(r, 10.0, fade(bg), Stroke::new(1.0, fade(border)), StrokeKind::Inside);
        icons::paint(p, Rect::from_min_size(pos2(r.left() + 12.0, r.top() + 13.0), Vec2::splat(16.0)), c.icon, fade(fg));
        look::text_cut(p, pos2(r.left() + 36.0, r.top() + 21.0), Align2::LEFT_CENTER, &c.label, fonts::semibold(13.0), fade(fg), w - 48.0);
        p.galley(pos2(r.left() + 12.0, r.top() + 36.0), note, fade(c.note_color));
        if let Some(why) = &c.why_not {
            response = response.on_hover_text(why.as_str());
        }
        out.push(response);
    }
    out
}

/// The checks' results, the actions and the preview.
fn ready(ui: &mut Ui, r: &mut Ready, info: &AttachmentInfo, auth: &Authentication, check: SenderCheck, temp: &mut TempFolder) {
    // The checks, each with its mark.
    Frame::new().inner_margin(Margin { left: 22, right: 22, top: 14, bottom: 0 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        for (outcome, text) in checks(&r.report, auth, check) {
            let (icon, color) = match outcome {
                Outcome::Good => (Icon::CheckCircle, t::ok()),
                Outcome::Caution => (Icon::Alert, t::warn()),
                Outcome::Bad => (Icon::CrossCircle, t::danger()),
            };
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (b, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                icons::paint_with(ui.painter(), b, icon, color, 2.2);
                ui.add(egui::Label::new(RichText::new(text).size(13.0).color(color)).wrap());
            });
        }
    });

    // What can be done.
    let policy = r.report.policy.clone();
    let dangerous = r.report.dangerous();
    let no_preview = if matches!(r.report.real, RealType::Pdf { .. }) {
        tr("MailALM does not preview PDFs: save it, or open it with Windows.")
    } else {
        tr("MailALM previews pictures and text only.")
    };
    let previewing = !matches!(r.preview, PreviewState::Off | PreviewState::Failed(_));
    let cards = [
        Card {
            icon: Icon::Eye,
            label: tr("Preview in MailALM").to_owned(),
            note: if policy.preview.is_some() { tr("Decoded by MailALM itself. No other program runs.").to_owned() } else { no_preview.to_owned() },
            note_color: t::muted(),
            enabled: policy.preview.is_some() && !previewing,
            primary: true,
            why_not: policy.preview.is_none().then(|| no_preview.to_owned()),
        },
        Card {
            icon: Icon::Download,
            label: tr("Save as…").to_owned(),
            note: if dangerous { tr("Only if you know why you need it. Saved with the \"from the internet\" mark.").to_owned() } else { tr("Saved with the \"from the internet\" mark.").to_owned() },
            note_color: if dangerous { t::warn() } else { t::muted() },
            enabled: true,
            primary: false,
            why_not: None,
        },
        Card {
            icon: Icon::External,
            label: tr("Open with Windows…").to_owned(),
            note: match &policy.open {
                Ok(_) => tr("Opens a copy with the program Windows uses for this type, after you confirm.").to_owned(),
                Err(why) => why.clone(),
            },
            note_color: t::muted(),
            enabled: policy.open.is_ok(),
            primary: false,
            why_not: policy.open.as_ref().err().cloned(),
        },
    ];
    Frame::new().inner_margin(Margin { left: 22, right: 22, top: 18, bottom: 0 }).show(ui, |ui| {
        ui.label(look::caps(tr("What do you want to do?")));
        ui.add_space(10.0);
        let responses = action_cards(ui, &cards);
        if responses.first().is_some_and(|x| x.clicked())
            && let Some(kind) = policy.preview
        {
            r.preview = PreviewState::Working(preview::start(ui.ctx(), kind, Arc::clone(&r.bytes)));
        }
        if responses.get(1).is_some_and(|x| x.clicked()) {
            r.confirm_open = false;
            r.note = save_as(&info.name, &r.bytes);
        }
        if responses.get(2).is_some_and(|x| x.clicked()) {
            r.confirm_open = true;
            r.note = None;
        }

        if r.confirm_open
            && let Ok(ext) = policy.open
        {
            ui.add_space(12.0);
            Frame::new().fill(t::warn_bg()).corner_radius(8).inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    egui::Label::new(
                        RichText::new(trf!("Open \"{name}\" with the program Windows uses for .{ext} files? Once it is open, MailALM cannot protect you: a marked copy is opened, so Office shows it in Protected View.", name = info.name, ext = ext))
                            .size(13.0)
                            .color(t::warn()),
                    )
                    .wrap(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if look::primary(ui, true, Some(Icon::External), tr("Open it")).clicked() {
                        r.confirm_open = false;
                        r.note = Some(match temp.copy(&info.name, ext, &r.bytes) {
                            Ok(path) => match open_with_windows(&path) {
                                Ok(()) => (trf!("Opened with Windows (a copy, in {folder}).", folder = temp.dir().display()), false),
                                Err(e) => (e, true),
                            },
                            Err(e) => (trf!("The copy could not be written: {error}", error = e), true),
                        });
                    }
                    if look::outline(ui, true, None, tr("Cancel")).clicked() {
                        r.confirm_open = false;
                    }
                });
            });
        }
        if let Some((text, problem)) = &r.note {
            ui.add_space(10.0);
            ui.add(egui::Label::new(RichText::new(text.as_str()).size(13.0).color(if *problem { t::danger() } else { t::accent_text() })).wrap());
        }

        if !matches!(r.preview, PreviewState::Off) {
            ui.add_space(12.0);
            Frame::new().fill(t::panel2()).stroke(Stroke::new(1.0, t::line())).corner_radius(10).inner_margin(Margin::same(10)).show(ui, |ui| {
                ScrollArea::vertical().id_salt("mailalm-review-preview").max_height(440.0).auto_shrink([false, true]).show(ui, |ui| show_preview(ui, &r.preview));
            });
        }
    });
}

/// Picks up the preview thread's answer and makes its textures.
fn poll_preview(ctx: &egui::Context, r: &mut Ready, name: &str) {
    let PreviewState::Working(rx) = &r.preview else { return };
    r.preview = match rx.try_recv() {
        Ok(Rendered::Image(img)) => PreviewState::Image(ctx.load_texture(format!("mailalm-preview-{name}"), img, TextureOptions::LINEAR)),
        Ok(Rendered::Text(text)) => PreviewState::Text(text),
        Ok(Rendered::Failed(e)) => PreviewState::Failed(e),
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => PreviewState::Failed(tr("The preview stopped: the file could not be drawn.").to_owned()),
    };
}

fn show_preview(ui: &mut Ui, p: &PreviewState) {
    let width = ui.available_width();
    let fit = |size: Vec2| if size.x > width && size.x > 0.0 { size * (width / size.x) } else { size };
    match p {
        PreviewState::Off => {}
        PreviewState::Working(_) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(tr("Drawing the preview…")).color(t::muted()));
            });
        }
        PreviewState::Image(tex) => {
            ui.add(egui::Image::new(egui::load::SizedTexture::new(tex.id(), fit(tex.size_vec2()))));
        }
        PreviewState::Text(text) => {
            ui.add(egui::Label::new(RichText::new(text.as_str()).monospace().size(12.5)).wrap().selectable(true));
        }
        PreviewState::Failed(e) => {
            ui.label(RichText::new(e.as_str()).color(t::danger()));
        }
    }
}

/// Asks where to save the attachment and writes it there, marked as coming from the internet.
/// The name offered is the one the checks judged (`folder_name`). The note to show, if anything
/// was done.
fn save_as(name: &str, bytes: &[u8]) -> Option<(String, bool)> {
    let path = rfd::FileDialog::new().set_title(tr("Save attachment")).set_file_name(folder_name(name)).save_file()?;
    Some(write_marked(&path, bytes))
}

/// Asks where to save a picture shown in a message's text, and writes it there as it was received,
/// marked as coming from the internet. The note to show, if anything was done.
pub fn save_picture(name: &str, content_type: &str, bytes: &[u8]) -> Option<(String, bool)> {
    let path = rfd::FileDialog::new()
        .set_title(tr("Save picture"))
        .set_file_name(picture_file_name(name, content_type))
        .add_filter(tr("Pictures"), picture_extensions(content_type))
        .save_file()?;
    Some(write_marked(&path, bytes))
}

/// The extensions of a picture's type (found from its content), the usual one first.
fn picture_extensions(content_type: &str) -> &'static [&'static str] {
    match content_type {
        "image/jpeg" => &["jpg", "jpeg", "jpe", "jfif"],
        "image/gif" => &["gif"],
        _ => &["png"],
    }
}

/// The file name offered for a picture: `name` (the message's, not trusted) with the extension
/// of what the picture is. Another picture type's extension is replaced; any other stays inside
/// the name (`a.exe` is offered as `a.exe.png`).
fn picture_file_name(name: &str, content_type: &str) -> String {
    const PICTURES: [&str; 10] = ["png", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "tif", "tiff"];
    let extensions = picture_extensions(content_type);
    let name = name.trim();
    let (stem, given) = match name.rsplit_once('.') {
        Some((stem, ext)) if PICTURES.iter().any(|p| ext.eq_ignore_ascii_case(p)) => (stem, ext),
        _ => (name, ""),
    };
    let stem = if stem.chars().all(|c| c == '.' || c.is_whitespace()) { tr("picture") } else { stem };
    let ext = extensions.iter().find(|e| given.eq_ignore_ascii_case(e)).or(extensions.first()).copied().unwrap_or("png");
    folder_name(&format!("{stem}.{ext}"))
}

/// Writes `bytes` to `path` with the Mark-of-the-Web: what to say of it, and whether it is a
/// warning.
fn write_marked(path: &Path, bytes: &[u8]) -> (String, bool) {
    match save_marked(path, bytes) {
        Ok(Mark::Written) => (trf!("Saved as {path}, marked as coming from the internet.", path = path.display()), false),
        Ok(Mark::NotWritten) => (
            trf!("Saved as {path}, but that drive cannot keep the \"from the internet\" mark: be careful when you open it.", path = path.display()),
            true,
        ),
        Err(e) => (trf!("It could not be saved: {error}", error = e), true),
    }
}

/// Hands a file to Windows, which opens it with the program set for its extension. rundll32
/// from the system folder, started directly: no command shell reads the path.
#[cfg(windows)]
fn open_with_windows(path: &Path) -> Result<(), String> {
    let system = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from("C:\\Windows"));
    let rundll32 = system.join("System32").join("rundll32.exe");
    std::process::Command::new(rundll32)
        .arg("shell32.dll,ShellExec_RunDLL")
        .arg(path)
        .spawn()
        .map(drop)
        .map_err(|e| trf!("Windows could not open it: {error}", error = e))
}

#[cfg(not(windows))]
fn open_with_windows(_path: &Path) -> Result<(), String> {
    Err(tr("Opening with another program is done on Windows only.").to_owned())
}

/// The colour a review's lock takes in the reading pane.
pub fn lock_color(reviewed: bool) -> Color32 {
    if reviewed { t::ok() } else { t::warn() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mailalm_safety::{Input, assess};

    fn auth(spf: Verdict, dkim: Verdict, dmarc: Verdict) -> Authentication {
        let c = |v: Verdict| Check { verdict: v, word: "x".to_owned() };
        Authentication { found: true, checked_by: None, trust: Trust::Provider, spf: c(spf), dkim: c(dkim), dmarc: c(dmarc), dmarc_domain: Some("example.com".to_owned()), ..Authentication::default() }
    }

    /// A picture is saved under its own name, with the extension of what it is.
    #[test]
    fn a_pictures_name_has_the_extension_of_its_content() {
        assert_eq!(picture_file_name("image001.png", "image/png"), "image001.png");
        assert_eq!(picture_file_name("Chalet.JPEG", "image/jpeg"), "Chalet.jpeg");
        assert_eq!(picture_file_name("chalet.png", "image/jpeg"), "chalet.jpg", "not the type it says");
        assert_eq!(picture_file_name("Relevé 2026.12", "image/gif"), "Relevé 2026.12.gif");
        assert_eq!(picture_file_name("a.exe", "image/png"), "a.exe.png");
        assert_eq!(picture_file_name("..\\..\\a.png", "image/png"), "a.png", "no folder");
        for nothing in ["", "  ", ".png", "..png"] {
            assert_eq!(picture_file_name(nothing, "image/png"), "picture.png", "{nothing:?}");
        }
    }

    /// Results the account's provider didn't write show none of theirs (R-1).
    #[test]
    fn checks_not_written_by_the_provider_say_nothing() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";
        let report = assess(&Input { raw_name: "key.png", name: "key.png", declared_type: "image/png", bytes: png });
        let forged = mailalm_safety::authentication(Some("mx.forged.example; spf=pass; dkim=pass; dmarc=pass"), &mailalm_safety::Verifier::Gmail);
        let list = checks(&report, &forged, SenderCheck::NotVerified);
        assert!(!list.iter().any(|(_, t)| t.contains("verified: SPF")), "{list:?}");
        assert!(list.iter().any(|(o, t)| *o == Outcome::Caution && t.contains("not your provider's")), "{list:?}");
    }

    #[test]
    fn a_clean_picture_from_a_verified_sender_has_three_good_checks() {
        // The 8 bytes of a PNG's signature, and its header's start.
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";
        let report = assess(&Input { raw_name: "key.png", name: "key.png", declared_type: "image/png", bytes: png });
        let list = checks(&report, &auth(Verdict::Pass, Verdict::Pass, Verdict::Pass), SenderCheck::Passed);
        assert!(list.iter().all(|(o, _)| *o == Outcome::Good), "{list:?}");
        assert_eq!(list.len(), 3);
        // Three passes, but not for the sender shown, or a message naming several: not verified
        // (MSG-2).
        let other = checks(&report, &auth(Verdict::Pass, Verdict::Pass, Verdict::Pass), SenderCheck::Unknown);
        assert!(!other.iter().any(|(_, t)| t.contains("verified: SPF")), "{other:?}");
        let several = checks(&report, &auth(Verdict::Pass, Verdict::Pass, Verdict::Pass), SenderCheck::Failed);
        assert!(several.iter().any(|(o, t)| *o == Outcome::Bad && t.contains("several senders")), "{several:?}");
    }

    #[test]
    fn a_program_named_as_a_pdf_is_marked_bad() {
        let exe = b"MZ\x90\0\x03\0\0\0\x04\0\0\0\xff\xff\0\0";
        let report = assess(&Input { raw_name: "Quote.pdf", name: "Quote.pdf", declared_type: "application/pdf", bytes: exe });
        let list = checks(&report, &auth(Verdict::Pass, Verdict::Pass, Verdict::Fail), SenderCheck::Failed);
        assert!(list.iter().any(|(o, _)| *o == Outcome::Bad));
        assert!(!list.iter().any(|(o, t)| *o == Outcome::Good && t.contains("extension")), "{list:?}");
        assert!(!list.iter().any(|(o, t)| *o == Outcome::Good && t.contains("program")), "{list:?}");
        assert!(list.iter().any(|(o, t)| *o == Outcome::Bad && t.contains("DMARC")));
        assert!(mismatch(&report) || report.warnings.iter().any(|w| matches!(w, Warning::Program)));
    }
}
