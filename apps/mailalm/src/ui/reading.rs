//! The reading pane: the message's header, its security banners (the sender that fails DMARC,
//! the pictures from the internet), its attachments (locked until reviewed), its invitation, and
//! its text (`crate::reading`); leaving its mailing list after a confirmation that says exactly
//! what happens (S4).

use egui::{Align, Button, Color32, Frame, Id, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke, Ui, Vec2, pos2, vec2};
use mailalm_engine::{Command, UnsubscribeHow};
use mailalm_mime::{AttachmentInfo, Outgoing, Unsubscribe};
use mailalm_model::{FolderRole, Person};
use mailalm_safety::{Authentication, Verdict};

use super::{MailApp, MenuPlace, avatar_color, menu_item, menu_of, pane_button, paint_avatar, people, size_text};
use crate::agenda::Ctx;
use crate::attachments::{self, Review};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::local::LOCAL;
use crate::mailbox::MessageKey;
use crate::reading::{MessageView, ViewAction};
use crate::theme as t;
use crate::time;

/// A mailing list to leave, waiting for the user's confirmation.
pub(super) struct LeaveList {
    key: MessageKey,
    how: Unsubscribe,
    /// The address the account writes from.
    me: String,
}

/// What the reading pane's buttons ask, done once it is drawn.
#[derive(Clone, Copy)]
enum Action {
    Reply,
    ReplyAll,
    Forward,
    Unsubscribe,
    Block,
    Junk,
    Unread,
}

/// SPF, DKIM and DMARC all pass: the mockup's "Sender verified".
fn verified(a: &Authentication) -> bool {
    [&a.spf, &a.dkim, &a.dmarc].iter().all(|c| c.verdict == Verdict::Pass)
}

/// A badge of the reading pane: its 14-point icon and its text in 12 points, on `bg` (framed by
/// a line when `framed`).
fn badge(ui: &mut Ui, icon: Icon, text: &str, fg: Color32, bg: Color32, framed: bool) {
    let stroke = if framed { Stroke::new(1.0, t::line()) } else { Stroke::NONE };
    Frame::new().fill(bg).stroke(stroke).corner_radius(6).inner_margin(Margin::symmetric(10, 4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
            icons::paint(ui.painter(), r, icon, fg);
            ui.label(RichText::new(text).size(12.0).color(fg));
        });
    });
}

/// A line across the whole pane, between its parts.
fn full_width_line(ui: &mut Ui) {
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line, 0.0, t::line());
}

/// An attachment's card: its kind's icon with the lock (or the check once reviewed), its name,
/// its size and declared type, and Review…. True when Review… was clicked.
fn attachment_card(ui: &mut Ui, a: &AttachmentInfo, reviewed: bool) -> bool {
    let mut review = false;
    Frame::new().fill(t::panel2()).stroke(Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_min_width(250.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (tile, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(tile, 6.0, t::raised());
            let kind = if a.declared_type.to_ascii_lowercase().starts_with("image/") { Icon::Image } else { Icon::File };
            icons::paint_with(p, Rect::from_center_size(tile.center(), Vec2::splat(18.0)), kind, t::muted(), 1.8);
            // The lock (or the check) in a small round badge on the tile's corner.
            let corner = pos2(tile.right() + 4.0 - 8.0, tile.bottom() + 4.0 - 8.0);
            let (fill, ink) = if reviewed { (t::ok_bg(), t::ok()) } else { (t::warn_bg(), attachments::lock_color(false)) };
            p.circle_filled(corner, 8.0, fill);
            icons::paint_with(p, Rect::from_center_size(corner, Vec2::splat(10.0)), if reviewed { Icon::Check } else { Icon::Lock }, ink, 2.6);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(&a.name).font(fonts::semibold(13.0)));
                ui.label(RichText::new(trf!("{size} · {kind} (declared)", size = size_text(a.size), kind = a.declared_type)).size(12.0).color(t::faint()));
            });
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            let button = Button::new(RichText::new(tr("Review…")).font(fonts::semibold(12.0)).color(t::accent_text()))
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::new(1.0, t::accent()))
                .corner_radius(6);
            if ui.add(button).on_hover_text(tr("Check what this file really is, then preview, save or open it")).clicked() {
                review = true;
            }
        });
    });
    review
}

impl MailApp {
    /// The view of the message being read, made when it has arrived.
    fn refresh_view(&mut self, ctx: &egui::Context) {
        let Some(r) = &mut self.reading else {
            self.message_view = None;
            return;
        };
        let Some(parsed) = &r.parsed else { return };
        if self.message_view.as_ref().is_some_and(|v| v.key == r.key) {
            return;
        }
        self.next_view += 1;
        let mut view = MessageView::new(r.key.clone(), r.html.take(), self.next_view);
        if self.settings.pictures_approved(&parsed.from.address) {
            view.load_pictures(ctx);
        }
        self.message_view = Some(view);
    }

    pub(super) fn reading_pane(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.refresh_view(&ctx);
        // Review… clicked: which attachment, from whom, and the message's sender checks.
        let mut review_request: Option<(usize, AttachmentInfo, Person, Authentication)> = None;
        let mut action: Option<Action> = None;
        let mut view_action: Option<ViewAction> = None;
        // The agenda draws a message's invitation, and the view the text; they are taken out
        // while the pane borrows the rest.
        let mut pim = std::mem::take(&mut self.pim);
        let mut view = self.message_view.take();
        if let Some(v) = &mut view {
            v.poll();
        }
        // What the pane shows of the app, read before it borrows the message (no method of the
        // app is called while it draws: the snooze menu keeps its date in `self.later`).
        let list_name = self.view_name();
        let summary = self.reading.as_ref().and_then(|r| self.summary_of(&r.key)).cloned();
        let account = self.reading.as_ref().and_then(|r| self.account(r.key.account)).cloned();
        let follow_up: Option<(i64, bool)> = self.reading.as_ref().zip(summary.as_ref()).and_then(|(r, s)| {
            self.boxes.account(r.key.account).and_then(|a| a.follow_ups.iter().find(|f| f.mark.is(s))).map(|f| (f.by, f.fired))
        });
        let can_snooze = self.reading.as_ref().is_some_and(|r| r.key.account != LOCAL);
        // The sender's picture (`senders.rs`): by this message's own DMARC result; never a
        // domain's logo in a Junk folder.
        let picture = self.reading.as_ref().and_then(|r| {
            let address = r.parsed.as_ref()?.from.address.clone();
            let junk = self.boxes.account(r.key.account).and_then(|st| st.folder(&r.key.folder)).is_some_and(|f| f.role == FolderRole::Junk);
            Some((address, r.key.clone(), junk))
        });
        if let Some((address, key, junk)) = &picture {
            self.senders.want(address, Some(key), *junk);
        }
        let picture = picture.and_then(|(address, key, junk)| self.senders.picture(&address, Some(&key), junk));
        let mut snooze_until: Option<i64> = None;
        egui::CentralPanel::default().frame(Frame::new().fill(t::panel())).show(ui, |ui| {
            let Some(r) = &self.reading else {
                // The mockup's empty pane: the mail icon and the words, in the middle.
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() / 2.0 - 40.0).max(0.0));
                    let (icon, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                    icons::paint_with(ui.painter(), icon, Icon::Mail, t::faint(), 1.4);
                    ui.add_space(8.0);
                    ui.label(RichText::new(trf!("Select a message in {list}", list = list_name)).color(t::faint()));
                });
                return;
            };
            let Some(parsed) = &r.parsed else {
                ui.vertical_centered(|ui| {
                    ui.add_space(58.0);
                    match &r.error {
                        Some(e) => {
                            ui.label(RichText::new(e).color(t::danger()));
                        }
                        None => {
                            ui.spinner();
                            ui.label(RichText::new(tr("Loading the message…")).color(t::faint()));
                        }
                    }
                });
                return;
            };
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let auth = mailalm_safety::authentication(parsed.authentication_results.as_deref());
                // The header: 18 x 24 points around its rows, 12 between them, a line under it.
                Frame::new().inner_margin(Margin { left: 24, right: 24, top: 18, bottom: 14 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let subject = if parsed.subject.is_empty() { tr("(no subject)") } else { parsed.subject.as_str() };
                        ui.label(RichText::new(subject).font(fonts::bold(20.0)));
                        if summary.as_ref().is_some_and(|s| s.flags.flagged) {
                            let (flag, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            icons::paint(ui.painter(), flag, Icon::Flag, t::danger());
                        }
                        if let Some(a) = &account {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                Frame::new().fill(t::raised()).stroke(Stroke::new(1.0, t::line())).corner_radius(12).inner_margin(Margin { left: 8, right: 10, top: 3, bottom: 3 }).show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                        ui.painter().circle_filled(r.center(), 4.0, t::account(a.color));
                                        ui.label(RichText::new(format!("{} · {}", a.name, a.address)).size(12.0));
                                    });
                                });
                            });
                        }
                    });
                    // The sender: avatar, name and address, the recipients; the date on the right.
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let from = parsed.from.display().to_owned();
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                        paint_avatar(ui.painter(), r.center(), 20.0, picture, avatar_color(&parsed.from.address), &from, fonts::semibold(14.0));
                        let date = time::long(parsed.date.or(summary.as_ref().map(|s| s.date)).unwrap_or(0));
                        let date_width = ui.painter().layout_no_wrap(date.clone(), fonts::regular(12.0), t::muted()).size().x;
                        let middle = (ui.available_width() - date_width - 12.0).max(120.0);
                        ui.allocate_ui_with_layout(vec2(middle, 40.0), Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(RichText::new(&from).font(fonts::semibold(13.0)));
                                if !parsed.from.address.is_empty() && parsed.from.address != from {
                                    ui.label(RichText::new(format!("<{}>", parsed.from.address)).color(t::muted()));
                                }
                            });
                            let mut recipients: Vec<String> = Vec::new();
                            if !parsed.to.is_empty() {
                                recipients.push(trf!("To: {people}", people = people(&parsed.to)));
                            }
                            if !parsed.cc.is_empty() {
                                recipients.push(trf!("Cc: {people}", people = people(&parsed.cc)));
                            }
                            if !recipients.is_empty() {
                                ui.add(egui::Label::new(RichText::new(recipients.join(" · ")).size(12.0).color(t::muted())).wrap());
                            }
                        });
                        ui.label(RichText::new(date).size(12.0).color(t::muted()));
                    });
                    if let Some(alert) = mailalm_safety::dmarc_alert(&auth, &parsed.from.address) {
                        Frame::new().fill(t::danger_bg()).stroke(Stroke::new(1.0, t::danger())).corner_radius(6).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(trf!("This message may not come from {domain}", domain = alert.domain)).strong().color(t::danger()));
                            let text = match (&alert.checked_by, &alert.action) {
                                (None, None) => trf!("It says it comes from {domain}, but that domain's DMARC check failed. Don't trust its links, its attachments or what it asks of you.", domain = alert.domain),
                                (Some(by), None) => trf!("It says it comes from {domain}, but that domain's DMARC check failed (checked by {by}). Don't trust its links, its attachments or what it asks of you.", domain = alert.domain, by = by),
                                (None, Some(policy)) => trf!("It says it comes from {domain}, but that domain's DMARC check failed; the domain asks for such mail to be handled as: {action}. Don't trust its links, its attachments or what it asks of you.", domain = alert.domain, action = policy),
                                (Some(by), Some(policy)) => trf!("It says it comes from {domain}, but that domain's DMARC check failed (checked by {by}); the domain asks for such mail to be handled as: {action}. Don't trust its links, its attachments or what it asks of you.", domain = alert.domain, by = by, action = policy),
                            };
                            ui.label(RichText::new(text).size(12.5).color(t::text()));
                        });
                    }
                    // The badges: the sender's checks, the pictures, how the text is shown, the
                    // follow-up.
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        if verified(&auth) {
                            badge(ui, Icon::ShieldCheck, tr("Sender verified · SPF, DKIM, DMARC pass"), t::ok(), t::ok_bg(), false);
                        } else {
                            attachments::auth_pills(ui, &auth);
                        }
                        if let Some(v) = &mut view
                            && v.key == r.key
                            && let Some(a) = v.pictures_banner(ui, &parsed.from.address)
                        {
                            view_action = Some(a);
                        }
                        let formatted = view.as_ref().is_some_and(MessageView::formatted);
                        if formatted {
                            badge(ui, Icon::Info, tr("Formatted by MailALM · no web content or scripts"), t::muted(), t::raised(), true);
                        } else if parsed.from_html {
                            badge(ui, Icon::Info, tr("Shown as text · no web content, pictures or scripts loaded"), t::muted(), t::raised(), true);
                        }
                        match follow_up {
                            Some((_, true)) => badge(ui, Icon::Flag, tr("No reply yet"), t::warn(), t::warn_bg(), false),
                            Some((by, false)) => badge(ui, Icon::Flag, &trf!("Follow up · due {date}", date = time::long(by)), t::muted(), t::raised(), true),
                            None => {}
                        }
                    });
                    // The actions: 6 x 10 points inside framed buttons, 6 between them.
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        ui.spacing_mut().button_padding = vec2(10.0, 6.0);
                        for (icon, label, what) in [(Icon::Reply, tr("Reply"), Action::Reply), (Icon::ReplyAll, tr("Reply all"), Action::ReplyAll), (Icon::Forward, tr("Forward"), Action::Forward)] {
                            if ui.add(pane_button(icon, label)).clicked() {
                                action = Some(what);
                            }
                        }
                        if can_snooze && let Some(until) = super::later::snooze_menu_ui(ui, MenuPlace::Pane, &mut self.later, true) {
                            snooze_until = Some(until);
                        }
                        if ui.add(pane_button(Icon::Ban, tr("Block sender"))).clicked() {
                            action = Some(Action::Block);
                        }
                        let unsubscribe = parsed.unsubscribe.is_some();
                        let more = menu_of(ui, MenuPlace::Pane, Icon::More, "", |ui| {
                            if menu_item(ui, Icon::Unsubscribe, tr("Unsubscribe…"), unsubscribe) {
                                action = Some(Action::Unsubscribe);
                            }
                            if menu_item(ui, Icon::Mail, tr("Mark as unread"), true) {
                                action = Some(Action::Unread);
                            }
                            if menu_item(ui, Icon::Alert, tr("Report junk"), true) {
                                action = Some(Action::Junk);
                            }
                        });
                        let _ = more.on_hover_text(tr("More actions: unsubscribe, mark as unread, report junk"));
                    });
                });
                full_width_line(ui);
                if !parsed.attachments.is_empty() {
                    let n = parsed.attachments.len();
                    Frame::new().inner_margin(Margin::symmetric(24, 14)).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                            icons::paint(ui.painter(), r, Icon::Lock, t::muted());
                            let text = if n > 1 { trf!("{count} attachments · locked until you review each one", count = n) } else { tr("1 attachment · locked until you review each one").to_owned() };
                            ui.label(RichText::new(text).size(12.0).color(t::muted()));
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                            for (index, a) in parsed.attachments.iter().enumerate() {
                                let reviewed = self.reviewed.contains(&(r.key.clone(), index));
                                if attachment_card(ui, a, reviewed) {
                                    review_request = Some((index, a.clone(), parsed.from.clone(), auth.clone()));
                                }
                            }
                        });
                    });
                    full_width_line(ui);
                }
                // The text: 20 x 24 points around it, 760 points wide at most.
                Frame::new().inner_margin(Margin::symmetric(24, 20)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.set_max_width(760.0);
                    let cx = Ctx { ws: &self.ws, engine: &self.engine };
                    pim.invitation_panel(ui, &cx, &r.key, parsed);
                    match &mut view {
                        Some(v) if v.key == r.key => v.body(ui, &parsed.text),
                        _ => {
                            ui.add(egui::Label::new(RichText::new(&parsed.text).size(14.0)).selectable(true).wrap());
                        }
                    }
                });
            });
        });
        if let Some(v) = &mut view
            && let Some(a) = v.link_dialog(&ctx)
        {
            view_action = Some(a);
        }
        self.pim = pim;
        self.message_view = view;
        match action {
            Some(Action::Reply) => self.reply(false, false),
            Some(Action::ReplyAll) => self.reply(true, false),
            Some(Action::Forward) => self.reply(false, true),
            Some(Action::Unsubscribe) => self.ask_unsubscribe(),
            Some(Action::Block) => self.junk_action(2),
            Some(Action::Junk) => self.junk_action(0),
            Some(Action::Unread) => self.set_seen(false),
            None => {}
        }
        if let Some(until) = snooze_until {
            let targets: Vec<MessageKey> = self.targets().into_iter().filter(|k| k.account != LOCAL).collect();
            self.snooze(&targets, until);
        }
        if let Some(a) = view_action {
            self.view_action(a);
        }
        if let Some((index, info, sender, auth)) = review_request
            && let Some(key) = self.reading.as_ref().map(|r| r.key.clone())
        {
            self.start_review(key, index, info, sender, auth);
        }
        self.unsubscribe_dialog(&ctx);
    }

    fn view_action(&mut self, a: ViewAction) {
        match a {
            ViewAction::OpenWeb(url) => {
                if let Err(e) = crate::accounts::open_web_link(&url) {
                    self.warn(trf!("The link was not opened: {error}.", error = e));
                }
            }
            ViewAction::Write { to, subject, body } => {
                let Some(account) = self.reading.as_ref().map(|r| r.key.account) else { return };
                let me = self.me(account);
                let o = Outgoing { from: me, to: vec![Person { name: String::new(), address: to }], subject, text: body, ..Outgoing::default() };
                self.compose(account, o, None);
            }
            ViewAction::ApproveSender => {
                let Some(sender) = self.reading.as_ref().and_then(|r| r.parsed.as_ref()).map(|p| p.from.address.clone()) else { return };
                self.settings.set_pictures_approved(&sender, true);
                match self.settings.save() {
                    Ok(()) => self.say(trf!("The pictures of {sender}'s messages will load without asking. Settings, Writing and reading lists the senders approved.", sender = sender)),
                    Err(e) => self.warn(e),
                }
            }
        }
    }

    /// Asks the account's worker for one attachment, and opens its approval dialog.
    pub(super) fn start_review(&mut self, key: MessageKey, index: usize, info: AttachmentInfo, sender: Person, auth: mailalm_safety::Authentication) {
        let command = Command::Attachment { folder: key.folder.clone(), uid: key.uid, index };
        if self.send(key.account, command) {
            self.review = Some(Review::new(key, index, info, sender, auth));
        } else {
            self.warn(tr("The account is not running: the attachment cannot be read."));
        }
    }

    pub(super) fn ask_unsubscribe(&mut self) {
        let Some(r) = &self.reading else { return };
        let Some(how) = r.parsed.as_ref().and_then(|p| p.unsubscribe.clone()) else { return };
        let me = self.me(r.key.account).address;
        self.leave_list = Some(LeaveList { key: r.key.clone(), how, me });
    }

    /// The confirmation to leave a mailing list: it says exactly what MailALM will do.
    fn unsubscribe_dialog(&mut self, ctx: &egui::Context) {
        // Shown in the main window only (a message window brings it forward).
        if self.in_window {
            return;
        }
        let Some(l) = &self.leave_list else { return };
        let mut chosen: Option<Option<UnsubscribeHow>> = None;
        let mut web: Option<String> = None;
        let m = egui::Modal::new(Id::unique("mailalm-unsubscribe")).show(ctx, |ui| {
            ui.set_width(500.0);
            ui.heading(tr("Leave this mailing list?"));
            ui.add_space(8.0);
            if let Some(url) = &l.how.one_click {
                let host = Unsubscribe::host_of(url);
                ui.label(RichText::new(tr("In one click")).strong());
                ui.label(trf!("MailALM sends one request to {host}: a POST holding only the words \"List-Unsubscribe=One-Click\" (no cookie, nothing about you). The list then stops writing to {me}.", host = host, me = l.me));
                if ui.button(trf!("Unsubscribe at {host}", host = host)).clicked() {
                    chosen = Some(Some(UnsubscribeHow::OneClick));
                }
                ui.add_space(8.0);
            }
            if let Some(mail) = &l.how.mailto {
                ui.label(RichText::new(tr("By mail")).strong());
                let subject = if mail.subject.is_empty() { tr("(no subject)").to_owned() } else { trf!("\"{subject}\"", subject = mail.subject) };
                ui.label(trf!("MailALM sends a message from {me} to {to}, subject {subject}, as the list asks.", me = l.me, to = mail.to, subject = subject));
                if ui.button(tr("Send the unsubscribe message")).clicked() {
                    chosen = Some(Some(UnsubscribeHow::Mail));
                }
                ui.add_space(8.0);
            }
            if l.how.one_click.is_none()
                && l.how.mailto.is_none()
                && let Some(url) = &l.how.web
            {
                ui.label(RichText::new(tr("On its web page")).strong());
                ui.label(trf!("This list unsubscribes on its web page, at {host}. MailALM opens it in your browser; finish there.", host = Unsubscribe::host_of(url)));
                if ui.button(tr("Open the page")).clicked() {
                    web = Some(url.clone());
                }
                ui.add_space(8.0);
            }
            if ui.button(tr("Cancel")).clicked() {
                chosen = Some(None);
            }
        });
        if m.should_close() && chosen.is_none() && web.is_none() {
            chosen = Some(None);
        }
        if let Some(url) = web {
            self.leave_list = None;
            if let Err(e) = crate::accounts::open_web_link(&url) {
                self.warn(trf!("The page was not opened: {error}.", error = e));
            }
            return;
        }
        let Some(choice) = chosen else { return };
        let Some(l) = self.leave_list.take() else { return };
        if let Some(how) = choice {
            let command = Command::Unsubscribe { folder: l.key.folder.clone(), uid: l.key.uid, how };
            if self.engine.send(l.key.account, command) {
                self.say(tr("Unsubscribing…"));
            } else {
                self.warn(tr("The account is not running: nothing was sent."));
            }
        }
    }
}
