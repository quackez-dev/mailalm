//! Settings → Appearance (the theme: dark, light, or as Windows is set) and Settings → Language
//! (English or French), each a card with a segmented choice.

use egui::Ui;

use super::MailApp;
use super::controls::{self, card, card_title, note};
use crate::i18n::{self, Language, tr};
use crate::theme::{self as t, ThemeChoice};

impl MailApp {
    pub(super) fn appearance_section(&mut self, ui: &mut Ui) {
        let mut theme: Option<ThemeChoice> = None;
        card(ui, |ui| {
            card_title(ui, tr("Theme"));
            let options: Vec<(ThemeChoice, &str)> = ThemeChoice::ALL.iter().map(|c| (*c, c.label())).collect();
            theme = controls::segmented(ui, self.settings.theme, &options);
            note(ui, tr("Dark, light, or as Windows is set for its apps: MailALM follows it when it changes."));
        });
        if let Some(choice) = theme {
            self.settings.theme = choice;
            t::apply(ui.ctx(), choice);
            if let Err(e) = self.settings.save() {
                self.warn(e);
            }
        }
    }

    pub(super) fn language_section(&mut self, ui: &mut Ui) {
        let mut language: Option<Language> = None;
        card(ui, |ui| {
            card_title(ui, tr("Language"));
            let options: Vec<(Language, &str)> = Language::ALL.iter().map(|l| (*l, l.label())).collect();
            language = controls::segmented(ui, self.settings.language, &options);
            note(ui, tr("The interface changes at once. Messages are shown as they were written."));
        });
        if let Some(choice) = language {
            self.settings.language = choice;
            i18n::set_language(choice);
            if let Err(e) = self.settings.save() {
                self.warn(e);
            }
        }
    }
}
