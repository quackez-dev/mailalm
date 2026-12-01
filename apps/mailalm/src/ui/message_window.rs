//! A message in a window of its own, as eM Client opens one: a double-click on a message of the
//! list, or a click on a card of the new-mail popup. The window shows what the reading pane shows,
//! with the same actions: the pane's code draws it, with the app's reading state (the message
//! open, its view, the selection) swapped for the window's while it does.
//!
//! An action that takes the message away (Delete, Archive, Move, Junk) closes its window. What asks
//! the user in a dialog (an attachment's review, leaving a mailing list, deleting for good) is asked
//! in the main window, brought forward.

use egui::{Key, Ui, ViewportBuilder, ViewportCommand, ViewportId};
use mailalm_engine::Command;
use mailalm_model::Change;

use super::MailApp;
use crate::i18n::tr;
use crate::mailbox::{MessageKey, Reading};
use crate::reading::MessageView;

pub(super) struct MessageWindow {
    key: MessageKey,
    /// The message, as the reading pane has it (`None` only while the pane draws it, swapped).
    reading: Option<Reading>,
    view: Option<MessageView>,
    /// To bring in front at the next frame (opened, or asked for again).
    raise: bool,
}

impl MessageWindow {
    pub(super) fn key(&self) -> &MessageKey {
        &self.key
    }
}

impl MailApp {
    /// Opens a message in its window, or brings its window in front. Opening it marks it read,
    /// as the reading pane does.
    pub(super) fn open_window(&mut self, key: MessageKey) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.key == key) {
            w.raise = true;
            return;
        }
        // Already read in the pane: the window starts with it.
        let loaded = self.reading.as_ref().filter(|r| r.key == key).and_then(|r| r.parsed.clone());
        let html = loaded
            .as_ref()
            .and_then(|_| self.message_view.as_ref().filter(|v| v.key == key).and_then(MessageView::html).cloned().map(Box::new));
        if loaded.is_none() {
            self.send(key.account, Command::Open { folder: key.folder.clone(), uid: key.uid });
        }
        if self.summary_of(&key).is_some_and(|s| !s.flags.seen) {
            self.send(key.account, Command::Apply(Change::SetSeen { folder: key.folder.clone(), uids: vec![key.uid], seen: true }));
            self.mark_hit(&key, |s| s.flags.seen = true);
        }
        let reading = Reading { key: key.clone(), parsed: loaded, html, error: None };
        self.windows.push(MessageWindow { key, reading: Some(reading), view: None, raise: true });
    }

    /// The window of a message, if it has one open.
    pub(super) fn window_of(&self, key: &MessageKey) -> Option<usize> {
        self.windows.iter().position(|w| &w.key == key)
    }

    /// A message has arrived from its account: its windows take it (`poll`).
    pub(super) fn window_message(&mut self, key: &MessageKey, parsed: &mailalm_mime::Parsed, html: Option<&mailalm_mime::HtmlBody>) {
        for w in self.windows.iter_mut().filter(|w| &w.key == key) {
            if let Some(r) = &mut w.reading {
                r.parsed = Some(Box::new(parsed.clone()));
                r.html = html.cloned().map(Box::new);
                r.error = None;
            }
            // Opened again: shown anew.
            w.view = None;
        }
    }

    /// A message could not be read: its windows say why (`poll`).
    pub(super) fn window_unavailable(&mut self, key: &MessageKey, reason: &str) {
        for w in self.windows.iter_mut().filter(|w| &w.key == key) {
            if let Some(r) = &mut w.reading {
                r.error = Some(reason.to_owned());
            }
        }
    }

    /// Runs `f` with the window `i`'s message as the one open: the pane's code and the actions
    /// on the message open act on it. The app's own is put back after.
    pub(super) fn as_window<R>(&mut self, i: usize, f: impl FnOnce(&mut Self) -> R) -> R {
        let key = self.windows[i].key.clone();
        std::mem::swap(&mut self.reading, &mut self.windows[i].reading);
        std::mem::swap(&mut self.message_view, &mut self.windows[i].view);
        let selected = self.selected.replace(key.clone());
        let selection = std::mem::take(&mut self.selection);
        self.selection.only(key);
        self.in_window = true;
        let result = f(self);
        self.in_window = false;
        self.selected = selected;
        self.selection = selection;
        std::mem::swap(&mut self.reading, &mut self.windows[i].reading);
        std::mem::swap(&mut self.message_view, &mut self.windows[i].view);
        result
    }

    /// Shows the message windows; closes those closed, and those whose message went away.
    pub(super) fn message_windows(&mut self, ui: &mut Ui) {
        if self.windows.is_empty() {
            return;
        }
        let ctx = ui.ctx().clone();
        let mut closed: Vec<usize> = Vec::new();
        for i in 0..self.windows.len() {
            let key = self.windows[i].key.clone();
            let title = self
                .summary_of(&key)
                .map(|s| s.subject.trim().to_owned())
                .or_else(|| self.windows[i].reading.as_ref().and_then(|r| r.parsed.as_ref()).map(|p| p.subject.trim().to_owned()))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| tr("(no subject)").to_owned());
            let raise = std::mem::take(&mut self.windows[i].raise);
            let builder = ViewportBuilder::default()
                .with_title(format!("{title} · MailALM"))
                .with_app_id("mailalm")
                // Its own icon in the taskbar, as the main window's.
                .with_icon(crate::app_icon::icon())
                .with_inner_size([980.0, 780.0])
                .with_min_inner_size([480.0, 360.0]);
            let asked_before = (self.review.is_some(), self.leave_list.is_some(), self.confirm_delete.is_some());
            let close = self.as_window(i, |app| {
                let mut close = false;
                ctx.show_viewport_immediate(ViewportId::from_hash_of(("mailalm-message", key.account.0, key.folder.as_str(), key.uid)), builder, |ui, _class| {
                    let c = ui.ctx().clone();
                    if raise {
                        c.send_viewport_cmd(ViewportCommand::Minimized(false));
                        c.send_viewport_cmd(ViewportCommand::Focus);
                    }
                    if c.input(|i| i.viewport().close_requested()) {
                        close = true;
                    }
                    // Esc closes the window; Delete deletes its message, as in the list.
                    if !c.egui_wants_keyboard_input() && app.review.is_none() {
                        let (escape, delete) = c.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Delete)));
                        if escape {
                            close = true;
                        } else if delete {
                            app.delete_selected();
                        }
                    }
                    app.reading_pane(ui);
                });
                // Taken away (deleted, moved), or another message opened in its place: closed.
                close || app.reading.as_ref().is_none_or(|r| r.key != key)
            });
            if close {
                closed.push(i);
            }
            // A dialog asked for from the window is in the main window: brought forward.
            let asked_after = (self.review.is_some(), self.leave_list.is_some(), self.confirm_delete.is_some());
            if (asked_after.0 && !asked_before.0) || (asked_after.1 && !asked_before.1) || (asked_after.2 && !asked_before.2) {
                self.show_main_window(&ctx);
            }
        }
        for i in closed.into_iter().rev() {
            self.windows.remove(i);
        }
        // The messages a window took away: the main window's open one moves on too.
        let removed = std::mem::take(&mut self.window_removed);
        if !removed.is_empty() && self.selected.as_ref().is_some_and(|k| removed.contains(k)) {
            self.select_after_removal_of(&removed);
        }
    }
}
