//! The engine between the interface and the servers.
//!
//! Each account has its own worker thread (IMAP, Outlook through Microsoft Graph, Gmail through its API), its own cache ([`mailalm_store::Store`]) and its own
//! connection: one slow or failing account never holds up another (PLAN.md, section 4.3). The
//! interface sends [`Command`]s and reads [`Event`]s; it never waits on the network. A Gmail or
//! Outlook account also has a reader (`reader`): the messages opened, their attachments and
//! invitations are read there, never behind a sync's request.
//!
//! A worker shows the cache first, then syncs with the server. Changes (read, flag, move, delete)
//! are made in the cache at once and kept in order until the server has them, so they also work
//! offline (C7).
//!
//! Calendars, tasks and contacts (phase 6) go the same way ([`PimCommand`]): the Outlook and Gmail
//! workers keep the provider's in the cache and sync them at start, every 15 minutes and on
//! demand; an IMAP account has a calendar and a task list kept on this computer, and sends and
//! answers invitations by mail (iMIP). What the interface works out from every account's cache
//! (reminders, clashes, addresses to suggest) is in [`agenda`].
//!
//! Phase 8 adds, for every kind of account:
//! - the rules ([`RuleCommand`]): the server's (Outlook's inbox rules, Gmail's filters) and
//!   MailALM's own, which the worker runs on new mail in the Inbox; a preview over the cache;
//! - snoozed messages and follow-ups ([`LaterCommand`]), checked every minute and at start;
//! - the search with its folders ([`Command::Find`]), and the server's search beside the cache's;
//! - leaving a mailing list ([`Command::Unsubscribe`]), only on the user's confirmation.
//!
//! Phase 7 adds the drafts kept on the account's server ([`Command::SaveDraft`],
//! [`Command::DeleteDraft`]): IMAP `APPEND` to Drafts with `\Draft`, a Graph message made from
//! MIME in Drafts, a Gmail draft; and the HTML version of a message opened
//! ([`Event::Message`]'s `html`), for the reading pane to show it formatted.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mailalm_mime::{AttachmentData, HtmlBody, Outgoing, OutgoingAttachment, Parsed};
use mailalm_model::pim::ical::{Invitation, Method};
use mailalm_model::pim::{Calendar, Contact, Event as CalendarEvent, Response, Task, TaskList, ZoneRules};
use mailalm_model::later::{FollowUp, Mark, Snoozed};
use mailalm_model::rules::{Rule, Where};
use mailalm_model::{Account, AccountId, Change, Folder, FolderScope, Provider, Summary};
use mailalm_safety::Report;
use mailalm_store::CacheGate;

pub mod agenda;
mod find;
mod gmail;
mod drafts;
mod ids;
mod itip;
mod later;
mod local;
mod mail_worker;
mod outlook;
mod pim_sync;
mod reader;
mod rules;
pub mod secrets;
mod signin;
mod unsubscribe;
mod worker;

pub use local::is_calendar_part;
pub use pim_sync::refusal_text;
pub use signin::{OAuthAccount, google_available, google_sign_in, microsoft_available, microsoft_sign_in};

/// The time zone rules the workers read and write times with (the app's zone database).
pub type Zones = Arc<dyn ZoneRules + Send + Sync>;

/// What the interface asks about an account's calendars, tasks and contacts (phase 6). Changes
/// are made in the cache at once (the interface hears of them by [`Event::Calendars`] and
/// [`Event::Tasks`]) and sent to the provider in order, now or once it can be reached.
#[derive(Debug)]
pub enum PimCommand {
    /// Syncs the calendars, tasks and contacts now (also done at start and every 15 minutes).
    Sync,
    /// The calendar page shows `[from, to)` (UTC seconds): its events are read if the cache
    /// doesn't keep them.
    Range { from: i64, to: i64 },
    /// Makes an event (one without a remote id) or changes one. `notify`: its guests hear of it
    /// (the providers always tell them; an IMAP account sends the invitation by mail).
    SaveEvent { event: Box<CalendarEvent>, notify: bool },
    /// Deletes an event (or one occurrence); `notify`: its guests hear of it.
    DeleteEvent { event: Box<CalendarEvent>, notify: bool },
    /// Answers an invitation: `event` as the calendar has it, or as the invitation says (found
    /// in the calendar by its UID). `send`: the organizer hears of it, with `comment`;
    /// `proposal`: another time proposed (start, end).
    Respond { event: Box<CalendarEvent>, answer: Response, send: bool, comment: String, proposal: Option<(i64, i64)> },
    /// Takes in, after the user's confirmation, an update or a cancellation of a meeting, or a
    /// guest's answer, received by mail (an IMAP account's calendar; the providers take them in
    /// by themselves, and a cancellation removes the event there). `sender`: the message's
    /// `From` address, which an answer must come from (`mailalm_model::pim::trust`).
    ApplyInvitation { method: Method, events: Vec<CalendarEvent>, sender: String },
    /// Makes a task (one without a remote id) or changes one (done or not, too).
    SaveTask(Box<Task>),
    DeleteTask(Box<Task>),
    /// Decodes the calendar part (attachment `index`) of a message the reading pane shows: the
    /// answer is [`Event::Invitation`]. Only that part is decoded, and read as an invitation.
    Invitation { folder: String, uid: u32, index: usize },
    /// Fetches the photo of the contact with this remote id, for the sender pictures (a sender
    /// the message list shows is this contact): Outlook asks Graph with the account's token;
    /// Gmail fetches the photo address the People API gave (read again from the cache, never
    /// from the interface). The answer is [`Event::ContactPhoto`]; nothing else is told, even a
    /// failure. Accounts without contacts answer `None`.
    ContactPhoto { id: String },
}

/// What the interface asks of an account's worker.
#[derive(Debug)]
pub enum Command {
    /// Syncs every folder (at start, and on ↻).
    SyncAll,
    /// The user opened this folder: sync it first.
    View(String),
    /// Opens a message: from the cache, or fetched from the server.
    Open { folder: String, uid: u32 },
    /// A change made by the user.
    Apply(Change),
    /// Sends a message, then keeps a copy in the Sent folder.
    Send(Box<Outgoing>),
    /// Searches the cache. `id` comes back with the results.
    Search { id: u64, query: String },
    /// The user asked to review attachment `index` of a message (PLAN.md, section 10.1): it is
    /// decoded from the cached message and looked at ([`mailalm_safety::assess`]); the answer is
    /// [`Event::Attachment`]. Never sent by anything but the user's click.
    Attachment { folder: String, uid: u32, index: usize },
    /// Signs in again (the password was changed).
    Reconnect,
    /// The account's blocked and allowed senders, kept on the server (Gmail filters). Other
    /// accounts answer with an error.
    Senders(SenderCommand),
    /// Calendars, tasks, contacts, invitations.
    Pim(PimCommand),
    /// The account's rules: the server's and MailALM's own.
    Rules(RuleCommand),
    /// Snoozed messages and follow-ups.
    Later(LaterCommand),
    /// Searches the cache in these folders (`account:` terms decide whether this account is
    /// searched at all): the answer is [`Event::SearchResults`] with `id`. With `server`, the
    /// server is asked too, and its messages come in [`Event::ServerResults`] with `id`.
    Find { id: u64, query: String, folders: FolderScope, server: bool },
    /// Leaves the mailing list a message came from, as its `List-Unsubscribe` says (read again
    /// from the cached message, never from the interface). **Only sent after the user confirmed
    /// it**, having seen the domain (`mailalm_mime::Unsubscribe`): the one-click POST contacts a
    /// domain the sender chose. A web page is opened by the interface, not here.
    Unsubscribe { folder: String, uid: u32, how: UnsubscribeHow },
    /// Keeps the message being written in compose window `compose` as a draft on the account's
    /// server (in its Drafts folder), in place of the draft `replace` saved before (what
    /// [`Event::Draft`] gave). The answer is [`Event::Draft`] with `compose`.
    SaveDraft { compose: u64, message: Box<Outgoing>, replace: Option<String> },
    /// Deletes a draft saved before (the message was sent, or discarded): what [`Event::Draft`]
    /// gave. One already gone counts as done.
    DeleteDraft(String),
    /// A message the account's reader downloaded to show it: the worker keeps it in the cache and
    /// completes its summary. Made by the engine only (the interface can't make a
    /// [`Downloaded`]).
    Downloaded(Box<Downloaded>),
    Stop,
}

/// A message the account's reader downloaded ([`Command::Downloaded`]): its folder, its number
/// there, its id on the server (the worker keeps it only while the number still names it), its
/// source. Its `Debug` leaves the source out.
pub struct Downloaded {
    pub(crate) folder: String,
    pub(crate) uid: u32,
    pub(crate) id: String,
    pub(crate) raw: Vec<u8>,
}

impl std::fmt::Debug for Downloaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Downloaded").field("folder", &self.folder).field("uid", &self.uid).field("bytes", &self.raw.len()).finish()
    }
}

/// What is asked about an account's rules (C5). Every change ends with [`Event::Rules`].
#[derive(Debug)]
pub enum RuleCommand {
    /// Lists them: the server's (Outlook, Gmail; read again now) then MailALM's own.
    List,
    /// Saves a rule, new (no id) or changed, where it says it runs (`rule.place`). It is checked
    /// first ([`Rule::check`]); a forwarding must carry `forward_confirmed`, set by the interface
    /// when the user confirmed it.
    Save(Box<Rule>),
    /// Deletes the rule with this id, where it is.
    Delete { id: String, place: Where },
    /// The cached messages the rule would touch, in these folders (the Inbox, usually: rules act
    /// on mail arriving there): [`Event::RulePreview`] with `id`.
    Preview { id: u64, rule: Box<Rule>, folders: FolderScope },
    /// A [`RuleCommand::List`], [`RuleCommand::Save`] or [`RuleCommand::Delete`] whose outcome is
    /// told back with [`Event::RuleDone`] and this `ticket`, besides the usual [`Event::Rules`]
    /// (an MCP call waits for it).
    Tracked { ticket: u64, command: Box<RuleCommand> },
}

/// What a [`RuleCommand::Tracked`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RulesDone {
    /// The rule saved, as it is kept now (a new server rule has the server's id); `None` for a
    /// deletion or a listing.
    pub saved: Option<Rule>,
    /// The account's rules afterwards: the server's (read again now) then MailALM's own.
    pub rules: Vec<Rule>,
    /// Why the server's rules could not be read (they are missing from `rules` then).
    pub unlisted: Option<String>,
}

/// What is asked about snoozed messages and follow-ups (C2). Every change ends with
/// [`Event::Later`].
#[derive(Debug)]
pub enum LaterCommand {
    /// Lists them.
    List,
    /// Moves the message to `MailALM/Snoozed` (made on the server the first time) until `until`
    /// (UTC seconds), when it comes back to the Inbox, unread.
    Snooze { folder: String, uid: u32, until: i64 },
    /// Brings a snoozed message back to the Inbox now.
    Wake(Box<Mark>),
    /// A reminder at `by` (UTC seconds) if no answer came in the message's thread by then:
    /// [`Event::FollowUpDue`].
    FollowUp { folder: String, uid: u32, by: i64 },
    /// Forgets a follow-up (its reminder dismissed, or not wanted any more).
    Dismiss(Box<Mark>),
}

/// How to leave a mailing list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsubscribeHow {
    /// RFC 8058's one-click POST to the list's https address.
    OneClick,
    /// The message the list's `mailto:` address asks for, sent from the account.
    Mail,
}

/// What is asked about the senders an account blocks or allows on its server.
#[derive(Debug)]
pub enum SenderCommand {
    /// Lists them: the answer is [`Event::SenderRules`].
    List,
    /// Blocks this address: its messages go to Spam (or, if Gmail refuses that, to the Trash).
    Block(String),
    /// Never sends this address to Spam.
    Allow(String),
    /// Removes the rule with this id.
    Remove(String),
}

/// What a rule on the server does with a sender's messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SenderRuleKind {
    /// Sent to Spam.
    Spam,
    /// Sent to the Trash (Gmail refused Spam as a filter's action).
    Trash,
    /// Never sent to Spam.
    NeverSpam,
}

/// One rule on the server about a sender, made by MailALM (or of the same shape).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderRule {
    /// The server's id for it, to remove it.
    pub id: String,
    pub address: String,
    pub kind: SenderRuleKind,
}

/// How the account's connection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Not connected yet, or between two syncs.
    Idle,
    Connecting,
    Online,
    /// The last attempt failed (no network, server down): the cache is shown.
    Offline,
    /// The server refused the password: nothing is tried until it is changed.
    SignInRefused,
}

/// What a worker tells the interface.
#[derive(Debug)]
pub enum Event {
    Folders { account: AccountId, folders: Vec<Folder> },
    /// The folder's summaries, newest first.
    Summaries { account: AccountId, folder: String, summaries: Vec<Summary> },
    /// A message opened; `html`: its HTML version and the pictures it shows (`cid:`), when it
    /// has one, for the reading pane to show it formatted (converted, never run).
    Message { account: AccountId, folder: String, uid: u32, parsed: Box<Parsed>, html: Option<Box<HtmlBody>> },
    /// A message could not be shown (gone from the server, or offline and not in the cache).
    MessageUnavailable { account: AccountId, folder: String, uid: u32, reason: String },
    Link { account: AccountId, link: Link, detail: String },
    /// What the worker is doing ("Syncing Inbox…"); `None` when it is done.
    Activity { account: AccountId, text: Option<String> },
    /// Something failed that the user should know about.
    Error { account: AccountId, text: String },
    Sent { account: AccountId, subject: String },
    /// The message was not sent: it comes back so nothing typed is lost.
    SendFailed { account: AccountId, text: String, message: Box<Outgoing> },
    SearchResults { account: AccountId, id: u64, hits: Vec<(String, Summary)> },
    /// The senders the account blocks or allows on its server, after [`SenderCommand`]s.
    SenderRules { account: AccountId, rules: Vec<SenderRule> },
    /// An attachment the user asked to review, with what MailALM found about it; or why it could
    /// not be read.
    Attachment { account: AccountId, folder: String, uid: u32, index: usize, result: Result<Box<Reviewed>, String> },
    /// The account's calendars and their events, as the cache has them (after a sync or a change).
    Calendars { account: AccountId, calendars: Vec<Calendar>, events: Vec<CalendarEvent> },
    /// The account's task lists and their tasks, as the cache has them.
    Tasks { account: AccountId, lists: Vec<TaskList>, tasks: Vec<Task> },
    /// The account's contacts, as the cache has them.
    Contacts { account: AccountId, contacts: Vec<Contact> },
    /// A contact's photo ([`PimCommand::ContactPhoto`]): its bytes as the provider sent them
    /// (unchecked: the interface decodes them with limits), `None` when it has none, or why it
    /// could not be fetched.
    ContactPhoto { account: AccountId, id: String, result: Result<Option<Vec<u8>>, String> },
    /// Whether a Google account's sign-in gave MailALM its "Other contacts" and its
    /// organization's directory to read (the senders' pictures, the addresses offered): told at
    /// each sign-in and each new access token. An account signed in before they were asked for
    /// has neither until it signs in again.
    GoogleGrants { account: AccountId, other_contacts: bool, directory: bool },
    /// The calendar part of a message, read as an invitation ([`PimCommand::Invitation`]); or why
    /// it could not be read.
    Invitation { account: AccountId, folder: String, uid: u32, index: usize, result: Result<Box<Invitation>, String> },
    /// Something done that the user should hear of ("The answer was sent to Zoe").
    Notice { account: AccountId, text: String },
    /// The account's rules: the server's (when it could be read) then MailALM's own.
    Rules { account: AccountId, rules: Vec<Rule> },
    /// The cached messages a rule would touch ([`RuleCommand::Preview`]), newest first.
    RulePreview { account: AccountId, id: u64, hits: Vec<(String, Summary)> },
    /// The outcome of a [`RuleCommand::Tracked`]: done, or why not (the error is also told with
    /// [`Event::Error`]).
    RuleDone { account: AccountId, ticket: u64, result: Result<RulesDone, String> },
    /// The account's snoozed messages and follow-ups.
    Later { account: AccountId, snoozed: Vec<Snoozed>, follow_ups: Vec<FollowUp> },
    /// No answer came in a followed message's thread by its date: the reminder to show. It stays
    /// (and isn't given again) until [`LaterCommand::Dismiss`].
    FollowUpDue { account: AccountId, follow_up: Box<FollowUp> },
    /// What the server's search found ([`Command::Find`] with `server`), "from the server",
    /// newest first; or why it couldn't search.
    ServerResults { account: AccountId, id: u64, result: Result<Vec<(String, Summary)>, String> },
    /// A draft of compose window `compose` was saved on the server ([`Command::SaveDraft`]):
    /// what names it there (to replace or delete it later); or why it was not.
    Draft { account: AccountId, compose: u64, result: Result<String, String> },
}

/// An attachment decoded for its review, and what MailALM found about it.
#[derive(Debug)]
pub struct Reviewed {
    pub data: AttachmentData,
    pub report: Report,
}

/// What MailALM lets a message weigh before sending it, by provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeLimit {
    /// The attachments together (what the providers announce: 25 MB for Gmail and most IMAP
    /// providers).
    Attachments(usize),
    /// The whole written message (Outlook: Microsoft Graph's `sendMail` takes about 4 MB per
    /// request, and the message goes in base64, a third larger).
    Message(usize),
}

/// The attachments' limit for Gmail and IMAP accounts: 25 MB.
pub const ATTACHMENTS_LIMIT: usize = 25 * 1024 * 1024;
/// The largest written message an Outlook account sends: 3 MB, which Graph receives as 4 MB of
/// base64. Larger messages need Graph's upload sessions, not done yet: they are refused.
pub const OUTLOOK_MESSAGE_LIMIT: usize = 3 * 1000 * 1000;

impl SizeLimit {
    pub fn of(provider: Provider) -> Self {
        match provider {
            Provider::Outlook => SizeLimit::Message(OUTLOOK_MESSAGE_LIMIT),
            Provider::Gmail | Provider::Imap(_) => SizeLimit::Attachments(ATTACHMENTS_LIMIT),
        }
    }

    /// What counts against the limit for a message with this text and these attachments
    /// (estimated for a whole message), and the limit.
    pub fn measure(self, text: &str, attachments: &[OutgoingAttachment]) -> (usize, usize) {
        match self {
            SizeLimit::Attachments(limit) => (mailalm_mime::attachments_size(attachments), limit),
            SizeLimit::Message(limit) => (mailalm_mime::estimated_size(text, attachments), limit),
        }
    }
}

impl Event {
    pub fn account(&self) -> AccountId {
        match self {
            Event::Folders { account, .. }
            | Event::Summaries { account, .. }
            | Event::Message { account, .. }
            | Event::MessageUnavailable { account, .. }
            | Event::Link { account, .. }
            | Event::Activity { account, .. }
            | Event::Error { account, .. }
            | Event::Sent { account, .. }
            | Event::SendFailed { account, .. }
            | Event::SearchResults { account, .. }
            | Event::SenderRules { account, .. }
            | Event::Attachment { account, .. }
            | Event::Calendars { account, .. }
            | Event::Tasks { account, .. }
            | Event::Contacts { account, .. }
            | Event::ContactPhoto { account, .. }
            | Event::GoogleGrants { account, .. }
            | Event::Invitation { account, .. }
            | Event::Notice { account, .. }
            | Event::Rules { account, .. }
            | Event::RulePreview { account, .. }
            | Event::RuleDone { account, .. }
            | Event::Later { account, .. }
            | Event::FollowUpDue { account, .. }
            | Event::ServerResults { account, .. }
            | Event::Draft { account, .. } => *account,
        }
    }
}

/// Wakes the interface when an event is waiting.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

struct WorkerHandle {
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
    /// Closed once the worker is stopped and ended (or given up on): its cache takes no write
    /// from it after that.
    gate: CacheGate,
    /// Gmail and Outlook: what the account's reader is started with, the first time the user
    /// reads a message.
    seed: Option<reader::Seed>,
    /// The reader, once started (`None`: it could not be: the worker reads).
    reader: OnceLock<Option<Sender<reader::Read>>>,
}

impl WorkerHandle {
    /// The account's reader, started now if it isn't yet; `None` for an IMAP account, or when it
    /// could not be started.
    fn reader(&self) -> Option<&Sender<reader::Read>> {
        self.reader.get_or_init(|| self.seed.clone().and_then(reader::start)).as_ref()
    }
}

/// A worker told to stop, maybe still ending what it was doing.
struct Stopping {
    thread: Option<JoinHandle<()>>,
    gate: CacheGate,
}

/// How long a stopped worker is waited for (it ends its network call, then saves) before its
/// cache is closed to it all the same: before its account's secrets and cache are forgotten, and
/// before the worker started again in its place uses the cache.
const STOP_WAIT: Duration = Duration::from_secs(3);

impl Stopping {
    /// Waits for the worker to end, [`STOP_WAIT`] at most, then closes its cache: from then on it
    /// writes nothing, whether it ended or not.
    fn finish(self) {
        if let Some(thread) = self.thread {
            let until = Instant::now().checked_add(STOP_WAIT);
            while !thread.is_finished() && until.is_some_and(|u| Instant::now() < u) {
                std::thread::sleep(Duration::from_millis(20));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
        self.gate.close();
    }
}

/// The workers of every account.
pub struct Engine {
    base: PathBuf,
    events_tx: Sender<Event>,
    events: Receiver<Event>,
    wake: Wake,
    zones: Zones,
    workers: HashMap<AccountId, WorkerHandle>,
}

/// What a worker is started with besides its account.
pub(crate) struct Start {
    pub(crate) base: PathBuf,
    /// What closes the worker's cache when it is stopped ([`mailalm_store::Store::open_with`]).
    pub(crate) gate: CacheGate,
    pub(crate) commands: Receiver<Command>,
    pub(crate) events: Sender<Event>,
    pub(crate) wake: Wake,
    pub(crate) zones: Zones,
    /// The access token the worker signs in with, shared with the account's reader (Gmail,
    /// Outlook).
    pub(crate) access: reader::Access,
}

impl Engine {
    /// `base` is the cache's folder (one sub-folder per account); `zones`, the time zone rules
    /// events are read and written with.
    pub fn new(base: PathBuf, wake: Wake, zones: Zones) -> Self {
        let (events_tx, events) = mpsc::channel();
        // The removals of accounts' caches cut short last time (a file in use) are finished
        // before any worker starts.
        for (account, e) in mailalm_store::finish_removals(&base) {
            log::warn!("the cache of removed account {} could still not be removed: {e}", account.0);
        }
        Self { base, events_tx, events, wake, zones, workers: HashMap::new() }
    }

    /// Starts an account's worker: IMAP, Outlook (Microsoft Graph) or Gmail (its API). A worker
    /// the account had (its settings were changed) is stopped; the new one waits for it to end
    /// before it uses the cache, so that two never write it at once.
    pub fn start(&mut self, account: Account) {
        let before = self.halt(account.id);
        let (tx, rx) = mpsc::channel();
        let gate = CacheGate::new();
        let access = reader::Access::default();
        let start = Start {
            base: self.base.clone(),
            gate: gate.clone(),
            commands: rx,
            events: self.events_tx.clone(),
            wake: Arc::clone(&self.wake),
            zones: Arc::clone(&self.zones),
            access: access.clone(),
        };
        let id = account.id;
        let provider = account.provider;
        let api = match provider {
            Provider::Gmail => Some(reader::Api::Gmail),
            Provider::Outlook => Some(reader::Api::Graph),
            Provider::Imap(_) => None,
        };
        let seed = api.map(|api| reader::Seed {
            api,
            account: id,
            base: self.base.clone(),
            gate: gate.clone(),
            access,
            worker: tx.clone(),
            events: self.events_tx.clone(),
            wake: Arc::clone(&self.wake),
            zones: Arc::clone(&self.zones),
        });
        let thread = std::thread::Builder::new()
            .name(format!("mailalm-account-{}", id.0))
            .spawn(move || {
                if let Some(before) = before {
                    before.finish();
                }
                match provider {
                    Provider::Outlook => outlook::run(account, start),
                    Provider::Gmail => gmail::run(account, start),
                    _ => worker::run(account, start),
                }
            })
            .ok();
        if thread.is_none() {
            let _ = self.events_tx.send(Event::Error { account: id, text: "The account's worker could not be started.".to_owned() });
        }
        self.workers.insert(id, WorkerHandle { commands: tx, thread, gate, seed, reader: OnceLock::new() });
    }

    /// Tells an account's worker to stop: it answers what it will not do, ends what it is doing
    /// and saves, then ends. What [`Stopping::finish`] waits for.
    fn halt(&mut self, id: AccountId) -> Option<Stopping> {
        let mut w = self.workers.remove(&id)?;
        let _ = w.commands.send(Command::Stop);
        Some(Stopping { thread: w.thread.take(), gate: w.gate })
    }

    /// Stops an account's worker (it finishes what it is doing first). Not waited for here: a
    /// worker in the middle of a network call ends on its own; a worker started again for the
    /// account waits for it.
    pub fn stop(&mut self, id: AccountId) {
        drop(self.halt(id));
    }

    pub fn is_running(&self, id: AccountId) -> bool {
        self.workers.contains_key(&id)
    }

    /// Sends a command to an account's worker. `false` if the account has none. What the user
    /// reads (a message opened, an attachment reviewed, an invitation) goes to the account's
    /// reader when it has one: never behind a sync's request.
    pub fn send(&self, id: AccountId, command: Command) -> bool {
        let Some(w) = self.workers.get(&id) else { return false };
        let command = match reader::Read::of(command) {
            Ok(read) => match w.reader() {
                Some(r) => match r.send(read) {
                    Ok(()) => return true,
                    // The reader ended: the worker reads.
                    Err(mpsc::SendError(read)) => read.into_command(),
                },
                None => read.into_command(),
            },
            Err(other) => other,
        };
        w.commands.send(command).is_ok()
    }

    /// The events waiting, oldest first.
    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// Removes an account: stops its worker (waited for a few seconds, its cache closed to it
    /// after that), forgets its password or sign-in and, if asked, its cache, even if the secrets
    /// could not be forgotten. A cache that could not be removed whole is finished at the next
    /// start.
    pub fn remove(&mut self, id: AccountId, forget_cache: bool) -> Result<(), String> {
        if let Some(stopping) = self.halt(id) {
            stopping.finish();
        }
        let forgotten = secrets::forget(id);
        let erased = if forget_cache {
            mailalm_store::remove_account(&self.base, id).map_err(|e| format!("The account's cache could not be removed: {e}"))
        } else {
            Ok(())
        };
        match (forgotten, erased) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(a), Err(b)) => Err(format!("{a} {b}")),
            (Err(e), Ok(())) | (Ok(()), Err(e)) => Err(e),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        for (_, w) in self.workers.drain() {
            let _ = w.commands.send(Command::Stop);
        }
    }
}

/// Signs in once with the given settings, to check them before an account is added. Blocking:
/// run it on a thread. The error is shown to the user as it is.
pub fn test_sign_in(account: &Account, password: &str) -> Result<(), String> {
    let server = account.imap.as_ref().ok_or("The account has no IMAP server.")?;
    let session = mailalm_net::ImapSession::connect(server, account.login(), password).map_err(|e| worker::describe(&e))?;
    session.logout();
    Ok(())
}
