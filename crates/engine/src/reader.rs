//! A Gmail or Outlook account's reader: a thread of its own, started the first time the user
//! reads a message, that opens messages and reviews their attachments and invitations. The
//! account's worker spends minutes on a first sync, one request after another, and waits when the
//! server says it is busy: what the user reads never waits for it.
//!
//! The reader never writes the cache: the worker stays its one writer. A message in the cache is
//! read from it. One that isn't is downloaded on a connection of the reader's own, with the access
//! token the worker signed in with ([`Access`]); its source goes to the worker
//! ([`Command::Downloaded`]) before it is shown, and the worker keeps it in the cache and
//! completes its summary between two of its own requests, so that a sync under way never saves
//! its folder over it ([`crate::local::complete_kept`]). Until then the reader keeps the last
//! messages it downloaded, for their attachments and invitations. Without a token (not signed in
//! yet, or it ran out), or with one the server refuses, the message goes to the worker, which
//! signs in again and opens it, as before.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use mailalm_model::AccountId;
use mailalm_net::NetError;
use mailalm_net::gmail::GmailClient;
use mailalm_net::graph::GraphClient;
use mailalm_net::oauth::{Tokens, now_unix};
use mailalm_store::{CacheGate, Store};

use crate::{Command, Downloaded, Event, PimCommand, Wake, Zones, drafts, local};

/// Messages downloaded kept in memory, the newest, until the worker has them in the cache.
const RECENT: usize = 4;

/// Which API the reader downloads with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Api {
    Gmail,
    Graph,
}

/// The access token an account's worker signed in with, shared with its reader, and when it runs
/// out (Unix seconds, a minute early: [`Tokens::expires_at`]). The reader never signs in itself.
/// Its `Debug` shows no token.
#[derive(Clone, Default)]
pub(crate) struct Access(Arc<Mutex<Option<(String, i64)>>>);

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Access(<redacted>)")
    }
}

impl Access {
    /// The worker signed in: its new token.
    pub(crate) fn set(&self, tokens: &Tokens) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some((tokens.access.clone(), tokens.expires_at));
    }

    /// The worker is signed out (refused, offline): no token.
    pub(crate) fn clear(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The token, while it hasn't run out.
    fn get(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).as_ref().filter(|(_, until)| now_unix() < *until).map(|(t, _)| t.clone())
    }

    /// Forgets `token`, which the server refused, unless the worker has put another in its place.
    fn refused(&self, token: &str) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.as_ref().is_some_and(|(t, _)| t == token) {
            *kept = None;
        }
    }
}

/// What the reader is asked: what the user reads.
#[derive(Debug)]
pub(crate) enum Read {
    Open { folder: String, uid: u32 },
    Attachment { folder: String, uid: u32, index: usize },
    Invitation { folder: String, uid: u32, index: usize },
}

impl Read {
    /// The command as a read, when it is one; else the command itself, back.
    pub(crate) fn of(c: Command) -> Result<Read, Command> {
        match c {
            Command::Open { folder, uid } => Ok(Read::Open { folder, uid }),
            Command::Attachment { folder, uid, index } => Ok(Read::Attachment { folder, uid, index }),
            Command::Pim(PimCommand::Invitation { folder, uid, index }) => Ok(Read::Invitation { folder, uid, index }),
            other => Err(other),
        }
    }

    /// The worker's command for it (the worker reads when the reader can't).
    pub(crate) fn into_command(self) -> Command {
        match self {
            Read::Open { folder, uid } => Command::Open { folder, uid },
            Read::Attachment { folder, uid, index } => Command::Attachment { folder, uid, index },
            Read::Invitation { folder, uid, index } => Command::Pim(PimCommand::Invitation { folder, uid, index }),
        }
    }
}

/// What a reader is started with.
#[derive(Clone)]
pub(crate) struct Seed {
    pub(crate) api: Api,
    pub(crate) account: AccountId,
    pub(crate) base: PathBuf,
    pub(crate) gate: CacheGate,
    pub(crate) access: Access,
    /// The worker's commands: a message downloaded, or a read handed over.
    pub(crate) worker: Sender<Command>,
    pub(crate) events: Sender<Event>,
    pub(crate) wake: Wake,
    pub(crate) zones: Zones,
}

/// Starts an account's reader: what it is sent. It ends once that is dropped (its account
/// stopped). `None` when it could not be started (its cache closed: the worker stopped).
pub(crate) fn start(seed: Seed) -> Option<Sender<Read>> {
    let store = Store::open_with(&seed.base, seed.account, seed.gate.clone()).ok()?;
    let (tx, rx) = mpsc::channel();
    let name = format!("mailalm-reader-{}", seed.account.0);
    let mut reader = Reader { seed, store, client: None, recent: VecDeque::new() };
    std::thread::Builder::new().name(name).spawn(move || reader.run(&rx)).ok()?;
    Some(tx)
}

/// The reader's connection.
enum Client {
    Gmail(GmailClient),
    Graph(GraphClient),
}

impl Client {
    fn new(api: Api, token: &str) -> Client {
        match api {
            Api::Gmail => Client::Gmail(GmailClient::new(token)),
            Api::Graph => Client::Graph(GraphClient::new(token)),
        }
    }

    fn set_token(&mut self, token: &str) {
        match self {
            Client::Gmail(c) => c.set_token(token),
            Client::Graph(c) => c.set_token(token),
        }
    }

    /// A message's source; `None` when it is gone from the server.
    fn download(&mut self, id: &str) -> Result<Option<Vec<u8>>, NetError> {
        match self {
            Client::Gmail(c) => c.download(id),
            Client::Graph(c) => c.download(id),
        }
    }
}

/// A message downloaded lately: its folder, its number there, its id on the server, its source.
struct Recent {
    folder: String,
    uid: u32,
    id: String,
    raw: Vec<u8>,
}

struct Reader {
    seed: Seed,
    store: Store,
    /// The connection, with the token it carries.
    client: Option<(Client, String)>,
    /// The last messages downloaded, the newest last: the worker may not have them in the cache
    /// yet.
    recent: VecDeque<Recent>,
}

/// The server's id of a message of the cache.
fn id_of(store: &Store, folder: &str, uid: u32) -> Option<String> {
    store.ids(folder).into_iter().find(|(u, _)| *u == uid).map(|(_, id)| id)
}

impl Reader {
    fn run(&mut self, requests: &Receiver<Read>) {
        while let Ok(read) = requests.recv() {
            match read {
                Read::Open { folder, uid } => self.open(folder, uid),
                Read::Attachment { folder, uid, index } => {
                    let raw = self.source(&folder, uid);
                    self.emit(local::review_of(raw.as_deref(), self.seed.account, &folder, uid, index));
                }
                Read::Invitation { folder, uid, index } => {
                    let raw = self.source(&folder, uid);
                    self.emit(local::invitation_of(raw.as_deref(), self.seed.account, &folder, uid, index, &*self.seed.zones));
                }
            }
        }
    }

    fn emit(&self, e: Event) {
        let _ = self.seed.events.send(e);
        (self.seed.wake)();
    }

    fn unavailable(&self, folder: &str, uid: u32, reason: impl Into<String>) {
        self.emit(Event::MessageUnavailable { account: self.seed.account, folder: folder.to_owned(), uid, reason: reason.into() });
    }

    /// A message's source: from the cache, else among those downloaded lately, while its number
    /// still names it.
    fn source(&self, folder: &str, uid: u32) -> Option<Vec<u8>> {
        self.store.message(folder, uid).or_else(|| {
            let r = self.recent.iter().rev().find(|r| r.folder == folder && r.uid == uid)?;
            (id_of(&self.store, folder, uid).as_deref() == Some(r.id.as_str())).then(|| r.raw.clone())
        })
    }

    /// Shows a message: what the reading pane shows, as the worker shows it.
    fn show(&self, folder: &str, uid: u32, raw: &[u8]) {
        match mailalm_mime::parse(raw) {
            Some(parsed) => self.emit(Event::Message { account: self.seed.account, folder: folder.to_owned(), uid, parsed: Box::new(parsed), html: drafts::html_of(raw) }),
            None => self.unavailable(folder, uid, "This message could not be read."),
        }
    }

    /// Hands a read over to the worker, which signs in again first.
    fn hand_over(&self, read: Read) {
        let _ = self.seed.worker.send(read.into_command());
    }

    fn open(&mut self, folder: String, uid: u32) {
        if let Some(raw) = self.source(&folder, uid) {
            self.show(&folder, uid, &raw);
            return;
        }
        let Some(id) = id_of(&self.store, &folder, uid) else {
            self.unavailable(&folder, uid, "This message is no longer in the folder.");
            return;
        };
        // Not signed in yet, or the token ran out: the worker signs in, then opens it.
        let Some(token) = self.seed.access.get() else {
            self.hand_over(Read::Open { folder, uid });
            return;
        };
        match self.download(&token, &id) {
            Ok(Some(raw)) => {
                let Some(parsed) = mailalm_mime::parse(&raw) else {
                    self.unavailable(&folder, uid, "This message could not be read.");
                    return;
                };
                // To the worker before it is shown: what the user does next with it (an
                // invitation the worker reads) finds it in the cache.
                let kept = Downloaded { folder: folder.clone(), uid, id: id.clone(), raw: raw.clone() };
                let _ = self.seed.worker.send(Command::Downloaded(Box::new(kept)));
                let html = drafts::html_of(&raw);
                self.remember(Recent { folder: folder.clone(), uid, id, raw });
                self.emit(Event::Message { account: self.seed.account, folder, uid, parsed: Box::new(parsed), html });
            }
            Ok(None) => self.unavailable(&folder, uid, "This message is no longer on the server."),
            // The token ran out early, or was revoked: the worker signs in again (or says why it
            // can't), then opens it.
            Err(e) if e.is_auth() => {
                self.seed.access.refused(&token);
                self.client = None;
                self.hand_over(Read::Open { folder, uid });
            }
            Err(e) => {
                if e.is_fatal() {
                    self.client = None;
                }
                let reason = if matches!(e, NetError::Io(_) | NetError::Tls(_) | NetError::Closed(_)) {
                    format!("This message is not in the cache, and the server cannot be reached: {e}")
                } else {
                    e.to_string()
                };
                self.unavailable(&folder, uid, reason);
            }
        }
    }

    /// Downloads a message with `token` (the worker's, now) on the reader's own connection.
    fn download(&mut self, token: &str, id: &str) -> Result<Option<Vec<u8>>, NetError> {
        let api = self.seed.api;
        let (client, carried) = self.client.get_or_insert_with(|| (Client::new(api, token), token.to_owned()));
        if carried.as_str() != token {
            client.set_token(token);
            *carried = token.to_owned();
        }
        client.download(id)
    }

    fn remember(&mut self, r: Recent) {
        self.recent.retain(|o| !(o.folder == r.folder && o.uid == r.uid));
        if self.recent.len() >= RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(r);
    }
}

#[cfg(test)]
mod tests;
