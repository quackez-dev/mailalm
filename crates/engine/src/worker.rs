//! One account's worker: its cache, its IMAP connection, its queue of changes.
//!
//! The connection stays open. Between commands, on a server that offers IDLE (RFC 2177), it idles
//! on the Inbox: the server tells of new mail as it comes, and a command from the interface ends
//! the wait within half a second. Without IDLE, the Inbox and the open folder are looked at every
//! three minutes. Every folder is synced every half hour either way.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use mailalm_mime::Outgoing;
use mailalm_model::later::Later;
use mailalm_model::{Account, AccountId, Change, DMARC_RULES, Flags, Folder, FolderRole, SenderDmarc, Summary, sort_folders};
use mailalm_net::oauth::now_unix;
use mailalm_net::{IdleEnd, ImapSession, Mailbox, NetError};
use mailalm_store::{FolderState, Store};

use crate::local::{self, sort_newest_first};
use crate::mail_worker::{self, MailWorker};
use crate::{Command, Event, Link, drafts, Start, Wake, Zones, find, later, rules, secrets, unsubscribe};

mod features;
mod pim;
#[cfg(test)]
mod tests;

/// How often the Inbox and the open folder are checked for new mail on a server that doesn't
/// push it (no IDLE).
const CHECK_EVERY: Duration = Duration::from_secs(3 * 60);
/// How often every folder is synced.
const SYNC_ALL_EVERY: Duration = Duration::from_secs(30 * 60);
/// The longest wait for a command without IDLE: between two, a NOOP keeps the connection alive.
const POLL_WAIT: Duration = Duration::from_secs(20);
/// The least time between two looks for new mail the server asked for by IDLE: a server that says
/// the Inbox changed again and again is not followed in a loop.
const MIN_CHECK_GAP: Duration = Duration::from_secs(15);
/// How soon after the last look for new mail the connection is opened again when IDLE lost it:
/// at once after a long wait, not in a loop when IDLE fails each time it starts.
const RETRY_GAP: Duration = Duration::from_secs(60);
/// Headers fetched per round trip, newest first.
const HEADER_BATCH: usize = 300;
/// The newest messages whose flags are refreshed at each sync (older ones at a full sync).
const FLAG_WINDOW: usize = 2_000;
/// The most summaries of a cache written before MailALM read the DMARC result whose header is
/// read again in one sync of a folder.
const MAX_DMARC_READS: usize = 3_000;
/// Messages fetched whole ahead of time (for their preview and the search): in the Inbox, in other
/// folders, and the largest such message.
const PREFETCH_INBOX: usize = 100;
const PREFETCH_OTHER: usize = 20;
const PREFETCH_MAX_SIZE: u32 = 2 * 1024 * 1024;

pub fn run(account: Account, start: Start) {
    // An IMAP account has no reader (its one session keeps IDLE between syncs): no token shared.
    let Start { base, gate, commands, events, wake, zones, access: _ } = start;
    let store = match Store::open_with(&base, account.id, gate) {
        Ok(s) => s,
        Err(e) => {
            let _ = events.send(Event::Error { account: account.id, text: format!("The cache of {} could not be opened: {e}", account.name) });
            wake();
            return;
        }
    };
    let mut w = Worker {
        id: account.id,
        account,
        store,
        events,
        wake,
        zones,
        session: None,
        selected: None,
        no_idle: false,
        folders: Vec::new(),
        viewed: None,
        refused: false,
        stop: false,
        flushing: false,
        queued: Vec::new(),
        serving: false,
        stale: Vec::new(),
    };
    w.show_cache();
    w.pim_show_cache();
    later::show(&w);
    w.sync_all(&commands);
    later::tick(&mut w, &commands);
    let mut clock = Clock::new(Instant::now());
    while !w.stop {
        // The folders a message sent or a draft saved during the sync changed.
        while let Some(path) = w.stale.pop() {
            MailWorker::refresh(&mut w, &path, &commands);
            if w.stop {
                break;
            }
        }
        if w.stop {
            break;
        }
        let got = match w.queued.pop() {
            Some(c) => Got::Command(c),
            None => w.wait(&commands, &mut clock),
        };
        match got {
            Got::Command(c) => w.handle(c, &commands),
            Got::Quiet => w.timed(&commands, &mut clock),
            Got::Closed => break,
        }
        // Snoozed messages and follow-ups whose time came.
        if !w.stop && clock.later.elapsed() >= later::EVERY {
            clock.later = Instant::now();
            later::tick(&mut w, &commands);
        }
    }
    // What was asked and will not be done is answered: a message to send comes back.
    let queued = std::mem::take(&mut w.queued);
    mail_worker::answer_unserved(&w, queued, &commands);
    if let Some(s) = w.session.take() {
        s.logout();
    }
}

/// What a wait for a command gave.
enum Got {
    Command(Command),
    /// Nothing asked, or the server said the Inbox changed: time for what is due.
    Quiet,
    /// The interface is gone.
    Closed,
}

/// A timed job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    /// Every folder synced.
    SyncAll,
    /// The Inbox and the open folder looked at for new mail ([`Worker::check_new`]).
    Check,
}

/// When the worker's timed jobs were last done, and when a look for new mail is wanted.
#[derive(Clone, Copy, Debug)]
struct Clock {
    /// The last look for new mail.
    checked: Instant,
    /// The last sync of every folder.
    synced: Instant,
    /// The last look at what is snoozed or followed ([`later::tick`]).
    later: Instant,
    /// A look for new mail wanted then: the server said the Inbox changed (IDLE), or IDLE lost the
    /// connection.
    check_at: Option<Instant>,
}

impl Clock {
    fn new(now: Instant) -> Self {
        Clock { checked: now, synced: now, later: now, check_at: None }
    }

    /// A look for new mail is wanted, `gap` after the last one at the soonest.
    fn want_check(&mut self, now: Instant, gap: Duration) {
        let at = self.checked.checked_add(gap).unwrap_or(now).max(now);
        self.check_at = Some(self.check_at.map_or(at, |c| c.min(at)));
    }

    /// What is due at `now`: every folder's sync, every half hour; else a look for new mail, when
    /// one is wanted or, on a server that doesn't push new mail (`idle` false), every three
    /// minutes.
    fn due(&self, now: Instant, idle: bool) -> Option<Job> {
        if self.synced.checked_add(SYNC_ALL_EVERY).is_none_or(|at| now >= at) {
            return Some(Job::SyncAll);
        }
        let polled = if idle { None } else { self.checked.checked_add(CHECK_EVERY) };
        let check = match (self.check_at, polled) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        check.filter(|at| now >= *at).map(|_| Job::Check)
    }

    /// When the wait ends: the next job due (as [`Clock::due`] says), or what is snoozed or followed
    /// to be looked at, `later_in` from now (a minute after the last look at the soonest).
    fn next(&self, now: Instant, idle: bool, later_in: Option<Duration>) -> Instant {
        let mut next = self.synced.checked_add(SYNC_ALL_EVERY).unwrap_or(now);
        if let Some(at) = self.check_at {
            next = next.min(at);
        }
        if !idle && let Some(at) = self.checked.checked_add(CHECK_EVERY) {
            next = next.min(at);
        }
        if let Some(at) = later_in.and_then(|d| now.checked_add(d)) {
            next = next.min(at.max(self.later.checked_add(later::EVERY).unwrap_or(now)));
        }
        next
    }

    /// `job` done at `now` (a sync of every folder looks for new mail too).
    fn done(&mut self, job: Job, now: Instant) {
        if job == Job::SyncAll {
            self.synced = now;
        }
        self.checked = now;
        self.check_at = None;
    }
}

/// How long until something snoozed or followed is due (zero when something is already); `None`
/// when nothing is waiting.
fn later_in(later: &Later, now: i64) -> Option<Duration> {
    let soonest = later.snoozed.iter().map(|s| s.until).chain(later.follow_ups.iter().filter(|f| !f.fired).map(|f| f.by)).min()?;
    Some(Duration::from_secs(u64::try_from(soonest.saturating_sub(now)).unwrap_or(0)))
}

struct Worker {
    id: AccountId,
    account: Account,
    store: Store,
    events: Sender<Event>,
    wake: Wake,
    /// The zone rules meeting messages are written with.
    zones: Zones,
    session: Option<ImapSession>,
    /// The folder selected on the connection (the Inbox after an IDLE).
    selected: Option<String>,
    /// The server refused IDLE on this connection (or selecting the Inbox for it): it is looked
    /// at every three minutes until the connection is opened again.
    no_idle: bool,
    folders: Vec<Folder>,
    /// The folder the user is looking at.
    viewed: Option<String>,
    /// The server refused the password: no new attempt until `Reconnect`.
    refused: bool,
    stop: bool,
    /// The waiting changes are being sent (guards against sending them twice).
    flushing: bool,
    /// Commands taken from the channel during a long sync, to run after it (the oldest last,
    /// taken first).
    queued: Vec<Command>,
    /// A sync is serving the user ([`Worker::serve_waiting`]): a folder to sync again waits in
    /// `stale` for the end of the sync.
    serving: bool,
    /// Folders to sync once the sync under way is over ([`mail_worker::sync_after`]).
    stale: Vec<String>,
}

/// An error as the user reads it. Never contains a password: the network layer never puts one in.
pub fn describe(e: &NetError) -> String {
    if e.is_auth() { format!("The server refused the sign-in: {e}") } else { e.to_string() }
}

impl Worker {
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

    /// Whose sender checks are believed for this account's mail: a server of its IMAP server's
    /// organization (R-1).
    fn verifier(&self) -> mailalm_mime::Verifier {
        mailalm_mime::verifier_of(Some(&self.account))
    }

    /// Shows what the cache has, before any network.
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
            Command::SyncAll => self.sync_all(commands),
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
            Command::Search { id, query } => self.search(id, &query),
            Command::Reconnect => {
                self.refused = false;
                self.drop_session();
                self.sync_all(commands);
            }
            Command::Senders(_) => self.error("An IMAP account's server keeps no blocked senders MailALM can reach: make a MailALM rule that moves the sender's mail to Junk."),
            Command::Pim(p) => self.pim(p),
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
            // Only a Gmail or Outlook account's reader downloads (none for IMAP).
            Command::Downloaded(_) => {}
            Command::Stop => self.stop = true,
        }
    }

    /// During a long sync: answers what the user is waiting for right away. Opening a message and
    /// searching are done now; a message is sent and a draft saved or deleted now (never minutes
    /// behind a first sync), the Sent or Drafts folder synced after the sync; a change is made in
    /// the cache now and sent to the server after the sync; the rest waits for the end of the
    /// sync. The sync selects its folder again by itself (`in_folder`).
    /// Returns whether anything was done (the sync then catches up with it).
    fn serve_waiting(&mut self, commands: &Receiver<Command>) -> bool {
        let mut served = false;
        self.serving = true;
        while let Ok(c) = commands.try_recv() {
            served = true;
            match c {
                Command::Open { folder, uid } => self.open(&folder, uid),
                Command::Attachment { folder, uid, index } => self.emit(local::review(&self.store, self.id, &folder, uid, index)),
                Command::Search { id, query } => self.search(id, &query),
                Command::Apply(change) => self.apply_local(change),
                // The calendar and tasks are this computer's: done now.
                Command::Pim(p) => self.pim(p),
                Command::Send(message) => self.send_message(*message, commands),
                Command::SaveDraft { compose, message, replace } => drafts::save(self, compose, &message, replace.as_deref(), commands),
                Command::DeleteDraft(draft) => drafts::delete(self, &draft, commands),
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

    fn folder(&self, path: &str) -> Option<Folder> {
        self.folders.iter().find(|f| f.path == path).cloned()
    }

    fn folder_with_role(&self, role: FolderRole) -> Option<Folder> {
        self.folders.iter().find(|f| f.role == role).cloned()
    }

    fn drop_session(&mut self) {
        self.session = None;
        self.selected = None;
    }

    /// The connection, opened if needed. `None` when offline or refused (already reported).
    fn connect(&mut self) -> Option<&mut ImapSession> {
        if self.session.is_none() {
            if self.refused {
                return None;
            }
            let Some(server) = self.account.imap.clone() else {
                self.link(Link::Offline, "The account has no IMAP server.");
                return None;
            };
            let password = match secrets::password(self.id) {
                Ok(Some(p)) => p,
                Ok(None) => {
                    self.refused = true;
                    self.link(Link::SignInRefused, "No password is kept for this account. Enter it in the account's settings.");
                    return None;
                }
                Err(e) => {
                    self.link(Link::Offline, e);
                    return None;
                }
            };
            self.link(Link::Connecting, format!("Connecting to {}…", server.host));
            match ImapSession::connect(&server, self.account.login(), &password) {
                Ok(s) => {
                    self.session = Some(s);
                    self.selected = None;
                    self.no_idle = false;
                    self.link(Link::Online, server.host.clone());
                    self.flush_pending();
                }
                Err(e) if e.is_auth() => {
                    self.refused = true;
                    self.link(Link::SignInRefused, describe(&e));
                    return None;
                }
                Err(e) => {
                    self.link(Link::Offline, describe(&e));
                    return None;
                }
            }
        }
        self.session.as_mut()
    }

    /// Selects a folder (again, for its current counts), connecting if needed.
    fn select(&mut self, path: &str) -> Result<Mailbox, String> {
        let wire = self.folder(path).map(|f| f.wire).unwrap_or_else(|| path.to_owned());
        self.selected = None;
        let Some(s) = self.connect() else { return Err("offline".to_owned()) };
        let r = s.select(&wire);
        match r {
            Ok(m) => {
                self.selected = Some(path.to_owned());
                Ok(m)
            }
            Err(e) => Err(self.failed(&e)),
        }
    }

    /// Runs one IMAP step with the folder `path` selected. A network error drops the connection
    /// (the next step reconnects) and is returned.
    fn in_folder<T>(&mut self, path: &str, step: impl FnOnce(&mut ImapSession) -> Result<T, NetError>) -> Result<T, String> {
        if self.session.is_none() || self.selected.as_deref() != Some(path) {
            self.select(path)?;
        }
        let Some(s) = self.session.as_mut() else { return Err("offline".to_owned()) };
        let r = step(s);
        r.map_err(|e| self.failed(&e))
    }

    /// An IMAP error as text. The server answering NO or BAD leaves the connection usable; any
    /// other error drops it.
    fn failed(&mut self, e: &NetError) -> String {
        if !matches!(e, NetError::Server(_)) {
            self.drop_session();
        }
        describe(e)
    }

    // ---- Waiting ----

    /// Whether the waits idle on the Inbox: online, on a server that offers IDLE and didn't refuse
    /// it on this connection, with an Inbox. The same connection serves the commands: one IDLE
    /// ends before a command is sent.
    fn can_idle(&self) -> bool {
        !self.no_idle && self.session.as_ref().is_some_and(ImapSession::can_idle) && self.folders.iter().any(|f| f.role == FolderRole::Inbox)
    }

    /// Waits for a command or the next timed job. On a server that offers IDLE the Inbox idles
    /// ([`Worker::idle`]); else a plain wait, of [`POLL_WAIT`] at most.
    fn wait(&mut self, commands: &Receiver<Command>, clock: &mut Clock) -> Got {
        let now = Instant::now();
        let due_later = later_in(&self.store.later(), now_unix());
        if self.can_idle() {
            let until = clock.next(now, true, due_later);
            // Something is due already: done before idling.
            if until <= now {
                return Got::Quiet;
            }
            return self.idle(commands, clock, until);
        }
        let wait = clock.next(now, false, due_later).saturating_duration_since(now).min(POLL_WAIT);
        match commands.recv_timeout(wait) {
            Ok(c) => Got::Command(c),
            Err(RecvTimeoutError::Timeout) => Got::Quiet,
            Err(RecvTimeoutError::Disconnected) => Got::Closed,
        }
    }

    /// IDLE on the Inbox until `until`, a command, or the server saying the Inbox changed (a look
    /// for new mail is then wanted). New mail the server won't tell of while idling is looked for
    /// first: that which came while another folder was selected (the Inbox's next UID is not the
    /// one of its last sync), and that which a command's answer told of in passing. A command
    /// taken from the channel to end the wait is the one given back: none is lost or put out of
    /// order.
    fn idle(&mut self, commands: &Receiver<Command>, clock: &mut Clock, until: Instant) -> Got {
        match commands.try_recv() {
            Ok(c) => return Got::Command(c),
            Err(TryRecvError::Disconnected) => return Got::Closed,
            Err(TryRecvError::Empty) => {}
        }
        let Some(inbox) = self.folder_with_role(FolderRole::Inbox) else { return Got::Quiet };
        if self.selected.as_deref() != Some(inbox.path.as_str()) {
            let synced = self.store.folder_state(&inbox.path);
            match self.select(&inbox.path) {
                Ok(m) => {
                    if synced.is_none_or(|s| (s.uidvalidity, s.uidnext) != (m.uidvalidity, m.uidnext)) {
                        clock.want_check(Instant::now(), MIN_CHECK_GAP);
                        return Got::Quiet;
                    }
                }
                Err(_) => return self.idle_failed(clock),
            }
        } else if self.session.as_mut().is_some_and(ImapSession::take_news) {
            clock.want_check(Instant::now(), MIN_CHECK_GAP);
            return Got::Quiet;
        }

        let mut woke: Option<Command> = None;
        let mut closed = false;
        let mut wake = || match commands.try_recv() {
            Ok(c) => {
                woke = Some(c);
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                closed = true;
                true
            }
        };
        let ended = self.in_folder(&inbox.path, |s| s.idle(until, &mut wake));
        match ended {
            Ok(IdleEnd::Changed) => clock.want_check(Instant::now(), MIN_CHECK_GAP),
            Ok(IdleEnd::Woken | IdleEnd::TimeUp) => {}
            Err(_) => {
                self.idle_failed(clock);
            }
        }
        if closed {
            return Got::Closed;
        }
        woke.map_or(Got::Quiet, Got::Command)
    }

    /// IDLE, or selecting the Inbox for it, failed ([`Worker::failed`] dropped the connection
    /// unless the server only refused). Refused, the connection goes on without IDLE until it is
    /// opened again. Lost, it is opened again for a look for new mail, [`RETRY_GAP`] after the
    /// last at the soonest. What the server said is not logged.
    fn idle_failed(&mut self, clock: &mut Clock) -> Got {
        if self.session.is_some() {
            log::info!("the server refused IDLE: the Inbox is looked at every three minutes on this connection");
            self.no_idle = true;
        } else {
            log::info!("IDLE lost the connection: it is opened again to look for new mail");
            clock.want_check(Instant::now(), RETRY_GAP);
        }
        Got::Quiet
    }

    /// What the clock says is due: every folder's sync, or a look for new mail. Else, without
    /// IDLE, a NOOP keeps the connection alive (a dead one is dropped and opened again next time).
    fn timed(&mut self, commands: &Receiver<Command>, clock: &mut Clock) {
        let idle = self.can_idle();
        let now = Instant::now();
        match clock.due(now, idle) {
            Some(job) => {
                clock.done(job, now);
                match job {
                    Job::SyncAll => self.sync_all(commands),
                    Job::Check => self.check_new(commands),
                }
            }
            None if !idle => {
                if let Some(s) = self.session.as_mut()
                    && s.noop().is_err()
                {
                    self.drop_session();
                }
            }
            None => {}
        }
    }

    // ---- Sync ----

    fn sync_all(&mut self, commands: &Receiver<Command>) {
        if !self.read_folder_list() {
            return;
        }

        // The Inbox, then the folder the user is looking at, then the others.
        let mut order: Vec<Folder> = self.folders.clone();
        let viewed = self.viewed.clone();
        order.sort_by_key(|f| (f.role != FolderRole::Inbox, Some(&f.path) != viewed.as_ref()));
        for f in order {
            // A message opened meanwhile is shown before the next folder is synced.
            let _ = self.serve_waiting(commands);
            if self.stop || self.session.is_none() && self.connect().is_none() {
                break;
            }
            self.sync_folder(&f, commands);
        }
        self.activity(None);
    }

    /// Reads the folder list again (counts kept), keeps and shows it. `false` when it couldn't be
    /// read (said).
    fn read_folder_list(&mut self) -> bool {
        if self.connect().is_none() {
            return false;
        }
        self.activity(Some("Reading the folder list…".to_owned()));
        let listed = match self.session.as_mut().map(ImapSession::folders) {
            Some(Ok(f)) => f,
            Some(Err(e)) => {
                self.error(format!("The folder list could not be read: {}", describe(&e)));
                self.drop_session();
                self.activity(None);
                return false;
            }
            None => return false,
        };
        let mut folders = listed;
        // Keeps the counts known so far until each folder is synced again.
        for f in &mut folders {
            if let Some(old) = self.folders.iter().find(|o| o.path == f.path) {
                f.total = old.total;
                f.unread = old.unread;
            }
        }
        sort_folders(&mut folders);
        self.folders = folders;
        let _ = self.store.save_folders(&self.folders);
        let _ = self.store.forget_folders_except(&self.folders);
        self.emit(Event::Folders { account: self.id, folders: self.folders.clone() });
        true
    }

    /// The Inbox and the open folder, between two full syncs.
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

    fn sync_folder(&mut self, folder: &Folder, commands: &Receiver<Command>) {
        let path = folder.path.clone();
        self.activity(Some(format!("Syncing {}…", folder.name())));
        let mailbox = match self.select(&path) {
            Ok(m) => m,
            Err(e) => {
                if self.session.is_some() {
                    self.error(format!("{} could not be opened: {e}", folder.name()));
                }
                return;
            }
        };

        let mut summaries = self.store.summaries(&path);
        let state = self.store.folder_state(&path);
        if state.as_ref().is_some_and(|s| s.uidvalidity != mailbox.uidvalidity) {
            // Every UID of the folder changed meaning: start it over.
            let _ = self.store.clear_folder(&path);
            summaries.clear();
        }

        let server: Vec<u32> = match self.in_folder(&path, ImapSession::uids) {
            Ok(u) => u,
            Err(e) => {
                self.error(format!("{} could not be read: {e}", folder.name()));
                return;
            }
        };
        let on_server: HashSet<u32> = server.iter().copied().collect();

        // Gone from the server: gone from the cache.
        let gone: Vec<u32> = summaries.iter().map(|s| s.uid).filter(|u| !on_server.contains(u)).collect();
        if !gone.is_empty() {
            summaries.retain(|s| on_server.contains(&s.uid));
            let _ = self.store.remove_messages(&path, &gone);
        }

        // Flags of the newest known messages (all of them when few).
        let known: HashSet<u32> = summaries.iter().map(|s| s.uid).collect();
        let mut window: Vec<u32> = known.iter().copied().collect();
        window.sort_unstable_by(|a, b| b.cmp(a));
        window.truncate(FLAG_WINDOW);
        if !window.is_empty() {
            match self.in_folder(&path, |s| s.fetch_flags(&window)) {
                Ok(flags) => {
                    let map: HashMap<u32, Flags> = flags.into_iter().map(|(u, f)| (u, Flags::from_imap(f.iter().map(String::as_str)))).collect();
                    for s in &mut summaries {
                        if let Some(f) = map.get(&s.uid) {
                            s.flags = *f;
                        }
                    }
                }
                Err(e) => {
                    self.error(format!("{} could not be read: {e}", folder.name()));
                    return;
                }
            }
        }
        // Changes still waiting for the server win over what it says.
        local::overlay_pending(&self.store, &path, &mut summaries);

        // New messages, newest first, by batches shown as they come.
        let verifier = self.verifier();
        let mut new: Vec<u32> = server.iter().copied().filter(|u| !known.contains(u)).collect();
        new.sort_unstable_by(|a, b| b.cmp(a));
        let total_new = new.len();
        let mut done = 0;
        for batch in new.chunks(HEADER_BATCH) {
            if total_new > HEADER_BATCH {
                self.activity(Some(format!("Syncing {}… {done} of {total_new}", folder.name())));
            }
            match self.in_folder(&path, |s| s.fetch_headers(batch)) {
                Ok(fetched) => {
                    for f in fetched {
                        let flags = Flags::from_imap(f.flags.iter().map(String::as_str));
                        summaries.push(mailalm_mime::summary_from_header(f.uid, &f.header, flags, f.size, f.internal_date, &verifier));
                    }
                }
                Err(e) => {
                    self.error(format!("{} could not be read: {e}", folder.name()));
                    break;
                }
            }
            done += batch.len();
            // Shown as they come at first, then every few thousand (a large folder is not written
            // out again for every batch).
            if done <= 3 * HEADER_BATCH || done % (10 * HEADER_BATCH) == 0 {
                sort_newest_first(&mut summaries);
                let _ = self.store.save_summaries(&path, &summaries);
                self.emit(Event::Summaries { account: self.id, folder: path.clone(), summaries: summaries.clone() });
            }
            if self.serve_waiting(commands) {
                self.catch_up(&path, &mut summaries);
            }
            if self.stop || self.session.is_none() {
                sort_newest_first(&mut summaries);
                let _ = self.store.save_summaries(&path, &summaries);
                return;
            }
        }

        self.catch_up(&path, &mut summaries);
        // Newer DMARC rules: the unknown results are looked at again.
        local::dmarc_outdated(state.as_ref().map_or(DMARC_RULES, |s| s.dmarc_version), &mut summaries);
        self.read_dmarc(&path, &mut summaries, commands);
        sort_newest_first(&mut summaries);
        let _ = self.store.save_summaries(&path, &summaries);
        let _ = self.store.save_folder_state(&FolderState { path: path.clone(), uidvalidity: mailbox.uidvalidity, uidnext: mailbox.uidnext, delta: None, dmarc_read: false, dmarc_version: DMARC_RULES, resume: None });
        self.update_counts(&path, &summaries);
        self.emit(Event::Summaries { account: self.id, folder: path.clone(), summaries: summaries.clone() });

        self.prefetch(folder, &mut summaries, commands);
        self.flush_pending();
        if folder.role == FolderRole::Inbox {
            rules::run_new(self, &path);
        }
    }

    /// What happened to the folder while the sync was serving the user: changes made in the cache
    /// (still waiting for the server), and previews of messages opened.
    /// Gives the summaries made before MailALM read the DMARC result theirs, newest first: from
    /// the cache when the message is in it, else from the server (their header read again, at
    /// most [`MAX_DMARC_READS`] per sync).
    fn read_dmarc(&mut self, path: &str, summaries: &mut Vec<Summary>, commands: &Receiver<Command>) {
        let verifier = self.verifier();
        local::dmarc_from_cache(&self.store, path, summaries, &verifier);
        let mut wanted = local::dmarc_unchecked(summaries);
        wanted.truncate(MAX_DMARC_READS);
        for batch in wanted.chunks(HEADER_BATCH) {
            let fetched = match self.in_folder(path, |s| s.fetch_headers(batch)) {
                Ok(f) => f,
                Err(_) => return,
            };
            let mut read: HashMap<u32, SenderDmarc> =
                fetched.iter().map(|f| (f.uid, mailalm_mime::summary_from_header(f.uid, &f.header, Flags::default(), f.size, None, &verifier).dmarc)).collect();
            // One the server didn't give back is looked at all the same (it leaves at the next sync).
            for uid in batch {
                read.entry(*uid).or_insert(SenderDmarc::Unknown);
            }
            for s in summaries.iter_mut() {
                if let Some(d) = read.get(&s.uid) {
                    s.dmarc = *d;
                }
            }
            if self.serve_waiting(commands) {
                self.catch_up(path, summaries);
            }
            if self.stop || self.session.is_none() {
                return;
            }
        }
    }

    fn catch_up(&self, path: &str, summaries: &mut Vec<Summary>) {
        local::overlay_pending(&self.store, path, summaries);
        let cached: HashMap<u32, Summary> = self.store.summaries(path).into_iter().filter(|s| !s.preview.is_empty()).map(|s| (s.uid, s)).collect();
        for s in summaries.iter_mut().filter(|s| s.preview.is_empty()) {
            if let Some(c) = cached.get(&s.uid) {
                s.preview = c.preview.clone();
                s.has_attachments = c.has_attachments;
            }
        }
    }

    /// Fetches the newest messages whole, for their preview and the search.
    fn prefetch(&mut self, folder: &Folder, summaries: &mut Vec<Summary>, commands: &Receiver<Command>) {
        let path = folder.path.clone();
        let limit = if folder.role == FolderRole::Inbox { PREFETCH_INBOX } else { PREFETCH_OTHER };
        let wanted: Vec<u32> = summaries
            .iter()
            .take(limit)
            .filter(|s| s.size <= PREFETCH_MAX_SIZE && !self.store.has_message(&path, s.uid))
            .map(|s| s.uid)
            .collect();
        if wanted.is_empty() {
            return;
        }
        let mut changed = false;
        let verifier = self.verifier();
        for uid in wanted {
            match self.in_folder(&path, |s| s.fetch_message(uid)) {
                Ok(Some(raw)) => {
                    if let Some(parsed) = mailalm_mime::parse(&raw) {
                        let _ = self.store.save_message(&path, uid, &raw, &parsed.text);
                        if let Some(s) = summaries.iter_mut().find(|s| s.uid == uid) {
                            mailalm_mime::complete_summary(s, &parsed, &verifier);
                            changed = true;
                        }
                    }
                }
                Ok(None) => {}
                Err(_) => break,
            }
            let _ = self.serve_waiting(commands);
            if self.stop || self.session.is_none() {
                break;
            }
        }
        if changed {
            self.catch_up(&path, summaries);
            let _ = self.store.save_summaries(&path, summaries);
            self.emit(Event::Summaries { account: self.id, folder: path, summaries: summaries.clone() });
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

    // ---- Reading ----

    fn open(&mut self, path: &str, uid: u32) {
        let raw = match self.store.message(path, uid) {
            Some(raw) => raw,
            None => match self.in_folder(path, |s| s.fetch_message(uid)) {
                Ok(Some(raw)) => raw,
                Ok(None) => {
                    self.emit(Event::MessageUnavailable { account: self.id, folder: path.to_owned(), uid, reason: "This message is no longer on the server.".to_owned() });
                    return;
                }
                Err(e) => {
                    let reason = if self.session.is_none() { format!("This message is not in the cache, and the server cannot be reached: {e}") } else { e };
                    self.emit(Event::MessageUnavailable { account: self.id, folder: path.to_owned(), uid, reason });
                    return;
                }
            },
        };
        let Some(parsed) = mailalm_mime::parse(&raw) else {
            self.emit(Event::MessageUnavailable { account: self.id, folder: path.to_owned(), uid, reason: "This message could not be read.".to_owned() });
            return;
        };
        if !self.store.has_message(path, uid) {
            let _ = self.store.save_message(path, uid, &raw, &parsed.text);
            let mut summaries = self.store.summaries(path);
            if let Some(s) = summaries.iter_mut().find(|s| s.uid == uid) {
                mailalm_mime::complete_summary(s, &parsed, &self.verifier());
                let _ = self.store.save_summaries(path, &summaries);
                self.emit(Event::Summaries { account: self.id, folder: path.to_owned(), summaries });
            }
        }
        self.emit(Event::Message { account: self.id, folder: path.to_owned(), uid, parsed: Box::new(parsed), html: drafts::html_of(&raw) });
    }

    // ---- Changes ----

    /// Makes the change in the cache, queues it for the server, sends it if online, and syncs the
    /// folder messages were moved to.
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

    /// Makes the change in the cache now (the interface shows it at once), and queues it for the
    /// server.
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
        self.emit(Event::Summaries { account: self.id, folder: path.clone(), summaries });

        if let Err(e) = self.store.push_pending(change) {
            self.error(format!("The change could not be kept for the server: {e}"));
        }
    }

    /// Sends the waiting changes, in order. A change the server refuses is dropped (and said);
    /// a network failure keeps it and the rest for next time.
    fn flush_pending(&mut self) {
        if self.flushing || self.store.pending().is_empty() {
            return;
        }
        self.flushing = true;
        self.flush_pending_now();
        self.flushing = false;
    }

    fn flush_pending_now(&mut self) {
        let mut pending = self.store.pending_entries();
        // Each folder's UIDVALIDITY on the server, as selected for its first change.
        let mut validity: HashMap<String, u32> = HashMap::new();
        while let Some(entry) = pending.first().cloned() {
            let change = entry.change;
            let path = change.folder().to_owned();
            // Made when the folder's UIDs meant other messages (its UIDVALIDITY changed since):
            // dropped, never sent to the messages that have those UIDs now.
            if let Some(made) = entry.generation {
                let now = match validity.get(&path) {
                    Some(v) => *v,
                    None => match self.select(&path) {
                        Ok(m) => {
                            validity.insert(path.clone(), m.uidvalidity);
                            m.uidvalidity
                        }
                        Err(e) if self.session.is_some() => {
                            self.error(format!("The server refused a change in {path}: {e}"));
                            pending.remove(0);
                            let _ = self.store.save_pending(&pending);
                            continue;
                        }
                        Err(_) => break,
                    },
                };
                if now != made {
                    self.emit(Event::Notice { account: self.id, text: local::renumbered(&path) });
                    pending.remove(0);
                    let _ = self.store.save_pending(&pending);
                    continue;
                }
            }
            let dest_wire = match &change {
                Change::Move { to, .. } => Some(self.folder(to).map(|f| f.wire).unwrap_or_else(|| to.clone())),
                // IMAP has no junk command: the messages are moved to Junk, or back to the Inbox.
                Change::MarkJunk { .. } => self.moved_to(&change).and_then(|to| self.folder(&to)).map(|f| f.wire),
                _ => None,
            };
            let result = self.in_folder(&path, |s| match &change {
                Change::SetSeen { uids, seen, .. } => s.set_flag(uids, "\\Seen", *seen),
                Change::SetFlagged { uids, flagged, .. } => s.set_flag(uids, "\\Flagged", *flagged),
                Change::Move { uids, .. } => s.move_to(uids, dest_wire.as_deref().unwrap_or_default()),
                Change::Delete { uids, .. } => s.delete(uids),
                Change::MarkJunk { uids, .. } => match dest_wire.as_deref() {
                    Some(to) => s.move_to(uids, to),
                    None => Err(NetError::Invalid("this account has no folder to move the messages to".to_owned())),
                },
            });
            match result {
                Ok(()) => {
                    pending.remove(0);
                }
                Err(e) if self.session.is_some() => {
                    // The server said no: telling the user is all that can be done.
                    self.error(format!("The server refused a change in {path}: {e}"));
                    pending.remove(0);
                }
                Err(_) => break,
            }
            let _ = self.store.save_pending(&pending);
        }
    }

    // ---- Sending ----

    fn send_message(&mut self, message: Outgoing, commands: &Receiver<Command>) {
        let fail = |w: &Self, text: String, message: Outgoing| {
            w.emit(Event::SendFailed { account: w.id, text, message: Box::new(message) });
        };
        let Some(server) = self.account.smtp.clone() else {
            fail(self, "The account has no outgoing (SMTP) server.".to_owned(), message);
            return;
        };
        let (raw, _id) = match mailalm_mime::build(&message) {
            Ok(r) => r,
            Err(e) => {
                fail(self, e, message);
                return;
            }
        };
        let password = match secrets::password(self.id) {
            Ok(Some(p)) => p,
            Ok(None) => {
                fail(self, "No password is kept for this account.".to_owned(), message);
                return;
            }
            Err(e) => {
                fail(self, e, message);
                return;
            }
        };
        self.activity(Some(format!("Sending \"{}\"…", message.subject)));
        let recipients = message.recipients();
        if let Err(e) = mailalm_net::smtp::send(&server, self.account.login(), &password, &message.from.address, &recipients, &raw) {
            self.activity(None);
            fail(self, format!("The message was not sent: {}", describe(&e)), message);
            return;
        }
        self.emit(Event::Sent { account: self.id, subject: message.subject.clone() });

        // A copy in the Sent folder (Vidéotron and Bell do not keep one themselves).
        if let Some(sent) = self.folder_with_role(FolderRole::Sent) {
            let wire = sent.wire.clone();
            let kept = match self.connect() {
                Some(s) => s.append(&wire, &["\\Seen"], &raw).map_err(|e| describe(&e)),
                None => Err("offline".to_owned()),
            };
            match kept {
                Ok(()) => MailWorker::refresh(self, &sent.path, commands),
                Err(e) => self.error(format!("The message was sent, but no copy could be kept in {}: {e}", sent.name())),
            }
        }
        self.activity(None);
    }

    // ---- Search ----

    fn search(&mut self, id: u64, query: &str) {
        let hits = local::search(&self.store, &self.folders, query, (self.account.name.as_str(), self.account.address.as_str()));
        self.emit(Event::SearchResults { account: self.id, id, hits });
    }

    /// The folder a change puts messages in, to sync it after.
    fn moved_to(&self, change: &Change) -> Option<String> {
        match change {
            Change::Move { to, .. } => Some(to.clone()),
            Change::MarkJunk { junk, .. } => self.folder_with_role(if *junk { FolderRole::Junk } else { FolderRole::Inbox }).map(|f| f.path),
            _ => None,
        }
    }
}
