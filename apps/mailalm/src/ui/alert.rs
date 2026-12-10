//! The new-mail popup, as eM Client's (and Windows' own notifications): a small window in the
//! bottom-right corner of the screen, over the other windows, without taking the focus. One card
//! per new message (the newest on top, three at most, then "+2 more"): "MailALM" and a close
//! button, the sender's avatar, name, subject, first words and account, then Reply, Flag and
//! Delete. A click on a card opens its message in the main window. The popup hides itself after
//! the time chosen in Settings, Notifications (never while the mouse is over it).
//!
//! Only new unread mail of an Inbox (`mailbox::arrivals`), only while MailALM runs, not for the
//! accounts made quiet, and not while MailALM's window is in front unless asked.

use std::time::{Duration, Instant};

use egui::{Align, Align2, Color32, CursorIcon, Frame, Id, Layout, Margin, Rect, RichText, Sense, Ui, UiBuilder, ViewportBuilder, ViewportCommand, ViewportId, pos2, vec2};
use mailalm_engine::Command;
use mailalm_model::{AccountId, Change, FolderRole, SenderDmarc, Summary};

use super::{MailApp, View, avatar_color, paint_avatar};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::mailbox::MessageKey;
use crate::theme as t;
use crate::window;

/// The cards shown at most; the others are counted.
const CARDS: usize = 3;
const WIDTH: f32 = 364.0;
/// A card: its header and body (clicked to open the message), then its row of actions.
const BODY: f32 = 124.0;
const ACTIONS: f32 = 58.0;
const MORE: f32 = 32.0;
const PAD: f32 = 16.0;

/// A new message, as its card shows it. No key: the example shown from the settings.
pub(super) struct Arrival {
    key: Option<MessageKey>,
    from: String,
    address: String,
    subject: String,
    preview: String,
}

impl Arrival {
    fn of(account: AccountId, folder: &str, s: Summary) -> Self {
        Self {
            key: Some(MessageKey { account, folder: folder.to_owned(), uid: s.uid }),
            from: if s.from.name.trim().is_empty() { s.from.address.clone() } else { s.from.name.clone() },
            address: s.from.address,
            subject: s.subject,
            preview: s.preview,
        }
    }
}

#[derive(Default)]
pub(super) struct NewMailPopup {
    /// New mail from the engine, not yet looked at.
    incoming: Vec<(AccountId, String, Vec<Summary>)>,
    /// The cards, newest first.
    items: Vec<Arrival>,
    /// When the cards last changed, or the mouse last left them.
    since: Option<Instant>,
    /// A message to answer once it has loaded (Reply on a card).
    reply: Option<MessageKey>,
}

impl NewMailPopup {
    pub(super) fn arrived(&mut self, account: AccountId, folder: String, summaries: Vec<Summary>) {
        self.incoming.push((account, folder, summaries));
    }

    /// The example card (Settings, Notifications).
    pub(super) fn example(&mut self) {
        self.items.insert(
            0,
            Arrival {
                key: None,
                from: "MailALM".to_owned(),
                address: String::new(),
                subject: tr("This is how new mail shows").to_owned(),
                preview: tr("A click on a card opens its message; the popup hides itself after the time chosen.").to_owned(),
            },
        );
        self.since = Some(Instant::now());
    }
}

/// What was clicked on a card.
enum Act {
    Open,
    Reply,
    Flag,
    Delete,
    Close,
}

impl MailApp {
    /// Takes the new mail in, hides the popup when its time is up, and shows it.
    pub(super) fn new_mail_popup(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.popup_reply();
        let incoming = std::mem::take(&mut self.popup.incoming);
        if !incoming.is_empty() {
            let in_front = ctx.input(|i| {
                let v = i.viewport();
                v.focused.unwrap_or(false) && !v.minimized.unwrap_or(false)
            });
            let p = &self.settings.popup;
            if p.on && (p.when_in_front || !in_front) {
                let mut added = false;
                for (account, folder, summaries) in incoming {
                    if p.quiet.contains(&account) {
                        continue;
                    }
                    // Oldest first, each put on top: the newest ends on top.
                    for s in summaries.into_iter().rev() {
                        let a = Arrival::of(account, &folder, s);
                        self.popup.items.retain(|o| o.key.is_none() || o.key != a.key);
                        self.popup.items.insert(0, a);
                        added = true;
                    }
                }
                if added {
                    self.popup.since = Some(Instant::now());
                }
            }
        }
        if self.popup.items.is_empty() {
            return;
        }
        let seconds = self.settings.popup.seconds;
        if seconds > 0
            && let Some(since) = self.popup.since
        {
            let limit = Duration::from_secs(u64::from(seconds));
            let gone = since.elapsed();
            if gone >= limit {
                self.popup.items.clear();
                return;
            }
            ctx.request_repaint_after(limit - gone);
        }
        self.popup_window(&ctx);
    }

    fn popup_window(&mut self, ctx: &egui::Context) {
        let shown = self.popup.items.len().min(CARDS);
        let more = self.popup.items.len() - shown;
        let height = shown as f32 * (BODY + ACTIONS) + if more > 0 { MORE } else { 0.0 };
        let builder = ViewportBuilder::default()
            .with_title(format!("{} · MailALM", tr("New mail")))
            .with_app_id("mailalm")
            .with_inner_size([WIDTH, height])
            .with_resizable(false)
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_active(false);
        // In the primary screen's bottom-right corner; hidden at its top-left corner until that
        // screen's size is known (`window::corner`).
        let (at, ready) = window::corner(ctx, vec2(WIDTH, height));
        let builder = builder.with_position(at).with_visible(ready);
        // What each card shows of its account: its name and colour.
        let accounts: Vec<(String, Color32)> = self.popup.items[..shown]
            .iter()
            .map(|a| match &a.key {
                Some(k) => (self.account(k.account).map(|x| x.name.clone()).unwrap_or_default(), self.color_of(k.account)),
                None => (String::new(), t::accent()),
            })
            .collect();
        // Each card's sender picture (`senders.rs`), by what its summary says of DMARC: the
        // popup shows only an Inbox's mail.
        let wanted: Vec<(String, Option<MessageKey>, SenderDmarc)> = self.popup.items[..shown]
            .iter()
            .map(|a| (a.address.clone(), a.key.clone(), a.key.as_ref().and_then(|k| self.summary_of(k)).map(|s| s.dmarc).unwrap_or_default()))
            .collect();
        for (address, key, dmarc) in &wanted {
            if key.is_some() {
                self.senders.want(address, key.as_ref(), *dmarc, false);
            }
        }
        let pictures: Vec<Option<egui::TextureId>> =
            wanted.iter().map(|(address, key, dmarc)| key.as_ref().and_then(|k| self.senders.picture(address, Some(k), *dmarc, false))).collect();
        let items = &self.popup.items;
        let mut acts: Vec<(usize, Act)> = Vec::new();
        let mut all = false;
        let mut hovered = false;
        ctx.show_viewport_immediate(ViewportId::from_hash_of("mailalm-new-mail"), builder, |ui, _class| {
            window::learn_primary(ui.ctx());
            hovered = ui.ctx().input(|i| i.pointer.has_pointer());
            if ui.ctx().input(|i| i.viewport().close_requested()) {
                acts.extend((0..items.len()).map(|n| (n, Act::Close)));
            }
            egui::CentralPanel::default().frame(Frame::new().fill(t::raised()).inner_margin(Margin::ZERO)).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                for (n, a) in items.iter().take(shown).enumerate() {
                    let (name, color) = &accounts[n];
                    if let Some(act) = card(ui, n, a, name, *color, pictures[n]) {
                        acts.push((n, act));
                    }
                }
                if more > 0 {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), MORE), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 0.0, t::folder_sel());
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    ui.painter().line_segment([r.left_top(), r.right_top()], (1.0, t::line()));
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, trf!("+{count} more", count = more), fonts::medium(12.0), t::accent_text());
                    all = resp.clicked();
                }
                // The popup's edge.
                ui.painter().rect_stroke(ui.max_rect(), 0.0, (1.0, t::line()), egui::StrokeKind::Inside);
            });
        });
        if !ready {
            // Shown at the next pass, in its corner.
            ctx.request_repaint();
        }
        if hovered {
            self.popup.since = Some(Instant::now());
        }
        if all {
            self.show_main_window(ctx);
            self.set_view(View::Unified);
            self.popup.items.clear();
            return;
        }
        // Acted on from the last card up, so the indices stay right.
        acts.sort_by(|a, b| b.0.cmp(&a.0));
        acts.dedup_by_key(|a| a.0);
        for (n, act) in acts {
            if n >= self.popup.items.len() {
                continue;
            }
            let a = self.popup.items.remove(n);
            let Some(key) = a.key else { continue };
            match act {
                Act::Close => {}
                // The message in a window of its own, as a double-click in the list opens it.
                Act::Open => self.open_window(key),
                Act::Reply => {
                    self.open_window(key.clone());
                    self.popup.reply = Some(key);
                }
                Act::Flag => {
                    self.send(key.account, Command::Apply(Change::SetFlagged { folder: key.folder.clone(), uids: vec![key.uid], flagged: true }));
                    self.mark_hit(&key, |s| s.flags.flagged = true);
                }
                Act::Delete => {
                    let trash = self.boxes.account(key.account).and_then(|s| s.folder_with_role(FolderRole::Trash)).map(|f| f.path.clone());
                    match trash {
                        Some(trash) if trash != key.folder => self.move_many(vec![(key, trash)]),
                        _ => self.say(tr("This account has no Trash folder.")),
                    }
                }
            }
        }
    }

    /// Brings MailALM's window back in front: shown again if it was hidden in the notification
    /// area (`ui/tray.rs`), restored if it was minimized.
    pub(super) fn show_main_window(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(true));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
    }

    /// Reply on a card: the answer is written once its message has loaded in its window.
    fn popup_reply(&mut self) {
        let Some(key) = self.popup.reply.clone() else { return };
        let Some(i) = self.window_of(&key) else {
            // Its window was closed.
            self.popup.reply = None;
            return;
        };
        let (loaded, failed) = self.as_window(i, |app| {
            let r = app.reading.as_ref();
            (r.is_some_and(|r| r.parsed.is_some()), r.is_none_or(|r| r.error.is_some()))
        });
        if loaded {
            self.popup.reply = None;
            self.as_window(i, |app| app.reply(false, false));
        } else if failed {
            self.popup.reply = None;
        }
    }
}

/// One card; what was clicked on it.
fn card(ui: &mut Ui, n: usize, a: &Arrival, account: &str, color: Color32, picture: Option<egui::TextureId>) -> Option<Act> {
    let width = ui.available_width();
    let mut act = None;
    let (body, open) = ui.allocate_exact_size(vec2(width, BODY), Sense::click());
    let painter = ui.painter().clone();
    if n > 0 {
        painter.line_segment([body.left_top(), body.right_top()], (1.0, t::line()));
    }
    // The popup is raised: a step above it under the pointer.
    if open.hovered() {
        painter.rect_filled(body.shrink(1.0), 0.0, t::folder_sel());
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if open.clicked() {
        act = Some(Act::Open);
    }
    // The header: the account's colour, "MailALM", the close button.
    painter.circle_filled(pos2(body.left() + PAD + 3.0, body.top() + 20.0), 3.5, color);
    painter.text(pos2(body.left() + PAD + 12.0, body.top() + 20.0), Align2::LEFT_CENTER, "MailALM", fonts::regular(12.0), t::muted());
    let close = Rect::from_center_size(pos2(body.right() - PAD - 4.0, body.top() + 20.0), vec2(24.0, 24.0));
    let mut c = ui.new_child(UiBuilder::new().max_rect(close).layout(Layout::left_to_right(Align::Center)));
    // On the card, itself that grey under the pointer: the line's, a step further.
    if icons::button(&mut c, Icon::Close, vec2(24.0, 24.0), t::muted(), t::line(), tr("Close")).clicked() {
        act = Some(Act::Close);
    }
    // The avatar, then the sender, subject, first words and account.
    let centre = pos2(body.left() + PAD + 22.0, body.top() + 40.0 + 24.0);
    let background = if a.address.is_empty() { t::accent() } else { avatar_color(&a.address) };
    paint_avatar(&painter, centre, 22.0, picture, background, &a.from, fonts::semibold(16.0));
    let text = Rect::from_min_max(pos2(centre.x + 22.0 + 14.0, body.top() + 38.0), pos2(body.right() - PAD, body.bottom() - 6.0));
    let mut c = ui.new_child(UiBuilder::new().max_rect(text).layout(Layout::top_down(Align::Min)));
    c.spacing_mut().item_spacing.y = 2.0;
    let subject = if a.subject.trim().is_empty() { tr("(no subject)") } else { a.subject.as_str() };
    line(&mut c, RichText::new(&a.from).font(fonts::semibold(14.0)).color(t::text()));
    line(&mut c, RichText::new(subject).size(13.0).color(t::text()));
    if !a.preview.trim().is_empty() {
        line(&mut c, RichText::new(a.preview.trim()).size(12.0).color(t::muted()));
    }
    if !account.is_empty() {
        line(&mut c, RichText::new(account).size(12.0).color(t::faint()));
    }
    // Reply, Flag, Delete.
    let (row, _) = ui.allocate_exact_size(vec2(width, ACTIONS), Sense::hover());
    let third = width / 3.0;
    for (i, (icon, label, what)) in [(Icon::Reply, tr("Reply"), Act::Reply), (Icon::Flag, tr("Flag"), Act::Flag), (Icon::Trash, tr("Delete"), Act::Delete)].into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(row.left() + third * i as f32, row.top()), vec2(third, ACTIONS));
        let resp = ui.interact(r, Id::unique(("mailalm-popup-action", n, i)), Sense::click());
        if resp.hovered() {
            painter.rect_filled(r.shrink(5.0), 4.0, t::folder_sel());
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        icons::paint(&painter, Rect::from_center_size(pos2(r.center().x, r.top() + 19.0), vec2(16.0, 16.0)), icon, t::text());
        painter.text(pos2(r.center().x, r.top() + 40.0), Align2::CENTER_CENTER, label, fonts::regular(12.0), t::text());
        if resp.clicked() {
            act = Some(what);
        }
    }
    act
}

/// One line of a card's text, cut with "…" when too long.
fn line(ui: &mut Ui, text: RichText) {
    ui.add(egui::Label::new(text).selectable(false).truncate());
}
