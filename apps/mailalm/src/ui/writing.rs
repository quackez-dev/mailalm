//! The Settings sections about writing and reading (C1, C4, PLAN.md sections 8 to 10.2), in the
//! cards of the settings page: Signatures and templates (each account's signature, templates and
//! quick replies, by an account tab; the undo delay and plain or rich text; the Antidote options)
//! and, under Security, the senders whose pictures load without asking.

use egui::{Color32, Frame, Id, Margin, RichText, Stroke, TextEdit, Ui};
use mailalm_compose::{Document, Editor, RichEditor, ToolbarRequest, ToolbarState, import_html, to_html, toolbar};
use mailalm_model::AccountId;

use super::MailApp;
use super::controls::{self, Look, card, card_title, muted, note};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::send_queue::{UNDO_MAX, UNDO_MIN};
use crate::settings::Settings;
use crate::signatures::{MAX_SAVED, QuickReply, Template, Writing, pictures};
use crate::theme as t;

/// What is being edited.
#[derive(Clone, Copy, PartialEq, Eq)]
enum What {
    Signature,
    /// A template (`None`: a new one).
    Template(Option<usize>),
    QuickReply(Option<usize>),
}

struct Editing {
    account: AccountId,
    what: What,
    name: String,
    subject: String,
    editor: Editor,
    toolbar: ToolbarState,
    /// A quick reply's text.
    text: String,
    error: Option<String>,
}

/// The state of the writing sections.
#[derive(Default)]
pub(super) struct WritingPage {
    account: Option<AccountId>,
    editing: Option<Editing>,
}

/// A line of a list in a card: its name, a detail in grey, and its buttons on the right. Which
/// button was clicked (0 for the first).
fn list_row(ui: &mut Ui, name: &str, detail: &str, buttons: &[&str]) -> Option<usize> {
    let mut clicked = None;
    controls::row_line(ui);
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 70.0 * buttons.len() as f32).max(120.0);
        ui.vertical(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(name).font(fonts::semibold(13.0)).color(t::text()));
            if !detail.is_empty() {
                ui.add(egui::Label::new(RichText::new(detail).size(12.0).color(t::faint())).truncate());
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Right to left: the last first.
            for (i, b) in buttons.iter().enumerate().rev() {
                let look = if *b == tr("Delete") { Look { fg: t::danger(), ..Look::small() } } else { Look::small() };
                if controls::button(ui, b, &look).clicked() {
                    clicked = Some(i);
                }
            }
        });
    });
    clicked
}

impl MailApp {
    /// Settings → Signatures and templates.
    pub(super) fn writing_section(&mut self, ui: &mut Ui) {
        let accounts: Vec<(AccountId, String, Color32)> = self.ws.accounts().iter().map(|a| (a.id, a.name.clone(), t::account(a.color))).collect();
        let mut changed = false;

        if accounts.is_empty() {
            card(ui, |ui| muted(ui, tr("Add an account first.")));
        } else {
            let current = self.writing_page.account.filter(|a| accounts.iter().any(|(id, ..)| id == a)).unwrap_or(accounts[0].0);
            self.writing_page.account = Some(current);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (id, name, color) in &accounts {
                    if controls::account_tab(ui, *color, name, *id == current).clicked() && *id != current {
                        self.writing_page.account = Some(*id);
                        self.writing_page.editing = None;
                    }
                }
            });
            ui.add_space(16.0);
            let current = self.writing_page.account.unwrap_or(current);
            changed |= self.writing_lists(ui, current);
            if self.writing_page.editing.is_some() {
                ui.add_space(16.0);
                changed |= self.writing_editor(ui);
            }
        }

        ui.add_space(16.0);
        card(ui, |ui| {
            card_title(ui, tr("Sending"));
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Undo send: a message waits")).size(13.0).color(t::text()));
                let mut delay = self.settings.undo_delay();
                if ui.add(egui::Slider::new(&mut delay, UNDO_MIN..=UNDO_MAX).suffix(" s")).changed() {
                    self.settings.undo_send_seconds = delay;
                    changed = true;
                }
                ui.label(RichText::new(tr("before it goes, with an Undo button.")).size(13.0).color(t::text()));
            });
            controls::row_line(ui);
            changed |= controls::switch_row(ui, &mut self.settings.plain_text, tr("Write new messages in plain text (no formatting or pictures)"), "");
            controls::row_line(ui);
            note(ui, tr("A message scheduled for later is kept on this PC and sent by MailALM at its time if it is running, else as soon as it starts."));
        });

        ui.add_space(16.0);
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                card_title(ui, "Antidote");
                if self.sending.antidote {
                    controls::chip(ui, Some(Icon::Check), tr("Installed"), t::ok(), t::ok_bg());
                } else {
                    controls::chip(ui, None, tr("Not found"), t::muted(), t::raised());
                }
            });
            if self.sending.antidote {
                muted(ui, tr("Antidote is installed: the compose window has its Corrector, Dictionaries and Guides."));
            } else {
                muted(ui, tr("Antidote's connector was not found on this PC: its buttons are hidden."));
            }
            ui.add_enabled_ui(self.sending.antidote, |ui| {
                changed |= controls::switch_row(ui, &mut self.settings.anti_oups, tr("Check each message with Anti-Oups! before it goes"), "");
            });
            note(ui, tr("The text goes to the Antidote installed on this PC only (127.0.0.1), never elsewhere."));
        });

        if changed {
            match self.settings.save() {
                Err(e) => self.warn(e),
                Ok(()) => self.prune_writing_pictures(),
            }
        }
    }

    /// Deletes the pictures the signatures and templates no longer show (after the settings are
    /// saved: the file on the disk never names a picture that is gone).
    fn prune_writing_pictures(&self) {
        let Some(base) = Settings::writing_pictures_dir() else { return };
        for w in &self.settings.writing {
            if let Err(e) = pictures::prune(&base, w) {
                log::warn!("the pictures no longer used by a signature or template could not be deleted: {e}");
            }
        }
    }

    /// Settings → Security: the senders whose pictures from the internet load without asking.
    pub(super) fn pictures_card(&mut self, ui: &mut Ui) {
        let mut remove: Option<String> = None;
        card(ui, |ui| {
            card_title(ui, tr("Pictures from the internet"));
            muted(ui, tr("Blocked in every message, except for these senders. Tracking pictures never load."));
            if self.settings.picture_senders.is_empty() {
                note(ui, tr("No sender approved: use \"Always for this sender\" on a message."));
            }
            for s in &self.settings.picture_senders {
                if list_row(ui, s, "", &[tr("Remove")]).is_some() {
                    remove = Some(s.clone());
                }
            }
        });
        if let Some(s) = remove {
            self.settings.set_pictures_approved(&s, false);
            if let Err(e) = self.settings.save() {
                self.warn(e);
            }
        }
    }

    /// The signature, the templates and the quick replies of `account`, each in its card.
    fn writing_lists(&mut self, ui: &mut Ui, account: AccountId) -> bool {
        let w = self.settings.writing(account).cloned();
        let signature = w.as_ref().map(|w| w.signature.clone()).unwrap_or_default();
        let signature_doc = || w.as_ref().and_then(Writing::signature_document).unwrap_or_default();
        let templates = w.as_ref().map(|w| w.templates.clone()).unwrap_or_default();
        let replies = w.as_ref().map(|w| w.quick_replies.clone()).unwrap_or_default();
        let mut open: Option<(What, Document, String, String, String)> = None;
        let mut delete: Option<What> = None;
        card(ui, |ui| {
            card_title(ui, tr("Signature"));
            let preview = mailalm_compose::plain_text(&import_html(&signature, &[]));
            let preview = if preview.trim().is_empty() { tr("none").to_owned() } else { preview.lines().take(2).collect::<Vec<_>>().join(" · ") };
            ui.add(egui::Label::new(RichText::new(preview).size(13.0).color(t::muted())).wrap());
            if controls::secondary(ui, tr("Edit…")).clicked() {
                open = Some((What::Signature, signature_doc(), String::new(), String::new(), String::new()));
            }
        });
        ui.add_space(16.0);
        controls::two_columns(ui, 760.0, 0.5, |ui, column| {
            if column == 0 {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        card_title(ui, tr("Templates"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if controls::button(ui, tr("New template…"), &Look::outline_accent().icon(Icon::Plus, 14.0)).clicked() {
                                open = Some((What::Template(None), Document::new(), String::new(), String::new(), String::new()));
                            }
                        });
                    });
                    if templates.is_empty() {
                        note(ui, tr("none"));
                    }
                    for (i, tpl) in templates.iter().enumerate() {
                        match list_row(ui, &tpl.name, &tpl.subject, &[tr("Edit…"), tr("Delete")]) {
                            Some(0) => {
                                let doc = w.as_ref().map_or_else(Document::new, |w| w.template_document(tpl));
                                open = Some((What::Template(Some(i)), doc, tpl.name.clone(), tpl.subject.clone(), String::new()));
                            }
                            Some(_) => delete = Some(What::Template(Some(i))),
                            None => {}
                        }
                    }
                });
            } else {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        card_title(ui, tr("Quick replies"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if controls::button(ui, tr("New quick reply…"), &Look::outline_accent().icon(Icon::Plus, 14.0)).clicked() {
                                open = Some((What::QuickReply(None), Document::new(), String::new(), String::new(), String::new()));
                            }
                        });
                    });
                    if replies.is_empty() {
                        note(ui, tr("none"));
                    }
                    for (i, q) in replies.iter().enumerate() {
                        match list_row(ui, &q.name, q.text.lines().next().unwrap_or(""), &[tr("Edit…"), tr("Delete")]) {
                            Some(0) => open = Some((What::QuickReply(Some(i)), Document::new(), q.name.clone(), String::new(), q.text.clone())),
                            Some(_) => delete = Some(What::QuickReply(Some(i))),
                            None => {}
                        }
                    }
                });
            }
        });
        if let Some((what, doc, name, subject, text)) = open {
            self.writing_page.editing =
                Some(Editing { account, what, name, subject, editor: Editor::from_document(doc), toolbar: ToolbarState::default(), text, error: None });
        }
        match delete {
            Some(What::Template(Some(i))) => {
                let w = self.settings.writing_mut(account);
                if i < w.templates.len() {
                    w.templates.remove(i);
                }
                w.drop_unused_pictures();
                self.writing_page.editing = None;
                true
            }
            Some(What::QuickReply(Some(i))) => {
                let w = self.settings.writing_mut(account);
                if i < w.quick_replies.len() {
                    w.quick_replies.remove(i);
                }
                self.writing_page.editing = None;
                true
            }
            _ => false,
        }
    }

    /// The signature, template or quick reply being edited; whether it was saved.
    fn writing_editor(&mut self, ui: &mut Ui) -> bool {
        let Some(e) = &mut self.writing_page.editing else { return false };
        let (mut save, mut cancel, mut picture) = (false, false, false);
        controls::accent_card(ui, |ui| {
            let title = match e.what {
                What::Signature => tr("Signature"),
                What::Template(_) => tr("Template"),
                What::QuickReply(_) => tr("Quick reply"),
            };
            card_title(ui, title);
            if e.what != What::Signature {
                ui.horizontal(|ui| {
                    ui.label(tr("Name"));
                    ui.add(TextEdit::singleline(&mut e.name).desired_width(240.0));
                });
            }
            if matches!(e.what, What::Template(_)) {
                ui.horizontal(|ui| {
                    ui.label(tr("Subject"));
                    ui.add(TextEdit::singleline(&mut e.subject).desired_width(f32::INFINITY));
                });
            }
            if matches!(e.what, What::QuickReply(_)) {
                ui.add(TextEdit::multiline(&mut e.text).desired_rows(4).desired_width(f32::INFINITY));
            } else {
                if toolbar(ui, &mut e.editor, &mut e.toolbar) == Some(ToolbarRequest::InsertImage) {
                    picture = true;
                }
                Frame::new().fill(t::panel()).stroke(Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(Margin::same(8)).show(ui, |ui| {
                    RichEditor::new(&mut e.editor).id(Id::unique("mailalm-writing-editor")).min_height(110.0).show(ui);
                });
                // A picture pasted that could not be put in (too large, too many).
                if let Some(problem) = e.editor.take_problem() {
                    e.error = Some(problem.to_string());
                }
            }
            if let Some(err) = &e.error {
                ui.label(RichText::new(err).color(t::danger()));
            }
            ui.horizontal(|ui| {
                if controls::primary(ui, tr("Save")).clicked() {
                    save = true;
                }
                if controls::secondary(ui, tr("Cancel")).clicked() {
                    cancel = true;
                }
            });
        });
        if cancel {
            self.writing_page.editing = None;
            return false;
        }
        if picture && let Some(picked) = crate::compose::pick_picture() {
            match picked.and_then(|image| e.editor.insert_image(image).map_err(|err| err.to_string())) {
                Ok(()) => e.error = None,
                Err(err) => e.error = Some(err),
            }
        }
        if !save {
            return false;
        }
        // Its pictures under content ids of the account's own, kept beside the settings.
        let mut w = self.settings.writing(e.account).cloned().unwrap_or_else(|| Writing::new(e.account));
        let (doc, pool) = w.with_pictures_of(e.editor.document());
        let html = if doc.is_empty() { String::new() } else { to_html(&doc) };
        if html.len() > MAX_SAVED || e.text.len() > MAX_SAVED {
            e.error = Some(tr("This is too long to keep (256 KB at most).").to_owned());
            return false;
        }
        if e.what != What::Signature && e.name.trim().is_empty() {
            e.error = Some(tr("Give it a name.").to_owned());
            return false;
        }
        let (account, what, name, subject, text) = (e.account, e.what, e.name.trim().to_owned(), e.subject.trim().to_owned(), e.text.clone());
        match what {
            What::Signature => w.signature = html,
            What::Template(at) => {
                let tpl = Template { name, subject, html };
                match at.and_then(|i| w.templates.get_mut(i)) {
                    Some(slot) => *slot = tpl,
                    None => w.templates.push(tpl),
                }
            }
            What::QuickReply(at) => {
                let q = QuickReply { name, text };
                match at.and_then(|i| w.quick_replies.get_mut(i)) {
                    Some(slot) => *slot = q,
                    None => w.quick_replies.push(q),
                }
            }
        }
        w.pictures = pool;
        w.drop_unused_pictures();
        // The pictures' files first: the settings saved next name them.
        if let Some(base) = Settings::writing_pictures_dir()
            && let Err(err) = pictures::write(&base, &w)
        {
            e.error = Some(trf!("The pictures could not be saved: {error}", error = err));
            return false;
        }
        *self.settings.writing_mut(account) = w;
        self.writing_page.editing = None;
        true
    }
}
