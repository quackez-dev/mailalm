//! One Outlook account's worker (Hotmail, Outlook.com): its cache, its Microsoft Graph client, its
//! queue of changes (PLAN.md, section 5.1).
//!
//! Graph names messages by long ids; the interface and the cache by small numbers. Each folder
//! keeps the pairs (`ids.json`), and gives the next number from `FolderState::uidnext`. Ids are
//! Graph's immutable ones: a message keeps its id when it moves.
//!
//! A folder is synced with Graph's delta query: the first pass lists every message, later passes
//! only what changed since, from the delta link kept in the folder's state.

use std::collections::HashSet;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use mailalm_mime::{Outgoing, Parsed, Verifier};
use mailalm_model::{Account, AccountId, Change, DMARC_RULES, Folder, FolderRole, Summary};
use mailalm_net::NetError;
use mailalm_net::graph::{DeltaNext, GraphClient};
use mailalm_net::oauth::{self, Provider, Tokens};
use mailalm_store::{FolderState, Resume, Store};

use crate::ids::Ids;
use crate::local::{self, sort_newest_first};
use crate::mail_worker::wait_until_due;
use crate::pim_sync::{self, Memo};
use crate::reader::Access;
use crate::{Command, Downloaded, Event, Link, drafts, Start, Wake, Zones, find, later, rules, secrets, unsubscribe};

mod features;
mod pim;

/// How often the Inbox and the open folder are checked for new mail. A check with nothing new is
/// one delta request per folder (its kept delta link, answered with no change and a new link):
/// nothing is written to the cache nor shown. Two or so requests every 30 seconds are far below
/// Graph's throttling for Outlook (about 10,000 requests per 10 minutes per mailbox).
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// How often every folder is synced.
const SYNC_ALL_EVERY: Duration = Duration::from_secs(30 * 60);
/// Messages fetched whole ahead of time (for the search): in the Inbox, in other folders. Graph
/// lists no sizes: messages with attachments wait until they are opened.
const PREFETCH_INBOX: usize = 100;
const PREFETCH_OTHER: usize = 20;
/// Delta pages between two saves of a folder being synced for the first time.
const SAVE_EVERY_PAGES: usize = 10;
/// The most delta pages one sync of a folder reads (200 messages each).
const MAX_PAGES: usize = 2_000;
/// Messages read whole after a sync because the cache has them only in part (`repair`).
const MAX_REPAIR: usize = 200;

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
    let mut w = Outlook {
        id: account.id,
        name: account.name.clone(),
        address: account.address.clone(),
        store,
        events,
        wake,
        zones,
        client: None,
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
        kept: Vec::new(),
        pim: Memo::default(),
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

struct Outlook {
    id: AccountId,
    /// The account's short name (the search's `account:`).
    name: String,
    /// The account's address: the user, as a meeting's guest or organizer.
    address: String,
    store: Store,
    events: Sender<Event>,
    wake: Wake,
    zones: Zones,
    client: Option<GraphClient>,
    tokens: Option<Tokens>,
    /// The access token, shared with the account's reader ([`crate::reader`]).
    access: Access,
    folders: Vec<Folder>,
    viewed: Option<String>,
    /// Microsoft refused the sign-in: no new attempt until `Reconnect`.
    refused: bool,
    stop: bool,
    flushing: bool,
    queued: Vec<Command>,
    /// A sync is serving the user (`serve_waiting`, `serve_reads`): a folder to sync again waits
    /// in `stale` for the end of the sync.
    serving: bool,
    /// Folders to sync once the sync under way is over ([`crate::mail_worker::sync_after`]).
    stale: Vec<String>,
    /// The messages kept in the cache while a sync served the user (folder, number): the sync
    /// completes their summaries again in its own copy before saving it
    /// ([`local::complete_kept`]).
    kept: Vec<(String, u32)>,
    /// The calendars' and tasks' sync (`pim_sync`).
    pim: Memo,
}

/// An error as the user reads it. Never holds a token: the network layer never puts one in.
pub(crate) fn describe(e: &NetError) -> String {
    if e.is_auth() { format!("Microsoft refused the sign-in: {e}") } else { e.to_string() }
}

impl Outlook {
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
                    self.sync_folder(&f, commands);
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
            Command::Senders(_) => self.error("Microsoft's API cannot change Outlook.com's blocked senders: block a sender in Outlook.com's settings (Mail, Junk email)."),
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

    /// The Graph client with a fresh access token, signing in if needed. `None` when offline or
    /// refused (already reported).
    fn connect(&mut self) -> Option<&mut GraphClient> {
        let fresh = self.tokens.as_ref().is_some_and(|t| !t.expired());
        if self.client.is_none() || !fresh {
            if self.refused {
                return None;
            }
            let Some(provider) = oauth::microsoft() else {
                self.refused = true;
                self.link(Link::SignInRefused, "This copy of MailALM was built without Microsoft sign-in.");
                return None;
            };
            let first = self.client.is_none();
            if first {
                self.link(Link::Connecting, "Signing in to Microsoft…");
            }
            match self.refresh(&provider) {
                Ok(t) => {
                    if let Some(c) = self.client.as_mut() {
                        c.set_token(&t.access);
                    } else {
                        self.client = Some(GraphClient::new(&t.access));
                    }
                    self.access.set(&t);
                    self.tokens = Some(t);
                    if first {
                        self.link(Link::Online, "graph.microsoft.com");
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

    /// A new access token from the refresh token kept in the keychain. Microsoft may hand out a
    /// new refresh token at the same time: it replaces the old one.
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

    /// Runs one Graph call. Refused once (the access token ran out early): signed in again and
    /// tried once more. A network error drops the client (the next call reconnects).
    fn call<T>(&mut self, mut step: impl FnMut(&mut GraphClient) -> Result<T, NetError>) -> Result<T, NetError> {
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
        Err(NetError::Auth("Microsoft refused the sign-in".to_owned()))
    }

    fn online(&self) -> bool {
        self.client.is_some()
    }

    // ---- Sync ----

    fn sync_all(&mut self, commands: &Receiver<Command>) {
        if !self.read_folder_list() {
            return;
        }
        let mut order: Vec<Folder> = self.folders.clone();
        let viewed = self.viewed.clone();
        order.sort_by_key(|f| (f.role != FolderRole::Inbox, Some(&f.path) != viewed.as_ref()));
        for f in order {
            // A message opened meanwhile is shown before the next folder is synced.
            let _ = self.serve_waiting(commands);
            if self.stop || !self.online() && self.connect().is_none() {
                break;
            }
            self.sync_folder(&f, commands);
        }
        self.activity(None);
    }

    /// Reads the folder list again, keeps and shows it. `false` when it couldn't be read (said).
    fn read_folder_list(&mut self) -> bool {
        if self.connect().is_none() {
            return false;
        }
        self.activity(Some("Reading the folder list…".to_owned()));
        let mut folders = match self.call(GraphClient::folders) {
            Ok(f) => f,
            Err(e) => {
                self.error(format!("The folder list could not be read: {}", describe(&e)));
                self.activity(None);
                return false;
            }
        };
        mailalm_model::sort_folders(&mut folders);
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
        for p in paths {
            if let Some(f) = self.folder(&p) {
                self.sync_folder(&f, commands);
            }
        }
        self.activity(None);
    }

    /// Syncs one folder from its kept delta link (or lists it all the first time). "Syncing…" is
    /// shown once the delta brings something (at once for a first pass). Nothing new (one page,
    /// no change): the one delta request is all, the new link is kept, and nothing is shown,
    /// written or fetched (unless the cache still has messages in part, or DMARC results to take
    /// from messages read whole since).
    fn sync_folder(&mut self, folder: &Folder, commands: &Receiver<Command>) {
        let path = folder.path.clone();
        let state = self.store.folder_state(&path).unwrap_or_else(|| FolderState { path: path.clone(), ..FolderState::default() });
        let mut summaries = self.store.summaries(&path);
        // Newer DMARC rules: the unknown results are worked out again from the cache below.
        let outdated = local::dmarc_outdated(state.dmarc_version, &mut summaries);
        let mut ids = Ids::load(&self.store, &path, state.uidnext);
        // The numbering's generation (kept as the state's UIDVALIDITY): a resync numbers the
        // messages again from 1, under the next one, so that a change waiting with the old numbers
        // is dropped, not sent to other messages.
        let mut generation = state.uidvalidity.max(1);
        let mut full = state.delta.is_none();
        // A first pass cut short (stopped, an error, too many pages) goes on from its next page,
        // with the messages it listed so far; not from the start every 30 seconds.
        let resume = state.resume.as_ref().filter(|_| full).and_then(|r| Some((r.link.clone(), r.numbers()?)));
        let mut resuming = resume.is_some();
        let (mut link, mut listed): (Option<String>, HashSet<u32>) = match resume {
            Some((next, listed)) => (Some(next), listed),
            // A full pass lists every message: those it doesn't list are gone.
            None => (state.delta.clone(), HashSet::new()),
        };
        // Whether the delta brought nothing so far: no message, no other page.
        let mut quiet = !full;
        if full {
            self.activity(Some(format!("Syncing {}…", folder.name())));
        }
        let mut restarted = false;
        let mut pages = 0;
        let done_link = loop {
            if pages >= MAX_PAGES {
                self.error(format!("{} has more messages than MailALM reads in one sync; the rest comes at the next one.", folder.name()));
                break None;
            }
            pages += 1;
            let wire = folder.wire.clone();
            let from = link.clone();
            let page = match self.call(|c| c.delta(&wire, from.as_deref())) {
                Ok(p) => p,
                Err(NetError::Resync(_)) if resuming => {
                    // The next page of the pass cut short is no longer there: the pass starts
                    // again, the cache and its numbers kept.
                    resuming = false;
                    link = None;
                    listed.clear();
                    continue;
                }
                Err(NetError::Resync(_)) if !restarted => {
                    // Graph forgot where the last sync ended: start the folder over.
                    restarted = true;
                    let _ = self.store.clear_folder(&path);
                    generation = generation.checked_add(1).unwrap_or(1);
                    let _ = self.store.save_folder_state(&FolderState { path: path.clone(), uidvalidity: generation, uidnext: 1, ..FolderState::default() });
                    summaries.clear();
                    ids = Ids::load(&self.store, &path, 1);
                    link = None;
                    full = true;
                    listed.clear();
                    quiet = false;
                    self.activity(Some(format!("Syncing {}…", folder.name())));
                    continue;
                }
                Err(e) => {
                    if self.online() {
                        self.error(format!("{} could not be synced: {}", folder.name(), describe(&e)));
                        // Graph refused the kept next page itself: the pass starts over next time.
                        if resuming {
                            link = None;
                        }
                    }
                    break None;
                }
            };
            resuming = false;
            if quiet && (!page.changed.is_empty() || !page.removed.is_empty() || matches!(page.next, DeltaNext::More(_))) {
                quiet = false;
                self.activity(Some(format!("Syncing {}…", folder.name())));
            }
            for id in &page.removed {
                if let Some(uid) = ids.by_id.get(id).copied() {
                    summaries.retain(|s| s.uid != uid);
                    let _ = self.store.remove_messages(&path, &[uid]);
                    ids.forget(uid);
                }
            }
            for m in page.changed {
                let uid = ids.number(&m.id);
                listed.insert(uid);
                match summaries.iter_mut().find(|o| o.uid == uid) {
                    // Graph may give only the fields that changed (its read mark…): the others
                    // keep what the cache has. Graph's short preview doesn't replace one taken
                    // from the whole message.
                    Some(old) => *old = m.merged(old),
                    // A message new to the cache. Given in part, its date is 0: it is read whole
                    // below (`repair`).
                    None => {
                        let mut s = m.summary;
                        s.uid = uid;
                        summaries.push(s);
                    }
                }
            }
            match page.next {
                DeltaNext::Done(d) => break Some(d),
                DeltaNext::More(next) => {
                    link = Some(next);
                    if full && (pages <= 2 || pages % SAVE_EVERY_PAGES == 0) {
                        self.activity(Some(format!("Syncing {}… {} messages", folder.name(), summaries.len())));
                        self.save_folder(&path, &mut summaries, &ids);
                        self.save_pass(&path, generation, ids.next, link.as_deref(), &listed);
                    }
                    if self.serve_waiting(commands) {
                        local::overlay_pending(&self.store, &path, &mut summaries);
                    }
                    if self.stop {
                        break None;
                    }
                }
            }
        };

        if quiet {
            // The delta could not be read (said): the folder stays as it is.
            let Some(d) = done_link.as_deref() else { return };
            let partial = summaries.iter().any(|s| s.date == 0);
            // Graph doesn't list the DMARC result: a message read whole since gives it.
            if !outdated && !partial && !local::dmarc_from_cache(&self.store, &path, &mut summaries, &Verifier::Microsoft) {
                // Nothing new: the new link is kept, nothing else is written, shown or fetched.
                if state.delta.as_deref() != Some(d) {
                    let _ = self.store.save_folder_state(&FolderState { delta: Some(d.to_owned()), ..state });
                }
                self.flush_pending();
                return;
            }
        }

        if done_link.is_some() {
            self.repair(&path, &mut summaries, &mut ids);
        }

        if full && done_link.is_some() {
            let gone: Vec<u32> = summaries.iter().map(|s| s.uid).filter(|u| !listed.contains(u)).collect();
            if !gone.is_empty() {
                summaries.retain(|s| listed.contains(&s.uid));
                let _ = self.store.remove_messages(&path, &gone);
                for u in gone {
                    ids.forget(u);
                }
            }
        }
        // Graph doesn't list the DMARC result: a message whose whole text is in the cache gives it.
        local::dmarc_from_cache(&self.store, &path, &mut summaries, &Verifier::Microsoft);
        self.save_folder(&path, &mut summaries, &ids);
        if let Some(d) = &done_link {
            let _ = self.store.save_folder_state(&FolderState {
                path: path.clone(),
                uidvalidity: generation,
                uidnext: ids.next,
                delta: Some(d.clone()),
                dmarc_read: false,
                dmarc_version: DMARC_RULES,
                resume: None,
            });
        } else if full {
            // An unfinished first pass goes on from its next page next time; the numbers given so
            // far are kept.
            self.save_pass(&path, generation, ids.next, link.as_deref(), &listed);
        }
        self.update_counts(&path, &summaries);
        if done_link.is_some() {
            self.prefetch(folder, &summaries, &ids, commands);
            self.flush_pending();
            if folder.role == FolderRole::Inbox {
                rules::run_new(self, &path);
            }
        }
    }

    /// Reads whole the messages the cache has only in part, at most [`MAX_REPAIR`] at a time: a
    /// message Graph gave in part before the cache had it, and those MailALM 0.1.0 emptied by
    /// putting such a part in place of the whole (no sender, no subject, date 0, so at the end of
    /// the list). Their date is 0, which no message read whole has. A message gone from the server
    /// is gone from the folder; an error leaves the rest for the next sync.
    fn repair(&mut self, path: &str, summaries: &mut Vec<Summary>, ids: &mut Ids) {
        let broken: Vec<(u32, String)> =
            summaries.iter().filter(|s| s.date == 0).filter_map(|s| ids.by_uid.get(&s.uid).map(|id| (s.uid, id.clone()))).take(MAX_REPAIR).collect();
        for (uid, id) in broken {
            match self.call(|c| c.message(&id)) {
                Ok(Some(m)) => {
                    if let Some(old) = summaries.iter_mut().find(|s| s.uid == uid) {
                        *old = m.merged(old);
                    }
                }
                Ok(None) => {
                    summaries.retain(|s| s.uid != uid);
                    let _ = self.store.remove_messages(path, &[uid]);
                    ids.forget(uid);
                }
                Err(_) => break,
            }
            if self.stop || !self.online() {
                break;
            }
        }
    }

    /// Keeps where a first pass of a folder stands: `link`, its next page (`None`: none known,
    /// it starts over), and the messages it listed so far.
    fn save_pass(&self, path: &str, generation: u32, next: u32, link: Option<&str>, listed: &HashSet<u32>) {
        let resume = link.map(|l| Resume { link: l.to_owned(), listed: Resume::ranges(listed) });
        let state = FolderState { path: path.to_owned(), uidvalidity: generation, uidnext: next, dmarc_version: DMARC_RULES, resume, ..FolderState::default() };
        let _ = self.store.save_folder_state(&state);
    }

    /// Saves and shows a folder's messages, with the changes still waiting for the server.
    fn save_folder(&self, path: &str, summaries: &mut Vec<Summary>, ids: &Ids) {
        local::overlay_pending(&self.store, path, summaries);
        // A message kept in the cache meanwhile (opened): its summary completed in this copy too.
        local::complete_kept(&self.store, path, summaries, &self.kept, &Verifier::Microsoft);
        sort_newest_first(summaries);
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
            .filter(|s| !s.has_attachments && !self.store.has_message(&path, s.uid))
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
    /// Microsoft refused (signed in again here), or no reader.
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
        if let Some(summaries) = local::keep_message(&self.store, path, uid, id, raw, parsed, &Verifier::Microsoft) {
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
                self.sync_folder(&f, commands);
            }
            self.activity(None);
        }
    }

    /// The folder a change puts messages in, to sync it after.
    fn moved_to(&self, change: &Change) -> Option<String> {
        match change {
            Change::Move { to, .. } => Some(to.clone()),
            Change::MarkJunk { junk, .. } => self.folder_with_role(if *junk { FolderRole::Junk } else { FolderRole::Inbox }).map(|f| f.path),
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

    /// Sends the waiting changes, in order. A change Graph refuses is dropped (and said); a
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
            let dest = match &change {
                Change::Move { to, .. } => self.folder(to).map(|f| f.wire),
                _ => None,
            };
            let result = if ids.is_empty() {
                // Messages the server no longer has: nothing to send.
                Ok(())
            } else {
                match &change {
                    Change::SetSeen { seen, .. } => self.call(|c| c.set_read(&ids, *seen)),
                    Change::SetFlagged { flagged, .. } => self.call(|c| c.set_flagged(&ids, *flagged)),
                    Change::Move { to, .. } => match dest.as_deref() {
                        Some(d) => self.call(|c| c.move_to(&ids, d)),
                        None => Err(NetError::Invalid(format!("the folder {to} no longer exists"))),
                    },
                    Change::Delete { .. } => self.call(|c| c.delete(&ids)),
                    Change::MarkJunk { junk, .. } => self.call(|c| c.mark_junk(&ids, *junk)),
                }
            };
            match result {
                Ok(()) => {
                    pending.remove(0);
                    if !local::removed_by(&change).is_empty() {
                        let kept: Vec<(u32, String)> = self.store.ids(&path).into_iter().filter(|(u, _)| !uids.contains(u)).collect();
                        let _ = self.store.save_ids(&path, &kept);
                    }
                }
                Err(e) if self.online() || matches!(e, NetError::Invalid(_)) => {
                    self.error(format!("Outlook refused a change in {path}: {}", describe(&e)));
                    pending.remove(0);
                    // The cache shows the change made (a message taken out of the folder), and
                    // the delta will never give it back: the folder is listed whole at its next
                    // sync, as Outlook keeps it.
                    local::relist(&self.store, &path);
                }
                Err(_) => break,
            }
            let _ = self.store.save_pending(&pending);
        }
    }

    // ---- Sending ----

    fn send_message(&mut self, message: Outgoing, commands: &Receiver<Command>) {
        // Graph takes the recipients from the headers: Bcc is written (and removed by Graph).
        let (raw, _id) = match mailalm_mime::build_for_api(&message) {
            Ok(r) => r,
            Err(e) => {
                self.emit(Event::SendFailed { account: self.id, text: e, message: Box::new(message) });
                return;
            }
        };
        // Graph's sendMail takes about 4 MB per request, and the message goes in base64. Larger
        // ones need an upload session, which MailALM does not do yet.
        if raw.len() > crate::OUTLOOK_MESSAGE_LIMIT {
            let text = format!(
                "The message was not sent: it weighs {:.1} MB, and MailALM sends at most {:.0} MB from an Outlook account for now. Remove or shrink an attachment, or share the file by a link.",
                raw.len() as f64 / 1e6,
                crate::OUTLOOK_MESSAGE_LIMIT as f64 / 1e6
            );
            self.emit(Event::SendFailed { account: self.id, text, message: Box::new(message) });
            return;
        }
        self.activity(Some(format!("Sending \"{}\"…", message.subject)));
        if let Err(e) = self.call(|c| c.send_mime(&raw)) {
            self.activity(None);
            let text = format!("The message was not sent: {}", describe(&e));
            self.emit(Event::SendFailed { account: self.id, text, message: Box::new(message) });
            return;
        }
        self.emit(Event::Sent { account: self.id, subject: message.subject.clone() });
        // Outlook keeps the copy in Sent Items itself.
        if let Some(sent) = self.folder_with_role(FolderRole::Sent) {
            crate::mail_worker::MailWorker::refresh(self, &sent.path, commands);
        }
        self.activity(None);
    }
}

enum Refresh {
    /// Microsoft refused: sign in again.
    Refused(String),
    /// No network, or Microsoft busy: tried again later.
    Offline(String),
}
