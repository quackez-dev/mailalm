//! The reading pane: the message's header, its security banners (the sender that fails DMARC,
//! the pictures from the internet), its attachments (locked until reviewed), its invitation, and
//! its text (`crate::reading`); leaving its mailing list after a confirmation that says exactly
//! what happens (S4).

use egui::epaint::Shadow;
use egui::{Align, Color32, CornerRadius, Frame, Id, Layout, Margin, RichText, ScrollArea, Sense, Stroke, Ui, Vec2, vec2};
use mailalm_engine::{Command, UnsubscribeHow};
use mailalm_mime::{AttachmentInfo, Mailto, Parsed, Unsubscribe};
use mailalm_model::{AccountId, FolderRole, Person, Provider};
use mailalm_safety::{Authentication, SenderCheck, Trust, Verdict};

use super::controls;
use super::strip::{self, StripAction};
use super::{MailApp, MenuPlace, avatar_color, menu_item, menu_of, pane_button, paint_avatar, people};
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

/// The mockup's "Sender verified": SPF, DKIM and DMARC all pass, the DMARC result names its
/// domain, and that is the domain of the From address shown, of a message naming one sender
/// (`check`, [`mailalm_mime::sender_check`]: MSG-2).
fn verified(a: &Authentication, check: SenderCheck) -> bool {
    check == SenderCheck::Passed && a.dmarc_domain.is_some() && [&a.spf, &a.dkim, &a.dmarc].iter().all(|c| c.verdict == Verdict::Pass)
}

/// What the reading pane's first badge says of a message's sender checks (R-1, MSG-2).
#[derive(Clone, Debug, PartialEq, Eq)]
enum SenderBadge {
    /// "Sender verified": every check passed for the From address shown, by the account's
    /// provider; `by`, the server its result names.
    Verified { by: Option<String> },
    /// "Possible forgery": the message names several senders.
    Forgery,
    /// "Not verified": mail imported, or kept on this PC; no provider of the user's checked it.
    Imported,
    /// "Not verified": the only result is not the account's provider's; `by`, the server it
    /// names, when it names one.
    OtherServer { by: Option<String> },
    /// The provider's own results, one pill each (a failure, a partial or neutral result).
    Pills,
    /// Nothing: the message carries no result at all (the user's own sent mail and drafts, a
    /// provider that adds none). No "verified" badge is the sign.
    Nothing,
}

/// The badge for a message's sender checks: `auth` and `check` as [`MailApp::sender_checks`]
/// gives them, `several_senders` from its parse.
fn sender_badge(auth: &Authentication, check: SenderCheck, several_senders: bool) -> SenderBadge {
    if several_senders {
        return SenderBadge::Forgery;
    }
    match auth.trust {
        Trust::Imported => SenderBadge::Imported,
        Trust::NotProvider if auth.found => SenderBadge::OtherServer { by: auth.checked_by.clone() },
        Trust::NotProvider => SenderBadge::Nothing,
        Trust::Provider if verified(auth, check) => SenderBadge::Verified { by: auth.checked_by.clone() },
        Trust::Provider => SenderBadge::Pills,
    }
}

/// A badge's colours: green, neutral (framed) or red.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Ok,
    Neutral,
    Danger,
}

/// How a sender badge is drawn: its icon, its text, its colours, the line beside it, its tooltip.
struct BadgeLook {
    icon: Icon,
    text: &'static str,
    tone: Tone,
    why: String,
    tip: &'static str,
}

/// How `badge` is drawn for a message of an account of `provider` (`None`: kept on this PC).
/// `None` for the pills and for nothing.
fn badge_look(badge: &SenderBadge, provider: Option<&Provider>) -> Option<BadgeLook> {
    let look = match badge {
        SenderBadge::Verified { by } => BadgeLook {
            icon: Icon::ShieldCheck,
            text: tr("Sender verified · SPF, DKIM, DMARC pass"),
            tone: Tone::Ok,
            why: by.as_ref().map(|by| trf!("Result from {server}", server = by)).unwrap_or_default(),
            tip: match provider {
                Some(Provider::Gmail) => tr("Gmail checked this sender when the message arrived"),
                Some(Provider::Outlook) => tr("Outlook checked this sender when the message arrived"),
                _ => tr("Your mail server checked this sender when the message arrived"),
            },
        },
        SenderBadge::Imported => BadgeLook {
            icon: Icon::Help,
            text: tr("Not verified"),
            tone: Tone::Neutral,
            why: tr("Imported mail: no server checked it for you").to_owned(),
            tip: tr("The checks inside an imported file cannot be trusted"),
        },
        SenderBadge::OtherServer { by } => BadgeLook {
            icon: Icon::Help,
            text: tr("Not verified"),
            tone: Tone::Neutral,
            why: match by {
                Some(by) => trf!("The only result comes from another server ({server})", server = by),
                None => tr("The only result was not written by your provider").to_owned(),
            },
            tip: tr("Only your own provider's result counts"),
        },
        SenderBadge::Forgery => BadgeLook {
            icon: Icon::Alert,
            text: tr("Possible forgery"),
            tone: Tone::Danger,
            why: tr("It names more than one sender").to_owned(),
            tip: tr("A real message names one sender"),
        },
        SenderBadge::Pills | SenderBadge::Nothing => return None,
    };
    Some(look)
}

/// A sender badge, its tooltip, and the line beside it.
fn sender_badge_ui(ui: &mut Ui, look: &BadgeLook) {
    let (fg, bg, framed) = match look.tone {
        Tone::Ok => (t::ok(), t::ok_bg(), false),
        Tone::Neutral => (t::muted(), t::raised(), true),
        Tone::Danger => (t::danger(), t::danger_bg(), false),
    };
    let _ = framed_badge(ui, look.icon, look.text, fg, bg, framed).on_hover_text(look.tip);
    if !look.why.is_empty() {
        ui.add(egui::Label::new(RichText::new(look.why.as_str()).size(12.0).color(t::faint())).wrap());
    }
}

/// A badge of the reading pane: its 14-point icon and its text in 12 points, on `bg` (framed by
/// a line when `framed`).
fn badge(ui: &mut Ui, icon: Icon, text: &str, fg: Color32, bg: Color32, framed: bool) {
    let _ = framed_badge(ui, icon, text, fg, bg, framed);
}

/// [`badge`], and its response (for a tooltip).
fn framed_badge(ui: &mut Ui, icon: Icon, text: &str, fg: Color32, bg: Color32, framed: bool) -> egui::Response {
    let stroke = if framed { Stroke::new(1.0, t::line()) } else { Stroke::NONE };
    Frame::new()
        .fill(bg)
        .stroke(stroke)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                icons::paint(ui.painter(), r, icon, fg);
                ui.label(RichText::new(text).size(12.0).color(fg));
            });
        })
        .response
}

/// The unsubscribe message as it goes (MSG-8): from (the account's colour and address), to, its
/// subject, and its text in a small box, all chosen by the list; then what becomes of it.
fn mail_preview(ui: &mut Ui, color: Color32, me: &str, mail: &Mailto) {
    egui::Grid::new("mailalm-unsubscribe-mail").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
        ui.label(RichText::new(tr("From")).color(t::muted()));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
            ui.painter().rect_filled(r, 3.0, color);
            ui.label(me);
        });
        ui.end_row();
        ui.label(RichText::new(tr("To")).color(t::muted()));
        ui.add(egui::Label::new(mail.to.as_str()).wrap());
        ui.end_row();
        ui.label(RichText::new(tr("Subject")).color(t::muted()));
        ui.add(egui::Label::new(mail.subject.as_str()).wrap());
        ui.end_row();
    });
    ui.add_space(6.0);
    Frame::new().fill(t::panel2()).stroke(Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ScrollArea::vertical().id_salt("mailalm-unsubscribe-body").max_height(76.0).show(ui, |ui| {
            let text = if mail.body.is_empty() { RichText::new(tr("(no text)")).italics().color(t::faint()) } else { RichText::new(mail.body.as_str()).color(t::text()) };
            ui.add(egui::Label::new(text.monospace().size(12.0)).wrap());
        });
    });
    // Sent by the account's worker as any message: its provider (or MailALM, for IMAP) keeps the
    // copy in Sent.
    ui.add(egui::Label::new(RichText::new(tr("The list chose this address and text. The message is sent once, and a copy is kept in Sent like any message you send.")).size(12.0).color(t::faint())).wrap());
}

/// A line across the whole pane, between its parts.
fn full_width_line(ui: &mut Ui) {
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line, 0.0, t::line());
}

impl MailApp {
    /// A message's sender checks as MailALM believes them (R-1): only those its account's own
    /// provider wrote, none for mail kept on this PC; and what they say of the sender shown
    /// (a failure for a message naming several: MSG-2).
    pub(super) fn sender_checks(&self, account: AccountId, parsed: &Parsed) -> (Authentication, SenderCheck) {
        let verifier = mailalm_mime::verifier_of(self.account(account));
        let auth = mailalm_safety::authentication(parsed.authentication_results.as_deref(), &verifier);
        let check = mailalm_mime::sender_check(&auth, &parsed.from.address, parsed.several_senders);
        (auth, check)
    }

    /// Whether a message is in a Junk folder.
    fn in_junk(&self, key: &MessageKey) -> bool {
        self.boxes.account(key.account).and_then(|st| st.folder(&key.folder)).is_some_and(|f| f.role == FolderRole::Junk)
    }

    /// Whether a message's pictures from the internet may load by its sender's approval, and its
    /// sender be approved (R-7): its sender checks passed for the From address shown, by its
    /// provider's own header, and it is not in Junk. A spoofed approved sender gets nothing.
    fn sender_may_load_pictures(&self, key: &MessageKey, parsed: &Parsed) -> bool {
        !self.in_junk(key) && self.sender_checks(key.account, parsed).1 == SenderCheck::Passed
    }

    /// The view of the message being read, made when it has arrived.
    fn refresh_view(&mut self, ctx: &egui::Context) {
        let trusted = self.reading.as_ref().and_then(|r| r.parsed.as_ref().map(|p| self.sender_may_load_pictures(&r.key, p))).unwrap_or(false);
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
        if trusted && self.settings.pictures_approved(&parsed.from.address) {
            view.load_pictures(ctx);
        }
        self.message_view = Some(view);
    }

    pub(super) fn reading_pane(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.refresh_view(&ctx);
        // The strips of the messages no longer open are forgotten (the main window's pane runs
        // with the windows' messages known).
        if !self.in_window {
            let open: Vec<MessageKey> = self.reading.iter().map(|r| r.key.clone()).chain(self.windows.iter().map(|w| w.key().clone())).collect();
            self.strips.retain(|k, _| open.contains(k));
        }
        // Review… clicked: which attachment, from whom, and the message's sender checks.
        let mut review_request: Option<(usize, AttachmentInfo, Person, Authentication, SenderCheck)> = None;
        // What else the attachment strip asked.
        let mut strip_request: Option<StripAction> = None;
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
        // The sender's picture (`senders.rs`): by this message's own DMARC result (else what
        // its summary says); none in a Junk folder.
        let listed = summary.as_ref().map(|s| s.dmarc).unwrap_or_default();
        let picture = self.reading.as_ref().and_then(|r| {
            let address = r.parsed.as_ref()?.from.address.clone();
            Some((address, r.key.clone(), self.in_junk(&r.key)))
        });
        if let Some((address, key, junk)) = &picture {
            self.senders.want(address, Some(key), listed, *junk);
        }
        let picture = picture.and_then(|(address, key, junk)| self.senders.picture(&address, Some(&key), listed, junk));
        // The message's sender checks: its provider's only.
        let (auth, check) = self
            .reading
            .as_ref()
            .and_then(|r| r.parsed.as_ref().map(|p| self.sender_checks(r.key.account, p)))
            .unwrap_or_else(|| (Authentication::default(), SenderCheck::NotVerified));
        // "Always for this sender" only where the approval would count (R-7).
        let may_approve = check == SenderCheck::Passed && !self.reading.as_ref().is_some_and(|r| self.in_junk(&r.key));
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
                            // "to Alex Morin and copy to Sam Okafor", as eM Client says it.
                            let recipients = match (parsed.to.is_empty(), parsed.cc.is_empty()) {
                                (false, true) => Some(trf!("to {people}", people = people(&parsed.to))),
                                (false, false) => Some(trf!("to {people} and copy to {copy}", people = people(&parsed.to), copy = people(&parsed.cc))),
                                (true, false) => Some(trf!("copy to {copy}", copy = people(&parsed.cc))),
                                (true, true) => None,
                            };
                            if let Some(recipients) = recipients {
                                ui.add(egui::Label::new(RichText::new(recipients).size(12.0).color(t::muted())).wrap());
                            }
                        });
                        ui.label(RichText::new(date).size(12.0).color(t::muted()));
                    });
                    // The red banner: a sender that fails DMARC, or a message naming several
                    // senders (MSG-2: its checks can't say which one they were about).
                    let alert = mailalm_safety::dmarc_alert(&auth, &parsed.from.address);
                    if alert.is_some() || parsed.several_senders {
                        Frame::new().fill(t::danger_bg()).stroke(Stroke::new(1.0, t::danger())).corner_radius(6).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.set_width(ui.available_width());
                            let title = match &alert {
                                _ if parsed.several_senders => tr("This message names several senders.").to_owned(),
                                Some(alert) => trf!("This message may not come from {domain}", domain = alert.domain),
                                None => String::new(),
                            };
                            ui.label(RichText::new(title).strong().color(t::danger()));
                            let text = match &alert {
                                _ if parsed.several_senders => {
                                    let first = if parsed.from.address.is_empty() { parsed.from.display() } else { parsed.from.address.as_str() };
                                    trf!("MailALM shows the first, {address}, but its sender checks may be about another one. Treat it as forged: do not click its links or reply with personal information.", address = first)
                                }
                                None => String::new(),
                                Some(alert) => match (&alert.checked_by, &alert.action) {
                                    (None, None) => trf!("It says it comes from {domain}, but that domain's DMARC check failed. Don't trust its links, its attachments or what it asks of you.", domain = alert.domain),
                                    (Some(by), None) => trf!("It says it comes from {domain}, but that domain's DMARC check failed (checked by {by}). Don't trust its links, its attachments or what it asks of you.", domain = alert.domain, by = by),
                                    (None, Some(policy)) => trf!("It says it comes from {domain}, but that domain's DMARC check failed; the domain asks for such mail to be handled as: {action}. Don't trust its links, its attachments or what it asks of you.", domain = alert.domain, action = policy),
                                    (Some(by), Some(policy)) => trf!("It says it comes from {domain}, but that domain's DMARC check failed (checked by {by}); the domain asks for such mail to be handled as: {action}. Don't trust its links, its attachments or what it asks of you.", domain = alert.domain, by = by, action = policy),
                                },
                            };
                            ui.label(RichText::new(text).size(12.5).color(t::text()));
                        });
                    }
                    // The badges: the sender's checks, the pictures, how the text is shown, the
                    // follow-up.
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        let sender = sender_badge(&auth, check, parsed.several_senders);
                        match badge_look(&sender, account.as_ref().map(|a| &a.provider)) {
                            Some(look) => sender_badge_ui(ui, &look),
                            None if sender == SenderBadge::Pills => attachments::auth_pills(ui, &auth),
                            None => {}
                        }
                        if let Some(v) = &mut view
                            && v.key == r.key
                            && let Some(a) = v.pictures_banner(ui, &parsed.from.address, may_approve)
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
                    // The strip: `ui/strip.rs`.
                    let state = self.strips.entry(r.key.clone()).or_default();
                    let reviewed = |index: usize| self.reviewed.contains(&(r.key.clone(), index));
                    match strip::show(ui, &parsed.attachments, state, &reviewed) {
                        Some(StripAction::Review(index)) => {
                            if let Some(a) = parsed.attachments.get(index) {
                                review_request = Some((index, a.clone(), parsed.from.clone(), auth.clone(), check));
                            }
                        }
                        Some(other) => strip_request = Some(other),
                        None => {}
                    }
                    full_width_line(ui);
                }
                // The text: 20 x 24 points around it, as wide as the pane (as eM Client shows it).
                Frame::new().inner_margin(Margin::symmetric(24, 20)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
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
        if let Some((index, info, sender, auth, check)) = review_request
            && let Some(key) = self.reading.as_ref().map(|r| r.key.clone())
        {
            self.start_review(key, index, info, sender, auth, check);
        }
        if let Some(a) = strip_request {
            self.strip_action(a);
        }
        // A drag of attachments under way in this pane.
        self.drag_tick(&ctx);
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
                // From the account that received the message; mail kept on this PC has none.
                let Some(received) = self.reading.as_ref().map(|r| r.key.account) else { return };
                let pending = super::PendingWrite::Mailto { to: to.clone(), subject: subject.clone(), body: body.clone() };
                if let Some(account) = self.sender_for(received, pending) {
                    self.write_to(account, to, subject, body);
                }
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
    pub(super) fn start_review(&mut self, key: MessageKey, index: usize, info: AttachmentInfo, sender: Person, auth: Authentication, check: SenderCheck) {
        let command = Command::Attachment { folder: key.folder.clone(), uid: key.uid, index };
        if self.send(key.account, command) {
            self.review = Some(Review::new(key, index, info, sender, auth, check));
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
        // The account the message goes from, by its colour (MSG-8).
        let color = self.color_of(l.key.account);
        let mut chosen: Option<Option<UnsubscribeHow>> = None;
        let mut web: Option<String> = None;
        let one_click = l.how.one_click.as_deref();
        let mailto = l.how.mailto.as_ref();
        // The web page only when nothing else is offered.
        let page = if one_click.is_none() && mailto.is_none() { l.how.web.as_deref() } else { None };
        let mail_only = one_click.is_none() && mailto.is_some();
        // Both ways: each has its own button, the footer only Cancel.
        let both = one_click.is_some() && mailto.is_some();
        let frame = Frame::new()
            .fill(t::panel())
            .stroke(Stroke::new(1.0, t::line()))
            .corner_radius(14)
            .inner_margin(Margin::ZERO)
            .shadow(Shadow { offset: [0, 16], blur: 48, spread: 0, color: Color32::from_black_alpha(120) });
        let m = egui::Modal::new(Id::unique("mailalm-unsubscribe")).frame(frame).backdrop_color(Color32::from_black_alpha(158)).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            // The heading.
            Frame::new().inner_margin(Margin::symmetric(20, 16)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    icons::paint(ui.painter(), r, if mail_only { Icon::Mail } else { Icon::Unsubscribe }, t::accent_text());
                    let title = if mail_only { tr("Unsubscribe by sending this message?") } else { tr("Leave this mailing list?") };
                    ui.label(RichText::new(title).font(fonts::bold(16.0)).color(t::text()));
                });
            });
            full_width_line(ui);
            Frame::new().inner_margin(Margin { left: 20, right: 20, top: 14, bottom: 0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                if let Some(url) = one_click {
                    let host = Unsubscribe::host_of(url);
                    ui.label(RichText::new(tr("In one click")).strong());
                    ui.add(egui::Label::new(trf!("MailALM sends one request to {host}: a POST holding only the words \"List-Unsubscribe=One-Click\" (no cookie, nothing about you). The list then stops writing to {me}.", host = host, me = l.me)).wrap());
                    if both {
                        ui.add_space(4.0);
                        if controls::primary(ui, &trf!("Unsubscribe at {host}", host = host)).clicked() {
                            chosen = Some(Some(UnsubscribeHow::OneClick));
                        }
                        ui.add_space(14.0);
                    }
                }
                if let Some(mail) = mailto {
                    if both {
                        ui.label(RichText::new(tr("By mail")).strong());
                    }
                    mail_preview(ui, color, &l.me, mail);
                    if both {
                        ui.add_space(4.0);
                        if controls::secondary(ui, tr("Send and unsubscribe")).clicked() {
                            chosen = Some(Some(UnsubscribeHow::Mail));
                        }
                    }
                }
                if let Some(url) = page {
                    ui.label(RichText::new(tr("On its web page")).strong());
                    ui.add(egui::Label::new(trf!("This list unsubscribes on its web page, at {host}. MailALM opens it in your browser; finish there.", host = Unsubscribe::host_of(url))).wrap());
                }
            });
            // The answers.
            ui.add_space(14.0);
            full_width_line(ui);
            Frame::new().fill(t::panel2()).corner_radius(CornerRadius { nw: 0, ne: 0, sw: 14, se: 14 }).inner_margin(Margin::symmetric(20, 14)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    match (one_click, mailto, page) {
                        (Some(url), None, _) => {
                            if controls::primary(ui, &trf!("Unsubscribe at {host}", host = Unsubscribe::host_of(url))).clicked() {
                                chosen = Some(Some(UnsubscribeHow::OneClick));
                            }
                        }
                        (None, Some(_), _) => {
                            if controls::primary(ui, tr("Send and unsubscribe")).clicked() {
                                chosen = Some(Some(UnsubscribeHow::Mail));
                            }
                        }
                        (None, None, Some(url)) => {
                            if controls::primary(ui, tr("Open the page")).clicked() {
                                web = Some(url.to_owned());
                            }
                        }
                        _ => {}
                    }
                    if controls::secondary(ui, tr("Cancel")).clicked() {
                        chosen = Some(None);
                    }
                });
            });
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

#[cfg(test)]
mod tests {
    use mailalm_safety::{Verifier, authentication};

    use super::*;

    const PASS: &str = "mx.google.com; spf=pass smtp.mailfrom=news@shop.example; dkim=pass header.d=shop.example; dmarc=pass (p=REJECT) header.from=shop.example";

    /// The badge of a message from `from` carrying `header` on top, in an account `verifier`
    /// checks.
    fn badge_of(header: Option<&str>, verifier: &Verifier, from: &str, several: bool) -> SenderBadge {
        let auth = authentication(header, verifier);
        let check = mailalm_mime::sender_check(&auth, from, several);
        sender_badge(&auth, check, several)
    }

    #[test]
    fn the_sender_badge_says_whose_checks_count() {
        assert_eq!(badge_of(Some(PASS), &Verifier::Gmail, "news@shop.example", false), SenderBadge::Verified { by: Some("mx.google.com".into()) });
        // Several senders: a forgery, whatever the checks say (MSG-2).
        assert_eq!(badge_of(Some(PASS), &Verifier::Gmail, "news@shop.example", true), SenderBadge::Forgery);
        assert_eq!(badge_of(None, &Verifier::Nobody, "news@shop.example", true), SenderBadge::Forgery);
        // Imported or kept on this PC: never verified, even by a header that passes (R-1).
        assert_eq!(badge_of(Some(PASS), &Verifier::Nobody, "news@shop.example", false), SenderBadge::Imported);
        assert_eq!(badge_of(None, &Verifier::Nobody, "news@shop.example", false), SenderBadge::Imported);
        // Another server's result on top: not verified, and that server named.
        let other = PASS.replace("mx.google.com", "relay.other.example");
        assert_eq!(badge_of(Some(&other), &Verifier::Gmail, "news@shop.example", false), SenderBadge::OtherServer { by: Some("relay.other.example".into()) });
        // No result at all (the user's own sent mail): nothing said.
        assert_eq!(badge_of(None, &Verifier::Gmail, "me@mail.example", false), SenderBadge::Nothing);
        // The provider's results, not all passing: the pills.
        let partial = "mx.google.com; spf=pass smtp.mailfrom=news@shop.example; dkim=none; dmarc=fail header.from=shop.example";
        assert_eq!(badge_of(Some(partial), &Verifier::Gmail, "news@shop.example", false), SenderBadge::Pills);
        // A pass for another domain than the sender shown: the pills, not "verified".
        assert_eq!(badge_of(Some(PASS), &Verifier::Gmail, "billing@bank.example", false), SenderBadge::Pills);
    }

    #[test]
    fn each_sender_badge_has_its_look() {
        let tone = |b: SenderBadge| badge_look(&b, Some(&Provider::Gmail)).map(|l| (l.icon, l.tone));
        assert_eq!(tone(SenderBadge::Verified { by: None }), Some((Icon::ShieldCheck, Tone::Ok)));
        assert_eq!(tone(SenderBadge::Imported), Some((Icon::Help, Tone::Neutral)));
        assert_eq!(tone(SenderBadge::OtherServer { by: None }), Some((Icon::Help, Tone::Neutral)));
        assert_eq!(tone(SenderBadge::Forgery), Some((Icon::Alert, Tone::Danger)));
        assert_eq!(tone(SenderBadge::Pills), None);
        assert_eq!(tone(SenderBadge::Nothing), None);
        // The server a result names is said beside the badge.
        let look = badge_look(&SenderBadge::OtherServer { by: Some("relay.other.example".into()) }, None).map(|l| l.why);
        assert!(look.is_some_and(|why| why.contains("relay.other.example")));
    }
}
