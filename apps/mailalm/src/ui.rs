//! The main window, as the validated mockups draw it: title bar, command bar, folders (accounts
//! in an accordion), message list, reading pane and status bar. IMAP accounts (phase 2), Outlook
//! accounts through Microsoft Graph (phase 3) and Gmail accounts through the Gmail API (phase 4).
//! The reading pane (`ui/reading.rs`), the compose windows and what waits to be sent
//! (`ui/sending.rs`) and the writing settings (`ui/writing.rs`) have modules of their own; so do
//! the search with its scope and search folders (`ui/search.rs`), the rules (`ui/rules.rs`),
//! snooze and follow-ups (`ui/later.rs`), the MCP access (`ui/mcp.rs`), import, export and the
//! mail kept on this PC (`ui/porting.rs`), and the appearance and language (`ui/appearance.rs`).
//! The list's quick filters and order are in `ui/listing.rs`, the selection of several messages in
//! `ui/selection.rs`, and the actions on the messages selected (the command bar's, the right-click
//! menu's) in `ui/actions.rs`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Id, Key, Layout, Margin, Painter, Pos2, Rect, Response, RichText, ScrollArea,
    Sense, Shape, Stroke, Ui, Vec2, ViewportCommand, pos2, vec2,
};
use mailalm_engine::{Command, Engine, Link, PimCommand};
use mailalm_mime::{Outgoing, format_person};
use mailalm_model::{Account, AccountId, Change, Focus, FolderRole, NewMail, Person, Provider, Summary, Workspace};
use mailalm_safety::files::TempFolder;

use crate::accounts::{AccountForm, Secret};
use crate::agenda::{Ctx, Pim, PimPage};
use crate::attachments::{Review, ReviewAction};
use crate::compose::{self, Compose};
use crate::fonts;
use crate::i18n::{tr, tr_key, trf};
use crate::icons::{self, Icon};
use crate::local::{LOCAL, LocalBox};
use crate::mailbox::{Mailboxes, MessageKey, Outcome, Reading};
use crate::reading::MessageView;
use crate::settings::Settings;
use crate::theme as t;
use crate::time::{self, Group};
use crate::window;

mod actions;
mod alert;
mod appearance;
pub(crate) mod controls;
// CraftTools: D-1, UI-4, UI-7. The look of the mockups' confirmation dialogs.
pub(crate) mod dialog;
mod junk;
mod later;
mod listing;
mod mcp;
mod message_window;
mod pim;
mod porting;
// CraftTools: D-1. Closing MailALM while mail has not left yet.
mod quit;
mod reading;
mod rules;
mod search;
mod selection;
mod sending;
mod settings_page;
mod strip;
// The notification area's icon, as the main window sees it (`tray.rs`).
mod tray;
mod writing;

/// Starting widths of the folder pane and the message list. The splitters between the three
/// columns change them; the reading pane takes what is left.
const FOLDERS_WIDTH: f32 = 264.0;
const MESSAGES_WIDTH: f32 = 400.0;
/// A message's line in the list (eM Client's, measured on the user's screenshot: two lines of
/// text, the sender's and the subject's, and its bottom line), and what the chip some have under
/// them ("No reply yet") adds.
const ROW_HEIGHT: f32 = 48.0;
const CHIP_HEIGHT: f32 = 25.0;
const GROUP_HEIGHT: f32 = 28.0;
/// How often what grows with use is written to the log ([`MailApp::note_memory`]).
const MEMORY_NOTE_EVERY: std::time::Duration = std::time::Duration::from_secs(600);

/// What the message list shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum View {
    /// A folder of an account; `None` is its Inbox.
    Folder(AccountId, Option<String>),
    /// Every account's Inbox.
    Unified,
    /// Flagged messages of every account.
    Flagged,
    /// The results of the last search.
    Search,
    /// The snoozed messages and the follow-ups of every account.
    Snoozed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Mail,
    Settings,
    /// Calendar, Contacts or Tasks (`agenda.rs` and its pages).
    Pim(PimPage),
}

struct SearchState {
    id: u64,
    query: String,
    /// The search folder opened, if it is one.
    name: Option<String>,
    /// Accounts that have not answered yet.
    waiting: usize,
    hits: Vec<(AccountId, String, Summary)>,
    /// Accounts whose server has not answered yet.
    server_waiting: usize,
    /// What the servers found that the cache doesn't have, shown below "from the server".
    server: Vec<(AccountId, String, Summary)>,
    /// Why a server could not search.
    server_errors: Vec<String>,
    /// Where it looked, and whether the servers were asked: what a search folder keeps.
    targets: Vec<(AccountId, mailalm_model::FolderScope)>,
    server_asked: bool,
}

/// The `source` of a search hit in a [`Row::Message`].
const HIT: usize = usize::MAX;
/// The `source` of a hit from a server.
const SERVER_HIT: usize = usize::MAX - 1;

/// One line of the message list: a message (where its summary is) or a group's title.
#[derive(Clone, Copy)]
enum Row {
    Group(Group),
    /// A title of its own ("FROM THE SERVER"), in English: shown with `tr`.
    Heading(&'static str),
    /// `source` indexes `ListCache::sources` (or is [`HIT`] or [`SERVER_HIT`] for a search hit);
    /// `pos` is the summary's place in that folder's list (or in the hits). `no_reply`: a
    /// follow-up of the message came without an answer (its chip, "No reply yet").
    Message { source: usize, pos: usize, no_reply: bool },
}

/// What to write once the user has chosen the account to send from (no default sender, PLAN
/// 4.3): about mail kept on this PC, in the unified view.
enum PendingWrite {
    /// A `mailto:` link of the message read.
    Mailto { to: String, subject: String, body: String },
    /// An answer to, or a forward of, this message (still the one read).
    Reply { key: MessageKey, all: bool, forward: bool },
}

/// What the list was built from: rebuilt when one of them changes.
type ListKey = (View, u64, u64, usize, usize, listing::Filter, listing::Sort);

#[derive(Default)]
struct ListCache {
    key: Option<ListKey>,
    sources: Vec<(AccountId, String)>,
    rows: Vec<Row>,
    tops: Vec<f32>,
    /// The messages in list order, for moving the selection.
    order: Vec<MessageKey>,
    unread: usize,
}

pub struct MailApp {
    settings: Settings,
    ws: Workspace,
    engine: Engine,
    boxes: Mailboxes,
    view: View,
    page: Page,
    /// The message open: in the reading pane, or the current one of several selected.
    selected: Option<MessageKey>,
    /// Every message selected (Ctrl+click, Shift+click), the one open among them.
    selection: selection::Selection<MessageKey>,
    reading: Option<Reading>,
    list: ListCache,
    /// The list's quick filter (All, Unread, Flagged, Has files) and order (By date ▾).
    filter: listing::Filter,
    sort: listing::Sort,
    /// Where the "New mail" menu opens, while it is open.
    create_menu: Option<Pos2>,
    /// The menu opened during this frame: the click that opened it must not close it.
    create_menu_just_opened: bool,
    /// What the "New mail" menu was opened to write, once an account is chosen in it.
    pending_write: Option<PendingWrite>,
    /// Where the "New mail" button's menu opens (under the button, as it was last drawn).
    new_mail_at: Pos2,
    search: String,
    search_state: Option<SearchState>,
    next_search: u64,
    /// The last thing MailALM has to say, in the status bar (and whether it is a problem).
    notice: Option<(String, bool)>,
    form: Option<AccountForm>,
    confirm_remove: Option<AccountId>,
    /// The messages to delete for good, waiting for the user's confirmation.
    confirm_delete: Option<Vec<MessageKey>>,
    /// The settings page: the section shown, the blocked senders' tab (`ui/settings_page.rs`).
    settings_ui: settings_page::SettingsUi,
    composes: Vec<Compose>,
    next_compose: u64,
    /// The attachment being reviewed (its approval dialog is open).
    review: Option<Review>,
    /// The attachments reviewed in this session (their lock is shown open).
    reviewed: HashSet<(MessageKey, usize)>,
    /// The attachment strips of the messages open: their selection (`ui/strip.rs`).
    strips: HashMap<MessageKey, strip::StripState>,
    /// Attachments being decoded to be saved or dragged, and their confirmation.
    batch: Option<strip::Batch>,
    /// The copies of attachments opened with Windows: emptied at start and at exit.
    temp: TempFolder,
    /// Calendars, reminders, invitations, tasks and contacts (phase 6).
    pim: Pim,
    /// The text of the message being read (its HTML converted, its pictures, its links).
    message_view: Option<MessageView>,
    next_view: u64,
    /// A mailing list to leave, waiting for the user's confirmation.
    leave_list: Option<reading::LeaveList>,
    /// The undo delays, the scheduled messages.
    sending: sending::Sending,
    /// The writing settings being edited.
    writing_page: writing::WritingPage,
    /// Wakes the interface (for the threads of the MCP, the imports and exports).
    wake: mailalm_engine::Wake,
    /// The mail kept on this PC only (imported mail).
    local: LocalBox,
    /// The search's scope, the search folder being named or renamed.
    search_ui: search::SearchUi,
    /// The rules page and its editor.
    rules: rules::RulesPage,
    /// Snooze and follow-ups: the date picked, the reminders due.
    later: later::LaterUi,
    /// The new-mail popup in the screen's bottom-right corner.
    popup: alert::NewMailPopup,
    /// The MCP access: its server, the journal, what waits for the user's confirmation.
    mcp: mcp::McpState,
    /// The import or export under way.
    porting: porting::PortingState,
    /// A pass was asked for while the window is minimized (`logic`).
    hidden_pass_asked: bool,
    /// The messages open in windows of their own (`ui/message_window.rs`).
    windows: Vec<message_window::MessageWindow>,
    /// A message window's message stands in as the one open (`MailApp::as_window`).
    in_window: bool,
    /// The messages a window's action took away, for the main window's open one.
    window_removed: Vec<MessageKey>,
    /// The senders' pictures: contacts' photos, BIMI logos, Gravatar pictures and website icons
    /// (`senders.rs`).
    senders: crate::senders::Senders,
    /// CraftTools: D-1. Closing MailALM while mail has not left yet (`ui/quit.rs`).
    quit: quit::QuitState,
    /// MailALM's icon in the notification area (`tray.rs`); `None` where there is none.
    tray: Option<crate::tray::Tray>,
    /// Started in the notification area (`--tray`): the window is hidden at the first pass.
    start_in_tray: bool,
    /// When what grows with use was last written to the log ([`MailApp::note_memory`]).
    memory_noted: Option<std::time::Instant>,
}

impl MailApp {
    /// `in_tray`: started in the notification area, as Windows starts it at sign-in.
    pub fn new(ctx: &egui::Context, in_tray: bool) -> Self {
        let (settings, problem) = Settings::load();
        let (sending, schedule_problem) = sending::Sending::load();
        let problem = problem.or(schedule_problem);
        crate::fonts::install(ctx);
        t::apply(ctx, settings.theme);
        crate::i18n::set_language(settings.language);
        mailalm_compose::set_translator(crate::i18n::tr);
        let wake_ctx = ctx.clone();
        let wake: mailalm_engine::Wake = Arc::new(move || wake_ctx.request_repaint());
        let zones: mailalm_engine::Zones = Arc::new(crate::zones::TzRules);
        let mut engine = Engine::new(Settings::cache_dir(), Arc::clone(&wake), zones);
        let local = LocalBox::start(Settings::cache_dir(), Arc::clone(&wake));
        for a in &settings.accounts {
            engine.start(a.clone());
        }
        let ws = Workspace::new(settings.accounts.clone());
        let view = match ws.focused_account() {
            Some(a) => View::Folder(a.id, None),
            None => View::Unified,
        };
        let mcp_on = settings.mcp_enabled;
        let senders = crate::senders::Senders::new(Settings::cache_dir(), settings.sender_pictures);
        let tray = crate::tray::Tray::start(ctx);
        // Without the icon, a hidden window could not be brought back: shown as usual.
        let start_in_tray = in_tray && tray.is_some();
        let mut app = Self {
            settings,
            ws,
            engine,
            boxes: Mailboxes::default(),
            view,
            page: Page::Mail,
            selected: None,
            selection: selection::Selection::default(),
            popup: alert::NewMailPopup::default(),
            reading: None,
            list: ListCache::default(),
            filter: listing::Filter::default(),
            sort: listing::Sort::default(),
            create_menu: None,
            create_menu_just_opened: false,
            pending_write: None,
            new_mail_at: pos2(16.0, 96.0),
            search: String::new(),
            search_state: None,
            next_search: 1,
            notice: problem.map(|p| (p, true)),
            form: None,
            confirm_remove: None,
            confirm_delete: None,
            settings_ui: settings_page::SettingsUi::default(),
            composes: Vec::new(),
            next_compose: 1,
            review: None,
            reviewed: HashSet::new(),
            strips: HashMap::new(),
            batch: None,
            temp: TempFolder::new(Settings::cache_dir().join("open")),
            pim: Pim::new(),
            message_view: None,
            next_view: 0,
            leave_list: None,
            sending,
            writing_page: writing::WritingPage::default(),
            wake,
            local,
            search_ui: search::SearchUi::default(),
            rules: rules::RulesPage::default(),
            later: later::LaterUi::default(),
            mcp: mcp::McpState::default(),
            porting: porting::PortingState::default(),
            hidden_pass_asked: false,
            windows: Vec::new(),
            in_window: false,
            window_removed: Vec::new(),
            senders,
            quit: quit::QuitState::default(),
            tray,
            start_in_tray,
            memory_noted: None,
        };
        app.pim.calendar.set_hidden(&app.settings.hidden_calendars);
        // MCP access left on when MailALM was last closed listens again.
        if mcp_on {
            app.start_mcp();
        }
        app
    }

    /// Sends a command to an account's worker, or to the thread of the mail kept on this PC.
    fn send(&self, id: AccountId, command: Command) -> bool {
        if id == LOCAL { self.local.send(command) } else { self.engine.send(id, command) }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), false));
    }

    fn warn(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), true));
    }

    fn account(&self, id: AccountId) -> Option<&Account> {
        self.ws.account(id)
    }

    fn color_of(&self, id: AccountId) -> Color32 {
        self.account(id).map_or(t::faint(), |a| t::account(a.color))
    }

    /// The folder path a view of an account shows: the one chosen, or its Inbox.
    fn folder_path(&self, id: AccountId, folder: &Option<String>) -> Option<String> {
        match folder {
            Some(p) => Some(p.clone()),
            None => self.boxes.account(id).and_then(|s| s.inbox()).map(|f| f.path.clone()),
        }
    }

    fn view_name(&self) -> String {
        match &self.view {
            View::Folder(id, folder) => {
                let account = if *id == LOCAL { tr(crate::local::LOCAL_NAME) } else { self.account(*id).map_or("", |a| a.name.as_str()) }.to_owned();
                let folder = self
                    .folder_path(*id, folder)
                    .and_then(|p| self.boxes.account(*id).and_then(|s| s.folder(&p)).map(|f| display_name(f.role, f.name())))
                    .unwrap_or_else(|| tr("Inbox").to_owned());
                format!("{account} · {folder}")
            }
            View::Unified => tr("Unified inbox").to_owned(),
            View::Flagged => tr("Flagged, all accounts").to_owned(),
            View::Search => match &self.search_state {
                Some(s) => match &s.name {
                    Some(name) => trf!("Search folder: {name}", name = name),
                    None => trf!("Search: {query}", query = s.query),
                },
                None => tr("Search").to_owned(),
            },
            View::Snoozed => tr("Snoozed and follow-ups").to_owned(),
        }
    }

    fn open_create_menu(&mut self, at: Pos2) {
        self.create_menu = Some(at);
        self.create_menu_just_opened = true;
    }

    fn focus_account(&mut self, id: AccountId) {
        if self.ws.focus_account(id) {
            self.set_view(View::Folder(id, None));
        }
    }

    fn focus_unified(&mut self) {
        if self.ws.focus_unified() {
            self.set_view(View::Unified);
        }
    }

    fn set_view(&mut self, view: View) {
        if let View::Folder(id, folder) = &view
            && let Some(path) = self.folder_path(*id, folder)
        {
            self.send(*id, Command::View(path));
        }
        // Another folder shows all its messages (as Outlook); the order chosen stays.
        if self.view != view {
            self.filter = listing::Filter::All;
        }
        self.view = view;
        self.create_menu = None;
        self.page = Page::Mail;
    }

    // ---- events ----

    fn poll(&mut self) {
        let events: Vec<mailalm_engine::Event> = self.engine.poll().into_iter().chain(self.local.poll()).collect();
        for e in events {
            // A contact's photo is the sender pictures' (`senders.rs`); what a Gmail sign-in
            // grants of their permissions, Settings' (its banner asking for the missing ones).
            let e = match e {
                mailalm_engine::Event::ContactPhoto { account, id, result } => {
                    self.senders.photo_arrived(account, id, result);
                    continue;
                }
                mailalm_engine::Event::GoogleGrants { account, other_contacts, directory } => {
                    self.settings_ui.google_grants.insert(account, (other_contacts, directory));
                    continue;
                }
                other => other,
            };
            let Some(e) = self.pim.take(e) else { continue };
            match self.boxes.apply(e) {
                Outcome::None => {}
                Outcome::Message { key, parsed, html } => {
                    // Its DMARC result: whether its sender's picture may show, and whether its
                    // domain's logo may be looked up.
                    let (auth, _) = self.sender_checks(key.account, &parsed);
                    self.senders.message_read(&key, &auth, &parsed.from.address, parsed.several_senders);
                    self.window_message(&key, &parsed, html.as_deref());
                    if let Some(r) = &mut self.reading
                        && r.key == key
                    {
                        r.parsed = Some(parsed);
                        r.html = html;
                        r.error = None;
                        if self.message_view.as_ref().is_some_and(|v| v.key == key) {
                            // Opened again: shown anew.
                            self.message_view = None;
                        }
                    }
                }
                Outcome::Draft { account, request, result } => self.draft_saved(account, request, result),
                Outcome::MessageUnavailable { key, reason } => {
                    self.window_unavailable(&key, &reason);
                    if let Some(r) = &mut self.reading
                        && r.key == key
                    {
                        r.error = Some(reason);
                    }
                }
                Outcome::Notice(text) => self.say(text),
                Outcome::Error(text) => self.warn(text),
                Outcome::Sent { account, subject } => self.message_sent(account, subject),
                // Nothing typed is lost: the message comes back in its window, or to the schedule.
                Outcome::SendFailed { account, text, message } => self.send_failed(account, text, message),
                Outcome::Attachment { key, index, result } => {
                    // A save or a drag waits for it; the review may too (it then gets a copy).
                    let for_review = self.review.as_ref().is_some_and(|r| r.key == key && r.index == index);
                    let mut result = Some(result);
                    if self.batch.as_ref().is_some_and(|b| b.wants(&key, index)) {
                        let mine = if for_review { result.as_ref().map(strip::copy_result) } else { result.take() };
                        if let Some(mine) = mine {
                            self.batch_loaded(index, mine);
                        }
                    }
                    if let Some(result) = result
                        && let Some(r) = &mut self.review
                        && r.key == key
                        && r.index == index
                    {
                        if result.is_ok() {
                            self.reviewed.insert((key, index));
                        }
                        r.loaded(result);
                    }
                }
                Outcome::SearchResults { account, id, hits } => {
                    if let Some(s) = &mut self.search_state
                        && s.id == id
                    {
                        s.hits.extend(hits.into_iter().map(|(folder, summary)| (account, folder, summary)));
                        s.hits.sort_by(|a, b| b.2.date.cmp(&a.2.date));
                        s.waiting = s.waiting.saturating_sub(1);
                    }
                }
                Outcome::ServerResults { account, id, result } => self.server_results(account, id, result),
                Outcome::RulePreview { account, id, hits } => self.rules.preview_arrived(account, id, hits),
                Outcome::FollowUpDue { account, follow_up } => self.follow_up_due(account, *follow_up),
                Outcome::NewMail { account, folder, summaries } => self.popup.arrived(account, folder, summaries),
                Outcome::RuleDone { account, ticket, result } => self.mcp_rule_done(account, ticket, result),
            }
        }
        // A view on a folder the account no longer has falls back to its Inbox.
        if let View::Folder(id, Some(p)) = &self.view
            && self.boxes.account(*id).is_some_and(|s| !s.folders.is_empty() && s.folder(p).is_none())
        {
            self.view = View::Folder(*id, None);
        }
    }

    // ---- the message list's content ----

    fn rebuild_list(&mut self) {
        let search_len = self.search_state.as_ref().map_or(0, |s| s.hits.len());
        let server_len = self.search_state.as_ref().map_or(0, |s| s.server.len());
        let search_id = self.search_state.as_ref().map_or(0, |s| s.id);
        let key = (self.view.clone(), self.boxes.generation, search_id, search_len, server_len, self.filter, self.sort);
        if self.list.key.as_ref() == Some(&key) {
            return;
        }
        let mut sources: Vec<(AccountId, String)> = Vec::new();
        match &self.view {
            View::Folder(id, folder) => {
                if let Some(p) = self.folder_path(*id, folder) {
                    sources.push((*id, p));
                }
            }
            View::Unified => {
                for a in self.ws.accounts() {
                    if let Some(f) = self.boxes.account(a.id).and_then(|s| s.inbox()) {
                        sources.push((a.id, f.path.clone()));
                    }
                }
            }
            View::Flagged => {
                for a in self.ws.accounts() {
                    if let Some(s) = self.boxes.account(a.id) {
                        for f in &s.folders {
                            if !matches!(f.role, FolderRole::Trash | FolderRole::Junk) {
                                sources.push((a.id, f.path.clone()));
                            }
                        }
                    }
                }
            }
            View::Search | View::Snoozed => {}
        }

        // (date, source, pos) of every message shown.
        let mut entries: Vec<(i64, usize, usize)> = Vec::new();
        // The server's hits, shown below the cache's.
        let mut server: Vec<(i64, usize, usize)> = Vec::new();
        let flagged_only = self.view == View::Flagged;
        if self.view == View::Search {
            if let Some(s) = &self.search_state {
                entries.extend(s.hits.iter().enumerate().map(|(pos, h)| (h.2.date, HIT, pos)));
                server.extend(s.server.iter().enumerate().map(|(pos, h)| (h.2.date, SERVER_HIT, pos)));
            }
        } else {
            for (n, (id, path)) in sources.iter().enumerate() {
                if let Some(list) = self.boxes.account(*id).and_then(|s| s.summaries.get(path)) {
                    entries.extend(list.iter().enumerate().filter(|(_, s)| !flagged_only || s.flags.flagged).map(|(pos, s)| (s.date, n, pos)));
                }
            }
        }
        // The quick filter (the message open stays, though it no longer matches: read in Unread).
        let filter = self.filter;
        let selected = self.selected.clone();
        let shown = |source: usize, pos: usize| -> bool {
            self.lookup(&sources, source, pos).is_some_and(|(account, folder, s)| {
                filter.keeps(s) || selected.as_ref().is_some_and(|k| k.account == account && k.folder == folder && k.uid == s.uid)
            })
        };
        entries.retain(|(_, source, pos)| shown(*source, *pos));
        server.retain(|(_, source, pos)| shown(*source, *pos));
        // The order: a folder's summaries come newest first already.
        let sort = self.sort;
        let by_order = |a: &(i64, usize, usize), b: &(i64, usize, usize)| match (self.lookup(&sources, a.1, a.2), self.lookup(&sources, b.1, b.2)) {
            (Some((_, _, x)), Some((_, _, y))) => sort.compare(x, y),
            _ => b.0.cmp(&a.0),
        };
        if sources.len() > 1 || self.view == View::Search || sort != listing::Sort::Newest {
            entries.sort_by(by_order);
        }
        server.sort_by(by_order);

        let mut rows = Vec::with_capacity(entries.len() + 8);
        let mut tops = Vec::with_capacity(entries.len() + 8);
        let mut order = Vec::with_capacity(entries.len());
        let mut y = 0.0;
        let mut last_group = None;
        let mut unread = 0;
        let first_server = entries.len();
        entries.extend(server);
        for (n, (date, source, pos)) in entries.into_iter().enumerate() {
            if n == first_server && source == SERVER_HIT {
                rows.push(Row::Heading(tr_key("FROM THE SERVER")));
                tops.push(y);
                y += GROUP_HEIGHT;
                last_group = None;
            }
            if sort.grouped() {
                let group = Group::of(date);
                if last_group != Some(group) {
                    rows.push(Row::Group(group));
                    tops.push(y);
                    y += GROUP_HEIGHT;
                    last_group = Some(group);
                }
            }
            let mut no_reply = false;
            if let Some((account, folder, s)) = self.lookup(&sources, source, pos) {
                if !s.flags.seen {
                    unread += 1;
                }
                no_reply = self.boxes.account(account).is_some_and(|a| a.follow_ups.iter().any(|f| f.fired && f.mark.is(s)));
                order.push(MessageKey { account, folder: folder.to_owned(), uid: s.uid });
            }
            rows.push(Row::Message { source, pos, no_reply });
            tops.push(y);
            y += ROW_HEIGHT + if no_reply { CHIP_HEIGHT } else { 0.0 };
        }
        tops.push(y);
        self.list = ListCache { key: Some(key), sources, rows, tops, order, unread };
        // What left the list leaves the selection.
        self.selection.retain_listed(&self.list.order, self.selected.as_ref());
    }

    /// A message of the list: its account, folder and summary.
    fn lookup<'a>(&'a self, sources: &'a [(AccountId, String)], source: usize, pos: usize) -> Option<(AccountId, &'a str, &'a Summary)> {
        if source == HIT || source == SERVER_HIT {
            let s = self.search_state.as_ref()?;
            let h = if source == HIT { s.hits.get(pos)? } else { s.server.get(pos)? };
            return Some((h.0, h.1.as_str(), &h.2));
        }
        let (id, path) = sources.get(source)?;
        let s = self.boxes.account(*id)?.summaries.get(path)?.get(pos)?;
        Some((*id, path.as_str(), s))
    }

    fn summary_of(&self, key: &MessageKey) -> Option<&Summary> {
        if let Some(s) = self.boxes.account(key.account).and_then(|a| a.summary(&key.folder, key.uid)) {
            return Some(s);
        }
        let s = self.search_state.as_ref()?;
        s.hits.iter().chain(&s.server).find(|h| h.0 == key.account && h.1 == key.folder && h.2.uid == key.uid).map(|h| &h.2)
    }

    // ---- actions on messages ----

    /// Opens one message (alone in the selection), and marks it read.
    fn select(&mut self, key: MessageKey) {
        self.selection.only(key.clone());
        // Open already (not the current one of several selected, which has no reading).
        if self.selected.as_ref() == Some(&key) && self.reading.as_ref().is_some_and(|r| r.key == key) {
            return;
        }
        let unread = self.summary_of(&key).is_some_and(|s| !s.flags.seen);
        self.send(key.account, Command::Open { folder: key.folder.clone(), uid: key.uid });
        if unread {
            self.send(key.account, Command::Apply(Change::SetSeen { folder: key.folder.clone(), uids: vec![key.uid], seen: true }));
            self.mark_hit(&key, |s| s.flags.seen = true);
        }
        self.reading = Some(Reading { key: key.clone(), parsed: None, html: None, error: None });
        self.selected = Some(key);
    }

    /// Keeps a search hit in step with a change made to its message.
    fn mark_hit(&mut self, key: &MessageKey, f: impl Fn(&mut Summary)) {
        if let Some(s) = &mut self.search_state {
            for h in s.hits.iter_mut().chain(s.server.iter_mut()).filter(|h| h.0 == key.account && h.1 == key.folder && h.2.uid == key.uid) {
                f(&mut h.2);
            }
            // The list is rebuilt from the hits.
            self.list.key = None;
        }
    }

    /// Moves the selection by `step` lines of the list.
    fn move_selection(&mut self, step: isize) {
        let order = &self.list.order;
        if order.is_empty() {
            return;
        }
        let at = self.selected.as_ref().and_then(|k| order.iter().position(|o| o == k));
        let next = match at {
            Some(i) => i.saturating_add_signed(step).min(order.len() - 1),
            None => 0,
        };
        if let Some(k) = order.get(next).cloned() {
            self.select(k);
        }
    }

    /// After messages leave the list: the one after them is selected.
    fn select_after_removal_of(&mut self, removed: &[MessageKey]) {
        // In a message window: the window closes; the main window's open message moves on after.
        if self.in_window {
            self.reading = None;
            self.window_removed.extend(removed.iter().cloned());
            return;
        }
        // Their windows close.
        self.windows.retain(|w| !removed.contains(w.key()));
        // Messages taken away from elsewhere (the popup, Empty Trash) leave the one open alone.
        if !self.targets().iter().any(|k| removed.contains(k)) {
            return;
        }
        let next = selection::next_after(&self.list.order, removed);
        self.selected = None;
        self.reading = None;
        self.selection.clear();
        if let Some(k) = next {
            self.select(k);
        }
    }

    fn drop_hit(&mut self, key: &MessageKey) {
        if let Some(s) = &mut self.search_state {
            s.hits.retain(|h| !(h.0 == key.account && h.1 == key.folder && h.2.uid == key.uid));
            s.server.retain(|h| !(h.0 == key.account && h.1 == key.folder && h.2.uid == key.uid));
        }
    }

    // ---- writing ----

    fn me(&self, id: AccountId) -> Person {
        Person { name: String::new(), address: self.account(id).map(|a| a.address.clone()).unwrap_or_default() }
    }

    fn new_mail_from(&mut self, account: AccountId) {
        let me = self.me(account);
        self.compose(account, Outgoing { from: me, ..Outgoing::default() }, Some(compose::new_document()));
    }

    /// A new message from one of the account's templates.
    fn new_mail_from_template(&mut self, account: AccountId, index: usize) {
        let Some(tpl) = self.settings.writing(account).and_then(|w| w.templates.get(index)).cloned() else { return };
        let me = self.me(account);
        let mut doc = mailalm_compose::import_html(&tpl.html, &[]);
        doc.paragraphs.push(mailalm_compose::Paragraph::default());
        self.compose(account, Outgoing { from: me, subject: tpl.subject, ..Outgoing::default() }, Some(doc));
    }

    fn reply(&mut self, all: bool, forward: bool) {
        if self.selection.is_multiple() {
            self.say(tr("Select only one message to answer or forward it."));
            return;
        }
        let Some(r) = &self.reading else {
            self.say(tr("Select a message first."));
            return;
        };
        if r.parsed.is_none() {
            self.say(tr("The message is still loading."));
            return;
        }
        let key = r.key.clone();
        if let Some(account) = self.sender_for(key.account, PendingWrite::Reply { key: key.clone(), all, forward }) {
            self.reply_from(account, all, forward);
        }
    }

    /// The account to write from about a message `received` by an account: that account. Mail
    /// kept on this PC is written from the focused account; in the unified view the user chooses
    /// (no default sender, PLAN 4.3): the "New mail" menu opens, and `then` waits for the
    /// account chosen in it.
    fn sender_for(&mut self, received: AccountId, then: PendingWrite) -> Option<AccountId> {
        if received != LOCAL {
            return Some(received);
        }
        if let Some(a) = self.ws.focused_account() {
            return Some(a.id);
        }
        if self.ws.accounts().is_empty() {
            self.say(tr("Add an account to answer from."));
            return None;
        }
        self.pending_write = Some(then);
        self.open_create_menu(self.new_mail_at);
        None
    }

    /// What waited for the account chosen in the "New mail" menu, written from `account`.
    fn write_pending(&mut self, account: AccountId, pending: PendingWrite) {
        match pending {
            PendingWrite::Mailto { to, subject, body } => self.write_to(account, to, subject, body),
            PendingWrite::Reply { key, all, forward } => {
                if self.reading.as_ref().is_some_and(|r| r.key == key && r.parsed.is_some()) {
                    self.reply_from(account, all, forward);
                } else {
                    self.say(tr("Select a message first."));
                }
            }
        }
    }

    /// A message to `to` (a `mailto:` link), from `account`.
    fn write_to(&mut self, account: AccountId, to: String, subject: String, body: String) {
        let me = self.me(account);
        let o = Outgoing { from: me, to: vec![Person { name: String::new(), address: to }], subject, text: body, ..Outgoing::default() };
        self.compose(account, o, None);
    }

    /// The answer to (or the forward of) the message read, from `account`.
    fn reply_from(&mut self, account: AccountId, all: bool, forward: bool) {
        let Some(r) = &self.reading else { return };
        let Some(parsed) = &r.parsed else { return };
        let date = parsed.date.or_else(|| self.summary_of(&r.key).map(|s| s.date)).unwrap_or(0);
        let me = self.me(account);
        let long = time::long(date);
        // The original's HTML, as the reading pane has it: quoted with its formatting.
        let html = self.message_view.as_ref().filter(|v| v.key == r.key).and_then(MessageView::html);
        let original = compose::document_of(&parsed.text, html);
        let (o, doc) = if forward {
            // The header written in the forward follows the interface's language, except its first
            // line, which mailalm_mime and the signature's placement recognise (Gmail keeps it in
            // English in every language too).
            let mut header = vec![
                "---------- Forwarded message ----------".to_owned(),
                trf!("From: {sender}", sender = format_person(&parsed.from)),
                trf!("Date: {date}", date = long),
                trf!("Subject: {subject}", subject = parsed.subject),
                trf!("To: {recipients}", recipients = people(&parsed.to)),
            ];
            if !parsed.cc.is_empty() {
                header.push(trf!("Cc: {recipients}", recipients = people(&parsed.cc)));
            }
            (mailalm_mime::forward(parsed, &me, &long), compose::forward_document(&header, original))
        } else {
            let attribution = trf!("On {date}, {name} wrote:", date = long, name = parsed.from.display());
            (mailalm_mime::reply(parsed, &me, all, &format!("On {long},")), compose::reply_document(&attribution, original))
        };
        self.compose(account, o, Some(doc));
    }

    // ---- accounts ----

    fn finish_form(&mut self, account: Account, secret: Option<Secret>) {
        let kept = match &secret {
            Some(Secret::Password(p)) => mailalm_engine::secrets::set_password(account.id, p),
            Some(Secret::RefreshToken(t)) => mailalm_engine::secrets::set_refresh_token(account.id, t),
            None => Ok(()),
        };
        if let Err(e) = kept {
            self.warn(e);
            return;
        }
        let new = self.account(account.id).is_none();
        self.settings.upsert(account.clone());
        if let Err(e) = self.settings.save() {
            self.warn(e);
        }
        if new {
            self.ws.add_account(account.clone());
            self.say(trf!("{name} was added. Its mail is being synced.", name = account.name));
        } else {
            // The workspace keeps the focus; only the account's details change.
            let focus = self.ws.focus();
            let accounts: Vec<Account> = self.settings.accounts.clone();
            self.ws = Workspace::new(accounts);
            match focus {
                Focus::Account(id) => {
                    self.ws.focus_account(id);
                }
                Focus::Unified => {
                    self.ws.focus_unified();
                }
            }
            self.say(trf!("{name} was saved.", name = account.name));
        }
        self.engine.start(account.clone());
        if new {
            self.focus_account(account.id);
        }
    }

    /// The sender pictures' lookups taken in and the next ones started; the contacts' photos
    /// they need asked of their accounts' workers.
    fn sender_pictures(&mut self, ctx: &egui::Context) {
        let asks = self.senders.tick(ctx, &self.pim, &self.settings.accounts);
        for (account, id) in asks {
            if !self.engine.send(account, Command::Pim(PimCommand::ContactPhoto { id: id.clone() })) {
                self.senders.not_asked(account, &id);
            }
        }
    }

    /// Every [`MEMORY_NOTE_EVERY`], what grows with use written to the log: egui's font atlas
    /// (one texture, kept in memory too, that only grows until it is 80 % full), the textures and
    /// their size, the sender pictures, the messages listed, the windows. When MailALM's memory
    /// grows, the log says which.
    fn note_memory(&mut self, ctx: &egui::Context) {
        if self.memory_noted.is_some_and(|at| at.elapsed() < MEMORY_NOTE_EVERY) {
            return;
        }
        self.memory_noted = Some(std::time::Instant::now());
        let (atlas, fill) = ctx.fonts(|f| (f.font_image_size(), f.font_atlas_fill_ratio()));
        let (textures, bytes) = {
            let manager = ctx.tex_manager();
            let manager = manager.read();
            (manager.num_allocated(), manager.allocated().map(|(_, meta)| meta.bytes_used()).sum::<usize>())
        };
        let (slots, pictures) = self.senders.counts();
        let summaries: usize = self.boxes.accounts.values().flat_map(|a| a.summaries.values()).map(Vec::len).sum();
        log::info!(
            "memory: font atlas {}x{} ({:.0} % full), {textures} textures ({:.1} MB), {slots} sender pictures looked up ({pictures} found), \
             {summaries} summaries, {} message windows, {} compose windows",
            atlas[0],
            atlas[1],
            fill * 100.0,
            bytes as f64 / 1e6,
            self.windows.len(),
            self.composes.len(),
        );
    }

    fn remove_account(&mut self, id: AccountId) {
        let name = self.account(id).map(|a| a.name.clone()).unwrap_or_default();
        if let Err(e) = self.engine.remove(id, true) {
            self.warn(e);
        }
        self.settings.remove(id);
        match self.settings.save() {
            Err(e) => self.warn(e),
            // Its signature's and templates' pictures, once the settings no longer name them.
            Ok(()) => {
                if let Some(base) = Settings::writing_pictures_dir()
                    && let Err(e) = crate::signatures::pictures::remove_account(&base, id)
                {
                    log::warn!("the pictures of a removed account's signature could not be deleted: {e}");
                }
            }
        }
        self.ws.remove_account(id);
        self.boxes.forget(id);
        self.pim.forget(id);
        self.senders.forget_account(id);
        if self.selected.as_ref().is_some_and(|k| k.account == id) {
            self.selected = None;
            self.reading = None;
            self.selection.clear();
        }
        // CraftTools: UI-7. What it had waiting is dropped, not sent, as its dialog said: its
        // windows close (their conversation with Antidote ends), its messages in their undo delay
        // or handed to its worker and its scheduled messages are forgotten.
        let dropped = !self.sending.account_waiting(&self.composes, id).lines().is_empty();
        for c in self.composes.iter_mut().filter(|c| c.account == id) {
            c.close_antidote();
        }
        self.forget_sending(id);
        self.composes.retain(|c| c.account != id);
        if self.review.as_ref().is_some_and(|r| r.key.account == id) {
            self.review = None;
        }
        if self.batch.as_ref().is_some_and(|b| b.account() == id) {
            self.batch = None;
        }
        self.strips.retain(|k, _| k.account != id);
        self.reviewed.retain(|(k, _)| k.account != id);
        self.rules.forget(id);
        self.view = match self.ws.focused_account() {
            Some(a) => View::Folder(a.id, None),
            None => View::Unified,
        };
        if dropped {
            self.say(trf!("{name} was removed from MailALM, with what was waiting in it: nothing was sent. Its mail on the server is untouched.", name = name));
        } else {
            self.say(trf!("{name} was removed from MailALM. Its mail on the server is untouched.", name = name));
        }
    }
}

impl eframe::App for MailApp {
    /// While MailALM's window is minimized, egui runs no ui: only this, at each wake-up (new mail
    /// from an account, an MCP call, a timer). Everything is done in `ui` (the mail taken in, the
    /// new-mail popup, the reminders, the MCP calls, the messages waiting to be sent), so each
    /// wake-up asks for one pass of it, without painting the hidden window. Without this the popup
    /// never showed while MailALM was minimized: the mail was taken in only once the window came
    /// back, in front, when the popup is not shown.
    ///
    /// Hidden in the notification area (`ViewportCommand::Visible(false)`, `ui/tray.rs`), the
    /// window is not minimized, and eframe 0.37 treats it as shown: egui's
    /// `ViewportInfo::visible()` knows only minimized and occluded, and winit never reports
    /// occlusion on Windows, so `run_ui_and_paint` (eframe's wgpu_integration.rs) runs `logic`
    /// and `ui` and paints the hidden window at each wake-up. Windows sends no WM_PAINT to a hidden
    /// window: eframe's loop (run.rs, `check_redraw_requests`) runs those passes itself, repaints
    /// asked for spaced by 100 ms at least (`INVISIBLE_WINDOW_REPAINT_INTERVAL`). The popup, the
    /// reminders and the compose and message windows (drawn from `ui`) and the MCP calls thus go
    /// on there with nothing more to do; `hidden` below is true only for a window minimized too
    /// (minimized, then closed from the taskbar), which this then wakes as any minimized one.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // What was asked through the notification area's icon, and its tooltip (`ui/tray.rs`):
        // here, so that it works while the window is hidden or minimized.
        self.tray_tick(ctx);
        // CraftTools: D-1. A close asked for is held while mail has not left (`ui/quit.rs`); here,
        // so that it is held while the window is minimized too.
        self.quit_requested(ctx);
        let hidden = ctx.input(|i| i.viewport().visible() == Some(false));
        if !hidden {
            self.hidden_pass_asked = false;
            return;
        }
        if self.hidden_pass_asked {
            // This is the pass asked for (its `ui` follows).
            self.hidden_pass_asked = false;
        } else {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
            self.hidden_pass_asked = true;
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        t::sync(ui.ctx());
        self.poll();
        self.sender_pictures(ui.ctx());
        self.note_memory(ui.ctx());
        self.mcp_tick(ui);
        // The selection follows the message open, whoever changed it.
        self.selection.follow(self.selected.as_ref());
        self.rebuild_list();
        self.keys(ui);
        self.title_bar(ui);
        // The settings page has its own column of sections, without the command bar and the
        // folder pane (JunkRules and McpSettings mockups).
        let settings = self.page == Page::Settings;
        if !settings {
            self.command_bar(ui);
        }
        self.status_bar(ui);
        if !settings {
            self.folder_pane(ui);
        }
        match self.page {
            Page::Mail if self.ws.accounts().is_empty() && !matches!(self.view, View::Folder(LOCAL, _)) => self.welcome(ui),
            Page::Mail if self.view == View::Snoozed => self.snoozed_page(ui),
            Page::Mail => {
                self.message_list(ui);
                if self.selection.is_multiple() {
                    self.selection_pane(ui);
                } else {
                    self.reading_pane(ui);
                }
            }
            Page::Settings => self.settings_page(ui),
            Page::Pim(p) => {
                let cx = Ctx { ws: &self.ws, engine: &self.engine };
                self.pim.page(ui, p, &cx);
            }
        }
        self.create_menu(ui);
        self.dialogs(ui);
        self.compose_windows(ui);
        self.sending_tick(ui);
        self.pim_windows(ui);
        self.message_windows(ui);
        self.new_mail_popup(ui);
        self.later_windows(ui);
        self.porting_window(ui);
        self.mcp_dialogs(ui);
        // CraftTools: D-1. After the windows and the sending: what waits is up to date.
        self.quit_dialog(ui);
        window::resize_edges(ui);
    }
}

// ---- keyboard ---------------------------------------------------------------------------------

impl MailApp {
    fn keys(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let (new_event, new_task) = ctx.input(|i| {
            let both = i.modifiers.ctrl && i.modifiers.shift;
            (both && i.key_pressed(Key::E), both && i.key_pressed(Key::K))
        });
        if new_event && !self.ws.accounts().is_empty() {
            self.new_event(false);
        }
        if new_task && !self.ws.accounts().is_empty() {
            self.new_task();
        }
        // F9: send and receive all (as eM Client's), on every page.
        if ctx.input(|i| i.key_pressed(Key::F9)) && !self.ws.accounts().is_empty() {
            self.sync_all();
        }
        if ctx.egui_wants_keyboard_input() || self.page != Page::Mail || self.form.is_some() || self.review.is_some() || self.batch.as_ref().is_some_and(strip::Batch::asks) {
            return;
        }
        let (down, up, delete) = ctx.input(|i| (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::Delete)));
        let (all, junk) = ctx.input(|i| (i.modifiers.command && i.key_pressed(Key::A), i.modifiers.command && !i.modifiers.shift && i.key_pressed(Key::J)));
        if down {
            self.move_selection(1);
        }
        if up {
            self.move_selection(-1);
        }
        // Delete, and Ctrl+J (Report junk), act on every message selected.
        if delete && self.selected.is_some() {
            self.delete_selected();
        }
        if junk && self.selected.is_some() {
            self.junk_action(0);
        }
        if all {
            self.select_all();
        }
    }
}

// ---- title bar --------------------------------------------------------------------------------

impl MailApp {
    fn title_bar(&mut self, ui: &mut Ui) {
        let unread: u32 = match &self.view {
            View::Folder(id, folder) => self
                .folder_path(*id, folder)
                .and_then(|p| self.boxes.account(*id).and_then(|s| s.folder(&p)).map(|f| f.unread))
                .unwrap_or(0),
            _ => u32::try_from(self.list.unread).unwrap_or(u32::MAX),
        };
        let title = match self.page {
            Page::Settings => tr("Settings").to_owned(),
            _ if self.ws.accounts().is_empty() => tr("No account yet").to_owned(),
            Page::Pim(p) => p.title().to_owned(),
            _ => trf!("{view} · {count} unread", view = self.view_name(), count = unread),
        };
        // The redesign's title bar (2026-12-10, as eM Client's): 32 points, the title bar's grey,
        // the window's buttons as Windows draws them, flush with the top-right corner.
        egui::Panel::top("title-bar")
            .exact_size(32.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(t::title()))
            .show(ui, |ui| {
                let bar = ui.max_rect();
                window::title_bar_drag(ui, bar);
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add_space(12.0);
                    // MailALM's icon, as the taskbar shows it.
                    let (logo, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    if let Some(texture) = logo_texture(ui.ctx(), (16.0 * ui.ctx().pixels_per_point()).ceil() as u32) {
                        ui.painter().image(texture.id(), logo, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    ui.add(egui::Label::new(RichText::new("MailALM").color(t::title_text()).font(fonts::semibold(13.0))).selectable(false));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let size = vec2(46.0, 32.0);
                        let hover = TitleHover { fill: t::raised(), radius: 0.0, ink: t::title_text() };
                        let ctx = ui.ctx().clone();
                        // Windows' red under Close, its cross in white.
                        let close = TitleHover { fill: Color32::from_rgb(0xc4, 0x2b, 0x1c), ink: Color32::WHITE, ..hover };
                        if title_button(ui, Icon::Close, size, (14.0, 2.0), close, tr("Close")).clicked() {
                            // CraftTools: D-1. Held, and asked about, while mail has not left (`ui/quit.rs`).
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                        if title_button(ui, Icon::Maximize, size, (13.0, 2.0), hover, tr("Maximize or restore")).clicked() {
                            window::toggle_maximized(&ctx);
                        }
                        if title_button(ui, Icon::Minimize, size, (14.0, 2.0), hover, tr("Minimize")).clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                        }
                        // The line between the window's buttons and MailALM's.
                        ui.add_space(8.0);
                        let (line, _) = ui.allocate_exact_size(vec2(1.0, 16.0), Sense::hover());
                        ui.painter().rect_filled(line, 0.0, t::line());
                        ui.add_space(8.0);
                        if title_button(ui, Icon::Sliders, vec2(32.0, 28.0), (16.0, 1.8), TitleHover { radius: 4.0, ..hover }, tr("Settings")).clicked() {
                            self.page = if self.page == Page::Settings { Page::Mail } else { Page::Settings };
                            self.create_menu = None;
                        }
                        // The user's choice (2026-12-07): "Send and receive all" is in the command
                        // bar, after "New", as eM Client's Refresh.
                        ui.add_space(10.0);
                        ui.centered_and_justified(|ui| {
                            ui.add(egui::Label::new(RichText::new(title).color(t::muted()).size(12.0)).selectable(false).truncate());
                        });
                    });
                });
            });
    }
}

/// How a button of the title bar looks under the pointer: the fill, its corners (none for the
/// window's buttons, flush with the window's edge as Windows draws them), the icon's ink.
#[derive(Clone, Copy)]
struct TitleHover {
    fill: Color32,
    radius: f32,
    ink: Color32,
}

/// A button of the title bar: its icon (`icon_size`: `side` points, a line `width` wide in the 24
/// box) in the title's ink, as `hover` says under the pointer, and its tooltip.
fn title_button(ui: &mut Ui, icon: Icon, size: Vec2, icon_size: (f32, f32), hover: TitleHover, tooltip: &str) -> Response {
    let (side, width) = icon_size;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let ink = if response.hovered() {
        ui.painter().rect_filled(rect, hover.radius, hover.fill);
        hover.ink
    } else {
        t::title_text()
    };
    icons::paint_with(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(side)), icon, ink, width);
    response.on_hover_text(tooltip)
}

/// MailALM's icon for the title bar, `side` pixels wide: the picture of `windows/mailalm.ico`
/// made for that size (at 100 % the 16-pixel one, drawn sharp for it), uploaded once per size
/// (the screen's scale can change) and kept in egui's memory. None if the icon could not be read.
fn logo_texture(ctx: &egui::Context, side: u32) -> Option<egui::TextureHandle> {
    let id = Id::unique(("mailalm-title-logo", side));
    if let Some(made) = ctx.data(|d| d.get_temp::<Option<egui::TextureHandle>>(id)) {
        return made;
    }
    let texture = crate::app_icon::picture(side).map(|icon| {
        let image = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
        ctx.load_texture("mailalm-title-logo", image, egui::TextureOptions::LINEAR)
    });
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    texture
}

// ---- command bar ------------------------------------------------------------------------------

/// The line between groups of commands (1 x 18, 6 points on each side).
fn separator(ui: &mut Ui) {
    ui.add_space(2.0);
    let (r, _) = ui.allocate_exact_size(vec2(1.0, 18.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t::line());
    ui.add_space(2.0);
}

/// The height of the command bar's buttons (the redesign's compact bar: 28 points in 4 points of
/// margin, as eM Client's), and their corners.
const BAR_BUTTON: f32 = 28.0;
const BAR_RADIUS: u8 = 4;

/// "Sync" of the command bar, after "New" (every page has it there).
pub fn sync_button(ui: &mut Ui) -> Response {
    tool(ui, Icon::Refresh, tr("Sync")).on_hover_text(tr("Send and receive all accounts (F9)"))
}

/// A command of the bar: its 16-point icon and its label, flat until hovered.
fn tool(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    ui.add(Button::new((icons::atom_sized(icon, 16.0), RichText::new(label).color(t::text()))).frame_when_inactive(false).gap(6.0).min_size(vec2(0.0, BAR_BUTTON)).corner_radius(BAR_RADIUS))
}

/// Where a menu of commands is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuPlace {
    /// In the command bar: a flat button, its icon, its label and a chevron.
    Bar,
    /// In the reading pane's row of actions: a framed button, its icon and its label.
    Pane,
    /// Inside another menu (the right-click one): a submenu.
    Sub,
    /// In the reading pane's header: a ghost button of 28 points, its icon alone, its label on
    /// hover ([`ghost_button`]).
    Header,
}

/// A menu of commands with its icon and label, drawn as `place` says.
fn menu_of(ui: &mut Ui, place: MenuPlace, icon: Icon, label: &str, add_contents: impl FnOnce(&mut Ui)) -> Response {
    match place {
        MenuPlace::Bar => {
            let button = Button::new((icons::atom_sized(icon, 16.0), RichText::new(label).color(t::text()), icons::atom(Icon::ChevronDown)))
                .frame_when_inactive(false)
                .gap(6.0)
                .min_size(vec2(0.0, BAR_BUTTON))
                .corner_radius(BAR_RADIUS);
            egui::menu::MenuButton::from_button(button).ui(ui, add_contents).0
        }
        MenuPlace::Pane => {
            let button = pane_button(icon, label);
            egui::menu::MenuButton::from_button(button).ui(ui, add_contents).0
        }
        MenuPlace::Sub => ui.menu_button((icons::atom_sized(icon, 16.0), label), add_contents).response,
        MenuPlace::Header => {
            let response = egui::menu::MenuButton::from_button(ghost_button(icon)).ui(ui, add_contents).0;
            if label.is_empty() { response } else { response.on_hover_text(label) }
        }
    }
}

/// A button of the reading pane's header: 28 points square, its 16-point icon alone, framed only
/// on hover (the caller says its name on hover).
fn ghost_button(icon: Icon) -> Button<'static> {
    Button::new(icons::atom_sized(icon, 16.0)).frame_when_inactive(false).min_size(Vec2::splat(28.0)).corner_radius(6)
}

/// A button of the reading pane's row of actions: framed, raised, its 15-point icon.
fn pane_button(icon: Icon, label: &str) -> Button<'static> {
    let text = RichText::new(label.to_owned()).color(t::text());
    let button = if label.is_empty() { Button::new(icons::atom_sized(icon, 15.0)) } else { Button::new((icons::atom_sized(icon, 15.0), text)) };
    button.fill(t::raised()).stroke(Stroke::new(1.0, t::line())).corner_radius(6).gap(6.0)
}

/// A line of a menu: its icon and label; true when clicked (the menu is then closed).
fn menu_item(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> bool {
    let clicked = ui.add_enabled(enabled, Button::new((icons::atom_sized(icon, 16.0), label)).gap(10.0)).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

impl MailApp {
    fn command_bar(&mut self, ui: &mut Ui) {
        egui::Panel::top("command-bar")
            .resizable(false)
            // 4 points above and below the 28-point buttons and the "New mail" button's two lines:
            // a bar of about 38 points (54 before the redesign).
            .frame(Frame::new().fill(t::panel()).inner_margin(Margin::symmetric(8, 4)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // The calendar, contacts and tasks have their own commands.
                    if let Page::Pim(p) = self.page {
                        let cx = Ctx { ws: &self.ws, engine: &self.engine };
                        self.pim.commands(ui, p, &cx);
                        if std::mem::take(&mut self.pim.sync_asked) {
                            self.sync_all();
                        }
                        return;
                    }
                    // The redesign's toolbar: 4 points between commands, 5 x 8 inside them (the
                    // buttons' height is set: 28).
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.spacing_mut().button_padding = vec2(8.0, 5.0);
                    self.new_mail_button(ui);
                    if sync_button(ui).clicked() {
                        self.sync_all();
                    }
                    separator(ui);
                    if tool(ui, Icon::Reply, tr("Reply")).clicked() {
                        self.reply(false, false);
                    }
                    if tool(ui, Icon::ReplyAll, tr("Reply all")).clicked() {
                        self.reply(true, false);
                    }
                    if tool(ui, Icon::Forward, tr("Forward")).clicked() {
                        self.reply(false, true);
                    }
                    separator(ui);
                    if tool(ui, Icon::Archive, tr("Archive")).clicked() {
                        self.move_selected(FolderRole::Archive);
                    }
                    if tool(ui, Icon::Trash, tr("Delete")).clicked() {
                        self.delete_selected();
                    }
                    self.junk_menu(ui, MenuPlace::Bar);
                    separator(ui);
                    self.move_menu(ui, MenuPlace::Bar);
                    self.snooze_menu(ui, MenuPlace::Bar);
                    self.flag_menu(ui, MenuPlace::Bar);
                    self.more_menu(ui);
                    // The search box takes the rest, up to 440 points, on the right.
                    let width = (ui.available_width() - 4.0).clamp(220.0, 440.0);
                    let gap = ui.available_width() - width;
                    if gap > 0.0 {
                        ui.add_space(gap);
                    }
                    self.search_bar(ui, width);
                });
            });
    }

    /// Sends what waits and checks every account for new mail, calendars, tasks and contacts.
    fn sync_all(&mut self) {
        let ids: Vec<AccountId> = self.ws.accounts().iter().map(|a| a.id).collect();
        for id in ids {
            self.engine.send(id, Command::SyncAll);
        }
        self.say(tr("Checking every account for new mail…"));
    }

    /// "New mail", with the focused account's name under it (the user asked to keep it), and its
    /// arrow: the one orange button. Its width follows its texts, measured in the language shown
    /// (the redesign's: 10 points, the 14-point plus, 7 points, the texts, 10 points; then the
    /// 22-point arrow). As high as its two lines and 4 points, 30 at least.
    fn new_mail_button(&mut self, ui: &mut Ui) {
        let action = self.ws.new_mail();
        let sender = match action {
            NewMail::From(id) => self.ws.account(id).map(|a| a.name.clone()),
            NewMail::ChooseAccount | NewMail::NoAccount => None,
        };
        let (main, arrow) = ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let ink = t::on_new();
                let title = ui.painter().layout_no_wrap(tr("New mail").to_owned(), fonts::semibold(12.5), ink);
                let under = sender.as_ref().map(|name| ui.painter().layout_no_wrap(name.clone(), fonts::regular(10.0), ink));
                // A very long account name is cut, not the button made huge.
                let text_width = under.as_ref().map_or(0.0, |g| g.size().x).min(220.0).max(title.size().x);
                let text_height = title.size().y + under.as_ref().map_or(0.0, |g| g.size().y);
                let h = (text_height + 4.0).max(30.0);
                let (main_rect, main) = ui.allocate_exact_size(vec2(10.0 + 14.0 + 7.0 + text_width.ceil() + 10.0, h), Sense::click());
                let (arrow_rect, arrow) = ui.allocate_exact_size(vec2(22.0, h), Sense::click());
                let p = ui.painter();
                // Hovered: the orange a tenth of the way to black (its ink stays dark on it).
                let fill = |r: &Response| if r.hovered() { t::new_fill().lerp_to_gamma(Color32::BLACK, 0.1) } else { t::new_fill() };
                p.rect_filled(main_rect, CornerRadius { nw: BAR_RADIUS, sw: BAR_RADIUS, ne: 0, se: 0 }, fill(&main));
                p.rect_filled(arrow_rect, CornerRadius { nw: 0, sw: 0, ne: BAR_RADIUS, se: BAR_RADIUS }, fill(&arrow));
                // The thin line between the two parts, a darker orange.
                p.line_segment([arrow_rect.left_top() + vec2(0.0, 5.0), arrow_rect.left_bottom() - vec2(0.0, 5.0)], Stroke::new(1.0, Color32::from_black_alpha(56)));
                icons::paint(p, Rect::from_center_size(pos2(main_rect.left() + 17.0, main_rect.center().y), Vec2::splat(14.0)), Icon::Plus, ink);
                let text_x = main_rect.left() + 31.0;
                let top = main_rect.center().y - text_height / 2.0;
                let under_height = under.as_ref().map_or(0.0, |g| g.size().y);
                p.galley(pos2(text_x, top), title, ink);
                if let Some(g) = under {
                    let clip = Rect::from_min_max(pos2(text_x, main_rect.top()), pos2(main_rect.right() - 10.0, main_rect.bottom()));
                    p.with_clip_rect(clip).galley(pos2(text_x, top + text_height - under_height), g, ink);
                }
                icons::paint_with(p, Rect::from_center_size(arrow_rect.center(), Vec2::splat(12.0)), Icon::ChevronDown, ink, 2.2);
                (main, arrow)
            })
            .inner;
        let main = match &sender {
            Some(name) => main.on_hover_text(trf!("New mail from {name}", name = name)),
            None => main.on_hover_text(tr("New mail: choose the account to send from")),
        };
        let arrow = arrow.on_hover_text(tr("New mail from another account, event, meeting, task or contact"));
        self.new_mail_at = main.rect.left_bottom();
        if main.clicked() {
            match action {
                NewMail::From(id) => self.new_mail_from(id),
                NewMail::ChooseAccount => self.open_create_menu(main.rect.left_bottom()),
                NewMail::NoAccount => self.form = Some(AccountForm::new()),
            }
        }
        if arrow.clicked() {
            if self.create_menu.is_some() {
                self.create_menu = None;
            } else {
                self.open_create_menu(main.rect.left_bottom());
            }
        }
    }

    /// The "New mail" menu: the account to write from, then the other things to create.
    fn create_menu(&mut self, ui: &mut Ui) {
        let Some(anchor) = self.create_menu else {
            // Closed without an account chosen: what it was opened to write is dropped.
            self.pending_write = None;
            return;
        };
        let ctx = ui.ctx().clone();
        // Opened to choose who writes a message (a mailto link, an answer): the accounts alone.
        let choosing = self.pending_write.is_some();
        let focused = self.ws.focused_account().map(|a| a.id);
        let accounts: Vec<(AccountId, String, String, Color32)> =
            self.ws.accounts().iter().map(|a| (a.id, a.name.clone(), a.address.clone(), t::account(a.color))).collect();
        let mut from: Option<AccountId> = None;
        let mut chosen: Option<String> = None;
        let mut create: Option<&'static str> = None;
        let mut template: Option<(AccountId, usize)> = None;
        // The templates of the focused account, or of every account in the unified inbox.
        let templates: Vec<(AccountId, usize, String, String)> = accounts
            .iter()
            .filter(|_| !choosing)
            .filter(|(id, ..)| focused.is_none_or(|f| f == *id))
            .flat_map(|(id, name, ..)| {
                self.settings.writing(*id).map(|w| w.templates.iter().enumerate().map(|(i, tpl)| (*id, i, tpl.name.clone(), name.clone())).collect::<Vec<_>>()).unwrap_or_default()
            })
            .collect();
        let area = egui::Area::new(Id::unique("mailalm-create-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(anchor + vec2(0.0, 4.0))
            .show(&ctx, |ui| {
                Frame::new()
                    .fill(t::raised())
                    .stroke(Stroke::new(1.0, t::line()))
                    .corner_radius(10)
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_width(330.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let (heading, color) = match focused {
                            Some(_) => (tr("NEW MAIL FROM"), t::faint()),
                            None => (tr("CHOOSE THE ACCOUNT TO SEND FROM"), t::accent_text()),
                        };
                        ui.add_space(4.0);
                        ui.label(RichText::new(heading).size(11.0).strong().color(color));
                        ui.add_space(4.0);
                        for (id, name, address, dot) in &accounts {
                            let current = focused == Some(*id);
                            let right = if current { tr("current") } else { "" };
                            if menu_row(ui, Some(*dot), name, address, right, current).clicked() {
                                from = Some(*id);
                            }
                        }
                        if accounts.is_empty() && menu_row(ui, None, tr("Add an account…"), "", "", false).clicked() {
                            chosen = Some("add".to_owned());
                        }
                        for (id, i, name, account) in &templates {
                            let detail = if focused.is_none() { account.as_str() } else { "" };
                            if menu_row(ui, None, &trf!("From the template {name}", name = name), detail, "", false).clicked() {
                                template = Some((*id, *i));
                            }
                        }
                        if choosing {
                            return;
                        }
                        if templates.is_empty() && !accounts.is_empty() && menu_row(ui, None, tr("New mail from a template…"), "", "", false).clicked() {
                            chosen = Some(tr("No template yet: add them in Settings, Signatures, templates and quick replies.").to_owned());
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        // The labels stay English (`create` is matched below): shown with `tr`.
                        for (label, keys) in [(tr_key("New event"), "Ctrl+Shift+E"), (tr_key("New meeting"), ""), (tr_key("New task"), "Ctrl+Shift+K"), (tr_key("New contact"), "")] {
                            if menu_row(ui, None, tr(label), "", keys, false).clicked() {
                                create = Some(label);
                            }
                        }
                    });
            });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if let Some(what) = create {
            match what {
                "New event" => self.new_event(false),
                "New meeting" => self.new_event(true),
                "New task" => self.new_task(),
                _ => self.say(tr("Contacts are read from Outlook and Google for now: add one there. Adding contacts in MailALM arrives in phase 8.")),
            }
            self.create_menu = None;
        } else if let Some(id) = from {
            match self.pending_write.take() {
                Some(pending) => self.write_pending(id, pending),
                None => self.new_mail_from(id),
            }
            self.create_menu = None;
        } else if let Some((id, i)) = template {
            self.new_mail_from_template(id, i);
            self.create_menu = None;
        } else if let Some(text) = chosen {
            if text == "add" {
                self.form = Some(AccountForm::new());
            } else {
                self.say(text);
            }
            self.create_menu = None;
        } else if escape || (!self.create_menu_just_opened && area.response.clicked_elsewhere()) {
            self.create_menu = None;
        }
        self.create_menu_just_opened = false;
    }
}

/// One line of a menu: an optional colour dot, a label, a detail in grey, and a note on the right,
/// followed by a check mark on the current line.
fn menu_row(ui: &mut Ui, dot: Option<Color32>, label: &str, detail: &str, right: &str, current: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    let p = ui.painter_at(rect);
    // The current line on the selected folder's grey: the accent's check and note read on it.
    if current {
        p.rect_filled(rect, 6.0, t::folder_sel());
    } else if response.hovered() {
        p.rect_filled(rect, 6.0, t::panel2());
    }
    let mut x = rect.left() + 10.0;
    if let Some(c) = dot {
        p.circle_filled(pos2(x + 4.0, rect.center().y), 4.5, c);
        x += 16.0;
    }
    let label_rect = p.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, label, FontId::proportional(13.0), t::text());
    if !detail.is_empty() {
        p.text(pos2(label_rect.right() + 8.0, rect.center().y), Align2::LEFT_CENTER, detail, FontId::proportional(12.0), t::faint());
    }
    let mut right_edge = rect.right() - 10.0;
    if current {
        icons::paint(&p, Rect::from_center_size(pos2(right_edge - 5.0, rect.center().y), Vec2::splat(10.0)), Icon::Check, t::accent_text());
        right_edge -= 16.0;
    }
    if !right.is_empty() {
        p.text(pos2(right_edge, rect.center().y), Align2::RIGHT_CENTER, right, FontId::proportional(11.5), t::accent_text());
    }
    response
}

// ---- folder pane ------------------------------------------------------------------------------

/// A text spaced out as the mockups' small capitals titles are (`letter-spacing: .05em` to
/// `.06em`), placed at `pos` by `anchor`. Gives where it was drawn.
fn spaced(painter: &Painter, pos: Pos2, anchor: Align2, text: &str, font: FontId, color: Color32) -> Rect {
    let spacing = font.size * 0.06;
    let job = LayoutJob::single_section(text.to_owned(), TextFormat { font_id: font, extra_letter_spacing: spacing, color, ..TextFormat::default() });
    let galley = painter.layout_job(job);
    let rect = anchor.anchor_size(pos, galley.size());
    painter.galley(rect.min, galley, color);
    rect
}

/// A title of the folder pane ("FAVORITES", "SEARCH FOLDERS"): 11 points, semibold, spaced out.
fn section(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    spaced(&ui.painter_at(rect), pos2(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, text, fonts::semibold(11.0), t::faint());
}

/// A folder line with the folder icon: `indent` from the left, selected or not, with its count
/// on the right.
fn folder_row(ui: &mut Ui, indent: f32, selected: bool, label: &str, count: u32) -> Response {
    folder_line(ui, FolderLine { indent, selected, icon: Icon::Folder, label, count, ..FolderLine::default() })
}

/// What a line of the folder pane shows.
struct FolderLine<'a> {
    /// Where its icon starts, from the line's left.
    indent: f32,
    selected: bool,
    icon: Icon,
    label: &'a str,
    /// Its unread messages (none: 0), in the accent colour.
    count: u32,
    /// Semibold (a folder with unread messages, the unified inbox).
    strong: bool,
    /// The line's height (28: a folder; 32: a favourite) and its icon's size.
    height: f32,
    icon_size: f32,
    /// The colour dots of the accounts it covers (the unified inbox), before its count.
    dots: Vec<Color32>,
    /// The count drawn as a filled badge (the unified inbox's).
    badge: bool,
}

impl Default for FolderLine<'_> {
    fn default() -> Self {
        Self { indent: 10.0, selected: false, icon: Icon::Folder, label: "", count: 0, strong: false, height: 28.0, icon_size: 15.0, dots: Vec::new(), badge: false }
    }
}

/// A line of the folder pane, as the mockup draws them: icon, name, count; the current one on the
/// selected folder's grey (eM Client's: the blue is the selected message's).
fn folder_line(ui: &mut Ui, l: FolderLine<'_>) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), l.height), Sense::click());
    let p = ui.painter_at(rect);
    if l.selected {
        p.rect_filled(rect, 6.0, t::folder_sel());
    } else if response.hovered() {
        p.rect_filled(rect, 6.0, t::raised());
    }
    let y = rect.center().y;
    let mut right = rect.right() - 10.0;
    if l.count > 0 {
        let text = l.count.to_string();
        if l.badge {
            let galley = p.layout_no_wrap(text, fonts::regular(11.0), t::on_accent());
            let w = (galley.size().x + 12.0).max(20.0);
            let badge = Rect::from_min_max(pos2(right - w, y - 8.0), pos2(right, y + 8.0));
            p.rect_filled(badge, 8.0, t::accent());
            p.galley(badge.center() - galley.size() / 2.0, galley, t::on_accent());
            right = badge.left() - 8.0;
        } else {
            right = p.text(pos2(right, y), Align2::RIGHT_CENTER, text, fonts::regular(13.0), t::accent_text()).left() - 8.0;
        }
    }
    for c in l.dots.iter().rev() {
        p.circle_filled(pos2(right - 3.5, y), 3.5, *c);
        right -= 10.0;
    }
    let icon_rect = Rect::from_min_size(pos2(rect.left() + l.indent, y - l.icon_size / 2.0), Vec2::splat(l.icon_size));
    icons::paint_with(&p, icon_rect, l.icon, t::text(), 1.8);
    let font = if l.strong { fonts::semibold(13.0) } else { fonts::regular(13.0) };
    p.with_clip_rect(Rect::from_min_max(rect.min, pos2(right, rect.bottom()))).text(pos2(icon_rect.right() + 8.0, y), Align2::LEFT_CENTER, l.label, font, t::text());
    response
}

/// A folder's icon, by its role (the mockup's: inbox, file, send, archive, alert, trash), the
/// clock for the folder snoozed messages wait in.
fn folder_icon(f: &mailalm_model::Folder) -> Icon {
    match f.role {
        FolderRole::Inbox => Icon::Inbox,
        FolderRole::Drafts => Icon::File,
        FolderRole::Sent => Icon::Send,
        FolderRole::Archive => Icon::Archive,
        FolderRole::Junk => Icon::Alert,
        FolderRole::Trash => Icon::Trash,
        FolderRole::Other if mailalm_model::later::is_snooze_folder(f) => Icon::Clock,
        FolderRole::Other => Icon::Folder,
    }
}

/// The name a folder is shown with: the usual ones in the interface's language, the others as the
/// server names them.
fn display_name(role: FolderRole, name: &str) -> String {
    match role {
        FolderRole::Inbox => tr("Inbox").to_owned(),
        FolderRole::Drafts => tr("Drafts").to_owned(),
        FolderRole::Sent => tr("Sent").to_owned(),
        // "Archives" (as Thunderbird names it): "Archive" is the button's verb.
        FolderRole::Archive => tr("Archives").to_owned(),
        FolderRole::Junk => tr("Junk").to_owned(),
        FolderRole::Trash => tr("Trash").to_owned(),
        FolderRole::Other => name.to_owned(),
    }
}

fn link_color(link: Link) -> Color32 {
    match link {
        Link::Online => t::ok(),
        Link::Connecting | Link::Idle => t::warn(),
        Link::Offline => t::faint(),
        Link::SignInRefused => t::danger(),
    }
}

impl MailApp {
    /// The unread messages of every account's Inbox: the unified inbox's count, in the folder pane
    /// and in the notification area's tooltip.
    fn unified_unread(&self) -> u32 {
        self.ws.accounts().iter().filter_map(|a| self.boxes.account(a.id)).map(|s| s.unread_inbox()).sum()
    }

    fn folder_pane(&mut self, ui: &mut Ui) {
        // Resizable: the line on its right edge is a splitter.
        egui::Panel::left("folders")
            .resizable(true)
            .default_size(FOLDERS_WIDTH)
            .size_range(200.0..=420.0)
            .frame(Frame::new().fill(t::panel()))
            .show(ui, |ui| {
                // Mail, Calendar, Contacts, Tasks: 40 x 36 icons spread along the bottom.
                egui::Panel::bottom("modules").resizable(false).frame(Frame::new().fill(t::panel()).inner_margin(Margin::same(8))).show(ui, |ui| {
                    let pages = [
                        (tr("Mail"), Icon::Mail, Page::Mail),
                        (tr("Calendar"), Icon::Calendar, Page::Pim(PimPage::Calendar)),
                        (tr("Contacts"), Icon::Users, Page::Pim(PimPage::Contacts)),
                        (tr("Tasks"), Icon::Tasks, Page::Pim(PimPage::Tasks)),
                    ];
                    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                    let step = row.width() / pages.len() as f32;
                    for (n, (label, icon, page)) in pages.into_iter().enumerate() {
                        let active = self.page == page || (page == Page::Mail && self.page == Page::Settings);
                        let rect = Rect::from_center_size(pos2(row.left() + step * (n as f32 + 0.5), row.center().y), vec2(40.0, 36.0));
                        let response = ui.interact(rect, ui.scope_id().with(("mailalm-module", n)), Sense::click()).on_hover_text(label);
                        // The module shown: its icon in the accent over a short accent bar (eM
                        // Client's), on the selected folder's grey.
                        if active {
                            ui.painter().rect_filled(rect, 8.0, t::folder_sel());
                            ui.painter().rect_filled(Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 1.0), vec2(16.0, 2.0)), 1.0, t::accent());
                        } else if response.hovered() {
                            ui.painter().rect_filled(rect, 8.0, t::raised());
                        }
                        let color = if active { t::accent_text() } else { t::muted() };
                        icons::paint_with(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(19.0)), icon, color, 1.8);
                        if response.clicked() && !active {
                            self.page = page;
                            self.create_menu = None;
                        }
                    }
                });
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    Frame::new().inner_margin(Margin::symmetric(8, 10)).show(ui, |ui| self.folder_list(ui));
                });
            });
    }

    /// The favourites, the accounts and their folders, the search folders, Later, and the mail
    /// on this PC (or the agenda's own list).
    fn folder_list(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 2.0;
        if let Page::Pim(p) = self.page {
            let cx = Ctx { ws: &self.ws, engine: &self.engine };
            self.pim.sidebar(ui, p, &cx);
            // The calendars ticked are kept for the next start.
            if std::mem::take(&mut self.pim.calendar.hidden_changed) {
                self.settings.hidden_calendars = self.pim.calendar.hidden_list();
                if let Err(e) = self.settings.save() {
                    self.warn(e);
                }
            }
            return;
        }
        if self.ws.accounts().is_empty() {
            section(ui, tr("ACCOUNTS"));
            if ui.button(tr("Add an account…")).clicked() {
                self.form = Some(AccountForm::new());
            }
            self.local_pane(ui);
            return;
        }
        if self.ws.unified_available() {
            section(ui, tr("FAVORITES"));
            let unread = self.unified_unread();
            let dots: Vec<Color32> = self.ws.accounts().iter().map(|a| t::account(a.color)).collect();
            let unified = FolderLine {
                selected: self.view == View::Unified,
                icon: Icon::Inbox,
                label: tr("Unified inbox"),
                count: unread,
                strong: true,
                height: 32.0,
                icon_size: 16.0,
                dots,
                badge: true,
                ..FolderLine::default()
            };
            if folder_line(ui, unified).clicked() {
                self.focus_unified();
            }
            let flagged = FolderLine { selected: self.view == View::Flagged, icon: Icon::Flag, label: tr("Flagged, all accounts"), height: 32.0, icon_size: 16.0, ..FolderLine::default() };
            if folder_line(ui, flagged).clicked() {
                self.ws.focus_unified();
                self.set_view(View::Flagged);
            }
        }
        let ids: Vec<AccountId> = self.ws.accounts().iter().map(|a| a.id).collect();
        for id in ids {
            self.account_block(ui, id);
        }
        ui.add_space(8.0);
        self.saved_searches_pane(ui);
        let snoozed: usize = self.boxes.accounts.values().map(|s| s.snoozed.len() + s.follow_ups.len()).sum();
        section(ui, tr("LATER"));
        let count = u32::try_from(snoozed).unwrap_or(u32::MAX);
        let later = FolderLine { selected: self.view == View::Snoozed, icon: Icon::Clock, label: tr("Snoozed and follow-ups"), count, ..FolderLine::default() };
        if folder_line(ui, later).clicked() {
            self.open_snoozed();
        }
        self.local_pane(ui);
    }

    /// An account: its header (click: focus, expand, collapse the others), then its folders when
    /// it has the focus.
    fn account_block(&mut self, ui: &mut Ui, id: AccountId) {
        let Some(account) = self.ws.account(id) else { return };
        let (name, address) = (account.name.clone(), account.address.clone());
        let color = t::account(account.color);
        let expanded = self.ws.is_expanded(id);
        let state = self.boxes.account(id);
        let unread = state.map_or(0, |s| s.unread_inbox());
        let (link, detail) = state.map_or((Link::Idle, String::new()), |s| (s.link, s.link_detail.clone()));
        // The mockup's account block: 8 points above it, a 3-point line of the account's colour on
        // its left, and, open, the raised background behind its header and its folders.
        ui.add_space(6.0);
        let top = ui.cursor().top();
        let background = ui.painter().add(Shape::Noop);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
        let p = ui.painter_at(rect);
        if !expanded && response.hovered() {
            p.rect_filled(rect, 2.0, t::raised());
        }
        let chevron = if expanded { Icon::ChevronDown } else { Icon::ChevronRight };
        icons::paint(&p, Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(14.0)), chevron, t::text());
        let unread_left = if unread > 0 {
            p.text(pos2(rect.right() - 8.0, rect.center().y), Align2::RIGHT_CENTER, unread.to_string(), fonts::semibold(13.0), t::accent_text()).left() - 8.0
        } else {
            rect.right() - 8.0
        };
        let text = p.with_clip_rect(Rect::from_min_max(rect.min, pos2(unread_left, rect.bottom())));
        let name_rect = text.text(pos2(rect.left() + 33.0, rect.top() + 16.0), Align2::LEFT_CENTER, &name, fonts::semibold(13.0), t::text());
        text.circle_filled(pos2(name_rect.right() + 8.0, name_rect.center().y), 3.5, link_color(link));
        text.text(pos2(rect.left() + 33.0, rect.top() + 33.0), Align2::LEFT_CENTER, &address, fonts::regular(11.0), t::faint());
        let status = match link {
            Link::Online => trf!("Connected to {detail}", detail = detail),
            Link::Connecting => detail.clone(),
            Link::Idle => tr("Not connected yet").to_owned(),
            Link::Offline => trf!("Offline: {detail}", detail = detail),
            Link::SignInRefused => detail.clone(),
        };
        let response = response.on_hover_text(status);
        if response.clicked() {
            self.focus_account(id);
        }
        let browser = self.ws.account(id).is_some_and(|a| matches!(a.provider, Provider::Outlook | Provider::Gmail));
        let fix = if browser { tr("Sign-in refused: sign in again…") } else { tr("Sign-in refused: check the password…") };
        if link == Link::SignInRefused && ui.small_button(fix).clicked() {
            if let Some(a) = self.ws.account(id) {
                self.form = Some(AccountForm::edit(a));
            }
        }
        if expanded {
            let folders: Vec<(String, String, usize, u32, Icon, FolderRole)> = self
                .boxes
                .account(id)
                .map(|s| s.folders.iter().map(|f| (f.path.clone(), display_name(f.role, f.name()), f.depth(), f.unread, folder_icon(f), f.role)).collect())
                .unwrap_or_default();
            let current = match &self.view {
                View::Folder(v, folder) if *v == id => self.folder_path(id, folder),
                _ => None,
            };
            let gmail = self.ws.account(id).is_some_and(|a| a.provider == Provider::Gmail);
            let mut open: Option<String> = None;
            let mut empty: Option<String> = None;
            // The folders: 4 points in from the block, 26 before their icon.
            Frame::new().inner_margin(Margin { left: 7, right: 4, top: 0, bottom: 6 }).show(ui, |ui| {
                if folders.is_empty() {
                    ui.label(RichText::new(tr("  Waiting for the server…")).size(12.0).color(t::faint()));
                }
                for (path, label, depth, unread, icon, role) in &folders {
                    let selected = current.as_deref() == Some(path.as_str());
                    let line = FolderLine { indent: 26.0 + 14.0 * *depth as f32, selected, icon: *icon, label, count: *unread, strong: *unread > 0, ..FolderLine::default() };
                    let response = folder_line(ui, line);
                    if response.clicked() {
                        open = Some(path.clone());
                    }
                    // Right-click on the Trash: Empty Trash (Gmail empties its own).
                    if *role == FolderRole::Trash {
                        response.context_menu(|ui| {
                            ui.set_min_width(220.0);
                            if menu_item(ui, Icon::Trash, tr("Empty Trash…"), !gmail) {
                                empty = Some(path.clone());
                            }
                            if gmail {
                                ui.set_max_width(300.0);
                                ui.label(RichText::new(tr("Gmail empties its Trash by itself after 30 days: MailALM does not delete Gmail messages for good.")).size(12.0).color(t::faint()));
                            }
                        });
                    }
                }
            });
            if let Some(path) = open {
                self.set_view(View::Folder(id, Some(path)));
            }
            if let Some(path) = empty {
                self.empty_trash(id, &path);
            }
        }
        let block = Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), ui.min_rect().bottom().max(rect.bottom())));
        if expanded {
            ui.painter().set(background, Shape::rect_filled(block, 2.0, t::panel2()));
        }
        ui.painter().rect_filled(Rect::from_min_size(block.min, vec2(3.0, block.height())), 1.0, color);
    }
}

// ---- message list -----------------------------------------------------------------------------

/// The colour of a sender's avatar, from their address.
pub(crate) fn avatar_color(address: &str) -> Color32 {
    const COLORS: [Color32; 8] = [
        Color32::from_rgb(0x3d, 0x7e, 0xd6),
        Color32::from_rgb(0xc2, 0x6a, 0x3a),
        Color32::from_rgb(0x8a, 0x5c, 0xd1),
        Color32::from_rgb(0x2f, 0x9e, 0x8f),
        Color32::from_rgb(0xb8, 0x4a, 0x6e),
        Color32::from_rgb(0x6a, 0x8f, 0x2f),
        Color32::from_rgb(0xa0, 0x7a, 0x1e),
        Color32::from_rgb(0x4a, 0x6f, 0x8f),
    ];
    let h = address.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    COLORS[(h % 8) as usize]
}

fn initials(name: &str) -> String {
    let mut out: String = name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).take(2).collect();
    if out.is_empty() {
        out.push('?');
    }
    out.to_uppercase()
}

/// A sender's avatar of `radius` around `centre`: their picture when there is one (a disc
/// already, `senders.rs`), else their initials in `font` on `color`.
pub(crate) fn paint_avatar(p: &Painter, centre: Pos2, radius: f32, picture: Option<egui::TextureId>, color: Color32, name: &str, font: FontId) {
    match picture {
        Some(id) => picture_disc(p, centre, radius, id),
        None => {
            p.circle_filled(centre, radius, color);
            p.text(centre, Align2::CENTER_CENTER, initials(name), font, Color32::WHITE);
        }
    }
}

/// A sender's picture as a disc whose rim egui smooths: a fan of triangles, then a ring one
/// screen pixel wide fading out. The picture's own cut edge (made on 96 pixels, drawn on far
/// fewer, which egui's renderer shrinks without mipmaps) is left just outside. Nothing goes
/// under it: what the picture leaves transparent (a logo's background, a photo saved with
/// transparency) shows the line behind, selected or hovered too, as eM Client does (the user's
/// choice of 2026-12-09).
fn picture_disc(p: &Painter, centre: Pos2, radius: f32, id: egui::TextureId) {
    p.add(egui::Shape::mesh(disc_mesh(p, centre, radius, id)));
}

/// The disc of [`picture_disc`], textured with `texture`'s disc. The ring fades to transparent
/// (egui blends premultiplied colours): no dark edge, whatever is behind.
fn disc_mesh(p: &Painter, centre: Pos2, radius: f32, texture: egui::TextureId) -> egui::epaint::Mesh {
    use egui::epaint::{Mesh, Vertex};
    let pixel = 1.0 / p.pixels_per_point().max(0.1);
    let (inner, outer) = ((radius - pixel * 0.5).max(0.0), radius + pixel * 0.5);
    // The texture's disc, short of its smoothed edge (a texel and a half).
    let half = crate::senders::SIDE as f32 / 2.0;
    let reach = 0.5 * (half - 1.5) / half;
    let segments = ((radius / pixel) as u32).clamp(24, 128);
    let mut mesh = Mesh::with_texture(texture);
    let uv_at = |dir: Vec2| pos2(0.5 + dir.x * reach, 0.5 + dir.y * reach);
    mesh.vertices.push(Vertex { pos: centre, uv: uv_at(Vec2::ZERO), color: Color32::WHITE });
    for i in 0..segments {
        let angle = std::f32::consts::TAU * i as f32 / segments as f32;
        let dir = Vec2::angled(angle);
        let uv = uv_at(dir);
        mesh.vertices.push(Vertex { pos: centre + dir * inner, uv, color: Color32::WHITE });
        mesh.vertices.push(Vertex { pos: centre + dir * outer, uv, color: Color32::TRANSPARENT });
    }
    for i in 0..segments {
        let (a, b) = (1 + 2 * i, 1 + 2 * ((i + 1) % segments));
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, a + 1, b + 1);
        mesh.add_triangle(a, b + 1, b);
    }
    mesh
}

impl MailApp {
    fn message_list(&mut self, ui: &mut Ui) {
        let (title, subtitle, swatch) = match &self.view {
            View::Folder(id, _) => (self.view_name(), self.account(*id).map(|a| a.address.clone()).unwrap_or_default(), self.color_of(*id)),
            View::Unified => (tr("Unified inbox").to_owned(), trf!("{count} accounts", count = self.ws.accounts().len()), t::accent()),
            View::Flagged => (tr("Flagged").to_owned(), tr("all accounts").to_owned(), t::accent()),
            View::Search => (self.view_name(), self.search_subtitle(), t::accent()),
            View::Snoozed => (self.view_name(), String::new(), t::accent()),
        };
        // Search results always show their account's colour (a server's hits most of all).
        let mark_accounts = (self.ws.unified_available() && !matches!(self.view, View::Folder(..))) || self.view == View::Search;
        let mut clicked: Option<(MessageKey, selection::Click)> = None;
        let mut right_clicked: Option<MessageKey> = None;
        // A double-click opens the message in a window of its own.
        let mut double_clicked: Option<MessageKey> = None;
        // A click on a line's flag (the flag it gets), or on its Trash button.
        let mut flag_clicked: Option<(MessageKey, bool)> = None;
        let mut trash_clicked: Option<MessageKey> = None;
        // The rows shown, for their right-click menu (drawn once the list has its borrows back).
        let mut shown: Vec<Response> = Vec::new();
        // The senders shown, whose pictures are wanted (looked up once the list has its borrows
        // back): address, message, what its summary says of DMARC, in a Junk folder.
        let mut wanted: Vec<(String, MessageKey, mailalm_model::SenderDmarc, bool)> = Vec::new();
        let mut new_filter: Option<listing::Filter> = None;
        let mut new_sort: Option<listing::Sort> = None;
        let (filter, sort) = (self.filter, self.sort);
        // Resizable: the line between the list and the reading pane is a splitter.
        egui::Panel::left("messages")
            .resizable(true)
            .default_size(MESSAGES_WIDTH)
            .size_range(300.0..=720.0)
            .frame(Frame::new().fill(t::panel2()))
            .show(ui, |ui| {
                // A resizable panel takes the width of what it holds: anything a little wider than
                // the list (a line of chips, a long title) brought it back to its largest size at
                // the next frame, whatever width the user gave it. The list is drawn in a box of
                // the panel's own size, and only that box counts; what overflows it is cut.
                let area = ui.max_rect();
                ui.advance_cursor_after_rect(area);
                let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Min)));
                ui.shrink_clip_rect(area);
                Frame::new().inner_margin(Margin { left: 14, right: 14, top: 12, bottom: 0 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    list_title(ui, &title, &subtitle, swatch);
                    // Where the mockup's Focused and Other tabs stand: their line.
                    ui.add_space(10.0);
                    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().rect_filled(line, 0.0, t::line());
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for f in listing::Filter::ALL {
                            if chip(ui, tr(f.label()), filter == f).clicked() && filter != f {
                                new_filter = Some(f);
                            }
                        }
                        if let Some(s) = sort_menu(ui, sort) {
                            new_sort = Some(s);
                        }
                    });
                    ui.add_space(8.0);
                });
                // The lines are drawn in the rest of the panel's box, whatever the header above
                // them did to its own: something wider there can no longer widen the lines.
                let below = Rect::from_min_max(pos2(area.left(), ui.cursor().min.y), area.max);
                let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(below).layout(Layout::top_down(Align::Min)));
                if self.list.rows.is_empty() {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| {
                        let text = match &self.view {
                            _ if self.filter != listing::Filter::All => tr("No message matches this filter."),
                            View::Search => tr("Nothing found in the cached mail."),
                            View::Flagged => tr("No flagged message."),
                            _ => tr("No message here yet."),
                        };
                        ui.label(RichText::new(text).color(t::faint()));
                    });
                    return;
                }
                let total = self.list.tops.last().copied().unwrap_or(0.0);
                let modifiers = ui.input(|i| i.modifiers);
                let how = selection::Click::of(modifiers.command || modifiers.ctrl, modifiers.shift);
                ScrollArea::vertical().auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                    ui.set_min_height(total);
                    let origin = ui.max_rect().min;
                    let width = ui.available_width();
                    // The first row whose bottom is in sight (`tops[i + 1]` is row i's bottom).
                    let first = self.list.tops.get(1..).map_or(0, |bottoms| bottoms.partition_point(|bottom| *bottom <= viewport.min.y));
                    for i in first..self.list.rows.len() {
                        let top = self.list.tops[i];
                        if top > viewport.max.y {
                            break;
                        }
                        let height = self.list.tops.get(i + 1).copied().unwrap_or(top) - top;
                        let rect = Rect::from_min_size(origin + vec2(0.0, top), vec2(width, height));
                        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                        match self.list.rows[i] {
                            Row::Group(g) => {
                                // The mockup's group title: 6 x 14 points around 11-point capitals.
                                spaced(&painter, pos2(rect.left() + 14.0, rect.center().y), Align2::LEFT_CENTER, g.label(), fonts::semibold(11.0), t::faint());
                                painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, t::line()));
                            }
                            Row::Heading(text) => {
                                painter.rect_filled(rect, 0.0, t::raised());
                                spaced(&painter, pos2(rect.left() + 14.0, rect.center().y), Align2::LEFT_CENTER, tr(text), fonts::semibold(11.0), t::accent_text());
                                painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, t::line()));
                            }
                            Row::Message { source, pos, no_reply } => {
                                let Some((account, folder, s)) = self.lookup(&self.list.sources, source, pos) else { continue };
                                let key = MessageKey { account, folder: folder.to_owned(), uid: s.uid };
                                let response = ui.interact(rect, ui.scope_id().with(("mailalm-row", account.0, folder, s.uid)), Sense::click());
                                let selected = self.selection.contains(&key) || self.selected.as_ref() == Some(&key);
                                let stripe = mark_accounts.then(|| self.color_of(account));
                                // The flag and the Trash button are over the line (interacted
                                // after it, they take the click).
                                let hovered = response.contains_pointer();
                                let flag = ui.interact(row_flag_rect(rect, !s.flags.seen),ui.scope_id().with(("mailalm-row-flag", account.0, folder, s.uid)), Sense::click());
                                if flag.clicked() {
                                    flag_clicked = Some((key.clone(), !s.flags.flagged));
                                }
                                // Gmail's Trash is emptied by Gmail only (gmail.modify cannot delete for good).
                                let gmail_trash = self.account(account).is_some_and(|a| a.provider == Provider::Gmail)
                                    && self.boxes.account(account).and_then(|st| st.folder(folder)).is_some_and(|f| f.role == FolderRole::Trash);
                                let trash = (hovered && !gmail_trash).then(|| {
                                    let button = ui.interact(row_trash_rect(rect), ui.scope_id().with(("mailalm-row-trash", account.0, folder, s.uid)), Sense::click());
                                    if button.clicked() {
                                        trash_clicked = Some(key.clone());
                                    }
                                    button.hovered()
                                });
                                // The sender's picture: by what the list knows of its DMARC
                                // result; none in Junk.
                                let junk = self.boxes.account(account).and_then(|st| st.folder(folder)).is_some_and(|f| f.role == FolderRole::Junk);
                                let picture = self.senders.picture(&s.from.address, Some(&key), s.dmarc, junk);
                                wanted.push((s.from.address.clone(), key.clone(), s.dmarc, junk));
                                message_row(&painter, rect, s, RowLook { selected, hovered, flag_hovered: flag.hovered(), trash, stripe, no_reply, picture });
                                if response.clicked() {
                                    clicked = Some((key.clone(), how));
                                }
                                if response.double_clicked() {
                                    double_clicked = Some(key.clone());
                                }
                                if response.secondary_clicked() {
                                    right_clicked = Some(key);
                                }
                                shown.push(response);
                            }
                        }
                    }
                });
            });
        for (address, key, dmarc, junk) in wanted {
            self.senders.want(&address, Some(&key), dmarc, junk);
        }
        if let Some(f) = new_filter {
            self.filter = f;
        }
        if let Some(s) = new_sort {
            self.sort = s;
        }
        if let Some((k, how)) = clicked {
            let current = self.selection.click(k, how, &self.list.order);
            self.open_current(current);
        }
        if let Some(k) = double_clicked {
            self.open_window(k);
        }
        if let Some((k, flagged)) = flag_clicked {
            self.flag_keys(&[k], flagged);
        }
        if let Some(k) = trash_clicked {
            self.delete_keys(vec![k]);
        }
        // A right-click on a message outside the selection selects it first (as Outlook); on one
        // of the selection, the menu acts on all of it.
        if let Some(k) = right_clicked
            && self.selection.context(&k)
        {
            self.select(k);
        }
        for response in &shown {
            response.context_menu(|ui| self.message_menu(ui));
        }
    }

    /// After a click in the list: the message to show as the current one. Alone, it opens (and
    /// is marked read); one of several, it is only the current one (the pane shows the
    /// selection); none, the pane is empty.
    fn open_current(&mut self, current: Option<MessageKey>) {
        match current {
            None => {
                self.selected = None;
                self.reading = None;
            }
            Some(k) if self.selection.is_multiple() => {
                self.selected = Some(k);
                self.reading = None;
            }
            Some(k) => self.select(k),
        }
    }

    /// Ctrl+A: every message of the list.
    fn select_all(&mut self) {
        let order = self.list.order.clone();
        self.selection.all(&order);
        if self.selection.is_multiple() {
            let current = self.selected.clone().filter(|k| order.contains(k)).or_else(|| order.first().cloned());
            self.open_current(current);
        } else if let Some(k) = order.first().cloned() {
            self.select(k);
        }
    }
}

/// The list's title (17 points, bold) after its colour, and its subtitle on the same line.
fn list_title(ui: &mut Ui, title: &str, subtitle: &str, swatch: Color32) {
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let p = ui.painter_at(row);
    let y = row.center().y;
    p.rect_filled(Rect::from_center_size(pos2(row.left() + 5.0, y), Vec2::splat(10.0)), 3.0, swatch);
    let x = row.left() + 18.0;
    let head = p.layout_no_wrap(title.to_owned(), fonts::bold(17.0), t::text());
    let head_width = head.size().x.min(row.right() - x);
    let head_height = head.size().y;
    p.with_clip_rect(Rect::from_min_max(pos2(x, row.top()), pos2(x + head_width, row.bottom()))).galley(pos2(x, y - head_height / 2.0), head, t::text());
    let sub_x = x + head_width + 8.0;
    if !subtitle.is_empty() && sub_x < row.right() {
        let sub = p.layout_no_wrap(subtitle.to_owned(), fonts::regular(12.0), t::faint());
        let sub_height = sub.size().y;
        p.galley(pos2(sub_x, y - sub_height / 2.0), sub, t::faint());
    }
    // Cut when the list is narrow: the whole of it on hover.
    if !subtitle.is_empty() {
        response.on_hover_text(format!("{title} · {subtitle}"));
    }
}

/// A quick filter's chip: 12 points, rounded; the one chosen outlined in the accent, on the
/// selected folder's grey.
fn chip(ui: &mut Ui, label: &str, on: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), fonts::regular(12.0), Color32::PLACEHOLDER);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 22.0, 24.0), Sense::click());
    let (fill, line, ink) = if on {
        (t::folder_sel(), t::accent(), t::accent_text())
    } else if response.hovered() {
        (t::raised(), t::line(), t::text())
    } else {
        (Color32::TRANSPARENT, t::line(), t::muted())
    };
    ui.painter().rect(rect, 12.0, fill, Stroke::new(1.0, line), egui::StrokeKind::Inside);
    let size = galley.size();
    ui.painter().galley(rect.center() - size / 2.0, galley, ink);
    response
}

/// "By date ▾", on the right of the chips: the list's order. Gives the order chosen.
fn sort_menu(ui: &mut Ui, sort: listing::Sort) -> Option<listing::Sort> {
    let galley = ui.painter().layout_no_wrap(sort.label().to_owned(), fonts::regular(12.0), Color32::PLACEHOLDER);
    let width = galley.size().x + 4.0 + 12.0;
    // Pushed to the right of its line. In a wrapping line, `available_width` is the whole line's
    // width, not what is left of it after the chips: a space of that size went past the list's
    // right edge, and the list's box grew with it, so its lines were drawn wider than the list and
    // their time and "…" were cut off. What is left of the line is `available_size_before_wrap`;
    // when the menu does not fit in it, it goes on a line of its own, on the right.
    // The space and the menu are two items, with the layout's spacing between them: counting it
    // keeps the line inside the list. One more point keeps rounding from widening the list.
    let spacing = ui.spacing().item_spacing.x;
    if ui.available_size_before_wrap().x < width + spacing + 1.0 {
        ui.end_row();
    }
    let room = ui.available_size_before_wrap().x - width - spacing - 1.0;
    if room > 0.0 {
        ui.add_space(room);
    }
    let (rect, response) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click());
    let ink = if response.hovered() { t::text() } else { t::muted() };
    let size = galley.size();
    ui.painter().galley(pos2(rect.left(), rect.center().y - size.y / 2.0), galley, ink);
    icons::paint(ui.painter(), Rect::from_center_size(pos2(rect.right() - 6.0, rect.center().y), Vec2::splat(12.0)), Icon::ChevronDown, ink);
    let mut chosen = None;
    egui::Popup::menu(&response).show(|ui| {
        for s in listing::Sort::ALL {
            if ui.add(Button::selectable(sort == s, s.label())).clicked() {
                chosen = Some(s);
                ui.close();
            }
        }
    });
    chosen
}

/// How a message's line is drawn.
struct RowLook {
    selected: bool,
    /// The pointer is over the line (its flag and Trash button included).
    hovered: bool,
    /// The pointer is over the flag.
    flag_hovered: bool,
    /// The Trash button, shown while the line is hovered (not in Gmail's Trash): whether the
    /// pointer is over it.
    trash: Option<bool>,
    /// The account's colour on the left (lists of several accounts).
    stripe: Option<Color32>,
    /// The chip "No reply yet" under it.
    no_reply: bool,
    /// The sender's picture, drawn instead of their initials (`senders.rs`).
    picture: Option<egui::TextureId>,
}

/// The middle of the column before the avatar (24 points after the account's colour), where the
/// unread dot and the flag are.
const ROW_MARK_X: f32 = 3.0 + 12.0 + 1.0;
/// The avatar's left edge in a line, and its radius: a 24-point disc (eM Client's), centred in
/// the line's 48 points.
const ROW_AVATAR_LEFT: f32 = 27.0;
const ROW_AVATAR_RADIUS: f32 = 12.0;
/// The height of the avatar's centre in a line: the flag's of a message read.
const ROW_AVATAR_Y: f32 = 24.0;
/// The heights of the two lines of text in a line: the sender's (and the date's, the unread
/// dot's), then the subject's (and the clip's, the Trash button's).
const ROW_SENDER_Y: f32 = 17.0;
const ROW_SUBJECT_Y: f32 = 33.0;
/// The flag's height in a line of a message not read: under the unread dot, on the subject's
/// line.
const ROW_FLAG_UNDER_DOT_Y: f32 = ROW_SUBJECT_Y;

/// The centre of a line's flag: level with the avatar, or under the unread dot when the message is
/// not read (the mockup's compact line of 2026-12-09).
fn row_flag_center(row: Rect, unread: bool) -> Pos2 {
    pos2(row.left() + ROW_MARK_X, row.top() + if unread { ROW_FLAG_UNDER_DOT_Y } else { ROW_AVATAR_Y })
}

/// Where a line's flag takes the click: the width of its column, 22 points high around it,
/// inside the line. The unread dot above it takes none.
fn row_flag_rect(row: Rect, unread: bool) -> Rect {
    let center = row_flag_center(row, unread);
    Rect::from_min_max(pos2(row.left() + 3.0, center.y - 11.0), pos2(row.left() + 27.0, center.y + 11.0))
}

/// Where a line's Trash button is: on the right, on the subject's line, inside the line.
fn row_trash_rect(row: Rect) -> Rect {
    Rect::from_center_size(pos2(row.right() - 9.0 - 11.0, row.top() + ROW_SUBJECT_Y), Vec2::splat(22.0))
}

/// A message's line, as eM Client's (the mockup's compact line of 2026-12-09): 3 points of the
/// account's colour, the column of the unread dot and the flag (red and filled when the message is
/// flagged, its outline when the line is hovered; under the dot when the message is not read),
/// the 24-point avatar, 10 points, then the sender and the date, the subject with its clip (grey
/// once read), and the chip of a follow-up without an answer; a line under it. No preview: the
/// search still finds it. While hovered, a Trash button on the right, on the subject's line.
/// Selected, the line is solid blue (the redesign's, as eM Client's): its texts and marks are
/// then written in the selection's own inks, the accent and the greys not reading on it.
fn message_row(p: &Painter, rect: Rect, m: &Summary, look: RowLook) {
    let on_sel = look.selected;
    // The ink of what is secondary (the date, a read subject, the clip, a flag's outline), of an
    // unread subject and date, and of the unread dot.
    let (secondary, unread_ink, dot) = if on_sel { (t::sel_muted(), t::sel_muted(), t::sel_text()) } else { (t::faint(), t::accent_text(), t::accent()) };
    if on_sel {
        p.rect_filled(rect, 0.0, t::sel());
    } else if look.hovered {
        p.rect_filled(rect, 0.0, t::raised());
    }
    if let Some(c) = look.stripe {
        p.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 0.0, c);
    }
    p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, t::line()));
    let unread = !m.flags.seen;
    let from = m.from.display();
    // Not read: an accent dot of 8 points on the sender's line (as eM Client's). It stays while
    // the line is hovered.
    if unread {
        p.circle_filled(pos2(rect.left() + ROW_MARK_X, rect.top() + ROW_SENDER_Y), 4.0, dot);
    }
    // The flag, level with the avatar's centre, or under the dot.
    let flag = Rect::from_center_size(row_flag_center(rect, unread), Vec2::splat(13.0));
    if m.flags.flagged {
        icons::paint_flag_filled(p, flag, t::danger());
    } else if look.hovered {
        icons::paint(p, flag, Icon::Flag, if look.flag_hovered { t::danger() } else { secondary });
    }
    let avatar = pos2(rect.left() + ROW_AVATAR_LEFT + ROW_AVATAR_RADIUS, rect.top() + ROW_AVATAR_Y);
    paint_avatar(p, avatar, ROW_AVATAR_RADIUS, look.picture, avatar_color(&m.from.address), from, fonts::semibold(9.5));

    let x = rect.left() + ROW_AVATAR_LEFT + 2.0 * ROW_AVATAR_RADIUS + 10.0;
    let right = rect.right() - 12.0;
    let (line1, line2) = (rect.top() + ROW_SENDER_Y, rect.top() + ROW_SUBJECT_Y);
    let weight = |size: f32| if unread { fonts::semibold(size) } else { fonts::regular(size) };
    // The date always shows; the texts before it end with "…" when too long (as eM Client's).
    let time_rect = p.text(pos2(right, line1), Align2::RIGHT_CENTER, time::short(m.date), weight(11.5), if unread { unread_ink } else { secondary });
    one_line(p, x, line1, time_rect.left() - 8.0, from, weight(12.5), if on_sel { t::sel_text() } else { t::text() });
    // The subject stops before the Trash button while it shows.
    let text_right = if look.trash.is_some() { row_trash_rect(rect).left() - 5.0 } else { right };
    // The clip at the end of the subject's line.
    let mut marks_left = text_right;
    if m.has_attachments {
        icons::paint(p, Rect::from_min_size(pos2(marks_left - 13.0, line2 - 6.5), Vec2::splat(13.0)), Icon::Clip, secondary);
        marks_left -= 19.0;
    }
    let subject = if m.subject.is_empty() { tr("(no subject)") } else { m.subject.as_str() };
    let read_subject = if on_sel { t::sel_muted() } else { t::muted() };
    one_line(p, x, line2, marks_left - 4.0, subject, weight(12.5), if unread { unread_ink } else { read_subject });
    if look.no_reply {
        let text = p.layout_no_wrap(tr("No reply yet").to_owned(), fonts::regular(11.0), t::muted());
        let chip = Rect::from_min_size(pos2(x, rect.top() + ROW_HEIGHT - 3.0), vec2(7.0 + 11.0 + 4.0 + text.size().x + 7.0, 19.0));
        p.rect(chip, 10.0, t::raised(), Stroke::new(1.0, t::line()), egui::StrokeKind::Inside);
        icons::paint(p, Rect::from_center_size(pos2(chip.left() + 12.5, chip.center().y), Vec2::splat(11.0)), Icon::Flag, t::muted());
        let text_height = text.size().y;
        p.galley(pos2(chip.left() + 22.0, chip.center().y - text_height / 2.0), text, t::muted());
    }
    if let Some(over) = look.trash {
        let button = row_trash_rect(rect);
        if over {
            p.rect_filled(button, 5.0, t::line());
        }
        let idle = if on_sel { t::sel_muted() } else { t::muted() };
        icons::paint_with(p, Rect::from_center_size(button.center(), Vec2::splat(15.0)), Icon::Trash, if over { t::text() } else { idle }, 1.8);
    }
}

/// Text on one line, from `x` to `to` and centred on `y`, cut with "…" when it is longer.
fn one_line(p: &Painter, x: f32, y: f32, to: f32, text: &str, font: FontId, color: Color32) {
    let width = to - x;
    if width <= 0.0 || text.trim().is_empty() {
        return;
    }
    let flat: String = text.chars().map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c }).collect();
    let mut job = LayoutJob::single_section(flat, TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = p.layout_job(job);
    let height = galley.size().y;
    p.galley(pos2(x, y - height / 2.0), galley, color);
}

// ---- reading pane -----------------------------------------------------------------------------

fn people(list: &[Person]) -> String {
    list.iter().map(mailalm_mime::format_person).collect::<Vec<_>>().join(", ")
}

fn size_text(bytes: usize) -> String {
    match bytes {
        b if b >= 1024 * 1024 => trf!("{size} MB", size = format!("{:.1}", b as f64 / (1024.0 * 1024.0))),
        b if b >= 1024 => trf!("{size} KB", size = b / 1024),
        b => trf!("{size} bytes", size = b),
    }
}

impl MailApp {
    fn welcome(&mut self, ui: &mut Ui) {
        egui::CentralPanel::default().frame(Frame::new().fill(t::panel())).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(120.0);
                ui.label(RichText::new(tr("Welcome to MailALM")).size(24.0).strong());
                ui.add_space(8.0);
                ui.label(RichText::new(tr("Add your Vidéotron, Bell, Hotmail, Outlook.com, Gmail or other IMAP account to start.")).color(t::muted()));
                ui.add_space(16.0);
                if ui.add(Button::new(RichText::new(tr("Add an account")).strong().color(t::on_accent())).fill(t::accent())).clicked() {
                    self.form = Some(AccountForm::new());
                }
            });
        });
    }

    fn dialogs(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let close_review = match &mut self.review {
            Some(review) => matches!(review.show(&ctx, &mut self.temp), ReviewAction::Close),
            None => false,
        };
        if close_review {
            self.review = None;
        }
        // The confirmation before saving attachments that can harm the PC: `ui/strip.rs`.
        self.batch_dialog(&ctx);
        // The account dialog: `ui/settings_page.rs`.
        self.account_form_dialog(&ctx);
        if let Some(id) = self.confirm_remove {
            let name = self.account(id).map(|a| a.name.clone()).unwrap_or_default();
            // CraftTools: UI-7. What the account has waiting, said before it is dropped (the
            // AppDialogs mockup's "Remove the account …?").
            let lines = self.sending.account_waiting(&self.composes, id).lines();
            let mut answer: Option<bool> = None;
            let m = dialog::modal(Id::unique("mailalm-confirm-remove")).show(&ctx, |ui| {
                ui.set_width(dialog::WIDTH);
                ui.spacing_mut().item_spacing.y = 0.0;
                dialog::heading(ui, Icon::Trash, t::danger(), &trf!("Remove the account {name}?", name = name));
                if lines.is_empty() {
                    dialog::paragraph(ui, tr("MailALM forgets the account, its password or sign-in and its cached mail on this PC. The mail on the server is not touched."), 13.0, t::muted(), 14, 0);
                } else {
                    dialog::paragraph(ui, tr("Its mail, calendars and settings on this PC are deleted. On the server, nothing changes. Still waiting in this account:"), 13.0, t::muted(), 14, 8);
                    dialog::list(ui, |ui| {
                        for (n, (icon, text)) in lines.iter().enumerate() {
                            if n > 0 {
                                dialog::rule(ui);
                            }
                            Frame::new().inner_margin(Margin::symmetric(0, 9)).show(ui, |ui| {
                                ui.horizontal_top(|ui| {
                                    ui.spacing_mut().item_spacing.x = 10.0;
                                    let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                                    icons::paint_with(ui.painter(), r, *icon, t::muted(), 1.8);
                                    ui.add(egui::Label::new(RichText::new(text).size(13.0).color(t::text())).wrap());
                                });
                            });
                        }
                    });
                    dialog::paragraph(ui, tr("They are not sent and are deleted with the account."), 12.0, t::faint(), 12, 0);
                }
                dialog::footer(ui, 16.0, |ui| {
                    if dialog::danger(ui, tr("Remove the account")).clicked() {
                        answer = Some(true);
                    }
                    if dialog::quiet(ui, tr("Cancel")).clicked() {
                        answer = Some(false);
                    }
                });
            });
            if m.should_close() && answer.is_none() {
                answer = Some(false);
            }
            if let Some(yes) = answer {
                self.confirm_remove = None;
                if yes {
                    self.remove_account(id);
                }
            }
        }
        if let Some(keys) = self.confirm_delete.clone() {
            let mut answer: Option<bool> = None;
            let m = egui::Modal::new(Id::unique("mailalm-confirm-delete")).show(&ctx, |ui| {
                ui.set_width(420.0);
                ui.heading(tr("Delete for good?"));
                ui.add_space(6.0);
                if keys.len() > 1 {
                    ui.label(trf!("The {count} messages are removed from the server (or from this PC). They cannot be brought back.", count = keys.len()));
                } else if keys.first().is_some_and(|k| k.account == LOCAL) {
                    ui.label(tr("The message is removed from this PC. It cannot be brought back."));
                } else {
                    ui.label(tr("The message is removed from the server. It cannot be brought back."));
                }
                ui.add_space(12.0);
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
                self.confirm_delete = None;
                if yes {
                    self.delete_for_good(&keys);
                }
            }
        }
    }
}

// ---- status bar -------------------------------------------------------------------------------

impl MailApp {
    fn status_bar(&mut self, ui: &mut Ui) {
        let items = self.list.order.len();
        let unread = self.list.unread;
        let notice = self.notice.clone();
        let activity: Option<String> = self.ws.accounts().iter().find_map(|a| {
            self.boxes.account(a.id).and_then(|s| s.activity.clone()).map(|text| format!("{}: {text}", a.name))
        });
        let accounts: Vec<(String, Color32, Link)> = self
            .ws
            .accounts()
            .iter()
            .map(|a| (a.name.clone(), t::account(a.color), self.boxes.account(a.id).map_or(Link::Idle, |s| s.link)))
            .collect();
        egui::Panel::bottom("status-bar")
            .exact_size(26.0)
            .resizable(false)
            .frame(Frame::new().fill(t::panel()).inner_margin(Margin::symmetric(14, 0)))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(RichText::new(trf!("Items: {items} · Unread: {unread}", items = items, unread = unread)).size(12.0).color(t::faint()));
                    if let Some(text) = activity {
                        ui.add_space(12.0);
                        ui.spinner();
                        ui.label(RichText::new(text).size(12.0).color(t::muted()));
                    }
                    if let Some((text, problem)) = notice {
                        ui.add_space(12.0);
                        let label = ui.add(egui::Label::new(RichText::new(&text).size(12.0).color(if problem { t::danger() } else { t::accent_text() })).truncate().sense(Sense::click()));
                        if label.on_hover_text(tr("Click to dismiss")).clicked() {
                            self.notice = None;
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        for (name, color, link) in accounts.iter().rev() {
                            ui.add_space(10.0);
                            ui.label(RichText::new(name).size(12.0).color(t::faint()));
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 3.5, *color);
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 2.5, link_color(*link));
                        }
                    });
                });
            });
    }
}

#[cfg(test)]
mod row_tests {
    use super::*;

    #[test]
    fn the_unread_dot_is_not_in_the_flags_click() {
        let row = Rect::from_min_size(pos2(100.0, 200.0), vec2(400.0, ROW_HEIGHT));
        // The dot, 8 points on the sender's line, all of it.
        let dot = Rect::from_center_size(pos2(row.left() + ROW_MARK_X, row.top() + ROW_SENDER_Y), Vec2::splat(8.0));
        // Read: the flag is level with the avatar, in the line.
        let read = row_flag_rect(row, false);
        assert!(read.contains(pos2(row.left() + ROW_MARK_X, row.top() + ROW_AVATAR_Y)));
        assert!(row.contains_rect(read));
        // Not read: the flag is under the dot, on the subject's line, and still inside the line.
        let under = row_flag_rect(row, true);
        assert!(!under.intersects(dot));
        assert!(under.contains(row_flag_center(row, true)));
        assert_eq!(row_flag_center(row, true).y, row.top() + ROW_SUBJECT_Y);
        assert!(row.contains_rect(under));
    }

    #[test]
    fn a_line_has_two_lines_of_text_and_its_picture_centred() {
        let row = Rect::from_min_size(pos2(100.0, 200.0), vec2(400.0, ROW_HEIGHT));
        assert_eq!(row.height(), 48.0);
        // The picture's 24 points, centred (to the half point) in the line above its bottom line.
        let picture = Rect::from_center_size(pos2(row.left() + ROW_AVATAR_LEFT + ROW_AVATAR_RADIUS, row.top() + ROW_AVATAR_Y), Vec2::splat(2.0 * ROW_AVATAR_RADIUS));
        assert_eq!(picture.size(), Vec2::splat(24.0));
        assert!((picture.center().y - (row.top() + row.bottom() - 1.0) / 2.0).abs() <= 0.5);
        assert!(row.contains_rect(picture));
        // The two lines of text around the picture's centre.
        assert!(row.top() + ROW_SENDER_Y < picture.center().y && picture.center().y < row.top() + ROW_SUBJECT_Y);
        // The Trash button: on the subject's line, on the right, inside the line.
        let trash = row_trash_rect(row);
        assert!(row.contains_rect(trash));
        assert_eq!(trash.center().y, row.top() + ROW_SUBJECT_Y);
        assert!(trash.left() > row.center().x);
    }
}
