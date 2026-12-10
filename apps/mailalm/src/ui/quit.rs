//! CraftTools: D-1 (review of 2026-12-09). Closing MailALM while mail has not left yet, as the
//! `AppDialogs` mockup's "Close MailALM?" draws it. The main window's × and Windows' own close
//! are held while a message waits for its undo delay or for its worker's answer, a window has
//! changes its draft lacks, or a draft's save is not answered yet (`Sending::unsent`). With
//! nothing of the kind, MailALM closes at once, as before. Else the user chooses:
//!
//! - Back to MailALM: nothing changes.
//! - Keep as drafts and close: the messages in their undo delay go back to their windows, and
//!   every window with changes is kept as a draft on the server.
//! - Send now and close (when a message waits for its undo delay): those messages go now; the
//!   windows with changes are kept as drafts all the same (a window the user did not send is
//!   never sent).
//! - Close when done (when only messages handed to their workers wait): nothing to do but wait.
//!
//! MailALM then waits for every answer without holding the interface ("Saving drafts…"), and
//! closes once nothing waits. A message or a draft not kept brings its window back and keeps
//! MailALM open, said in the status bar; so does a server silent for longer than the drafts' two
//! minutes. The scheduled messages are not asked about: kept on disk, they go at their time the
//! next time MailALM is open.
//!
//! With MailALM's icon in the notification area (`tray.rs`, the user's choice of 2026-12-10),
//! closing the main window (its ×, Alt+F4, Windows' own close) hides it there instead, and nothing
//! is lost: only Quit MailALM, in the icon's menu, closes MailALM, held and asked about as above.

use std::collections::HashSet;
use std::time::Duration;

use egui::{Color32, Frame, Id, Margin, RichText, Sense, Ui, Vec2, ViewportCommand, ViewportId};

use super::MailApp;
use super::dialog;
use super::sending::{Unsent, UnsentState};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::theme as t;

/// How long the answers are waited for before MailALM gives up closing (seconds of the
/// interface's clock): past the drafts' own two minutes, so that a draft not answered comes back
/// in its window first.
const QUIT_WAIT: f64 = 130.0;

/// The closing of MailALM, while something has not left.
#[derive(Default)]
pub(super) struct QuitState {
    /// The dialog is up.
    asked: bool,
    /// The user chose to close: waiting for the answers.
    closing: Option<Closing>,
    /// Nothing waits any more: the next close request goes through.
    allowed: bool,
    /// Quit MailALM was chosen (the notification area's menu): a close that is not turned into
    /// hiding the window. Forgotten with the rest when the user goes back to MailALM.
    for_real: bool,
}

struct Closing {
    how: How,
    /// When it was chosen (the interface's clock).
    since: f64,
    /// The windows of what was waiting: one of them back (not closing) means it was not kept.
    windows: HashSet<u64>,
    /// The first window id after them: a window opened since with something in it (a message an
    /// agent sent that failed) keeps MailALM open too.
    first_new: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    Drafts,
    Send,
    Wait,
}

enum Answer {
    Back,
    Close(How),
}

/// A line of the list: its title (the subject, else "(no subject) to …").
fn title(u: &Unsent) -> String {
    if !u.subject.is_empty() {
        return u.subject.clone();
    }
    match &u.to {
        Some(name) => trf!("(no subject) to {name}", name = name),
        None => tr("(no subject)").to_owned(),
    }
}

/// A line of the list: where it is.
fn state_text(state: UnsentState) -> String {
    match state {
        UnsentState::Undo(seconds) => trf!("Sending in {seconds} s (Undo still possible)", seconds = seconds),
        UnsentState::Sending => tr("Handed to the account, waiting for the server's answer").to_owned(),
        UnsentState::SavingDraft => tr("Draft being saved, waiting for the server's answer").to_owned(),
        UnsentState::Unsaved => tr("Open window, changes not saved").to_owned(),
    }
}

impl MailApp {
    /// A close asked for (the title bar's ×, Windows' own): held when something has not left,
    /// and the dialog opens (the window shown again if it was minimized). Called from `logic`,
    /// which runs even while the window is minimized.
    pub(super) fn quit_requested(&mut self, ctx: &egui::Context) {
        if self.quit.allowed || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        // With the icon in the notification area, closing the window hides it there: MailALM
        // goes on (new mail, reminders, the MCP). Not without the icon: nothing could bring the
        // window back.
        if self.tray.is_some() && !self.quit.for_real {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::CancelClose);
            super::tray::hide_main_window(ctx);
            return;
        }
        if !self.quit.asked && self.sending.unsent(&self.composes).is_empty() {
            // Nothing waits: MailALM closes, as before.
            return;
        }
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::CancelClose);
        self.quit.asked = true;
        self.show_main_window(ctx);
        ctx.request_repaint();
    }

    /// The dialog, and the closing under way: closes once nothing waits, stops when a window
    /// comes back or the servers stay silent.
    pub(super) fn quit_dialog(&mut self, ui: &mut Ui) {
        if !self.quit.asked {
            return;
        }
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let unsent = self.sending.unsent(&self.composes);
        let progress = self.quit.closing.as_ref().map(|c| {
            // A window of what was waiting back (not closing): its message or its draft was not kept.
            let back = self.composes.iter().any(|w| !w.closing && (c.windows.contains(&w.id) || (w.id >= c.first_new && w.unsaved())));
            (back, c.since)
        });
        if let Some((back, since)) = progress {
            if back {
                self.quit_failed(&ctx, tr("MailALM stayed open: a message or a draft could not be kept, and its window is back."));
                return;
            }
            if unsent.is_empty() {
                self.quit_now(&ctx);
                return;
            }
            if now - since > QUIT_WAIT {
                self.quit_failed(&ctx, tr("MailALM stayed open: the server has not answered in two minutes. Look at the messages being sent before closing it."));
                return;
            }
            ctx.request_repaint_after(Duration::from_millis(250));
        } else if unsent.is_empty() {
            // Nothing waits any more (a message went meanwhile): MailALM closes, as asked.
            self.quit_now(&ctx);
            return;
        }
        let closing = self.quit.closing.as_ref().map(|c| c.how);
        let has_undo = unsent.iter().any(|u| matches!(u.state, UnsentState::Undo(_)));
        let has_windows = unsent.iter().any(|u| !matches!(u.state, UnsentState::Sending));
        let scheduled = self.sending.has_scheduled();
        let rows: Vec<(Color32, String, String)> = unsent
            .iter()
            .map(|u| {
                let account = self.account(u.account).map(|a| a.name.clone()).unwrap_or_default();
                (self.color_of(u.account), title(u), format!("{} · {account}", state_text(u.state)))
            })
            .collect();
        let mut answer: Option<Answer> = None;
        let modal = dialog::modal(Id::unique("mailalm-quit")).show(&ctx, |ui| {
            ui.set_width(dialog::WIDTH);
            ui.spacing_mut().item_spacing.y = 0.0;
            dialog::heading(ui, Icon::Send, t::warn(), tr("Close MailALM?"));
            dialog::paragraph(ui, tr("Some mail has not left yet. If MailALM closes now, it would be lost."), 13.0, t::muted(), 14, 8);
            dialog::list(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("mailalm-quit-list").max_height((ctx.content_rect().height() - 320.0).max(140.0)).show(ui, |ui| {
                    for (n, (color, subject, state)) in rows.iter().enumerate() {
                        if n > 0 {
                            dialog::rule(ui);
                        }
                        Frame::new().inner_margin(Margin::symmetric(0, 10)).show(ui, |ui| {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 18.0), Sense::hover());
                                ui.painter().circle_filled(r.center(), 4.0, *color);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(egui::Label::new(RichText::new(subject).font(fonts::semibold(13.0)).color(t::text())).wrap());
                                    ui.add(egui::Label::new(RichText::new(state).size(12.0).color(t::muted())).wrap());
                                });
                            });
                        });
                    }
                });
            });
            if scheduled {
                dialog::paragraph(ui, tr("Scheduled messages are kept: they go at their time the next time MailALM is open."), 12.0, t::faint(), 12, 0);
            }
            dialog::footer(ui, 16.0, |ui| match closing {
                Some(how) => {
                    if dialog::quiet(ui, tr("Back to MailALM")).on_hover_text(tr("Stop closing: what was asked goes on")).clicked() {
                        answer = Some(Answer::Back);
                    }
                    let text = match how {
                        How::Drafts => tr("Saving drafts…"),
                        How::Send => tr("Sending…"),
                        How::Wait => tr("Waiting for the server's answers…"),
                    };
                    ui.label(RichText::new(text).size(13.0).color(t::muted()));
                    ui.spinner();
                }
                None => {
                    if has_undo && dialog::strong(ui, tr("Send now and close")).clicked() {
                        answer = Some(Answer::Close(How::Send));
                    }
                    if has_windows && dialog::safe(ui, tr("Keep as drafts and close")).clicked() {
                        answer = Some(Answer::Close(How::Drafts));
                    }
                    if !has_windows && dialog::strong(ui, tr("Close when done")).clicked() {
                        answer = Some(Answer::Close(How::Wait));
                    }
                    if dialog::quiet(ui, tr("Back to MailALM")).clicked() {
                        answer = Some(Answer::Back);
                    }
                }
            });
        });
        if answer.is_none() && closing.is_none() && modal.should_close() {
            answer = Some(Answer::Back);
        }
        match answer {
            // What was asked goes on (a draft kept forgets its window, as for any window closed).
            Some(Answer::Back) => self.quit = QuitState::default(),
            Some(Answer::Close(how)) => {
                let windows = unsent.iter().filter_map(|u| u.window).collect();
                let first_new = self.next_compose;
                match how {
                    How::Drafts => self.settle_for_closing(false),
                    How::Send => self.settle_for_closing(true),
                    How::Wait => {}
                }
                self.quit.closing = Some(Closing { how, since: now, windows, first_new });
                ctx.request_repaint();
            }
            None => {}
        }
    }

    /// Quit MailALM (the notification area's menu): a close that goes through to MailALM's end,
    /// held and asked about here as any close while mail has not left (the window then shown).
    pub(super) fn quit_for_real(&mut self, ctx: &egui::Context) {
        self.quit.for_real = true;
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
    }

    /// Nothing waits: MailALM closes.
    fn quit_now(&mut self, ctx: &egui::Context) {
        self.quit.allowed = true;
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
    }

    /// Something was not kept: MailALM stays open, and says why.
    fn quit_failed(&mut self, ctx: &egui::Context, text: &str) {
        self.quit = QuitState::default();
        self.warn(text);
        self.show_main_window(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mailalm_model::AccountId;

    fn unsent(subject: &str, to: Option<&str>) -> Unsent {
        Unsent { account: AccountId(1), subject: subject.to_owned(), to: to.map(str::to_owned), window: None, state: UnsentState::Sending }
    }

    #[test]
    fn a_line_is_named_by_its_subject_else_its_recipient() {
        assert_eq!(title(&unsent("Budget review", Some("Sam"))), "Budget review");
        assert_eq!(title(&unsent("", Some("Sam"))), "(no subject) to Sam");
        assert_eq!(title(&unsent("", None)), "(no subject)");
    }
}
