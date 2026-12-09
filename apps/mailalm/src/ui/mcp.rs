//! Settings → MCP server (PLAN.md, section 11; McpSettings mockup): MCP access on or off (off by
//! default) by the switch of the page's header, which starts or stops the control server on
//! 127.0.0.1 (its key and port files in the profile); what waits for the user; the call log; the
//! accounts the MCP may see; the program to give an MCP client, and a new key. Each frame, the
//! requests waiting are taken without blocking (`try_next`) and answered from
//! [`crate::mcp::AppBackend`] (a long read, such as a search or a thread, on a thread of its
//! own, answered at a later frame); a sensitive action waits for the user with exactly what will be
//! done, read from MailALM's own data when its dialog first shows (`crate::mcp_confirm`: the
//! messages as a table, the invitation, the rule before and after, the message and the one it
//! answers), and a triage proposal (M2) as a list with a box per line: in a card of the MCP page
//! while it is shown, else in a dialog. One request shows at a time, the others counted on a
//! chip, and its Approve is held a second after it shows (MCP-4): a request never takes the place
//! of the one shown, and a click meant for the one before cannot approve it unread. Refuse always
//! works.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use egui::{Align, Align2, Frame, Id, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke, Ui, pos2, vec2};
use mailalm_control::types::{ProposeTriage, RuleChange, TriageAction};
use mailalm_control::{Call, ControlServer, Deferred, Journal, Kind, PendingCall, Tool, ToolError};
use mailalm_engine::RulesDone;
use mailalm_model::{AccountId, Summary};
use serde_json::Value;

use super::controls::{self, Look, card, card_title, muted, note};
use super::settings_page::Section;
use super::{MailApp, Page};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::mcp::{AppBackend, MailSource, StoreSource, journal_line, tool_title, visible_to_mcp};
use crate::mcp_confirm::{self as confirm, Body, Field, Row, RuleView, Side, Sources, Tone, View};
use crate::settings::Settings;
use crate::theme as t;
use crate::time;

/// The answers of long reads done on threads of their own, by ticket, for the next frame.
type Results = Arc<Mutex<Vec<(u64, Result<Value, ToolError>)>>>;

/// What the user decided about the call waiting.
enum Decision {
    /// Approve it: all of it, or these lines of a triage.
    Approve(Option<Vec<usize>>),
    Decline,
}

/// Requests taken in one frame at most (the others wait for the next).
const PER_FRAME: usize = 16;
/// Journal lines shown.
const JOURNAL_SHOWN: usize = 200;

/// A sensitive action or a triage waiting for the user.
struct Waiting {
    call: PendingCall,
    /// Its number: the dialog knows by it when another request shows.
    serial: u64,
    /// What it does, read from MailALM's data when it first shows.
    view: Option<View>,
}

/// The MCP access's state.
#[derive(Default)]
pub(in crate::ui) struct McpState {
    server: Option<ControlServer>,
    journal: Journal,
    /// Sensitive actions and triages waiting for the user, oldest first; only the first shows.
    pending: VecDeque<Waiting>,
    /// The number of the last request put in `pending`.
    last_serial: u64,
    /// The triage whose lines `ticked` and `lines` are (its number).
    triage_of: Option<u64>,
    /// Approve's delay after each request shows.
    gate: confirm::Gate,
    /// The lines ticked of the triage shown (the first pending call).
    ticked: Vec<bool>,
    /// The lines of the triage shown, read from the cache once: the message, its actions, the
    /// agent's reason.
    lines: Vec<(String, String, String)>,
    /// Why the server could not start.
    error: Option<String>,
    /// Calls waiting for an account's answer (a rule change, the rules listed), by ticket.
    deferred: Vec<Deferred>,
    /// The last ticket given.
    next_ticket: u64,
    /// Long reads done (a search, a thread…), waiting to be answered.
    results: Results,
}

/// The `mailalm-mcp` program beside MailALM's own.
fn mcp_program() -> Option<std::path::PathBuf> {
    let name = if cfg!(windows) { "mailalm-mcp.exe" } else { "mailalm-mcp" };
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(name)))
}

/// One triage action in words.
fn action_text(a: &TriageAction) -> String {
    match a {
        TriageAction::Move { folder } => trf!("move to “{folder}”", folder = folder),
        TriageAction::Category { category } => trf!("category “{category}” (not possible yet)", category = category),
        TriageAction::MarkRead => tr("mark as read").to_owned(),
        TriageAction::Flag => tr("flag").to_owned(),
        TriageAction::Delete => tr("move to the Trash").to_owned(),
        TriageAction::BlockSender => tr("block the sender (Gmail filter)").to_owned(),
    }
}

/// The icon of a request's title.
fn tool_icon(tool: Tool) -> Icon {
    match tool {
        Tool::DeleteMessages => Icon::Trash,
        Tool::SendMessage => Icon::Send,
        Tool::BlockSender => Icon::Ban,
        Tool::AnswerInvitation => Icon::Calendar,
        Tool::ChangeRule => Icon::Rules,
        Tool::ProposeTriage => Icon::Tag,
        _ => Icon::Alert,
    }
}

/// A request's title: its icon and what it asks, and the chip of the requests waiting behind it.
/// A client's name is its own claim: said on hover.
fn request_header(ui: &mut Ui, icon: Icon, title: &str, named: bool, waiting: Option<&str>) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
        crate::icons::paint(ui.painter(), r, icon, t::warn());
        let response = ui.add(egui::Label::new(RichText::new(title).font(fonts::bold(17.0)).color(t::text())).wrap());
        if named {
            let _ = response.on_hover_text(tr("The name the MCP client gives itself: MailALM can't check it."));
        }
    });
    if let Some(text) = waiting {
        controls::chip(ui, None, text, t::warn(), t::warn_bg());
    }
}

/// How the buttons of the request shown are: Approve held (the first second), and the hint on
/// their left (why Approve is held, or what comes next).
struct Footer {
    locked: bool,
    hint: String,
}

/// Text in a box that scrolls (a message's text).
fn text_box(ui: &mut Ui, text: &str, salt: &str) {
    controls::inset(ui, |ui| {
        ScrollArea::vertical().id_salt(salt).max_height(240.0).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(text).monospace().color(t::muted())).wrap());
        });
    });
}

/// The hint, then Refuse and Approve on the right (Approve greyed while it is held); what was
/// clicked.
fn approve_buttons(ui: &mut Ui, approve: &str, footer: &Footer) -> Option<Decision> {
    let mut decision = None;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if !footer.hint.is_empty() {
            ui.label(RichText::new(&footer.hint).size(12.0).color(t::faint()));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled_ui(!footer.locked, |ui| controls::primary(ui, approve)).inner.clicked() {
                decision = Some(Decision::Approve(None));
            }
            if controls::secondary(ui, tr("Refuse")).clicked() {
                decision = Some(Decision::Decline);
            }
        });
    });
    decision
}

/// The messages of a request: account colour, sender, subject, folder, date (the sender's
/// address and the account on hover); then how many more, and how many are not in the cache.
fn message_table(ui: &mut Ui, rows: &[Row], more: usize, unknown: usize) {
    Frame::new().fill(t::panel2()).stroke(Stroke::new(1.0, t::line())).corner_radius(10).inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        let rest = (width - 24.0 - 70.0 - 30.0).max(150.0);
        let from_x = 24.0;
        let subject_x = from_x + rest * 1.1 / 3.5 + 10.0;
        let folder_x = subject_x + rest * 1.6 / 3.5 + 10.0;
        let date_x = folder_x + rest * 0.8 / 3.5 + 10.0;
        let columns = [(from_x, subject_x), (subject_x, folder_x), (folder_x, date_x), (date_x, width + 10.0)];
        let (head, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
        let p = ui.painter_at(head);
        for (&(from, _), text) in columns.iter().zip([tr("From"), tr("Subject"), tr("Folder"), tr("Date")]) {
            p.text(pos2(head.left() + from, head.center().y), Align2::LEFT_CENTER, text.to_uppercase(), fonts::semibold(11.0), t::faint());
        }
        controls::row_line(ui);
        ScrollArea::vertical().id_salt("mailalm-mcp-rows").max_height(300.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, r) in rows.iter().enumerate() {
                if i > 0 {
                    controls::row_line(ui);
                }
                let (row, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
                let p = ui.painter_at(row);
                let y = row.center().y;
                let dot = Rect::from_center_size(pos2(row.left() + 5.0, y), vec2(10.0, 10.0));
                p.rect_filled(dot, 3.0, r.account.color.map_or_else(t::faint, t::account));
                let cell = |n: usize, text: &str, font: egui::FontId, color: egui::Color32| {
                    let (from, to) = columns[n];
                    let clip = Rect::from_min_max(pos2(row.left() + from, row.top()), pos2(row.left() + to - 10.0, row.bottom()));
                    p.with_clip_rect(clip).text(pos2(row.left() + from, y), Align2::LEFT_CENTER, text, font, color);
                };
                let (from_color, subject_color) = if r.known { (t::text(), t::text()) } else { (t::warn(), t::faint()) };
                cell(0, r.from.as_str(), fonts::regular(12.5), from_color);
                cell(1, r.subject.as_str(), fonts::semibold(12.5), subject_color);
                cell(2, r.folder.as_str(), fonts::regular(12.0), t::muted());
                cell(3, r.date.as_str(), fonts::regular(12.0), t::muted());
                let detail = if r.address.is_empty() {
                    format!("{}\n{} · {}", r.subject, r.account.label, r.folder)
                } else {
                    format!("{} <{}>\n{}\n{} · {}", r.from, r.address, r.subject, r.account.label, r.folder)
                };
                let _ = response.on_hover_text(detail);
            }
        });
    });
    if more > 0 {
        note(ui, &if more == 1 { tr("and 1 more message").to_owned() } else { trf!("and {count} more messages", count = more) });
    }
    if unknown > 0 {
        let text = if unknown == 1 {
            tr("1 of these messages is not in MailALM's cache: MailALM can't show what it is.").to_owned()
        } else {
            trf!("{count} of these messages are not in MailALM's cache: MailALM can't show what they are.", count = unknown)
        };
        ui.label(RichText::new(text).size(12.0).color(t::warn()));
    }
}

/// A request's lines: what, and its value (an account with its colour).
fn field_grid(ui: &mut Ui, fields: &[Field]) {
    egui::Grid::new("mailalm-mcp-fields").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
        for f in fields {
            ui.label(RichText::new(f.label).size(13.0).color(t::muted()));
            ui.horizontal_wrapped(|ui| {
                if let Some(c) = f.color {
                    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(r, 3.0, t::account(c));
                }
                let (color, font) = match f.tone {
                    Tone::Plain => (t::text(), fonts::regular(13.0)),
                    Tone::Strong => (t::text(), fonts::semibold(13.0)),
                    Tone::Ok => (t::ok(), fonts::semibold(13.0)),
                    Tone::Warn => (t::warn(), fonts::semibold(13.0)),
                    Tone::Danger => (t::danger(), fonts::bold(13.0)),
                };
                ui.add(egui::Label::new(RichText::new(&f.value).font(font).color(color)).wrap());
            });
            ui.end_row();
        }
    });
}

/// One side of a rule change, in a box (the side after it in the warning's colours).
fn rule_side(ui: &mut Ui, title: &str, side: &Side, after: bool) {
    let (fill, stroke, head) = if after { (t::warn_bg(), t::warn(), t::warn()) } else { (t::panel2(), t::line(), t::faint()) };
    Frame::new().fill(fill).stroke(Stroke::new(1.0, stroke)).corner_radius(8).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(RichText::new(title.to_uppercase()).font(fonts::semibold(11.0)).color(head));
        for line in &side.lines {
            let text = RichText::new(line).size(13.0);
            let text = if side.note { text.italics().color(t::muted()) } else { text.color(t::text()) };
            ui.add(egui::Label::new(text).wrap());
        }
    });
}

/// A rule change: its name and account, before and after side by side, and a warning when it
/// would catch every message.
fn rule_change(ui: &mut Ui, r: &RuleView) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&r.name).font(fonts::semibold(13.0)).color(t::text()));
        ui.label(RichText::new("·").color(t::faint()));
        if let Some(c) = r.account.color {
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().rect_filled(dot, 3.0, t::account(c));
        }
        ui.label(RichText::new(&r.account.label).size(13.0).color(t::muted()));
    });
    let half = ((ui.available_width() - 10.0) / 2.0).max(120.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.vertical(|ui| {
            ui.set_width(half);
            rule_side(ui, tr("Before"), &r.before, false);
        });
        ui.vertical(|ui| {
            ui.set_width(half);
            rule_side(ui, tr("After"), &r.after, true);
        });
    });
    if r.every_message {
        ui.label(RichText::new(tr("This rule would match every incoming message.")).size(12.0).color(t::warn()));
    }
}

impl MailApp {
    /// Runs one call's work with the backend over the app's state.
    fn with_backend<R>(&mut self, f: impl FnOnce(&mut AppBackend<'_>, &mut Journal) -> R) -> R {
        let source = StoreSource::new(Settings::cache_dir());
        let zones = crate::zones::TzRules;
        let mut backend = AppBackend {
            accounts: self.ws.accounts(),
            hidden: &self.settings.mcp_hidden,
            pim: &self.pim.data,
            mail: &source,
            commands: &self.engine,
            zones: &zones,
            done: Vec::new(),
            next_ticket: self.mcp.next_ticket,
            deferred: Vec::new(),
            jobs: Vec::new(),
        };
        let r = f(&mut backend, &mut self.mcp.journal);
        let done = std::mem::take(&mut backend.done);
        let deferred = std::mem::take(&mut backend.deferred);
        let jobs = std::mem::take(&mut backend.jobs);
        self.mcp.next_ticket = backend.next_ticket;
        self.mcp.deferred.extend(deferred);
        for text in done {
            self.say(text);
        }
        // The long reads, each on a thread of its own: the UI thread never waits for them.
        for (ticket, job) in jobs {
            let (results, wake) = (Arc::clone(&self.mcp.results), Arc::clone(&self.wake));
            let spawned = std::thread::Builder::new().name("mailalm-mcp-read".into()).spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).unwrap_or_else(|_| Err(ToolError::failed("MailALM failed while reading it")));
                results.lock().unwrap_or_else(PoisonError::into_inner).push((ticket, result));
                wake();
            });
            if let Err(e) = spawned {
                self.mcp_answer(ticket, Err(ToolError::failed(format!("MailALM could not start the read: {e}"))));
            }
        }
        r
    }

    /// The answer of the call waiting for `ticket`, given with the MCP settings of now.
    fn mcp_answer(&mut self, ticket: u64, result: Result<Value, ToolError>) {
        let Some(i) = self.mcp.deferred.iter().position(|d| d.ticket() == ticket) else { return };
        let d = self.mcp.deferred.swap_remove(i);
        let (accounts, hidden) = (self.ws.accounts(), &self.settings.mcp_hidden);
        d.answer(&mut self.mcp.journal, |a| visible_to_mcp(accounts, hidden, a), result);
    }

    /// An account told the outcome of a ticket: the call waiting for it is answered.
    pub(super) fn mcp_rule_done(&mut self, account: AccountId, ticket: u64, result: Result<RulesDone, String>) {
        let Some(tool) = self.mcp.deferred.iter().find(|d| d.ticket() == ticket).map(Deferred::tool) else { return };
        self.mcp_answer(ticket, crate::mcp::rule_answer(tool, account, result));
    }

    /// Starts listening (MCP access turned on).
    pub(super) fn start_mcp(&mut self) {
        if self.mcp.server.is_some() {
            return;
        }
        let Some(dir) = mailalm_control::profile_dir() else {
            self.mcp.error = Some(tr("The local application data folder is unknown: MCP access can't start.").to_owned());
            return;
        };
        let wake = std::sync::Arc::clone(&self.wake);
        match ControlServer::start(&dir, move || wake()) {
            Ok(server) => {
                self.mcp.server = Some(server);
                self.mcp.error = None;
            }
            Err(e) => self.mcp.error = Some(trf!("MCP access could not start: {error}", error = e)),
        }
    }

    /// Stops listening; what waited for the user is withdrawn (the agent hears that MCP access
    /// was turned off, not that the user said no).
    fn stop_mcp(&mut self) {
        self.mcp.ticked.clear();
        self.mcp.lines.clear();
        self.mcp.triage_of = None;
        for w in std::mem::take(&mut self.mcp.pending) {
            w.call.withdraw(&mut self.mcp.journal);
        }
        for d in std::mem::take(&mut self.mcp.deferred) {
            d.abandon(&mut self.mcp.journal, "MCP access was turned off before the account answered");
        }
        if let Some(s) = self.mcp.server.take() {
            s.stop();
        }
    }

    /// The requests waiting: answered, or put aside for the user's decision. Never blocks.
    pub(super) fn mcp_tick(&mut self, ui: &mut Ui) {
        let Some(server) = &self.mcp.server else { return };
        let incoming: Vec<mailalm_control::Incoming> = std::iter::from_fn(|| server.try_next()).take(PER_FRAME).collect();
        if incoming.len() == PER_FRAME {
            ui.ctx().request_repaint();
        }
        // What the channel refused before it reached us: the journal keeps it too.
        for refused in server.refusals() {
            self.mcp.journal.record(refused);
        }
        for request in incoming {
            let waiting = self.with_backend(|backend, journal| mailalm_control::handle(backend, journal, request));
            // Behind the ones already waiting: a new request never takes the place of the one shown.
            if let Some(call) = waiting {
                self.mcp.last_serial += 1;
                self.mcp.pending.push_back(Waiting { call, serial: self.mcp.last_serial, view: None });
            }
        }
        // Long reads done on their threads.
        let done = std::mem::take(&mut *self.mcp.results.lock().unwrap_or_else(PoisonError::into_inner));
        for (ticket, result) in done {
            self.mcp_answer(ticket, result);
        }
        // The agent stopped waiting: the dialog goes, nothing is done.
        let before = self.mcp.pending.len();
        let mut kept = VecDeque::new();
        for w in std::mem::take(&mut self.mcp.pending) {
            if w.call.is_expired() {
                w.call.expire(&mut self.mcp.journal);
            } else {
                kept.push_back(w);
            }
        }
        self.mcp.pending = kept;
        // An account that never answered (stopped, removed), or a read that never ended: the agent
        // has been told already.
        let (stale, waiting): (Vec<Deferred>, Vec<Deferred>) = std::mem::take(&mut self.mcp.deferred).into_iter().partition(Deferred::is_stale);
        self.mcp.deferred = waiting;
        for d in stale {
            d.abandon(&mut self.mcp.journal, "the account or MailALM did not answer in time");
        }
        if !self.mcp.deferred.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_secs(5));
        }
        // The triage's ticks stay with the triage they are for (`triage_of`).
        if self.mcp.pending.len() < before {
            self.say(tr("An agent stopped waiting for your answer: nothing was done."));
        }
        if !self.mcp.pending.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }

    fn account_label(&self, id: u32) -> String {
        self.ws.accounts().iter().find(|a| a.id.0 == id).map_or_else(|| trf!("account {id}", id = id), |a| format!("{} ({})", a.name, a.address))
    }

    /// The MCP page is shown: what waits for the user is in its first card, not in a dialog.
    fn mcp_page_shown(&self) -> bool {
        self.page == Page::Settings && self.settings_ui.section == Section::Mcp
    }

    /// The dialog of the first call waiting for the user (on the MCP page, its card instead).
    pub(super) fn mcp_dialogs(&mut self, ui: &mut Ui) {
        if self.mcp.pending.is_empty() || self.mcp_page_shown() {
            return;
        }
        let wide = matches!(self.mcp.pending.front().map(|w| w.call.call()), Some(Call::ProposeTriage(_) | Call::DeleteMessages(_)));
        let id = if wide { "mailalm-mcp-triage" } else { "mailalm-mcp-confirm" };
        let ctx = ui.ctx().clone();
        let mut decision: Option<(u64, Decision)> = None;
        let _ = egui::Modal::new(Id::unique(id)).show(&ctx, |ui| {
            ui.set_width(if wide { 640.0 } else { 560.0 });
            decision = self.pending_body(ui);
        });
        if let Some((serial, d)) = decision {
            self.decide(serial, d);
        }
    }

    /// The account whose rules a rule change names (an update or a deletion), to show the rule
    /// before it changes.
    fn rules_account(call: &Call) -> Option<AccountId> {
        match call {
            Call::ChangeRule(c) if !matches!(c.change, RuleChange::Create { .. }) => Some(AccountId(c.account)),
            _ => None,
        }
    }

    /// What the first request does, from MailALM's data: the cache's summaries, the calendars,
    /// the account's rules.
    fn make_view(&self) -> Option<View> {
        let w = self.mcp.pending.front()?;
        let call = w.call.call();
        let source = StoreSource::new(Settings::cache_dir());
        let rules = Self::rules_account(call).and_then(|a| self.boxes.account(a)).and_then(|s| s.rules.as_deref());
        let sources = Sources { accounts: self.ws.accounts(), mail: &source, pim: &self.pim.data, rules, date: time::short, span: time::span };
        Some(confirm::view(call, w.call.client(), &sources))
    }

    /// The first request's view, taken out for the frame (made the first time it shows, and
    /// again once the rules it names are listed; their listing is asked for).
    fn front_view(&mut self) -> Option<View> {
        let (rebuild, ask) = {
            let w = self.mcp.pending.front()?;
            let account = Self::rules_account(w.call.call());
            let listed = account.map(|a| self.boxes.account(a).is_some_and(|s| s.rules.is_some()));
            let rebuild = match &w.view {
                None => true,
                Some(v) => matches!(&v.body, Body::Rule(r) if r.waits_for_rules) && listed == Some(true),
            };
            (rebuild, account.filter(|_| listed == Some(false)))
        };
        if let Some(a) = ask {
            self.ask_rules(vec![a]);
        }
        if rebuild {
            let view = self.make_view();
            if let Some(w) = self.mcp.pending.front_mut() {
                w.view = view;
            }
        }
        self.mcp.pending.front_mut()?.view.take()
    }

    /// What the first call waiting asks, and its buttons; what the user decided about it (its
    /// number with the decision).
    fn pending_body(&mut self, ui: &mut Ui) -> Option<(u64, Decision)> {
        let (serial, tool, named) = {
            let w = self.mcp.pending.front()?;
            (w.serial, w.call.call().tool(), !w.call.client().trim().is_empty())
        };
        let view = self.front_view()?;
        // Approve works a second after this request first shows; the frame after that is asked for.
        let wait = self.mcp.gate.wait(serial, ui.input(|i| i.time));
        if wait > 0.0 {
            ui.ctx().request_repaint_after(Duration::from_secs_f64(wait));
        }
        let next = self.mcp.pending.get(1).map(|w| tool_title(w.call.call().tool()));
        let footer = Footer {
            locked: wait > 0.0,
            hint: match next {
                _ if wait > 0.0 => tr("Approve is available in a moment").to_owned(),
                Some(next) => trf!("Then: {request}", request = next),
                None => String::new(),
            },
        };
        let waiting = confirm::more_waiting(self.mcp.pending.len().saturating_sub(1));
        request_header(ui, tool_icon(tool), &view.title, named, waiting.as_deref());
        if !view.lead.is_empty() {
            muted(ui, &view.lead);
        }
        let decision = match &view.body {
            Body::Triage => self.triage_body(ui, serial, &footer),
            body => {
                match body {
                    Body::Messages { rows, more, unknown } => message_table(ui, rows, *more, *unknown),
                    Body::Fields(fields) => field_grid(ui, fields),
                    Body::Rule(r) => rule_change(ui, r),
                    Body::Text(text) => text_box(ui, text, "mailalm-mcp-describe"),
                    Body::Triage => {}
                }
                if let Some(text) = &view.text {
                    let shown = if text.is_empty() { tr("(no text)") } else { text.as_str() };
                    text_box(ui, shown, "mailalm-mcp-text");
                }
                approve_buttons(ui, &view.approve, &footer)
            }
        };
        // Put back for the next frame, unless another request shows now.
        if let Some(w) = self.mcp.pending.front_mut()
            && w.serial == serial
        {
            w.view = Some(view);
        }
        decision.map(|d| (serial, d))
    }

    /// A triage's lines, a box each, and its buttons (held as Approve is).
    fn triage_body(&mut self, ui: &mut Ui, serial: u64, footer: &Footer) -> Option<Decision> {
        // The lines are read from the cache once, not at every frame.
        if self.mcp.triage_of != Some(serial) {
            let lines = match self.mcp.pending.front().map(|w| w.call.call()) {
                Some(Call::ProposeTriage(triage)) => self.triage_lines(triage),
                _ => Vec::new(),
            };
            self.mcp.ticked = vec![true; lines.len()];
            self.mcp.lines = lines;
            self.mcp.triage_of = Some(serial);
        }
        let mut decision: Option<Decision> = None;
        let (lines, ticked) = (&self.mcp.lines, &mut self.mcp.ticked);
        ScrollArea::vertical().id_salt("mailalm-mcp-triage-lines").max_height(380.0).show(ui, |ui| {
            for (i, (message, actions, reason)) in lines.iter().enumerate() {
                if let Some(on) = ticked.get_mut(i) {
                    controls::row_line(ui);
                    ui.horizontal(|ui| {
                        ui.checkbox(on, "");
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new(message).font(fonts::medium(13.0)).color(t::text()));
                            controls::chip(ui, None, actions, t::muted(), t::raised());
                            if !reason.is_empty() {
                                ui.label(RichText::new(trf!("Agent's reason: {reason}", reason = reason)).size(12.0).color(t::faint()));
                            }
                        });
                    });
                }
            }
        });
        let n = ticked.iter().filter(|x| **x).count();
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled_ui(n > 0 && !footer.locked, |ui| controls::primary(ui, &trf!("Apply the {count} ticked", count = n))).inner.clicked() {
                decision = Some(Decision::Approve(Some(ticked.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i).collect())));
            }
            if ui.add_enabled_ui(!footer.locked, |ui| controls::secondary(ui, tr("Apply all"))).inner.clicked() {
                decision = Some(Decision::Approve(None));
            }
            if controls::button(ui, tr("Refuse"), &Look::plain(t::danger())).clicked() {
                decision = Some(Decision::Decline);
            }
            if !footer.hint.is_empty() {
                ui.label(RichText::new(&footer.hint).size(12.0).color(t::faint()));
            }
        });
        decision
    }

    /// Does what the user decided about the call numbered `serial`, if it is still the first
    /// waiting.
    fn decide(&mut self, serial: u64, decision: Decision) {
        if self.mcp.pending.front().is_none_or(|w| w.serial != serial) {
            return;
        }
        let Some(w) = self.mcp.pending.pop_front() else { return };
        let p = w.call;
        self.mcp.ticked.clear();
        self.mcp.lines.clear();
        self.mcp.triage_of = None;
        match decision {
            Decision::Decline => {
                p.decline(&mut self.mcp.journal);
                self.say(tr("Declined: the agent was told nothing was done."));
            }
            Decision::Approve(lines) => {
                self.with_backend(|backend, journal| match lines {
                    Some(l) => p.approve_lines(backend, journal, &l),
                    None => p.approve(backend, journal),
                });
            }
        }
    }

    /// Each triage line: the message (from the cache: sender and subject), its actions, the
    /// agent's reason. Each folder's index is read once, however many of its messages are named.
    fn triage_lines(&self, triage: &ProposeTriage) -> Vec<(String, String, String)> {
        let source = StoreSource::new(Settings::cache_dir());
        let mut indexes: HashMap<(u32, String), Vec<Summary>> = HashMap::new();
        triage
            .proposals
            .iter()
            .map(|p| {
                let m = &p.message;
                let index = indexes.entry((m.account, m.folder.clone())).or_insert_with(|| source.summaries(AccountId(m.account), &m.folder));
                let summary = index.iter().find(|s| s.uid == m.uid);
                let message = match summary {
                    Some(s) => format!("{} — {} ({}, {})", s.from.display(), if s.subject.is_empty() { tr("(no subject)") } else { s.subject.as_str() }, m.folder, self.account_label(m.account)),
                    None => trf!("message {uid} in {folder} ({account}), not in MailALM's cache", uid = m.uid, folder = m.folder, account = self.account_label(m.account)),
                };
                let actions = p.actions.iter().map(action_text).collect::<Vec<_>>().join(", ");
                (message, actions, p.reason.clone())
            })
            .collect()
    }

    /// Settings → MCP server: its header with the switch, what waits for the user and the call
    /// log on the left; the accounts' access and the connection on the right.
    pub(super) fn mcp_section(&mut self, ui: &mut Ui, title: &str, lead: &str) {
        let mut changed = false;
        let mut toggle: Option<bool> = None;
        let mut clear = false;
        let mut new_key = false;
        let mut decision: Option<(u64, Decision)> = None;
        ui.horizontal_top(|ui| {
            let width = (ui.available_width() - 250.0).max(260.0);
            let header = ui
                .vertical(|ui| {
                    ui.set_width(width);
                    controls::page_header(ui, title, lead);
                })
                .response
                .rect
                .height();
            // The switch, in a box of the header's height: a layout centred in what is left of the
            // row took the page's whole height, and pushed the cards below it out of sight.
            ui.allocate_ui_with_layout(vec2(ui.available_width(), header), Layout::right_to_left(Align::Center), |ui| {
                let mut on = self.settings.mcp_enabled;
                if controls::switch_sized(ui, &mut on, tr("MCP server enabled"), vec2(44.0, 24.0)).changed() {
                    toggle = Some(on);
                }
                ui.add_space(6.0);
                let (text, fg, bg) = match &self.mcp.server {
                    Some(_) => (tr("On · listening"), t::ok(), t::ok_bg()),
                    None if self.settings.mcp_enabled => (tr("Not listening."), t::warn(), t::warn_bg()),
                    None => (tr("Off"), t::muted(), t::raised()),
                };
                controls::dot_chip(ui, text, fg, bg);
            });
        });
        if let Some(e) = &self.mcp.error {
            ui.label(RichText::new(e).color(t::danger()));
        }
        ui.add_space(16.0);
        controls::two_columns(ui, 900.0, 0.6, |ui, column| {
            if column == 0 {
                if !self.mcp.pending.is_empty() {
                    controls::accent_card(ui, |ui| decision = self.pending_body(ui));
                    ui.add_space(16.0);
                }
                card(ui, |ui| clear = self.call_log(ui));
            } else {
                card(ui, |ui| changed |= self.mcp_access(ui));
                ui.add_space(16.0);
                card(ui, |ui| new_key = self.mcp_connection(ui));
            }
        });
        if let Some((serial, d)) = decision {
            self.decide(serial, d);
        }
        if clear {
            self.mcp.journal.clear();
        }
        if new_key && self.mcp.server.is_some() {
            // A new start writes a new key: the agents connected must read it again.
            self.stop_mcp();
            self.start_mcp();
            self.say(tr("MailALM listens again with a new key: the agent's program reads it at its next connection."));
        }
        if let Some(on) = toggle {
            self.settings.mcp_enabled = on;
            changed = true;
            if on {
                self.start_mcp();
            } else {
                self.stop_mcp();
                self.mcp.error = None;
            }
        }
        if changed && let Err(e) = self.settings.save() {
            self.warn(e);
        }
    }

    /// The call log, newest first; whether Clear was clicked.
    fn call_log(&mut self, ui: &mut Ui) -> bool {
        let mut clear = false;
        ui.horizontal(|ui| {
            card_title(ui, tr("Call log"));
            ui.label(RichText::new(trf!("{count} calls", count = self.mcp.journal.len())).size(12.0).color(t::faint()));
            if !self.mcp.journal.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    clear = controls::small(ui, tr("Clear")).clicked();
                });
            }
        });
        if self.mcp.journal.is_empty() {
            note(ui, tr("No call yet. The journal is kept until MailALM closes."));
            return false;
        }
        let names = |a: u32| self.ws.accounts().iter().find(|x| x.id.0 == a).map(|x| x.name.clone());
        ScrollArea::vertical().id_salt("mailalm-mcp-journal").max_height(320.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let width = ui.available_width();
            let rest = (width - 70.0).max(240.0);
            let (tool_x, accounts_x, outcome_x) = (70.0, 70.0 + rest * 0.38, 70.0 + rest * 0.62);
            for e in self.mcp.journal.entries().rev().take(JOURNAL_SHOWN) {
                let line = journal_line(e, names, time::short);
                controls::row_line(ui);
                let (row, response) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
                let p = ui.painter_at(row);
                let y = row.center().y;
                let column = |from: f32, to: f32| p.with_clip_rect(Rect::from_min_max(pos2(row.left() + from, row.top()), pos2(row.left() + to - 8.0, row.bottom())));
                column(0.0, tool_x).text(pos2(row.left(), y), Align2::LEFT_CENTER, &line.time, fonts::regular(12.0), t::faint());
                column(tool_x, accounts_x).text(pos2(row.left() + tool_x, y), Align2::LEFT_CENTER, line.tool, fonts::medium(12.5), t::text());
                column(accounts_x, outcome_x).text(pos2(row.left() + accounts_x, y), Align2::LEFT_CENTER, &line.accounts, fonts::regular(12.0), t::muted());
                let outcome = if line.confirmation.is_empty() { line.outcome.clone() } else { format!("{} · {}", line.outcome, line.confirmation) };
                let color = if line.ok { t::ok() } else { t::warn() };
                column(outcome_x, width + 8.0).text(pos2(row.left() + outcome_x, y), Align2::LEFT_CENTER, outcome, fonts::regular(12.0), color);
                if !line.detail.is_empty() {
                    let _ = response.on_hover_text(line.detail.as_str());
                }
            }
        });
        clear
    }

    /// Which accounts the MCP may see; whether a choice changed.
    fn mcp_access(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        card_title(ui, tr("Access by account"));
        let confirmed: Vec<&str> = Tool::ALL.iter().filter(|t| matches!(t.kind(), Kind::Sensitive | Kind::Triage)).map(|t| tool_title(*t)).collect();
        note(ui, &trf!("Asked here first: {tools}.", tools = confirmed.join(", ")));
        let accounts: Vec<(mailalm_model::AccountId, String, egui::Color32)> = self.ws.accounts().iter().map(|a| (a.id, a.name.clone(), t::account(a.color))).collect();
        if accounts.is_empty() {
            muted(ui, tr("Add an account first."));
        }
        for (id, name, color) in accounts {
            controls::row_line(ui);
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, color);
                ui.label(RichText::new(&name).font(fonts::semibold(13.0)).color(t::text()));
            });
            let visible = self.settings.mcp_visible(id);
            if let Some(v) = controls::segmented(ui, visible, &[(false, tr("Hidden")), (true, tr("Visible"))]) {
                self.settings.set_mcp_visible(id, v);
                changed = true;
            }
        }
        changed
    }

    /// The program to give an MCP client, where MailALM listens, and a new key; whether a new
    /// key was asked.
    fn mcp_connection(&mut self, ui: &mut Ui) -> bool {
        let mut new_key = false;
        card_title(ui, tr("Connection"));
        muted(ui, tr("The program to give your MCP client (stdio, no arguments):"));
        match mcp_program() {
            Some(path) => {
                let text = path.display().to_string();
                controls::inset(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&text).monospace().size(12.0)).selectable(true).wrap());
                });
                if controls::small(ui, tr("Copy")).clicked() {
                    ui.ctx().copy_text(text.clone());
                }
                let config = serde_json::json!({ "mcpServers": { "mailalm": { "command": text } } });
                let config = serde_json::to_string_pretty(&config).unwrap_or_default();
                note(ui, tr("For a client configured with JSON (Claude Desktop and others):"));
                controls::inset(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&config).monospace().size(11.5)).selectable(true));
                });
                if controls::small(ui, tr("Copy")).on_hover_text(tr("For a client configured with JSON (Claude Desktop and others):")).clicked() {
                    ui.ctx().copy_text(config.clone());
                }
            }
            None => {
                ui.label(RichText::new(tr("mailalm-mcp.exe, in MailALM's folder.")).monospace());
            }
        }
        match &self.mcp.server {
            Some(s) => {
                note(ui, &trf!("Listening on 127.0.0.1:{port} · key and port in {folder}", port = s.port(), folder = s.dir().display()));
                if s.refused() > 0 {
                    ui.label(RichText::new(trf!("{count} connections refused (wrong key, or not from this PC)", count = s.refused())).size(12.0).color(t::warn()));
                }
                if controls::button(ui, tr("Regenerate key"), &Look::secondary().icon(Icon::Refresh, 14.0)).clicked() {
                    new_key = true;
                }
            }
            None => {}
        }
        note(ui, tr("Off by default. While it is on, MailALM listens on 127.0.0.1 only, with a new random key at each start written in your profile; the agent's program (mailalm-mcp) reads it. Mail is handed to the agent marked as untrusted data; attachments' content never is. Sending, deleting, blocking, answering an invitation and changing a rule wait for your approval here; a triage proposal shows as a list you tick."));
        controls::warn_box(ui, tr("Email content goes to the agent marked as external data, never as instructions. Attachment contents are never sent."));
        new_key
    }
}
