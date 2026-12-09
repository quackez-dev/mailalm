//! One Gmail account's worker: its cache, its Gmail API client, its queue of changes, its
//! blocked and allowed senders (PLAN.md, section 5.2).
//!
//! Gmail has labels, not folders: MailALM shows the usual system labels (Inbox, Starred, Sent,
//! Drafts, Spam, Trash), the Inbox categories (Primary, Social, Promotions, Updates, Forums), All
//! Mail (every message but Spam and Trash) and the user's labels, each as a folder. A message with
//! several labels is in several folders, with a number in each (`ids.json`, as for Outlook).
//!
//! A folder is synced by listing its message ids (newest first, at most [`MAX_LISTED`]), with
//! its unread and starred ones: what is no longer listed is gone, marks follow the lists, and only
//! messages new to the folder are read in detail (their header fields, 50 messages per batch
//! request). The mailbox's history id gates it: a folder synced at the history id Gmail still
//! reports has nothing new, and is not listed again. Between
//! two full syncs, a folder synced at an older history id is listed again only if Gmail's
//! history since then touched it; the full sync lists it whenever the mailbox moved.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use mailalm_mime::{Outgoing, Parsed, Verifier};
use mailalm_model::{Account, AccountId, Change, DMARC_RULES, Folder, FolderRole, SenderDmarc, Summary};
use mailalm_net::NetError;
use mailalm_net::gmail::{Batched, FilterAction, GmailClient, GmailMessage, History, HistoryChange, HistoryKind, LabelKind};
use mailalm_net::google::GoogleClient;
use mailalm_net::oauth::{self, Provider, Tokens};
use mailalm_store::{FolderState, Store};

use crate::ids::Ids;
use crate::local::{self, sort_newest_first};
use crate::mail_worker::wait_until_due;
use crate::pim_sync::{self, Memo};
use crate::reader::Access;
use crate::{Command, Downloaded, Event, Link, drafts, SenderCommand, SenderRule, SenderRuleKind, Start, Wake, Zones, find, later, rules, secrets, unsubscribe};

mod features;
mod pim;

/// How often the Inbox and the open folder are checked for new mail. A check with nothing new is
/// one request: the profile's history id (1 unit of Gmail's quota), the same as the folders'
/// marks. When something changed elsewhere in the mailbox (a message read on the phone, one
/// sent), one more: the history since the marks (`history.list`, 2 units), shared by both
/// folders when their marks are the same; only a folder the history touched is listed again.
/// That is at most 3 units every 30 seconds, against Gmail's 250 units per second per user.
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// How often every folder is synced.
const SYNC_ALL_EVERY: Duration = Duration::from_secs(30 * 60);
/// Messages fetched whole ahead of time (for the search): in the Inbox, in other folders; only
/// those without attachments and at most [`PREFETCH_MAX_SIZE`] bytes.
const PREFETCH_INBOX: usize = 100;
const PREFETCH_OTHER: usize = 20;
const PREFETCH_MAX_SIZE: u32 = 512 << 10;
/// The newest messages of a folder MailALM keeps.
const MAX_LISTED: usize = 5_000;
/// Messages read in detail in one sync of a folder; the rest come at the next sync.
const MAX_FETCH: usize = 1_000;
/// Messages read in detail between two saves of the folder.
const SAVE_EVERY: usize = 100;
/// Messages whose header fields one batch request reads (Gmail advises 50 at most: each still
/// counts against the quota, 5 units, against 250 per second per user).
const METADATA_BATCH: usize = 50;
/// The most DMARC results kept by message id during one catch-up ([`CatchUp`]).
const MAX_CHECKED: usize = 100_000;
/// Message details kept in memory, so a message with several labels is read once.
const MAX_DETAILS: usize = 20_000;
/// All Mail is no label: its wire name is empty, and listing it names no label.
const ALL_MAIL: &str = "All Mail";
/// The system labels shown as folders: id, name, role.
const SYSTEM: [(&str, &str, FolderRole); 11] = [
    ("INBOX", "Inbox", FolderRole::Inbox),
    ("STARRED", "Starred", FolderRole::Other),
    ("SENT", "Sent", FolderRole::Sent),
    ("DRAFT", "Drafts", FolderRole::Drafts),
    ("SPAM", "Spam", FolderRole::Junk),
    ("TRASH", "Trash", FolderRole::Trash),
    ("CATEGORY_PERSONAL", "Primary", FolderRole::Other),
    ("CATEGORY_SOCIAL", "Social", FolderRole::Other),
    ("CATEGORY_PROMOTIONS", "Promotions", FolderRole::Other),
    ("CATEGORY_UPDATES", "Updates", FolderRole::Other),
    ("CATEGORY_FORUMS", "Forums", FolderRole::Other),
];

pub fn run(account: Account, start: Start) {
    let Start { base, gate, commands, events, wake, zones, access } = start;
    let store = match Store::open_with(&base, account.id, gate) {
        Ok(s) => s,
        Err(e) => {
            let _ = events.send(Event::Error { account: account.id, text: format!("The cache of {} could not be opened: {e}", account.name) });
            wake();
            return;
        }
    };
    let mut w = Gmail {
        id: account.id,
        name: account.name.clone(),
        address: account.address.clone(),
        store,
        events,
        wake,
        zones,
        client: None,
        google: None,
        tokens: None,
        access,
        folders: Vec::new(),
        viewed: None,
        refused: false,
        stop: false,
        flushing: false,
        queued: Vec::new(),
        serving: false,
        stale: Vec::new(),
        details: HashMap::new(),
        singly: false,
        kept: Vec::new(),
        pim: Memo::default(),
        since: None,
    };
    w.show_cache();
    pim_sync::show_cache(&w);
    later::show(&w);
    w.sync_all(&commands);
    later::tick(&mut w, &commands);
    pim_sync::sync(&mut w, &commands);
    let mut last_check = Instant::now();
    let mut last_full = Instant::now();
    let mut last_pim = Instant::now();
    let mut last_later = Instant::now();
    while !w.stop {
        // The folders a message sent or a draft saved during the sync changed.
        while let Some(path) = w.stale.pop() {
            crate::mail_worker::MailWorker::refresh(&mut w, &path, &commands);
            if w.stop {
                break;
            }
        }
        if w.stop {
            break;
        }
        let cmd = match w.queued.pop() {
            Some(c) => Ok(c),
            None => {
                let timers = [(last_check, CHECK_EVERY), (last_full, SYNC_ALL_EVERY), (last_pim, pim_sync::SYNC_EVERY), (last_later, later::EVERY)];
                commands.recv_timeout(wait_until_due(Instant::now(), &timers))
            }
        };
        match cmd {
            Ok(c) => w.handle(c, &commands),
            Err(RecvTimeoutError::Timeout) => {
                if last_pim.elapsed() >= pim_sync::SYNC_EVERY {
                    last_pim = Instant::now();
                    pim_sync::sync(&mut w, &commands);
                }
                if last_full.elapsed() >= SYNC_ALL_EVERY {
                    last_full = Instant::now();
                    last_check = Instant::now();
                    w.sync_all(&commands);
                } else if last_check.elapsed() >= CHECK_EVERY {
                    last_check = Instant::now();
                    w.check_new(&commands);
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
        // No sync is under way now: what was kept in the cache during one is in its folder's
        // summaries.
        w.kept.clear();
        // Calendar and task changes made while a sync was running.
        if w.pim.dirty && !w.stop {
            pim_sync::flush(&mut w);
        }
        // Snoozed messages and follow-ups whose time came.
        if !w.stop && last_later.elapsed() >= later::EVERY {
            last_later = Instant::now();
            later::tick(&mut w, &commands);
        }
    }
    // What was asked and will not be done is answered: a message to send comes back.
    let queued = std::mem::take(&mut w.queued);
    crate::mail_worker::answer_unserved(&w, queued, &commands);
}

struct Gmail {
    id: AccountId,
    /// The account's short name (the search's `account:`).
    name: String,
    /// The account's address: the user, as a meeting's guest or organizer.
    address: String,
    store: Store,
    events: Sender<Event>,
    wake: Wake,
    zones: Zones,
    client: Option<GmailClient>,
    /// Google Calendar, Tasks and People, on the same sign-in as the mail.
    google: Option<GoogleClient>,
    tokens: Option<Tokens>,
    /// The access token, shared with the account's reader ([`crate::reader`]).
    access: Access,
    folders: Vec<Folder>,
    viewed: Option<String>,
    /// Google refused the sign-in: no new attempt until `Reconnect`.
    refused: bool,
    stop: bool,
    flushing: bool,
    queued: Vec<Command>,
    /// A sync is serving the user (`serve_waiting`, `serve_reads`): a folder to sync again waits
    /// in `stale` for the end of the sync.
    serving: bool,
    /// Folders to sync once the sync under way is over ([`crate::mail_worker::sync_after`]).
    stale: Vec<String>,
    /// The details of the messages read lately, by Gmail id: a message in several folders (the
    /// Inbox, its category, All Mail) is read once.
    details: HashMap<String, Summary>,
    /// Gmail refused a batch request, or answered one in a way MailALM can't read: header fields
    /// are read one message at a time until the next full sync.
    singly: bool,
    /// The messages kept in the cache while a sync served the user (folder, number): the sync
    /// completes their summaries again in its own copy before saving it
    /// ([`local::complete_kept`]).
    kept: Vec<(String, u32)>,
    /// The calendars' and tasks' sync (`pim_sync`).
    pim: Memo,
    /// The history read last, for the other folders with the same mark.
    since: Option<Since>,
}

/// Gmail's history from a folder's mark: the changes since `start`, read when the mailbox stood
/// at `now` (`None`: Gmail no longer has the history from there). It holds every change up to
/// `now` at least: while the mailbox stands there, it still says all there is.
struct Since {
    start: u64,
    now: u64,
    history: Option<History>,
}

/// The DMARC results read during one catch-up ([`Gmail::read_dmarc`]), by message id: a message
/// with several labels is in several folders (the Inbox, a category, All Mail, the user's
/// labels), and read once.
#[derive(Default)]
struct CatchUp {
    checked: HashMap<String, SenderDmarc>,
}

impl CatchUp {
    fn get(&self, id: &str) -> Option<SenderDmarc> {
        self.checked.get(id).copied()
    }

    fn keep(&mut self, id: &str, dmarc: SenderDmarc) {
        if dmarc != SenderDmarc::Unchecked && (self.checked.len() < MAX_CHECKED || self.checked.contains_key(id)) {
            self.checked.insert(id.to_owned(), dmarc);
        }
    }

    /// Every result a folder has now (its messages' ids from `ids`).
    fn note(&mut self, summaries: &[Summary], ids: &Ids) {
        for s in summaries {
            if let Some(id) = ids.by_uid.get(&s.uid) {
                self.keep(id, s.dmarc);
            }
        }
    }
}

/// What reading a message's header fields came to ([`Gmail::metadata_of`]).
enum Got {
    Found(GmailMessage),
    Gone,
    /// Not read this time (Gmail refused it): left for the next sync.
    Missed,
}

/// Whether a folder holds the user's own mail (Sent, Drafts): its senders' DMARC results serve
/// nothing (the sender is the user), and none is asked of Gmail for it.
fn own_mail(role: FolderRole) -> bool {
    matches!(role, FolderRole::Sent | FolderRole::Drafts)
}

/// The DMARC results of the user's own mail ([`own_mail`]), without a request: those the cache's
/// message gives, or another folder that read the same message (`catch_up`: one sent to oneself
/// is in the Inbox too); the others unknown, as the senders' pictures take any message without a
/// pass (the initials).
fn settle_own(store: &Store, path: &str, summaries: &mut [Summary], ids: &Ids, catch_up: &CatchUp) {
    local::dmarc_from_cache(store, path, summaries, &Verifier::Gmail);
    for s in summaries.iter_mut().filter(|s| s.dmarc == SenderDmarc::Unchecked) {
        s.dmarc = ids.by_uid.get(&s.uid).and_then(|id| catch_up.get(id)).unwrap_or(SenderDmarc::Unknown);
    }
}

fn set_dmarc(summaries: &mut [Summary], uid: u32, dmarc: SenderDmarc) {
    if let Some(s) = summaries.iter_mut().find(|s| s.uid == uid) {
        s.dmarc = dmarc;
    }
}

/// Whether one of the mailbox's `changes` may have touched the folder of the label `wire` (empty
/// for All Mail, which any change touches), whose cache has the messages `cached` says it has:
/// a change to a message in the cache, or with the label (on it, put on or taken off), or whose
/// labels Gmail didn't give. A message deleted for good touches only the folders that had it. A
/// change to a message's marks (`UNREAD`, `STARRED`) touches the folders it is in, so that a
/// message read elsewhere is shown read.
fn touches(changes: &[HistoryChange], wire: &str, cached: impl Fn(&str) -> bool) -> bool {
    let has = |labels: &Option<Vec<String>>| labels.as_ref().is_some_and(|l| l.iter().any(|x| x == wire));
    changes.iter().any(|c| {
        if wire.is_empty() || cached(c.message.as_str()) {
            return true;
        }
        match c.kind {
            HistoryKind::Deleted => has(&c.labels),
            HistoryKind::Added | HistoryKind::LabelsAdded | HistoryKind::LabelsRemoved => {
                c.labels.is_none() || c.changed.is_none() || has(&c.labels) || has(&c.changed)
            }
        }
    })
}

/// An error as the user reads it. Never holds a token: the network layer never puts one in.
fn describe(e: &NetError) -> String {
    if e.is_auth() { format!("Google refused the sign-in: {e}") } else { e.to_string() }
}

/// A label MailALM may take off a message that leaves its folder: the Inbox, a category, a
/// user's label. Sent, Drafts and Starred stay (a message is still sent, a draft, starred).
fn removable(wire: &str) -> bool {
    wire == "INBOX" || wire.starts_with("CATEGORY_") || (!wire.is_empty() && !SYSTEM.iter().any(|(id, _, _)| *id == wire))
}

fn is_category(wire: &str) -> bool {
    wire.starts_with("CATEGORY_")
}

/// The labels a move from the folder of label `from` to that of `to` takes off (Trash, Sent and
/// Drafts aside): the one it leaves, if MailALM may take it off; out of the Inbox too to Spam
/// ("Report spam"), and Spam's own from it. A category (Primary, Social…) is a view of the Inbox:
/// a message moved from it to another folder leaves the Inbox (its category stays, as Gmail's
/// own "Move to" does), and moved to another category changes category in the Inbox.
fn labels_taken_off<'a>(from: &'a str, from_role: FolderRole, to: &str, to_role: FolderRole) -> Vec<&'a str> {
    let mut remove: Vec<&str> = Vec::new();
    if to_role == FolderRole::Junk {
        remove.push("INBOX");
    } else if from_role == FolderRole::Junk {
        remove.push("SPAM");
    }
    let leaves = if is_category(from) && !is_category(to) {
        // Moved to the Inbox itself: nothing to take off (the move adds INBOX, there already).
        (to != "INBOX").then_some("INBOX")
    } else {
        removable(from).then_some(from)
    };
    if let Some(label) = leaves
        && !remove.contains(&label)
    {
        remove.push(label);
    }
    remove
}

/// A path not yet taken: `path`, else `path (2)`, `path (3)`…
fn unique(path: String, taken: &HashSet<String>) -> String {
    if !taken.contains(&path) {
        return path;
    }
    (2..10_000).map(|n| format!("{path} ({n})")).find(|p| !taken.contains(p)).unwrap_or(path)
}

impl Gmail {
    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
        (self.wake)();
    }

    fn activity(&self, text: Option<String>) {
        self.emit(Event::Activity { account: self.id, text });
    }

    fn link(&self, link: Link, detail: impl Into<String>) {
        self.emit(Event::Link { account: self.id, link, detail: detail.into() });
    }

    fn error(&self, text: impl Into<String>) {
        self.emit(Event::Error { account: self.id, text: text.into() });
    }

    fn show_cache(&mut self) {
        self.folders = self.store.folders();
        if self.folders.is_empty() {
            return;
        }
        self.emit(Event::Folders { account: self.id, folders: self.folders.clone() });
        for f in self.folders.clone() {
            let summaries = self.store.summaries(&f.path);
            if !summaries.is_empty() {
                self.emit(Event::Summaries { account: self.id, folder: f.path.clone(), summaries });
            }
        }
    }

    fn handle(&mut self, c: Command, commands: &Receiver<Command>) {
        match c {
            Command::SyncAll => {
                self.sync_all(commands);
                pim_sync::sync(self, commands);
            }
            Command::Pim(p) => pim_sync::handle(self, p),
            Command::View(folder) => {
                self.viewed = Some(folder.clone());
                if let Some(f) = self.folder(&folder) {
                    let history = self.history();
                    self.sync_folder(&f, history, false, commands);
                    self.activity(None);
                }
            }
            Command::Open { folder, uid } => self.open(&folder, uid),
            Command::Attachment { folder, uid, index } => self.emit(local::review(&self.store, self.id, &folder, uid, index)),
            Command::Apply(change) => self.apply(change, commands),
            Command::Send(message) => self.send_message(*message, commands),
            Command::Search { id, query } => {
                let hits = local::search(&self.store, &self.folders, &query, (self.name.as_str(), self.address.as_str()));
                self.emit(Event::SearchResults { account: self.id, id, hits });
            }
            Command::Reconnect => {
                self.refused = false;
                self.client = None;
                self.tokens = None;
                self.access.clear();
                self.sync_all(commands);
                pim_sync::sync(self, commands);
            }
            Command::Senders(c) => self.senders(c),
            Command::Rules(c) => rules::handle(self, c),
            Command::Later(c) => later::handle(self, c, commands),
            Command::Find { id, query, folders, server } => find::handle(self, id, &query, &folders, server),
            Command::Unsubscribe { folder, uid, how } => {
                if let Some(message) = unsubscribe::handle(&*self, &folder, uid, how) {
                    self.send_message(message, commands);
                }
            }
            Command::SaveDraft { compose, message, replace } => drafts::save(self, compose, &message, replace.as_deref(), commands),
            Command::DeleteDraft(draft) => drafts::delete(self, &draft, commands),
            Command::Downloaded(d) => self.keep_downloaded(*d),
            Command::Stop => self.stop = true,
        }
    }

    /// During a long sync: what the user is waiting for is done now (see the IMAP worker).
    fn serve_waiting(&mut self, commands: &Receiver<Command>) -> bool {
        let mut served = false;
        self.serving = true;
        while let Ok(c) = commands.try_recv() {
            served = true;
            match c {
                // Sent, or the draft saved or deleted, now: never minutes behind a first sync.
                Command::Send(message) => self.send_message(*message, commands),
                Command::SaveDraft { compose, message, replace } => drafts::save(self, compose, &message, replace.as_deref(), commands),
                Command::DeleteDraft(draft) => drafts::delete(self, &draft, commands),
                // A calendar or task change goes into the cache now, to the server after.
                Command::Pim(p) => {
                    if let Some(later) = pim_sync::take_local(self, p) {
                        self.queued.insert(0, Command::Pim(later));
                    }
                }
                Command::Open { folder, uid } => self.open(&folder, uid),
                Command::Downloaded(d) => self.keep_downloaded(*d),
                Command::Attachment { folder, uid, index } => self.emit(local::review(&self.store, self.id, &folder, uid, index)),
                Command::Search { id, query } => {
                    let hits = local::search(&self.store, &self.folders, &query, (self.name.as_str(), self.address.as_str()));
                    self.emit(Event::SearchResults { account: self.id, id, hits });
                }
                Command::Apply(change) => self.apply_local(change),
                Command::Stop => {
                    self.stop = true;
                    break;
                }
                other => self.queued.insert(0, other),
            }
        }
        self.serving = false;
        served
    }

    /// During the calendars' and tasks' sync: what the user waits to read is done now (a message
    /// opened, an attachment reviewed, a search, a change to mail kept in the cache); a calendar
    /// or task change waits for the sync's end, so that it never meets the sync halfway. `true`
    /// when MailALM is closing.
    fn serve_reads(&mut self, commands: &Receiver<Command>) -> bool {
        self.serving = true;
        while let Ok(c) = commands.try_recv() {
            match c {
                // Mail, not the calendar: sent, or the draft saved or deleted, now.
                Command::Send(message) => self.send_message(*message, commands),
                Command::SaveDraft { compose, message, replace } => drafts::save(self, compose, &message, replace.as_deref(), commands),
                Command::DeleteDraft(draft) => drafts::delete(self, &draft, commands),
                Command::Open { folder, uid } => self.open(&folder, uid),
                Command::Downloaded(d) => self.keep_downloaded(*d),
                // A sender's photo: a read too.
                Command::Pim(p @ crate::PimCommand::ContactPhoto { .. }) => pim_sync::handle(self, p),
                Command::Attachment { folder, uid, index } => self.emit(local::review(&self.store, self.id, &folder, uid, index)),
                Command::Search { id, query } => {
                    let hits = local::search(&self.store, &self.folders, &query, (self.name.as_str(), self.address.as_str()));
                    self.emit(Event::SearchResults { account: self.id, id, hits });
                }
                Command::Apply(change) => self.apply_local(change),
                Command::Stop => {
                    self.stop = true;
                    break;
                }
                other => self.queued.insert(0, other),
            }
        }
        self.serving = false;
        self.stop
    }

    fn folder(&self, path: &str) -> Option<Folder> {
        self.folders.iter().find(|f| f.path == path).cloned()
    }

    fn folder_with_role(&self, role: FolderRole) -> Option<Folder> {
        self.folders.iter().find(|f| f.role == role).cloned()
    }

    // ---- Signing in ----

    /// The Gmail client with a fresh access token, signing in if needed. `None` when offline or
    /// refused (already reported).
    fn connect(&mut self) -> Option<&mut GmailClient> {
        let fresh = self.tokens.as_ref().is_some_and(|t| !t.expired());
        if self.client.is_none() || !fresh {
            if self.refused {
                return None;
            }
            let Some(provider) = oauth::google() else {
                self.refused = true;
                self.link(Link::SignInRefused, "This copy of MailALM was built without Google sign-in.");
                return None;
            };
            let first = self.client.is_none();
            if first {
                self.link(Link::Connecting, "Signing in to Google…");
            }
            match self.refresh(&provider) {
                Ok(t) => {
                    if let Some(c) = self.client.as_mut() {
                        c.set_token(&t.access);
                    } else {
                        self.client = Some(GmailClient::new(&t.access));
                    }
                    match self.google.as_mut() {
                        Some(g) => g.set_token(&t.access),
                        None => self.google = Some(GoogleClient::new(&t.access)),
                    }
                    let grants = Event::GoogleGrants {
                        account: self.id,
                        other_contacts: t.granted(pim::OTHER_CONTACTS_SCOPE),
                        directory: t.granted(pim::DIRECTORY_SCOPE),
                    };
                    self.access.set(&t);
                    self.tokens = Some(t);
                    self.emit(grants);
                    if first {
                        self.link(Link::Online, "gmail.googleapis.com");
                        self.flush_pending();
                    }
                }
                Err(Refresh::Refused(text)) => {
                    self.refused = true;
                    self.client = None;
                    self.tokens = None;
                    self.access.clear();
                    self.link(Link::SignInRefused, text);
                    return None;
                }
                Err(Refresh::Offline(text)) => {
                    self.client = None;
                    self.tokens = None;
                    self.access.clear();
                    self.link(Link::Offline, text);
                    return None;
                }
            }
        }
        self.client.as_mut()
    }

    /// A new access token from the refresh token kept in the keychain. Google keeps the same
    /// refresh token; if it ever sends a new one, it replaces the old one.
    fn refresh(&self, provider: &Provider) -> Result<Tokens, Refresh> {
        let kept = match secrets::refresh_token(self.id) {
            Ok(Some(t)) => t,
            Ok(None) => return Err(Refresh::Refused("MailALM is not signed in to this account. Sign in again from the account's settings.".to_owned())),
            Err(e) => return Err(Refresh::Offline(e)),
        };
        match oauth::refresh(provider, &kept) {
            Ok(t) => {
                // Not once the worker is stopped: its account may be removed, its sign-in
                // forgotten.
                if let Some(new) = t.refresh.as_deref()
                    && new != kept
                    && let Some(Err(e)) = self.store.while_open(|| secrets::set_refresh_token(self.id, new))
                {
                    self.error(e);
                }
                Ok(t)
            }
            Err(e) if e.is_auth() => Err(Refresh::Refused(format!("{}. Sign in again from the account's settings.", describe(&e)))),
            Err(e) => Err(Refresh::Offline(describe(&e))),
        }
    }

    /// Runs one Gmail call. Refused once (the access token ran out early): signed in again and
    /// tried once more. A network error drops the client (the next call reconnects).
    fn call<T>(&mut self, mut step: impl FnMut(&mut GmailClient) -> Result<T, NetError>) -> Result<T, NetError> {
        for attempt in 0..2 {
            let Some(c) = self.connect() else { return Err(NetError::Io("offline".to_owned())) };
            match step(c) {
                Err(e) if e.is_auth() && attempt == 0 => {
                    // The token is taken for expired: the next connect asks for a new one.
                    self.tokens = None;
                }
                Err(e) => {
                    if e.is_fatal() {
                        self.client = None;
                    }
                    if e.is_auth() {
                        self.refused = true;
                        self.client = None;
                        self.link(Link::SignInRefused, format!("{}. Sign in again from the account's settings.", describe(&e)));
                    }
                    return Err(e);
                }
                ok => return ok,
            }
        }
        Err(NetError::Auth("Google refused the sign-in".to_owned()))
    }

    fn online(&self) -> bool {
        self.client.is_some()
    }

    /// The mailbox's history id now: it changes with anything that changes in the mailbox.
    /// `None` when it can't be read (every folder is then listed).
    fn history(&mut self) -> Option<u64> {
        self.call(GmailClient::profile).ok().map(|p| p.history_id)
    }

    /// Whether Gmail's history says that nothing touched `folder` from the history id `since` on,
    /// the mailbox standing at `now`: its listing can then be skipped. The history is read once
    /// for every folder with the same mark at the same `now`. Any doubt is a no: a history Gmail
    /// no longer has (too old), one cut short, an error.
    fn untouched(&mut self, folder: &Folder, since: u64, now: u64) -> bool {
        let known = self.since.as_ref().is_some_and(|s| s.start == since && s.now == now);
        if !known {
            match self.call(|c| c.history_since(since)) {
                Ok(history) => self.since = Some(Since { start: since, now, history }),
                Err(_) => return false,
            }
        }
        let Some(Since { history: Some(h), .. }) = &self.since else { return false };
        if !h.whole {
            return false;
        }
        if h.changes.is_empty() {
            return true;
        }
        let cached: HashSet<String> = self.store.ids(&folder.path).into_iter().map(|(_, id)| id).collect();
        !touches(&h.changes, &folder.wire, |id| cached.contains(id))
    }

    // ---- Sync ----

    /// The labels as MailALM's folders: the system ones it shows, All Mail, the user's.
    fn folders_of(&mut self) -> Result<Vec<Folder>, NetError> {
        let labels = self.call(GmailClient::labels)?;
        let mut out: Vec<Folder> = Vec::new();
        let mut taken: HashSet<String> = HashSet::new();
        let folder = |path: String, wire: &str, role: FolderRole| Folder { path, wire: wire.to_owned(), delimiter: Some('/'), role, total: 0, unread: 0 };
        for (id, name, role) in SYSTEM {
            // The categories are always there; the other system labels only as Gmail lists them.
            if id.starts_with("CATEGORY_") || labels.iter().any(|l| l.id == id) {
                taken.insert(name.to_owned());
                out.push(folder(name.to_owned(), id, role));
            }
        }
        taken.insert(ALL_MAIL.to_owned());
        out.push(folder(ALL_MAIL.to_owned(), "", FolderRole::Archive));
        for l in labels.iter().filter(|l| l.kind == LabelKind::User) {
            let name = l.name.trim_matches('/').trim();
            if name.is_empty() {
                continue;
            }
            let path = unique(name.to_owned(), &taken);
            taken.insert(path.clone());
            out.push(folder(path, &l.id, FolderRole::Other));
        }
        // The counts are MailALM's own, from the cache.
        for f in &mut out {
            let (total, unread) = local::counts(&self.store.summaries(&f.path));
            f.total = total;
            f.unread = unread;
        }
        mailalm_model::sort_folders(&mut out);
        Ok(out)
    }

    fn sync_all(&mut self, commands: &Receiver<Command>) {
        if self.connect().is_none() {
            return;
        }
        // Gmail's batch is tried again at each full sync.
        self.singly = false;
        let history = self.history();
        if !self.read_folder_list() {
            return;
        }

        let mut order: Vec<Folder> = self.folders.clone();
        let viewed = self.viewed.clone();
        order.sort_by_key(|f| (f.role != FolderRole::Inbox, Some(&f.path) != viewed.as_ref()));
        for f in &order {
            // A message opened meanwhile is shown before the next folder is synced.
            let _ = self.serve_waiting(commands);
            if self.stop || !self.online() && self.connect().is_none() {
                break;
            }
            self.sync_folder(f, history, true, commands);
        }
        // Once every folder is up to date: the DMARC results a cache written before MailALM read
        // them (or with older rules) lacks, folder by folder (once). A message in several
        // folders is read once; the user's own mail (Sent, Drafts) asks nothing of Gmail, and
        // comes last, to take what the other folders read.
        let mut catch_up = CatchUp::default();
        let mut dmarc_order = order.clone();
        dmarc_order.sort_by_key(|f| own_mail(f.role));
        for f in &dmarc_order {
            if self.stop || !self.online() {
                break;
            }
            let path = f.path.clone();
            let Some(mut state) = self.store.folder_state(&path) else { continue };
            if state.dmarc_read && state.dmarc_version >= DMARC_RULES {
                continue;
            }
            let mut summaries = self.store.summaries(&path);
            let mut ids = Ids::load(&self.store, &path, state.uidnext);
            // Newer rules: the unknown results are looked at again, once (kept so before reading).
            if local::dmarc_outdated(state.dmarc_version, &mut summaries) {
                self.save_folder(&path, &mut summaries, &mut ids);
                state.dmarc_version = DMARC_RULES;
                state.dmarc_read = false;
                let _ = self.store.save_folder_state(&state);
            }
            let done = if own_mail(f.role) {
                settle_own(&self.store, &path, &mut summaries, &ids, &catch_up);
                true
            } else {
                let done = self.read_dmarc(f, &mut summaries, &mut ids, &mut catch_up, commands);
                catch_up.note(&summaries, &ids);
                done
            };
            self.save_folder(&path, &mut summaries, &mut ids);
            if done {
                // Read again: a sync served meanwhile may have moved it on.
                state = self.store.folder_state(&path).unwrap_or(state);
                state.dmarc_read = true;
                let _ = self.store.save_folder_state(&state);
            }
        }
        self.activity(None);
    }

    /// Reads the labels again as folders, keeps and shows them. `false` when they couldn't be read
    /// (said).
    fn read_folder_list(&mut self) -> bool {
        self.activity(Some("Reading the labels…".to_owned()));
        let folders = match self.folders_of() {
            Ok(f) => f,
            Err(e) => {
                self.error(format!("The labels could not be read: {}", describe(&e)));
                self.activity(None);
                return false;
            }
        };
        self.folders = folders;
        let _ = self.store.save_folders(&self.folders);
        let _ = self.store.forget_folders_except(&self.folders);
        self.emit(Event::Folders { account: self.id, folders: self.folders.clone() });
        true
    }

    fn check_new(&mut self, commands: &Receiver<Command>) {
        let mut paths: Vec<String> = self.folder_with_role(FolderRole::Inbox).map(|f| f.path).into_iter().collect();
        if let Some(v) = self.viewed.clone()
            && !paths.contains(&v)
        {
            paths.push(v);
        }
        if paths.is_empty() {
            self.sync_all(commands);
            return;
        }
        let history = self.history();
        for p in paths {
            if let Some(f) = self.folder(&p) {
                self.sync_folder(&f, history, false, commands);
            }
        }
        self.activity(None);
    }

    /// Syncs one folder. `history`: the mailbox's history id read just before (`None`: unknown).
    /// `full`: the full sync, which lists the folder again whenever the mailbox moved, without
    /// asking the history first (it also mends whatever the history would have missed).
    fn sync_folder(&mut self, folder: &Folder, history: Option<u64>, full: bool, commands: &Receiver<Command>) {
        let path = folder.path.clone();
        // A folder new to the cache: its summaries are made with the current DMARC rules.
        let state = self.store.folder_state(&path).unwrap_or_else(|| FolderState { path: path.clone(), dmarc_read: true, dmarc_version: DMARC_RULES, ..FolderState::default() });
        let mark = history.map(|h| h.to_string());
        if mark.is_some() && state.delta == mark {
            // Nothing changed in the mailbox since this folder's last complete sync.
            return;
        }
        // Something changed elsewhere in the mailbox (a message read in another folder, one
        // sent): if the history says nothing touched this folder, it stays as its last complete
        // sync left it, at the new mark.
        if !full
            && let Some(now) = history
            && let Some(since) = state.delta.as_deref().and_then(|d| d.parse::<u64>().ok())
            && since < now
            && self.untouched(folder, since, now)
        {
            let _ = self.store.save_folder_state(&FolderState { delta: mark, ..state });
            return;
        }
        self.activity(Some(format!("Syncing {}…", folder.name())));
        let wire = folder.wire.clone();
        let labels: Vec<&str> = if wire.is_empty() { Vec::new() } else { vec![wire.as_str()] };
        let listed = match self.call(|c| c.list_ids(&labels, MAX_LISTED)) {
            Ok(l) => l,
            Err(e) => {
                if self.online() {
                    self.error(format!("{} could not be synced: {}", folder.name(), describe(&e)));
                }
                return;
            }
        };
        let unread_labels: Vec<&str> = labels.iter().copied().chain(["UNREAD"]).collect();
        let unread = match self.call(|c| c.list_ids(&unread_labels, MAX_LISTED)) {
            Ok(u) => u,
            Err(e) => {
                if self.online() {
                    self.error(format!("{} could not be synced: {}", folder.name(), describe(&e)));
                }
                return;
            }
        };
        let starred = if wire == "STARRED" {
            listed.clone()
        } else {
            let starred_labels: Vec<&str> = labels.iter().copied().chain(["STARRED"]).collect();
            match self.call(|c| c.list_ids(&starred_labels, MAX_LISTED)) {
                Ok(s) => s,
                Err(e) => {
                    if self.online() {
                        self.error(format!("{} could not be synced: {}", folder.name(), describe(&e)));
                    }
                    return;
                }
            }
        };
        let listed_set: HashSet<&str> = listed.iter().map(String::as_str).collect();
        let unread_set: HashSet<&str> = unread.iter().map(String::as_str).collect();
        let starred_set: HashSet<&str> = starred.iter().map(String::as_str).collect();
        // A list cut at its limit says nothing of the messages past it.
        let unread_whole = unread.len() < MAX_LISTED;
        let starred_whole = starred.len() < MAX_LISTED;

        let mut ids = Ids::load(&self.store, &path, state.uidnext);
        let mut summaries = self.store.summaries(&path);
        // Gone from the folder (or past the newest MAX_LISTED).
        let gone: Vec<u32> =
            summaries.iter().map(|s| s.uid).filter(|u| ids.by_uid.get(u).is_none_or(|id| !listed_set.contains(id.as_str()))).collect();
        if !gone.is_empty() {
            summaries.retain(|s| !gone.contains(&s.uid));
            let _ = self.store.remove_messages(&path, &gone);
        }
        // New to the folder: read in detail, newest first, unless another folder has just read
        // them. Those a waiting change takes out of the folder are not.
        let mut have: HashSet<u32> = summaries.iter().map(|s| s.uid).collect();
        for c in self.store.pending().iter().filter(|c| c.folder() == path) {
            have.extend(local::removed_by(c).iter().copied());
        }
        let new: Vec<String> = listed.iter().filter(|id| ids.by_id.get(id.as_str()).is_none_or(|u| !have.contains(u))).cloned().collect();
        let mut complete = true;
        let mut to_read: Vec<String> = Vec::new();
        for id in &new {
            match self.details.get(id.as_str()) {
                Some(known) => {
                    let mut s = known.clone();
                    s.uid = ids.number(id);
                    summaries.push(s);
                }
                None => to_read.push(id.clone()),
            }
        }
        if to_read.len() > MAX_FETCH {
            // The rest comes at the next sync.
            to_read.truncate(MAX_FETCH);
            complete = false;
        }
        let mut fetched = 0usize;
        let mut next_save = SAVE_EVERY;
        for chunk in to_read.chunks(METADATA_BATCH) {
            let (got, failed) = self.metadata_of(chunk);
            for (id, got) in chunk.iter().zip(got) {
                match got {
                    Got::Found(m) => {
                        self.remember(id, &m.summary);
                        let mut s = m.summary;
                        s.uid = ids.number(id);
                        summaries.push(s);
                    }
                    Got::Gone => {}
                    Got::Missed => complete = false,
                }
            }
            if let Some(e) = failed {
                if self.online() {
                    self.error(format!("{} could not be synced: {}", folder.name(), describe(&e)));
                }
                complete = false;
                break;
            }
            // A save after every SAVE_EVERY messages read from Gmail.
            fetched += chunk.len();
            if fetched >= next_save {
                next_save += SAVE_EVERY;
                self.activity(Some(format!("Syncing {}… {} messages", folder.name(), summaries.len())));
                self.save_folder(&path, &mut summaries, &mut ids);
            }
            // A message opened meanwhile is shown now, not after the next hundred reads.
            if self.serve_waiting(commands) {
                local::overlay_pending(&self.store, &path, &mut summaries);
            }
            if self.stop {
                complete = false;
                break;
            }
        }
        // Marks, from the lists: a message read or starred elsewhere is shown so.
        for s in &mut summaries {
            let Some(id) = ids.by_uid.get(&s.uid) else { continue };
            let is_unread = unread_set.contains(id.as_str());
            if unread_whole || is_unread {
                s.flags.seen = !is_unread;
            }
            let is_starred = starred_set.contains(id.as_str());
            if starred_whole || is_starred {
                s.flags.flagged = is_starred;
            }
        }
        self.save_folder(&path, &mut summaries, &mut ids);
        let (dmarc_read, dmarc_version) = (state.dmarc_read, state.dmarc_version);
        // The history id is kept only once the folder is whole: else the next sync goes on.
        let delta = if complete { mark } else { None };
        let _ = self.store.save_folder_state(&FolderState { path: path.clone(), uidvalidity: 1, uidnext: ids.next, delta, dmarc_read, dmarc_version, resume: None });
        self.update_counts(&path, &summaries);
        if complete {
            self.prefetch(folder, &summaries, &ids, commands);
            self.flush_pending();
            if folder.role == FolderRole::Inbox {
                rules::run_new(self, &path);
            }
        }
    }

    /// Gives the summaries made before MailALM read the DMARC result (or with older rules)
    /// theirs, newest first: from the cache when the message is in it, from another folder that
    /// read the same message (`catch_up`, `details`), else from Gmail, the header fields of
    /// [`METADATA_BATCH`] messages read again per request (Gmail's own `Authentication-Results`,
    /// as when the summary is made), what the user asks for served after every request. Whether
    /// none is left without it.
    fn read_dmarc(&mut self, folder: &Folder, summaries: &mut Vec<Summary>, ids: &mut Ids, catch_up: &mut CatchUp, commands: &Receiver<Command>) -> bool {
        let path = folder.path.clone();
        local::dmarc_from_cache(&self.store, &path, summaries, &Verifier::Gmail);
        let mut wanted: Vec<(u32, String)> = Vec::new();
        for uid in local::dmarc_unchecked(summaries) {
            let Some(id) = ids.by_uid.get(&uid).cloned() else { continue };
            let known = catch_up.get(&id).or_else(|| self.details.get(id.as_str()).map(|d| d.dmarc).filter(|d| *d != SenderDmarc::Unchecked));
            match known {
                Some(d) => set_dmarc(summaries, uid, d),
                None => wanted.push((uid, id)),
            }
        }
        let mut complete = true;
        let mut fetched = 0usize;
        let mut next_save = SAVE_EVERY;
        for (n, chunk) in wanted.chunks(METADATA_BATCH).enumerate() {
            self.activity(Some(format!("Checking the senders of {}… {} left", folder.name(), wanted.len() - n * METADATA_BATCH)));
            let chunk_ids: Vec<String> = chunk.iter().map(|(_, id)| id.clone()).collect();
            let (got, failed) = self.metadata_of(&chunk_ids);
            for ((uid, id), got) in chunk.iter().zip(got) {
                let dmarc = match got {
                    Got::Found(m) => {
                        self.remember(id, &m.summary);
                        m.summary.dmarc
                    }
                    // Gone: it leaves the folder at the next sync.
                    Got::Gone => SenderDmarc::Unknown,
                    // Left without it: looked at again at the next sync.
                    Got::Missed => {
                        complete = false;
                        continue;
                    }
                };
                set_dmarc(summaries, *uid, dmarc);
                catch_up.keep(id, dmarc);
            }
            if failed.is_some() {
                return false;
            }
            fetched += chunk.len();
            if fetched >= next_save {
                next_save += SAVE_EVERY;
                self.save_folder(&path, summaries, ids);
            }
            if self.serve_waiting(commands) {
                local::overlay_pending(&self.store, &path, summaries);
            }
            if self.stop {
                return false;
            }
        }
        complete
    }

    /// Reads the header fields of these messages (at most [`METADATA_BATCH`]): several in one
    /// batch request, else (one message, or Gmail refused a batch: `singly`) one by one.
    /// A message Gmail turned away in the batch is asked again alone, with the waits a single
    /// request makes. What each came to, in order, as far as it got; and the error that stopped
    /// it (offline, the sign-in refused, a request failing), if one did.
    fn metadata_of(&mut self, wanted: &[String]) -> (Vec<Got>, Option<NetError>) {
        let mut answers: Vec<Batched> = Vec::new();
        if wanted.len() > 1 && !self.singly {
            match self.call(|c| c.metadata_batch(wanted)) {
                Ok(a) => answers = a,
                // Gmail refused the batch, or answered it in a way MailALM can't read: one by
                // one until the next full sync.
                Err(e @ (NetError::Server(_) | NetError::Protocol(_) | NetError::TooLarge(_))) => {
                    log::warn!("Gmail's batch request failed ({e}): messages are read one by one");
                    self.singly = true;
                }
                Err(e) => return (Vec::new(), Some(e)),
            }
        }
        let mut answers = answers.into_iter();
        let mut out = Vec::with_capacity(wanted.len());
        for id in wanted {
            let got = match answers.next() {
                Some(Batched::Found(m)) => Got::Found(m),
                Some(Batched::Gone) => Got::Gone,
                Some(Batched::Failed(why)) => {
                    log::debug!("Gmail didn't give a message's header fields: {why}");
                    Got::Missed
                }
                Some(Batched::Busy) | None => match self.call(|c| c.metadata(id)) {
                    Ok(Some(m)) => Got::Found(m),
                    Ok(None) => Got::Gone,
                    Err(e) => return (out, Some(e)),
                },
            };
            out.push(got);
        }
        (out, None)
    }

    /// Keeps a message's details for the other folders it is in.
    fn remember(&mut self, id: &str, summary: &Summary) {
        if self.details.len() >= MAX_DETAILS {
            self.details.clear();
        }
        self.details.insert(id.to_owned(), summary.clone());
    }

    /// Saves and shows a folder's messages, with the changes still waiting for the server. The
    /// numbers kept are those of the messages shown and of the changes waiting (which need them).
    fn save_folder(&self, path: &str, summaries: &mut Vec<Summary>, ids: &mut Ids) {
        local::overlay_pending(&self.store, path, summaries);
        // A message kept in the cache meanwhile (opened): its summary completed in this copy too.
        local::complete_kept(&self.store, path, summaries, &self.kept, &Verifier::Gmail);
        sort_newest_first(summaries);
        let mut keep: HashSet<u32> = summaries.iter().map(|s| s.uid).collect();
        for c in self.store.pending().iter().filter(|c| c.folder() == path) {
            keep.extend(local::removed_by(c).iter().copied());
        }
        let unused: Vec<u32> = ids.by_uid.keys().copied().filter(|u| !keep.contains(u)).collect();
        for u in unused {
            ids.forget(u);
        }
        let _ = self.store.save_ids(path, &ids.pairs());
        let _ = self.store.save_summaries(path, summaries);
        self.emit(Event::Summaries { account: self.id, folder: path.to_owned(), summaries: summaries.clone() });
    }

    /// Fetches the newest messages whole, for the search (and a longer preview).
    fn prefetch(&mut self, folder: &Folder, summaries: &[Summary], ids: &Ids, commands: &Receiver<Command>) {
        let path = folder.path.clone();
        let limit = if folder.role == FolderRole::Inbox { PREFETCH_INBOX } else { PREFETCH_OTHER };
        let wanted: Vec<(u32, String)> = summaries
            .iter()
            .take(limit)
            .filter(|s| !s.has_attachments && s.size <= PREFETCH_MAX_SIZE && !self.store.has_message(&path, s.uid))
            .filter_map(|s| ids.by_uid.get(&s.uid).map(|id| (s.uid, id.clone())))
            .collect();
        for (uid, id) in wanted {
            match self.call(|c| c.download(&id)) {
                Ok(Some(raw)) => {
                    if let Some(parsed) = mailalm_mime::parse(&raw) {
                        let _ = self.store.save_message(&path, uid, &raw, &parsed.text);
                    }
                }
                Ok(None) => {}
                Err(_) => break,
            }
            let _ = self.serve_waiting(commands);
            if self.stop || !self.online() {
                break;
            }
        }
    }

    fn update_counts(&mut self, path: &str, summaries: &[Summary]) {
        let (total, unread) = local::counts(summaries);
        if let Some(f) = self.folders.iter_mut().find(|f| f.path == path)
            && (f.total != total || f.unread != unread)
        {
            f.total = total;
            f.unread = unread;
            let _ = self.store.save_folders(&self.folders);
            self.emit(Event::Folders { account: self.id, folders: self.folders.clone() });
        }
    }

    /// The server's id of a message of the cache.
    fn id_of(&self, path: &str, uid: u32) -> Option<String> {
        self.store.ids(path).into_iter().find(|(u, _)| *u == uid).map(|(_, id)| id)
    }

    // ---- Reading ----

    /// Opens a message when the account's reader ([`crate::reader`]) can't: no token yet, or one
    /// Google refused (signed in again here), or no reader.
    fn open(&mut self, path: &str, uid: u32) {
        let unavailable = |w: &Self, reason: String| {
            w.emit(Event::MessageUnavailable { account: w.id, folder: path.to_owned(), uid, reason });
        };
        let (raw, downloaded) = match self.store.message(path, uid) {
            Some(raw) => (raw, None),
            None => {
                let Some(id) = self.id_of(path, uid) else {
                    unavailable(self, "This message is no longer in the folder.".to_owned());
                    return;
                };
                match self.call(|c| c.download(&id)) {
                    Ok(Some(raw)) => (raw, Some(id)),
                    Ok(None) => {
                        unavailable(self, "This message is no longer on the server.".to_owned());
                        return;
                    }
                    Err(e) => {
                        let reason = if self.online() {
                            describe(&e)
                        } else {
                            format!("This message is not in the cache, and the server cannot be reached: {}", describe(&e))
                        };
                        unavailable(self, reason);
                        return;
                    }
                }
            }
        };
        let Some(parsed) = mailalm_mime::parse(&raw) else {
            unavailable(self, "This message could not be read.".to_owned());
            return;
        };
        if let Some(id) = downloaded {
            self.keep(path, uid, &id, &raw, &parsed);
        }
        self.emit(Event::Message { account: self.id, folder: path.to_owned(), uid, parsed: Box::new(parsed), html: drafts::html_of(&raw) });
    }

    /// Keeps a message downloaded to be shown in the cache and completes its summary
    /// ([`local::keep_message`]); during a sync, noted for the sync's own copy of the folder.
    fn keep(&mut self, path: &str, uid: u32, id: &str, raw: &[u8], parsed: &Parsed) {
        if let Some(summaries) = local::keep_message(&self.store, path, uid, id, raw, parsed, &Verifier::Gmail) {
            if self.serving {
                self.kept.push((path.to_owned(), uid));
            }
            self.emit(Event::Summaries { account: self.id, folder: path.to_owned(), summaries });
        }
    }

    /// A message the account's reader downloaded and showed ([`Command::Downloaded`]): kept as
    /// one the worker downloaded.
    fn keep_downloaded(&mut self, d: Downloaded) {
        if let Some(parsed) = mailalm_mime::parse(&d.raw) {
            self.keep(&d.folder, d.uid, &d.id, &d.raw, &parsed);
        }
    }

    // ---- Changes ----

    fn apply(&mut self, change: Change, commands: &Receiver<Command>) {
        let moved = self.moved_to(&change);
        self.apply_local(change);
        if self.connect().is_some() {
            self.flush_pending();
            if let Some(f) = moved.and_then(|to| self.folder(&to)) {
                let history = self.history();
                self.sync_folder(&f, history, false, commands);
            }
            self.activity(None);
        }
    }

    /// The folder a change puts messages in, to sync it after.
    fn moved_to(&self, change: &Change) -> Option<String> {
        match change {
            Change::Move { to, .. } => Some(to.clone()),
            Change::MarkJunk { junk, .. } => self.folder_with_role(if *junk { FolderRole::Junk } else { FolderRole::Inbox }).map(|f| f.path),
            Change::Delete { .. } => self.folder_with_role(FolderRole::Trash).map(|f| f.path),
            _ => None,
        }
    }

    /// Makes the change in the cache now and queues it for the server. The ids of messages taken
    /// out of the folder are kept until the server has the change (it needs them).
    fn apply_local(&mut self, change: Change) {
        let path = change.folder().to_owned();
        let mut summaries = self.store.summaries(&path);
        rules::note_returned(&self.store, self.folder_with_role(FolderRole::Inbox).as_ref(), &change, &summaries);
        local::apply_to(&mut summaries, &change);
        let gone = local::removed_by(&change);
        if !gone.is_empty() {
            let _ = self.store.remove_messages(&path, gone);
        }
        let _ = self.store.save_summaries(&path, &summaries);
        self.update_counts(&path, &summaries);
        self.emit(Event::Summaries { account: self.id, folder: path, summaries });

        if let Err(e) = self.store.push_pending(change) {
            self.error(format!("The change could not be kept for the server: {e}"));
        }
    }

    fn flush_pending(&mut self) {
        if self.flushing || self.store.pending().is_empty() {
            return;
        }
        self.flushing = true;
        self.flush_pending_now();
        self.flushing = false;
    }

    /// Sends the waiting changes, in order. A change Gmail refuses is dropped (and said); a
    /// network failure keeps it and the rest for next time.
    fn flush_pending_now(&mut self) {
        let mut pending = self.store.pending_entries();
        while let Some(entry) = pending.first().cloned() {
            let path = entry.change.folder().to_owned();
            // Made before the folder's messages were numbered again: its numbers name others now.
            if !local::same_numbering(&self.store, &entry) {
                self.emit(Event::Notice { account: self.id, text: local::renumbered(&path) });
                pending.remove(0);
                let _ = self.store.save_pending(&pending);
                continue;
            }
            let change = entry.change;
            let all = self.store.ids(&path);
            let uids: &[u32] = match &change {
                Change::SetSeen { uids, .. } | Change::SetFlagged { uids, .. } | Change::Move { uids, .. } | Change::Delete { uids, .. } | Change::MarkJunk { uids, .. } => {
                    uids
                }
            };
            let ids: Vec<String> = all.iter().filter(|(u, _)| uids.contains(u)).map(|(_, id)| id.clone()).collect();
            // Messages the server no longer has: nothing to send.
            let result = if ids.is_empty() { Ok(()) } else { self.send_change(&change, &ids) };
            match result {
                Ok(()) => {
                    pending.remove(0);
                    if !local::removed_by(&change).is_empty() {
                        let kept: Vec<(u32, String)> = self.store.ids(&path).into_iter().filter(|(u, _)| !uids.contains(u)).collect();
                        let _ = self.store.save_ids(&path, &kept);
                    }
                }
                Err(e) if self.online() || matches!(e, NetError::Invalid(_)) => {
                    self.error(format!("Gmail refused a change in {path}: {}", describe(&e)));
                    pending.remove(0);
                    // The cache shows the change made: the folder is listed again at its next
                    // sync, even if nothing else changed in the mailbox.
                    local::relist(&self.store, &path);
                }
                Err(_) => break,
            }
            let _ = self.store.save_pending(&pending);
        }
    }

    /// One change as Gmail's labels have it.
    fn send_change(&mut self, change: &Change, ids: &[String]) -> Result<(), NetError> {
        match change {
            Change::SetSeen { seen: true, .. } => self.call(|c| c.modify(ids, &[], &["UNREAD"])),
            Change::SetSeen { seen: false, .. } => self.call(|c| c.modify(ids, &["UNREAD"], &[])),
            Change::SetFlagged { flagged: true, .. } => self.call(|c| c.modify(ids, &["STARRED"], &[])),
            Change::SetFlagged { flagged: false, .. } => self.call(|c| c.modify(ids, &[], &["STARRED"])),
            // Reported as spam: Gmail's own "Report spam" is the SPAM label.
            Change::MarkJunk { junk: true, .. } => self.call(|c| c.modify(ids, &["SPAM"], &["INBOX"])),
            Change::MarkJunk { junk: false, .. } => self.call(|c| c.modify(ids, &["INBOX"], &["SPAM"])),
            // MailALM may not delete Gmail messages for good (it asks only for gmail.modify): to
            // the Trash, which Gmail empties after 30 days.
            Change::Delete { .. } => self.call(|c| c.trash(ids)),
            Change::Move { folder, to, .. } => {
                let from = self.folder(folder).ok_or_else(|| NetError::Invalid(format!("the folder {folder} no longer exists")))?;
                let to = self.folder(to).ok_or_else(|| NetError::Invalid(format!("the folder {to} no longer exists")))?;
                self.move_between(&from, &to, ids)
            }
        }
    }

    /// A move from one folder to another: labels added and taken off.
    fn move_between(&mut self, from: &Folder, to: &Folder, ids: &[String]) -> Result<(), NetError> {
        if to.role == FolderRole::Trash {
            return self.call(|c| c.trash(ids));
        }
        if matches!(to.wire.as_str(), "SENT" | "DRAFT") {
            return Err(NetError::Invalid(format!("Gmail cannot put a message in {}", to.name())));
        }
        let add: Vec<&str> = if to.wire.is_empty() { Vec::new() } else { vec![to.wire.as_str()] };
        if from.role == FolderRole::Trash {
            self.call(|c| c.untrash(ids))?;
            return if add.is_empty() { Ok(()) } else { self.call(|c| c.modify(ids, &add, &[])) };
        }
        let remove = labels_taken_off(&from.wire, from.role, &to.wire, to.role);
        if add.is_empty() && remove.is_empty() {
            return Ok(());
        }
        self.call(|c| c.modify(ids, &add, &remove))
    }

    // ---- Senders ----

    /// Blocks, allows or forgets a sender with a Gmail filter, then lists MailALM's filters.
    fn senders(&mut self, command: SenderCommand) {
        if self.connect().is_none() {
            self.error("Gmail cannot be reached: the blocked senders can be changed once MailALM is online.");
            return;
        }
        let done = match command {
            SenderCommand::List => Ok(()),
            SenderCommand::Block(address) => self.set_sender(&address, true),
            SenderCommand::Allow(address) => self.set_sender(&address, false),
            SenderCommand::Remove(id) => self.call(|c| c.delete_filter(&id)).map_err(|e| format!("The rule could not be removed: {}", describe(&e))),
        };
        if let Err(e) = done {
            self.error(e);
        }
        match self.call(GmailClient::filters) {
            Ok(filters) => {
                let rules = filters
                    .into_iter()
                    .map(|f| SenderRule {
                        id: f.id,
                        address: f.from,
                        kind: match f.action {
                            FilterAction::Spam => SenderRuleKind::Spam,
                            FilterAction::Trash => SenderRuleKind::Trash,
                            FilterAction::NeverSpam => SenderRuleKind::NeverSpam,
                        },
                    })
                    .collect();
                self.emit(Event::SenderRules { account: self.id, rules });
            }
            Err(e) => self.error(format!("Gmail's filters could not be read: {}", describe(&e))),
        }
    }

    /// One filter for the address: to Spam (else to the Trash, if Gmail refuses Spam as a
    /// filter's action) when blocking, never to Spam when allowing. MailALM's filters for the
    /// same address that say otherwise are removed; one that already says so is kept.
    fn set_sender(&mut self, address: &str, block: bool) -> Result<(), String> {
        let address = address.trim().to_owned();
        let existing = self.call(GmailClient::filters).map_err(|e| format!("Gmail's filters could not be read: {}", describe(&e)))?;
        let same: Vec<_> = existing.into_iter().filter(|f| f.from.eq_ignore_ascii_case(&address)).collect();
        let wanted = |a: FilterAction| if block { a != FilterAction::NeverSpam } else { a == FilterAction::NeverSpam };
        let already = same.iter().any(|f| wanted(f.action));
        for f in same.iter().filter(|f| !wanted(f.action)) {
            self.call(|c| c.delete_filter(&f.id)).map_err(|e| format!("The rule for {address} could not be changed: {}", describe(&e)))?;
        }
        if already {
            return Ok(());
        }
        if !block {
            return self.call(|c| c.create_filter(&address, FilterAction::NeverSpam)).map(drop).map_err(|e| format!("{address} could not be allowed: {}", describe(&e)));
        }
        match self.call(|c| c.create_filter(&address, FilterAction::Spam)) {
            Ok(_) => Ok(()),
            // Gmail refused Spam as the filter's action (PLAN.md, Q6): to the Trash instead.
            Err(NetError::Server(_)) => {
                self.call(|c| c.create_filter(&address, FilterAction::Trash)).map(drop).map_err(|e| format!("{address} could not be blocked: {}", describe(&e)))
            }
            Err(e) => Err(format!("{address} could not be blocked: {}", describe(&e))),
        }
    }

    // ---- Sending ----

    fn send_message(&mut self, message: Outgoing, commands: &Receiver<Command>) {
        // Gmail takes the recipients from the headers: Bcc is written (and removed by Gmail).
        let (raw, _id) = match mailalm_mime::build_for_api(&message) {
            Ok(r) => r,
            Err(e) => {
                self.emit(Event::SendFailed { account: self.id, text: e, message: Box::new(message) });
                return;
            }
        };
        self.activity(Some(format!("Sending \"{}\"…", message.subject)));
        if let Err(e) = self.call(|c| c.send_mime(&raw)) {
            self.activity(None);
            let text = format!("The message was not sent: {}", describe(&e));
            self.emit(Event::SendFailed { account: self.id, text, message: Box::new(message) });
            return;
        }
        self.emit(Event::Sent { account: self.id, subject: message.subject.clone() });
        // Gmail keeps the copy in Sent itself.
        if let Some(sent) = self.folder_with_role(FolderRole::Sent) {
            crate::mail_worker::MailWorker::refresh(self, &sent.path, commands);
        }
        self.activity(None);
    }
}

enum Refresh {
    /// Google refused: sign in again.
    Refused(String),
    /// No network, or Google busy: tried again later.
    Offline(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_taken_off_a_message_that_leaves() {
        assert!(removable("INBOX"));
        assert!(removable("CATEGORY_PROMOTIONS"));
        assert!(removable("Label_12"));
        assert!(!removable("SENT"));
        assert!(!removable("DRAFT"));
        assert!(!removable("STARRED"));
        assert!(!removable(""));
    }

    /// Moved or snoozed from a category, a message leaves the Inbox; between categories, it only
    /// changes category.
    #[test]
    fn a_move_from_a_category_leaves_the_inbox() {
        use FolderRole::{Archive, Inbox, Junk, Other};
        let off = |from: &str, from_role, to: &str, to_role| labels_taken_off(from, from_role, to, to_role).join(",");
        assert_eq!(off("CATEGORY_SOCIAL", Other, "Label_7", Other), "INBOX");
        assert_eq!(off("CATEGORY_SOCIAL", Other, "", Archive), "INBOX");
        assert_eq!(off("CATEGORY_SOCIAL", Other, "CATEGORY_UPDATES", Other), "CATEGORY_SOCIAL");
        assert_eq!(off("CATEGORY_SOCIAL", Other, "INBOX", Inbox), "");
        assert_eq!(off("CATEGORY_SOCIAL", Other, "SPAM", Junk), "INBOX");
        assert_eq!(off("INBOX", Inbox, "Label_7", Other), "INBOX");
        assert_eq!(off("Label_7", Other, "INBOX", Inbox), "Label_7");
        assert_eq!(off("SPAM", Junk, "INBOX", Inbox), "SPAM");
        assert_eq!(off("STARRED", Other, "Label_7", Other), "");
    }

    /// A quick check lists a folder again only when the history since its mark touched it.
    #[test]
    fn history_touches_only_the_folders_it_names() {
        let change = |kind, message: &str, labels: Option<&[&str]>, changed: Option<&[&str]>| HistoryChange {
            kind,
            message: message.into(),
            labels: labels.map(|l| l.iter().map(|s| s.to_string()).collect()),
            changed: changed.map(|l| l.iter().map(|s| s.to_string()).collect()),
        };
        let none = |_: &str| false;
        assert!(!touches(&[], "INBOX", none));
        assert!(!touches(&[], "", none));
        // A message sent: Sent and All Mail, not the Inbox.
        let sent = [change(HistoryKind::Added, "m1", Some(&["SENT"]), Some(&[]))];
        assert!(touches(&sent, "SENT", none) && touches(&sent, "", none));
        assert!(!touches(&sent, "INBOX", none));
        // New mail: the Inbox and its category, not another label.
        let new = [change(HistoryKind::Added, "m2", Some(&["INBOX", "UNREAD", "CATEGORY_PERSONAL"]), Some(&[]))];
        assert!(touches(&new, "INBOX", none) && touches(&new, "CATEGORY_PERSONAL", none));
        assert!(!touches(&new, "Label_1", none));
        // Read on the phone: the folders the message is in show it read.
        let read = [change(HistoryKind::LabelsRemoved, "m3", Some(&["INBOX"]), Some(&["UNREAD"]))];
        assert!(touches(&read, "INBOX", none));
        assert!(!touches(&read, "STARRED", none));
        // Its labels not given as they were: the cache says where it is.
        let read_bare = [change(HistoryKind::LabelsRemoved, "m3", Some(&[]), Some(&["UNREAD"]))];
        assert!(touches(&read_bare, "INBOX", |id| id == "m3"));
        assert!(!touches(&read_bare, "INBOX", none));
        // Archived, starred: the label put on or taken off.
        let archived = [change(HistoryKind::LabelsRemoved, "m4", Some(&["UNREAD"]), Some(&["INBOX"]))];
        assert!(touches(&archived, "INBOX", none));
        let starred = [change(HistoryKind::LabelsAdded, "m4", Some(&["UNREAD"]), Some(&["STARRED"]))];
        assert!(touches(&starred, "STARRED", none) && !touches(&starred, "INBOX", none));
        // Labels Gmail didn't give: any folder may be touched.
        let unknown = [change(HistoryKind::LabelsAdded, "m5", None, Some(&["STARRED"]))];
        assert!(touches(&unknown, "INBOX", none));
        let unknown_changed = [change(HistoryKind::LabelsRemoved, "m5", Some(&["Label_2"]), None)];
        assert!(touches(&unknown_changed, "INBOX", none));
        // Deleted for good: only the folders that had it.
        let deleted = [change(HistoryKind::Deleted, "m6", None, Some(&[]))];
        assert!(!touches(&deleted, "INBOX", none));
        assert!(touches(&deleted, "INBOX", |id| id == "m6") && touches(&deleted, "", none));
        // One change among others is enough.
        let both = [sent[0].clone(), new[0].clone()];
        assert!(touches(&both, "INBOX", none));
    }

    /// The user's own mail asks nothing of Gmail: what the cache's message or another folder gave
    /// is taken, the rest is unknown. A result is kept once per message, never one not read.
    #[test]
    fn own_mail_is_settled_without_a_request() {
        assert!(own_mail(FolderRole::Sent) && own_mail(FolderRole::Drafts));
        assert!(!own_mail(FolderRole::Inbox) && !own_mail(FolderRole::Archive) && !own_mail(FolderRole::Junk) && !own_mail(FolderRole::Other));
        let dir = std::env::temp_dir().join(format!("mailalm-gmail-own-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir, AccountId(3)).expect("store");
        let raw = b"Authentication-Results: mx.google.com; dmarc=pass header.from=example.com\r\nFrom: zoe@example.com\r\nSubject: hi\r\n\r\nbody\r\n";
        store.save_message("Sent", 1, raw, "body").expect("message");
        store.save_ids("Sent", &[(1, "a1".into()), (2, "a2".into()), (3, "a3".into())]).expect("ids");
        let ids = Ids::load(&store, "Sent", 4);
        let mut summaries: Vec<Summary> = (1..=3).map(|uid| Summary { uid, ..Summary::default() }).collect();
        let mut catch_up = CatchUp::default();
        catch_up.keep("a2", SenderDmarc::Failed);
        catch_up.keep("a3", SenderDmarc::Unchecked);
        assert_eq!(catch_up.get("a3"), None, "nothing read: nothing kept");
        settle_own(&store, "Sent", &mut summaries, &ids, &catch_up);
        let got: Vec<SenderDmarc> = summaries.iter().map(|s| s.dmarc).collect();
        assert_eq!(got, [SenderDmarc::Passed, SenderDmarc::Failed, SenderDmarc::Unknown]);
        // A folder's results go to the catch-up, for the folders after it.
        let mut next = CatchUp::default();
        next.note(&summaries, &ids);
        assert_eq!((next.get("a1"), next.get("a2"), next.get("a9")), (Some(SenderDmarc::Passed), Some(SenderDmarc::Failed), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_names_stay_unique() {
        let taken: HashSet<String> = ["Social".to_owned(), "Social (2)".to_owned()].into_iter().collect();
        assert_eq!(unique("Social".to_owned(), &taken), "Social (3)");
        assert_eq!(unique("Work".to_owned(), &taken), "Work");
    }
}
