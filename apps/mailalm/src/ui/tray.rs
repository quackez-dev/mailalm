//! The notification area's icon (`tray.rs`), as the main window sees it: what was asked through
//! it, done from `logic` (which runs even while the window is hidden or minimized), the window
//! hidden there at a start from Windows, and the tooltip's unread count. Closing the window into
//! the notification area is in `ui/quit.rs`, with the rest of closing.

use egui::{ViewportCommand, ViewportId};
use mailalm_model::NewMail;

use super::{MailApp, Page};
use crate::accounts::AccountForm;
use crate::i18n::trf;
use crate::tray::Action;

/// Hides the main window in the notification area: out of the taskbar, MailALM running.
pub(super) fn hide_main_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(false));
}

impl MailApp {
    pub(super) fn tray_tick(&mut self, ctx: &egui::Context) {
        if self.tray.is_none() {
            return;
        }
        // Started by Windows at sign-in: hidden in the first pass, the very one after which
        // eframe shows the window (it shows it after its first frame, whatever the builder says),
        // so that it is not seen, or for an instant at most.
        if std::mem::take(&mut self.start_in_tray) {
            hide_main_window(ctx);
        }
        // The unified inbox's count, as the folder pane shows it.
        let tip = if self.ws.accounts().is_empty() { "MailALM".to_owned() } else { trf!("MailALM · {count} unread", count = self.unified_unread()) };
        let actions = match &mut self.tray {
            Some(tray) => {
                tray.set_tip(&tip);
                tray.actions()
            }
            None => Vec::new(),
        };
        for action in actions {
            match action {
                Action::Show => self.show_main_window(ctx),
                // As the New mail button: from the current account, or the account chosen in its
                // menu (in the main window, then shown), or a first account added.
                Action::NewMail => match self.ws.new_mail() {
                    NewMail::From(id) => self.new_mail_from(id),
                    NewMail::ChooseAccount => {
                        self.page = Page::Mail;
                        self.show_main_window(ctx);
                        self.open_create_menu(self.new_mail_at);
                    }
                    NewMail::NoAccount => {
                        self.show_main_window(ctx);
                        self.form = Some(AccountForm::new());
                    }
                },
                // As F9.
                Action::SyncAll => {
                    if !self.ws.accounts().is_empty() {
                        self.sync_all();
                    }
                }
                Action::Quit => self.quit_for_real(ctx),
            }
        }
    }
}
