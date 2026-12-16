//! A message's text in the reading pane (PLAN.md section 10.2). An HTML message is shown
//! formatted: laid out by MailALM (`mailalm_compose::MessageHtml`: no web engine, nothing run,
//! nothing fetched; its tables, colours, sizes, widths and buttons kept, from inline styles and
//! HTML attributes only) and drawn by `mailalm_compose::HtmlReader`. A plain-text message is
//! shown as it is.
//!
//! - Links: only `http`, `https` and `mailto` ones are links at all. Pointed at, they say their
//!   real domain and what is odd about them (`links`); clicked, they ask first, then open the
//!   browser or a new message.
//! - Pictures from the internet are blocked: a banner offers to load them for this message, or
//!   always for this sender; even then only some are fetched (`pictures`).
//! - A picture shown can be copied, or saved where the user chooses ([`ViewAction::SavePicture`]).

use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{Frame, Id, Margin, RichText};
use mailalm_compose::{HtmlReader, InlineImage, MessageHtml, RemoteImage};
use mailalm_mime::HtmlBody;

use crate::compose::editor_images;
use crate::i18n::{tr, trf};
use crate::links::{self, LinkCheck, Opens};
use crate::mailbox::MessageKey;
use crate::pictures::{self, Fetched};
use crate::theme as t;

/// What the reading pane is asked to do.
pub enum ViewAction {
    /// Open this web address in the browser (the user confirmed).
    OpenWeb(String),
    /// Write a message (a `mailto:` link the user confirmed).
    Write { to: String, subject: String, body: String },
    /// Load this sender's pictures from now on.
    ApproveSender,
    /// Save a picture of the message where the user chooses; `name` is the one it has, if any.
    SavePicture { name: String, image: InlineImage },
}

/// A message's text as the reading pane shows it.
pub struct MessageView {
    pub key: MessageKey,
    html: Option<Box<HtmlBody>>,
    /// The pictures the message carries (`cid:`).
    provided: Vec<InlineImage>,
    /// The HTML, laid out by MailALM (`None`: plain text).
    page: Option<MessageHtml>,
    remote: Vec<RemoteImage>,
    loaded: Vec<(String, InlineImage)>,
    failed: usize,
    loading: Option<Receiver<Fetched>>,
    /// Loading was asked for (for this message, or by its sender's approval).
    asked: bool,
    serial: u64,
    /// A link clicked, waiting for the user's confirmation.
    confirm: Option<(String, LinkCheck)>,
}

impl MessageView {
    /// The view of a message; `html` is its HTML version, when it has one.
    pub fn new(key: MessageKey, html: Option<Box<HtmlBody>>, serial: u64) -> Self {
        let provided = html.as_ref().map(|h| editor_images(&h.images)).unwrap_or_default();
        let mut v = MessageView { key, html, provided, page: None, remote: Vec::new(), loaded: Vec::new(), failed: 0, loading: None, asked: false, serial, confirm: None };
        v.convert();
        v
    }

    fn convert(&mut self) {
        let Some(h) = &self.html else { return };
        let mut page = MessageHtml::new(&h.html, &self.provided, &self.loaded);
        // Built again as web pictures arrive: the pictures already on the GPU are kept, not
        // decoded and uploaded again each time.
        if let Some(old) = self.page.take() {
            page.keep_pictures_of(old);
        }
        self.remote = page.remote().to_vec();
        self.page = Some(page);
    }

    /// Whether the message is shown formatted (it has an HTML version).
    pub fn formatted(&self) -> bool {
        self.page.is_some()
    }

    /// The message's HTML version, to quote it in a reply or a forward.
    pub fn html(&self) -> Option<&HtmlBody> {
        self.html.as_deref()
    }

    /// Starts fetching the message's web pictures (those [`pictures::plan`] allows).
    pub fn load_pictures(&mut self, ctx: &egui::Context) {
        if self.asked {
            return;
        }
        self.asked = true;
        let plan = pictures::plan(&self.remote);
        if !plan.fetch.is_empty() {
            self.loading = Some(pictures::start(ctx, plan.fetch, self.serial));
        }
    }

    /// Takes in the pictures fetched since the last frame.
    pub fn poll(&mut self) {
        let Some(rx) = &self.loading else { return };
        let mut got = false;
        loop {
            match rx.try_recv() {
                Ok((url, Ok(image))) => {
                    self.loaded.push((url, image));
                    got = true;
                }
                Ok((url, Err(e))) => {
                    log::info!("a picture of the message was not shown ({}): {e}", url.chars().take(120).collect::<String>());
                    self.failed += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.loading = None;
                    break;
                }
            }
        }
        if got {
            self.convert();
        }
    }

    /// Whether the message has pictures from the internet (shown, or blocked): the header's slim
    /// line then says so ([`Self::pictures_banner`]).
    pub fn has_pictures(&self) -> bool {
        !(self.remote.is_empty() && self.loaded.is_empty())
    }

    /// What the header's slim line says of the pictures from the internet; `sender` is who sent
    /// the message, and `may_approve` whether "Always for this sender" is offered: only for a
    /// message whose sender checks passed for that address, out of Junk (R-7).
    pub fn pictures_banner(&mut self, ui: &mut egui::Ui, sender: &str, may_approve: bool) -> Option<ViewAction> {
        if !self.has_pictures() {
            return None;
        }
        let plan = pictures::plan(&self.remote);
        let mut action = None;
        // The mockup's slim line (CompactReading, 2): its picture icon, the texts in 12 points,
        // the buttons as links.
        let link = |text: &str| egui::Button::new(RichText::new(text).size(12.0).color(t::accent_text())).frame_when_inactive(false).small();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (icon, _) = ui.allocate_exact_size(egui::Vec2::splat(13.0), egui::Sense::hover());
            crate::icons::paint(ui.painter(), icon, crate::icons::Icon::Image, t::muted());
            let mut notes: Vec<String> = Vec::new();
            if plan.trackers > 0 {
                notes.push(if plan.trackers == 1 { tr("1 tracking picture never loads").to_owned() } else { trf!("{count} tracking pictures never load", count = plan.trackers) });
            }
            if plan.insecure > 0 {
                notes.push(if plan.insecure == 1 { tr("1 not over https, not loaded").to_owned() } else { trf!("{count} not over https, not loaded", count = plan.insecure) });
            }
            if plan.over > 0 {
                notes.push(if plan.over == 1 {
                    trf!("1 beyond the first {max}, not loaded", max = pictures::MAX_PICTURES)
                } else {
                    trf!("{count} beyond the first {max}, not loaded", count = plan.over, max = pictures::MAX_PICTURES)
                });
            }
            if self.loading.is_some() {
                ui.spinner();
                ui.label(RichText::new(trf!("Loading the pictures… {done} of {total}", done = self.loaded.len() + self.failed, total = plan.fetch.len() + self.loaded.len())).size(12.0).color(t::muted()));
            } else if self.asked {
                let mut text = if self.loaded.len() == 1 { tr("1 picture from the internet shown").to_owned() } else { trf!("{count} pictures from the internet shown", count = self.loaded.len()) };
                if self.failed == 1 {
                    text.push_str(tr(", 1 could not be"));
                } else if self.failed > 1 {
                    text.push_str(&trf!(", {count} could not be", count = self.failed));
                }
                ui.label(RichText::new(text).size(12.0).color(t::muted()));
            } else if plan.fetch.is_empty() {
                ui.label(RichText::new(tr("Pictures from the internet are blocked.")).size(12.0).color(t::muted()));
            } else {
                ui.label(RichText::new(trf!("Pictures from the internet are blocked ({count}).", count = plan.fetch.len())).size(12.0).color(t::muted()));
                if ui.add(link(tr("Load for this message"))).on_hover_text(tr("Fetches them now: their servers see that the message was opened, and from where.")).clicked() {
                    self.load_pictures(ui.ctx());
                }
                if may_approve && !sender.is_empty() && ui.add(link(tr("Always for this sender"))).on_hover_text(trf!("Loads the pictures of {sender}'s messages without asking (Settings, Writing and reading)", sender = sender)).clicked() {
                    self.load_pictures(ui.ctx());
                    action = Some(ViewAction::ApproveSender);
                }
            }
            if !notes.is_empty() {
                ui.label(RichText::new(format!("· {}", notes.join(" · "))).size(11.5).color(t::faint()));
            }
        });
        action
    }

    /// The text: formatted, with its links checked, or plain. A picture the user asked to save is
    /// returned.
    pub fn body(&mut self, ui: &mut egui::Ui, text: &str) -> Option<ViewAction> {
        let Some(page) = &mut self.page else {
            ui.add(egui::Label::new(RichText::new(text).size(14.0)).selectable(true).wrap());
            return None;
        };
        let bold = crate::fonts::bold(14.0).family;
        let response = HtmlReader::new(page).id(Id::unique(("mailalm-reading", &self.key))).bold_family(bold).background(t::panel()).show(ui);
        if let Some(hit) = page.hovered_link().cloned() {
            let check = links::check(hit.link.as_str(), &hit.text);
            response.on_hover_ui_at_pointer(|ui| {
                ui.set_max_width(420.0);
                ui.label(RichText::new(trf!("Goes to {domain}", domain = check.domain)).strong());
                for w in &check.warnings {
                    ui.label(RichText::new(w).size(12.0).color(t::warn()));
                }
                ui.label(RichText::new(clip(hit.link.as_str(), 200)).size(11.0).color(t::faint()));
            });
        }
        if let Some(hit) = page.take_clicked_link() {
            let check = links::check(hit.link.as_str(), &hit.text);
            self.confirm = Some((hit.link.as_str().to_owned(), check));
        }
        let image = page.take_picture_to_save()?;
        Some(ViewAction::SavePicture { name: self.picture_name(&image.content_id), image })
    }

    /// The name of a picture shown: the file name the message gives it, or the end of its web
    /// address; empty without one.
    fn picture_name(&self, content_id: &str) -> String {
        let carried = self.html.as_ref().and_then(|h| h.images.iter().find(|i| i.content_id == content_id)).map(|i| i.name.clone());
        let web = || self.loaded.iter().find(|(_, i)| i.content_id == content_id).map(|(url, _)| pictures::name_in_address(url).to_owned());
        carried.or_else(web).unwrap_or_default()
    }

    /// The confirmation a clicked link asks for.
    pub fn link_dialog(&mut self, ctx: &egui::Context) -> Option<ViewAction> {
        let (url, check) = self.confirm.as_ref()?;
        let mut answer: Option<bool> = None;
        let mail = matches!(check.opens, Some(Opens::Mail { .. }));
        let m = egui::Modal::new(Id::unique("mailalm-confirm-link")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.heading(if mail { tr("Write to this address?") } else { tr("Open this link?") });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(if mail { tr("Domain:") } else { tr("Site:") }).color(t::muted()));
                ui.label(RichText::new(&check.domain).strong().size(15.0));
            });
            if let Some(u) = &check.unicode {
                ui.label(RichText::new(trf!("written in the message as {unicode}", unicode = u)).size(12.0).color(t::faint()));
            }
            ui.add(egui::Label::new(RichText::new(clip(url, 600)).size(11.5).color(t::faint())).selectable(true).wrap());
            if !check.warnings.is_empty() {
                ui.add_space(6.0);
                Frame::new().fill(t::warn_bg()).corner_radius(6).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                    for w in &check.warnings {
                        ui.label(RichText::new(w).color(t::warn()));
                    }
                });
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                match &check.opens {
                    Some(Opens::Web(_)) => {
                        if ui.button(tr("Open in the browser")).clicked() {
                            answer = Some(true);
                        }
                    }
                    Some(Opens::Mail { .. }) => {
                        if ui.button(tr("Write a message")).clicked() {
                            answer = Some(true);
                        }
                    }
                    None => {
                        ui.label(RichText::new(tr("This link cannot be opened.")).color(t::danger()));
                    }
                }
                if ui.button(tr("Cancel")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some(false);
        }
        let yes = answer?;
        let (_, check) = self.confirm.take()?;
        if !yes {
            return None;
        }
        match check.opens? {
            Opens::Web(url) => Some(ViewAction::OpenWeb(url)),
            Opens::Mail { to, subject, body } => Some(ViewAction::Write { to, subject, body }),
        }
    }
}

/// At most `n` characters of `s`, without control characters.
fn clip(s: &str, n: usize) -> String {
    let mut out: String = s.chars().filter(|c| !c.is_control()).take(n).collect();
    if s.chars().count() > n {
        out.push('…');
    }
    out
}
