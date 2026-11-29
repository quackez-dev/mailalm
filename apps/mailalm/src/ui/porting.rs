//! Import and export (C6): Settings → Import and export, the export entries of More ▾ (a message
//! as `.eml` or PDF, the folder shown as `.mbox`), the window of the job under way (its progress
//! and Cancel), and "On this PC" in the folder pane: the mail imported, kept on this computer
//! only, which no server ever sees.

use egui::{Id, RichText, Ui};
use mailalm_store::Store;

use super::controls::{self, Look, card, card_title, muted, note};
use super::{MailApp, View, folder_row, section};
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::local::{self, Job, LOCAL, LOCAL_NAME, Source};
use crate::mailbox::MessageKey;
use crate::settings::Settings;
use crate::theme as t;
use crate::time;

/// An export asked from More ▾, done once the menu is closed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Export {
    Eml,
    Pdf,
    Mbox,
}

/// The imports' and exports' state.
#[derive(Default)]
pub(in crate::ui) struct PortingState {
    job: Option<Job>,
    /// The end of the last job: its title, and what it did or why it stopped.
    last: Option<(String, Result<String, String>)>,
    /// eM Client's help is shown.
    em_client: bool,
    /// A folder of "On this PC" to delete, waiting for the user's confirmation.
    delete: Option<String>,
    /// An export chosen in More ▾.
    export: Option<Export>,
}

impl MailApp {
    /// A cache to read from: an account's, or the mail kept on this PC.
    fn store_of(&self, account: mailalm_model::AccountId) -> Result<Store, String> {
        let opened = if account == LOCAL { self.local.store() } else { Store::open(&Settings::cache_dir(), account) };
        opened.map_err(|e| trf!("MailALM's cache can't be opened: {error}", error = e))
    }

    fn start_import(&mut self, source: Source) {
        if self.porting.job.is_some() {
            self.say(tr("An import or an export is already under way."));
            return;
        }
        match self.local.import(source, std::sync::Arc::clone(&self.wake)) {
            Ok(job) => {
                self.porting.last = None;
                self.porting.job = Some(job);
            }
            Err(e) => self.warn(e),
        }
    }

    /// The export entries of More ▾ (in its menu).
    pub(super) fn export_menu(&mut self, ui: &mut Ui) {
        let message = self.selected.is_some();
        let folder = matches!(self.view, View::Folder(..));
        if ui.add_enabled(message, egui::Button::new(tr("Save as .eml…"))).on_hover_text(tr("The message as the server sent it")).clicked() {
            self.porting.export = Some(Export::Eml);
            ui.close();
        }
        if ui.add_enabled(message, egui::Button::new(tr("Save as PDF…"))).on_hover_text(tr("Its header and its text")).clicked() {
            self.porting.export = Some(Export::Pdf);
            ui.close();
        }
        if ui.add_enabled(folder, egui::Button::new(tr("Export this folder as .mbox…"))).on_hover_text(tr("The messages of the folder MailALM has cached")).clicked() {
            self.porting.export = Some(Export::Mbox);
            ui.close();
        }
    }

    /// Asks where to save, then exports.
    fn run_export(&mut self, what: Export) {
        match what {
            Export::Eml | Export::Pdf => {
                let Some(key) = self.selected.clone() else { return };
                if let Err(e) = self.export_message(&key, what) {
                    self.warn(e);
                }
            }
            Export::Mbox => {
                let View::Folder(id, folder) = self.view.clone() else { return };
                let Some(path) = self.folder_path(id, &folder) else { return };
                if self.porting.job.is_some() {
                    self.say(tr("An import or an export is already under way."));
                    return;
                }
                let name = self.boxes.account(id).and_then(|s| s.folder(&path)).map_or_else(|| path.clone(), |f| f.name().to_owned());
                let suggested = mailalm_porting::eml::file_name(&name, "mbox");
                let Some(to) = rfd::FileDialog::new().set_title(tr("Export the folder as .mbox")).set_file_name(suggested).add_filter("mbox", &["mbox"]).save_file() else { return };
                let result = self.store_of(id).and_then(|store| local::export_mbox(store, path, to, std::sync::Arc::clone(&self.wake)));
                match result {
                    Ok(job) => {
                        self.porting.last = None;
                        self.porting.job = Some(job);
                    }
                    Err(e) => self.warn(e),
                }
            }
        }
    }

    fn export_message(&mut self, key: &MessageKey, what: Export) -> Result<(), String> {
        let store = self.store_of(key.account)?;
        let summary = self.summary_of(key).cloned().unwrap_or_default();
        let (ext, title) = if what == Export::Pdf { ("pdf", tr("Save the message as PDF")) } else { ("eml", tr("Save the message as .eml")) };
        let suggested = mailalm_porting::eml::file_name(&summary.subject, ext);
        let Some(to) = rfd::FileDialog::new().set_title(title).set_file_name(suggested).add_filter(ext, &[ext]).save_file() else { return Ok(()) };
        let not_cached = tr("This message is not in MailALM's cache yet: open it once, then save it.");
        if what == Export::Pdf {
            let raw = store.message(&key.folder, key.uid).ok_or(not_cached)?;
            mailalm_porting::pdf::export(&raw, &time::long(summary.date), &to).map_err(|e| trf!("The PDF could not be written: {error}", error = e))?;
        } else {
            if !store.has_message(&key.folder, key.uid) {
                return Err(not_cached.to_owned());
            }
            mailalm_porting::eml::export(&store, &key.folder, key.uid, &to).map_err(|e| trf!("The message could not be saved: {error}", error = e))?;
        }
        self.say(trf!("Saved as {path}.", path = to.display()));
        Ok(())
    }

    /// Settings → Import and export.
    pub(super) fn porting_section(&mut self, ui: &mut Ui) {
        let busy = self.porting.job.is_some();
        let mut chosen: Option<Source> = None;
        let mut export = false;
        let mut em_client = false;
        let place = tr(LOCAL_NAME);
        card(ui, |ui| {
            card_title(ui, tr("Import"));
            muted(ui, &trf!("Imported mail goes to \"{place}\", a folder tree kept on this computer only: nothing is sent to a server. Each file is read with the limits received mail has; damaged or oversized messages are left out and counted.", place = place));
            ui.add_enabled_ui(!busy, |ui| {
                // Each source on its line: what it is, and its button.
                let row = |ui: &mut Ui, label: &str, hover: &str| -> bool {
                    controls::row_line(ui);
                    let mut clicked = false;
                    ui.horizontal(|ui| {
                        let r = ui.label(RichText::new(label).size(13.0).color(t::text()));
                        if !hover.is_empty() {
                            let _ = r.on_hover_text(hover);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            clicked = controls::button(ui, tr("Choose…"), &Look::secondary().icon(Icon::Download, 14.0)).clicked();
                        });
                    });
                    clicked
                };
                if row(ui, tr("Import .eml files…"), "")
                    && let Some(files) = rfd::FileDialog::new().set_title(tr("Import .eml files")).add_filter(tr("Messages"), &["eml"]).pick_files()
                {
                    chosen = Some(Source::EmlFiles(files));
                }
                if row(ui, tr("Import a folder of .eml files…"), "") && let Some(dir) = rfd::FileDialog::new().set_title(tr("Import a folder of .eml files")).pick_folder() {
                    chosen = Some(Source::EmlTree(dir));
                }
                if row(ui, tr("Import an .mbox file…"), "") && let Some(file) = rfd::FileDialog::new().set_title(tr("Import an .mbox file")).pick_file() {
                    chosen = Some(Source::MboxFile(file));
                }
                if row(ui, tr("Import a Thunderbird profile or a folder of .mbox files…"), tr("Thunderbird: its profile's Mail\\Local Folders or ImapMail\\<server> folder"))
                    && let Some(dir) = rfd::FileDialog::new().set_title(tr("Import a Thunderbird mail folder")).pick_folder()
                {
                    chosen = Some(Source::MboxTree(dir));
                }
                if row(ui, tr("Import an Outlook data file (.pst, .ost)…"), "")
                    && let Some(file) = rfd::FileDialog::new().set_title(tr("Import an Outlook data file")).add_filter(tr("Outlook data files"), &["pst", "ost"]).pick_file()
                {
                    chosen = Some(Source::Outlook(file));
                }
                controls::row_line(ui);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("From eM Client…")).size(13.0).color(t::text()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if self.porting.em_client { tr("Hide the steps") } else { tr("Show the steps") };
                        if controls::button(ui, label, &Look::secondary().icon(Icon::Help, 14.0)).clicked() {
                            em_client = true;
                        }
                    });
                });
            });
            if self.porting.em_client {
                controls::inset(ui, |ui| {
                    ui.label(RichText::new(mailalm_porting::EM_CLIENT_HELP).size(12.5).color(t::accent_text()));
                });
            }
            if busy {
                note(ui, tr("An import or an export is under way: its window shows how far it is."));
            }
        });
        ui.add_space(16.0);
        card(ui, |ui| {
            card_title(ui, tr("Export"));
            muted(ui, tr("Export: a message as .eml or PDF, or the folder shown as .mbox, from More ▾ in the command bar."));
            if matches!(self.view, View::Folder(..)) && ui.add_enabled_ui(!busy, |ui| controls::secondary(ui, &trf!("Export {folder} as .mbox…", folder = self.view_name()))).inner.clicked() {
                export = true;
            }
            note(ui, tr("Mail kept on this PC is read, searched and moved between its own folders; moving it to an account's server isn't possible yet."));
        });
        if em_client {
            self.porting.em_client = !self.porting.em_client;
        }
        if let Some(source) = chosen {
            self.start_import(source);
        }
        if export {
            self.run_export(Export::Mbox);
        }
    }

    /// "On this PC" in the folder pane, when it holds mail (or an import is under way).
    pub(super) fn local_pane(&mut self, ui: &mut Ui) {
        let folders: Vec<(String, String, usize, u32)> =
            self.boxes.account(LOCAL).map(|s| s.folders.iter().map(|f| (f.path.clone(), f.name().to_owned(), f.depth(), f.unread)).collect()).unwrap_or_default();
        if folders.is_empty() && self.porting.job.is_none() {
            return;
        }
        section(ui, &tr(LOCAL_NAME).to_uppercase());
        if folders.is_empty() {
            ui.label(RichText::new(format!("  {}", tr("Importing…"))).size(12.0).color(t::faint()));
        }
        let current = match &self.view {
            View::Folder(LOCAL, Some(p)) => Some(p.clone()),
            _ => None,
        };
        let mut open: Option<String> = None;
        for (path, name, depth, unread) in folders {
            let row = folder_row(ui, 10.0 + 14.0 * depth as f32, current.as_deref() == Some(path.as_str()), &name, unread);
            if row.clicked() {
                open = Some(path.clone());
            }
            row.context_menu(|ui| {
                if ui.button(tr("Delete this folder…")).clicked() {
                    self.porting.delete = Some(path.clone());
                    ui.close();
                }
            });
        }
        if let Some(path) = open {
            self.set_view(View::Folder(LOCAL, Some(path)));
        }
    }

    /// The window of the job under way, or of its end; the folder deletion's confirmation; the
    /// export chosen in More ▾.
    pub(super) fn porting_window(&mut self, ui: &mut Ui) {
        if let Some(what) = self.porting.export.take() {
            self.run_export(what);
        }
        let ctx = ui.ctx().clone();
        let running = self.porting.job.as_ref().map(|j| (j.title.clone(), j.status()));
        if let Some((title, status)) = running {
            if let Some(end) = status.finished.clone() {
                self.porting.last = Some((title, end));
                self.porting.job = None;
                // What came in is shown at once in the folder of this PC shown.
                if let View::Folder(LOCAL, Some(p)) = &self.view {
                    self.local.send(mailalm_engine::Command::View(p.clone()));
                }
            } else {
                let mut cancel = false;
                let (fraction, text) = if status.exported.1 > 0 {
                    let (done, total) = status.exported;
                    (done as f32 / total as f32, trf!("{done} of {total} messages", done = done, total = total))
                } else {
                    let p = status.progress;
                    let fraction = if p.total > 0 { (p.done as f64 / p.total as f64) as f32 } else { 0.0 };
                    (fraction, trf!("{count} messages in, {skipped} left out", count = p.messages, skipped = p.skipped))
                };
                let _ = egui::Window::new(title.as_str()).id(Id::unique("mailalm-porting-job")).collapsible(false).resizable(false).default_width(420.0).show(&ctx, |ui| {
                    ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).text(text));
                    ui.label(RichText::new(tr("You can go on working meanwhile.")).size(12.0).color(t::muted()));
                    if ui.button(tr("Cancel")).on_hover_text(tr("What came in before stays; an export writes no file")).clicked() {
                        cancel = true;
                    }
                });
                if cancel && let Some(job) = &self.porting.job {
                    job.cancel();
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(300));
            }
        }
        let mut close = false;
        if let Some((title, end)) = &self.porting.last {
            let _ = egui::Window::new(title.as_str()).id(Id::unique("mailalm-porting-end")).collapsible(false).resizable(false).default_width(460.0).show(&ctx, |ui| {
                match end {
                    Ok(text) => ui.label(text.as_str()),
                    Err(e) => ui.label(RichText::new(e.as_str()).color(t::danger())),
                };
                if ui.button(tr("Close")).clicked() {
                    close = true;
                }
            });
        }
        if close {
            self.porting.last = None;
        }
        if let Some(path) = self.porting.delete.clone() {
            let mut answer: Option<bool> = None;
            let m = egui::Modal::new(Id::unique("mailalm-delete-local-folder")).show(&ctx, |ui| {
                ui.set_width(440.0);
                ui.heading(tr("Delete this folder?"));
                ui.add_space(6.0);
                ui.label(trf!("\"{folder}\", the folders under it and their messages are removed from this PC. They can't be brought back (the files they were imported from are untouched).", folder = path));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(tr("Delete")).clicked() {
                        answer = Some(true);
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        answer = Some(false);
                    }
                });
            });
            if m.should_close() && answer.is_none() {
                answer = Some(false);
            }
            if let Some(yes) = answer {
                self.porting.delete = None;
                if yes {
                    if self.selected.as_ref().is_some_and(|k| k.account == LOCAL) {
                        self.selected = None;
                        self.reading = None;
                    }
                    if let Err(e) = self.local.delete_folder(path, std::sync::Arc::clone(&self.wake)) {
                        self.warn(e);
                    }
                }
            }
        }
    }
}
