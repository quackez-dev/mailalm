//! Settings → MCP server (PLAN.md, section 11; McpSettings mockup): MCP access on or off (off by
//! default) by the switch of the page's header, which starts or stops the control server on
//! 127.0.0.1 (its key and port files in the profile); what waits for the user; the call log; the
//! accounts the MCP may see; the program to give an MCP client, and a new key. Each frame, the
//! requests waiting are taken without blocking (`try_next`) and answered from
//! [`crate::mcp::AppBackend`] (a long read, such as a search or a thread, on a thread of its
//! own, answered at a later frame); a sensitive action waits for the user with exactly what will be
//! done (approve or decline), and a triage proposal (M2) as a list with a box per line: in a card
//! of the MCP page while it is shown, else in a dialog.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use egui::{Align, Align2, Id, Layout, Rect, RichText, ScrollArea, Sense, Ui, pos2, vec2};
use mailalm_control::types::{ProposeTriage, TriageAction};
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

/// The MCP access's state.
#[derive(Default)]
pub(in crate::ui) struct McpState {
    server: Option<ControlServer>,
    journal: Journal,
    /// Sensitive actions and triages waiting for the user, oldest first.
    pending: VecDeque<PendingCall>,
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
        for p in std::mem::take(&mut self.mcp.pending) {
            p.withdraw(&mut self.mcp.journal);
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
            if let Some(p) = waiting {
                self.mcp.pending.push_back(p);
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
        for p in std::mem::take(&mut self.mcp.pending) {
            if p.is_expired() {
                p.expire(&mut self.mcp.journal);
            } else {
                kept.push_back(p);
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
        if self.mcp.pending.len() < before {
            self.mcp.ticked.clear();
            self.mcp.lines.clear();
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
        let triage = matches!(self.mcp.pending.front().map(PendingCall::call), Some(Call::ProposeTriage(_)));
        let id = if triage { "mailalm-mcp-triage" } else { "mailalm-mcp-confirm" };
        let ctx = ui.ctx().clone();
        let mut decision: Option<Decision> = None;
        let _ = egui::Modal::new(Id::unique(id)).show(&ctx, |ui| {
            ui.set_width(if triage { 640.0 } else { 560.0 });
            decision = self.pending_body(ui);
        });
        if let Some(d) = decision {
            self.decide(d);
        }
    }

    /// What the first call waiting asks, and its buttons; what the user decided.
    fn pending_body(&mut self, ui: &mut Ui) -> Option<Decision> {
        let p = self.mcp.pending.front()?;
        let call = p.call().clone();
        let describe = p.describe();
        let accounts: Vec<String> = call.accounts().into_iter().map(|a| self.account_label(a)).collect();
        let mut decision: Option<Decision> = None;
        match &call {
            Call::ProposeTriage(triage) => {
                // The lines are read from the cache once, not at every frame.
                if self.mcp.ticked.len() != triage.proposals.len() || self.mcp.lines.len() != triage.proposals.len() {
                    self.mcp.ticked = vec![true; triage.proposals.len()];
                    self.mcp.lines = self.triage_lines(triage);
                }
                let (lines, ticked) = (&self.mcp.lines, &mut self.mcp.ticked);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    crate::icons::paint(ui.painter(), r, Icon::Tag, t::accent_text());
                    card_title(ui, tr("An agent proposes a triage"));
                });
                note(ui, tr("Tick the lines to apply. Nothing is done until you choose; the subjects and senders below come from the messages, the reasons from the agent."));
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
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled_ui(n > 0, |ui| controls::primary(ui, &trf!("Apply the {count} ticked", count = n))).inner.clicked() {
                        decision = Some(Decision::Approve(Some(ticked.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i).collect())));
                    }
                    if controls::secondary(ui, tr("Apply all")).clicked() {
                        decision = Some(Decision::Approve(None));
                    }
                    if controls::button(ui, tr("Decline"), &Look::plain(t::danger())).clicked() {
                        decision = Some(Decision::Decline);
                    }
                });
            }
            _ => {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    crate::icons::paint(ui.painter(), r, Icon::Send, t::accent_text());
                    card_title(ui, &trf!("An agent asks: {tool}", tool = tool_title(call.tool())));
                });
                muted(ui, tr("MailALM does exactly this, and nothing else, if you approve:"));
                if !accounts.is_empty() {
                    note(ui, &trf!("Account: {accounts}", accounts = accounts.join(", ")));
                }
                egui::Frame::new().fill(t::panel()).stroke(egui::Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ScrollArea::vertical().id_salt("mailalm-mcp-describe").max_height(360.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&describe).monospace().color(t::muted())).wrap());
                    });
                });
                ui.horizontal(|ui| {
                    if controls::primary(ui, tr("Approve")).clicked() {
                        decision = Some(Decision::Approve(None));
                    }
                    if controls::button(ui, tr("Decline"), &Look::plain(t::danger())).clicked() {
                        decision = Some(Decision::Decline);
                    }
                });
            }
        }
        decision
    }

    /// Does what the user decided about the first call waiting.
    fn decide(&mut self, decision: Decision) {
        let Some(p) = self.mcp.pending.pop_front() else { return };
        self.mcp.ticked.clear();
        self.mcp.lines.clear();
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
        let mut decision: Option<Decision> = None;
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
        if let Some(d) = decision {
            self.decide(d);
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
