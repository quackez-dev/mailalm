//! The local cache (PLAN.md, sections 6, 10.3 and C7): what MailALM shows and searches while
//! offline.
//!
//! One folder per account, under the user's local data folder:
//!
//! ```text
//! <base>/<account id>/
//!   folders.json              the folder list
//!   pending.json              changes not yet confirmed by the server, in order
//!   f-<key>/state.json        the folder's path, UIDVALIDITY and UIDNEXT
//!   f-<key>/index.json        the message summaries
//!   f-<key>/ids.json          Outlook: each message's local number and its id on the server
//!   f-<key>/<uid>.eml         a message, as the server sent it
//!   f-<key>/<uid>.txt         its text, for the search
//!   pim/                      calendars, events, tasks, contacts and their changes ([`pim`])
//!   rules.json                MailALM's own rules of the account, in order
//!   rules-mark.json           the newest Inbox message those rules have seen
//!   later.json                snoozed messages and follow-ups
//! ```
//!
//! `<key>` is a hash of the folder's path, so no name sent by a server ever becomes a file name.
//! Files are replaced in one step (written beside, then renamed): a crash leaves the old file or
//! the new one, never half of one. The cache is not encrypted (decision Q8): BitLocker and the
//! Windows session protect it.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};

use mailalm_model::later::{Later, Mark};
use mailalm_model::rules::Rule;
use mailalm_model::{AccountId, Change, Folder, Summary};
use serde::{Deserialize, Serialize};
use serde::de::DeserializeOwned;

pub mod pim;

pub use pim::{PimChange, PimState};

/// What the cache remembers of a folder between two syncs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderState {
    pub path: String,
    pub uidvalidity: u32,
    pub uidnext: u32,
    /// Outlook (Graph): where the next sync of the folder starts (its delta link). `uidnext` is
    /// then the next local number to give a message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    /// Gmail: every summary of the folder has its DMARC result (those of a cache written before
    /// MailALM read it were read again).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dmarc_read: bool,
    /// The version of the DMARC rules ([`mailalm_model::DMARC_RULES`]) the folder's results were
    /// last reset for: older, its `Unknown` results are looked at again.
    #[serde(default)]
    pub dmarc_version: u32,
    /// Outlook (Graph): a first pass of the folder cut short (`delta` is then `None`), to go on
    /// from where it stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
}

/// Where a first pass of an Outlook folder stopped: its next page, and the messages it listed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    /// The nextLink the pass was to ask for next.
    pub link: String,
    /// The numbers of the messages listed so far, as ranges (first, last): at the pass's end,
    /// those it never listed are gone from the folder.
    pub listed: Vec<(u32, u32)>,
}

impl Resume {
    /// The most numbers a pass's ranges may hold (far more than a pass lists).
    pub const MAX_LISTED: u64 = 2_000_000;

    /// Numbers as ranges, in order.
    pub fn ranges(numbers: &HashSet<u32>) -> Vec<(u32, u32)> {
        let mut sorted: Vec<u32> = numbers.iter().copied().collect();
        sorted.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::new();
        for n in sorted {
            match out.last_mut() {
                Some((_, last)) if last.checked_add(1) == Some(n) => *last = n,
                _ => out.push((n, n)),
            }
        }
        out
    }

    /// The numbers listed so far; `None` when the ranges hold more than [`Resume::MAX_LISTED`]
    /// (a damaged file: the pass starts over).
    pub fn numbers(&self) -> Option<HashSet<u32>> {
        let mut total: u64 = 0;
        for (first, last) in &self.listed {
            total += u64::from(last.checked_sub(*first)?) + 1;
            if total > Self::MAX_LISTED {
                return None;
            }
        }
        Some(self.listed.iter().flat_map(|(first, last)| *first..=*last).collect())
    }
}

/// A change waiting for the server, with the numbering of its folder when it was made: its
/// UIDVALIDITY (IMAP), or the generation of an Outlook folder's numbers (a resync numbers its
/// messages again from 1). A change made under another numbering names other messages: it is
/// dropped, never sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub change: Change,
    /// `None`: the folder had no state yet (or the change was kept before MailALM noted it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u32>,
}

/// An entry of `pending.json`: as written now, or a bare change as written before.
#[derive(Deserialize)]
#[serde(untagged)]
enum StoredPending {
    Now(Pending),
    Before(Change),
}

impl From<StoredPending> for Pending {
    fn from(p: StoredPending) -> Self {
        match p {
            StoredPending::Now(p) => p,
            StoredPending::Before(change) => Pending { change, generation: None },
        }
    }
}

/// Where MailALM's own rules stand in the Inbox: the newest message they have seen (its number).
/// Messages with a higher one are new to them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesMark {
    /// The Inbox's path when it was set (another Inbox starts over).
    pub inbox: String,
    pub uid: u32,
    /// Messages the user moved back into the Inbox (its new number comes with the next sync):
    /// MailALM's rules leave them alone, they didn't arrive from the server. Forgotten once seen,
    /// the oldest first past [`RulesMark::MAX_RETURNED`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub returned: Vec<Mark>,
}

impl RulesMark {
    pub const MAX_RETURNED: usize = 200;

    /// Notes a message the user moved into the Inbox.
    pub fn note_returned(&mut self, m: Mark) {
        self.returned.retain(|x| *x != m);
        self.returned.push(m);
        if self.returned.len() > Self::MAX_RETURNED {
            let extra = self.returned.len() - Self::MAX_RETURNED;
            self.returned.drain(..extra);
        }
    }
}

/// Whether an account's cache may still be written: shared by the engine and the worker's
/// [`Store`] (and its clones). Once [`CacheGate::close`] returned, no write is under way and none
/// starts: a worker still ending (its account removed, or started again after a change) never
/// writes over what comes after it, never makes a removed account's folder again.
#[derive(Clone, Debug, Default)]
pub struct CacheGate(Arc<RwLock<bool>>);

impl CacheGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Closes the cache for good, once the writes under way are done.
    pub fn close(&self) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = true;
    }

    pub fn is_closed(&self) -> bool {
        *self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds the gate open while the caller writes; an error when it is closed.
    fn open(&self) -> io::Result<RwLockReadGuard<'_, bool>> {
        let guard = self.0.read().unwrap_or_else(PoisonError::into_inner);
        if *guard {
            return Err(io::Error::other("the account's cache is closed: its worker was stopped"));
        }
        Ok(guard)
    }
}

/// One account's cache.
#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
    gate: CacheGate,
}

impl Store {
    /// Opens (and creates) the cache of an account under `base`.
    pub fn open(base: &Path, account: AccountId) -> io::Result<Self> {
        Self::open_with(base, account, CacheGate::new())
    }

    /// Opens (and creates) the cache of an account under `base` for a worker the engine may stop:
    /// once `gate` is closed, every write fails (reads go on).
    pub fn open_with(base: &Path, account: AccountId, gate: CacheGate) -> io::Result<Self> {
        let root = base.join(account.0.to_string());
        {
            let _open = gate.open()?;
            fs::create_dir_all(&root)?;
        }
        Ok(Self { root, gate })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether the cache was closed (its worker stopped): nothing is written any more.
    pub fn is_closed(&self) -> bool {
        self.gate.is_closed()
    }

    /// Runs `write` (something kept elsewhere for the account, such as its sign-in) only while
    /// the cache is open, holding it open meanwhile: `None` when it is closed. A worker stopped
    /// for its account's removal never keeps a sign-in after the engine forgot it.
    pub fn while_open<T>(&self, write: impl FnOnce() -> T) -> Option<T> {
        let _open = self.gate.open().ok()?;
        Some(write())
    }

    /// Removes the whole cache of an account (when the account is removed).
    pub fn delete_all(self) -> io::Result<()> {
        match fs::remove_dir_all(&self.root) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    pub fn folders(&self) -> Vec<Folder> {
        read_json(&self.root.join("folders.json")).unwrap_or_default()
    }

    pub fn save_folders(&self, folders: &[Folder]) -> io::Result<()> {
        let _open = self.gate.open()?;
        write_json(&self.root.join("folders.json"), &folders)
    }

    /// Removes the cache of folders the server no longer lists.
    pub fn forget_folders_except(&self, keep: &[Folder]) -> io::Result<()> {
        let _open = self.gate.open()?;
        let keep: Vec<String> = keep.iter().map(|f| dir_name(&f.path)).collect();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("f-") && entry.path().is_dir() && !keep.contains(&name) {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(())
    }

    fn folder_dir(&self, path: &str) -> PathBuf {
        self.root.join(dir_name(path))
    }

    pub fn folder_state(&self, path: &str) -> Option<FolderState> {
        read_json::<FolderState>(&self.folder_dir(path).join("state.json")).filter(|s| s.path == path)
    }

    pub fn save_folder_state(&self, state: &FolderState) -> io::Result<()> {
        let _open = self.gate.open()?;
        let dir = self.folder_dir(&state.path);
        fs::create_dir_all(&dir)?;
        write_json(&dir.join("state.json"), state)
    }

    /// Forgets everything kept for a folder (its UIDVALIDITY changed: every UID is new). The
    /// Inbox's numbers start over: MailALM's rules start again from where it will stand (they
    /// never take its old messages for new ones).
    pub fn clear_folder(&self, path: &str) -> io::Result<()> {
        let _open = self.gate.open()?;
        if self.rules_mark().is_some_and(|m| m.inbox == path) {
            match fs::remove_file(self.root.join("rules-mark.json")) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        match fs::remove_dir_all(self.folder_dir(path)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// The folder's summaries, newest first.
    pub fn summaries(&self, path: &str) -> Vec<Summary> {
        read_json(&self.folder_dir(path).join("index.json")).unwrap_or_default()
    }

    pub fn save_summaries(&self, path: &str, summaries: &[Summary]) -> io::Result<()> {
        let _open = self.gate.open()?;
        let dir = self.folder_dir(path);
        fs::create_dir_all(&dir)?;
        write_json(&dir.join("index.json"), &summaries)
    }

    /// A message as the server sent it, if it is in the cache.
    pub fn message(&self, path: &str, uid: u32) -> Option<Vec<u8>> {
        fs::read(self.folder_dir(path).join(format!("{uid}.eml"))).ok()
    }

    pub fn has_message(&self, path: &str, uid: u32) -> bool {
        self.folder_dir(path).join(format!("{uid}.eml")).is_file()
    }

    /// Keeps a message and its text (for the search).
    pub fn save_message(&self, path: &str, uid: u32, raw: &[u8], text: &str) -> io::Result<()> {
        let _open = self.gate.open()?;
        let dir = self.folder_dir(path);
        fs::create_dir_all(&dir)?;
        write_atomic(&dir.join(format!("{uid}.eml")), raw)?;
        write_atomic(&dir.join(format!("{uid}.txt")), text.as_bytes())
    }

    /// The text kept for the search, if the message is in the cache.
    pub fn text(&self, path: &str, uid: u32) -> Option<String> {
        fs::read_to_string(self.folder_dir(path).join(format!("{uid}.txt"))).ok()
    }

    /// Forgets messages (moved, deleted, or gone from the server).
    pub fn remove_messages(&self, path: &str, uids: &[u32]) -> io::Result<()> {
        let _open = self.gate.open()?;
        let dir = self.folder_dir(path);
        for uid in uids {
            for ext in ["eml", "txt"] {
                match fs::remove_file(dir.join(format!("{uid}.{ext}"))) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Outlook (Graph): the local number of each message of the folder and its id on the server.
    pub fn ids(&self, path: &str) -> Vec<(u32, String)> {
        read_json(&self.folder_dir(path).join("ids.json")).unwrap_or_default()
    }

    pub fn save_ids(&self, path: &str, ids: &[(u32, String)]) -> io::Result<()> {
        let _open = self.gate.open()?;
        let dir = self.folder_dir(path);
        fs::create_dir_all(&dir)?;
        write_json(&dir.join("ids.json"), &ids)
    }

    /// Adds one message to a folder kept only on this computer (imported mail): see
    /// [`Store::import_messages`]. Its new UID.
    pub fn import_message(&self, path: &str, raw: &[u8], summary: Summary, text: &str) -> io::Result<u32> {
        let uids = self.import_messages(path, vec![(raw.to_vec(), summary, text.to_owned())])?;
        uids.first().copied().ok_or_else(|| io::Error::other("the message was not added"))
    }

    /// Adds messages to a folder kept only on this computer (imported mail): each `(raw message,
    /// its summary, its text for the search)` gets the next UID of the folder (the summary's
    /// own `uid` is replaced), its files, and its line in the folder's index; the folder's state
    /// is created when it has none. Their new UIDs, in order.
    ///
    /// Only for a folder no server syncs: a server's next sync would give its own messages the
    /// same UIDs. The index is read and written once for the whole batch, so a large import
    /// goes in batches of a few hundred messages.
    pub fn import_messages(&self, path: &str, batch: Vec<(Vec<u8>, Summary, String)>) -> io::Result<Vec<u32>> {
        let mut state = self.folder_state(path).unwrap_or_else(|| FolderState { path: path.to_owned(), uidvalidity: 1, uidnext: 1, delta: None, ..FolderState::default() });
        let mut summaries = self.summaries(path);
        let highest = summaries.iter().map(|s| s.uid).max().unwrap_or(0);
        let mut next = state.uidnext.max(highest.saturating_add(1)).max(1);
        let mut uids = Vec::with_capacity(batch.len());
        for (raw, mut summary, text) in batch {
            if next == u32::MAX {
                break;
            }
            self.save_message(path, next, &raw, &text)?;
            summary.uid = next;
            summaries.push(summary);
            uids.push(next);
            next += 1;
        }
        // Newest first, as the folder's index is kept.
        summaries.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.uid.cmp(&a.uid)));
        self.save_summaries(path, &summaries)?;
        state.uidnext = next;
        self.save_folder_state(&state)?;
        if uids.is_empty() && next == u32::MAX {
            return Err(io::Error::other("this folder holds as many messages as it can"));
        }
        Ok(uids)
    }

    /// Changes waiting for the server, oldest first.
    pub fn pending(&self) -> Vec<Change> {
        self.pending_entries().into_iter().map(|p| p.change).collect()
    }

    /// Changes waiting for the server with their folders' numbering, oldest first.
    pub fn pending_entries(&self) -> Vec<Pending> {
        read_json::<Vec<StoredPending>>(&self.root.join("pending.json")).unwrap_or_default().into_iter().map(Pending::from).collect()
    }

    pub fn save_pending(&self, changes: &[Pending]) -> io::Result<()> {
        let _open = self.gate.open()?;
        write_json(&self.root.join("pending.json"), &changes)
    }

    /// Keeps a change for the server after the others, with its folder's numbering now
    /// ([`FolderState::uidvalidity`]).
    pub fn push_pending(&self, change: Change) -> io::Result<()> {
        let generation = self.folder_state(change.folder()).map(|s| s.uidvalidity);
        let mut pending = self.pending_entries();
        pending.push(Pending { change, generation });
        self.save_pending(&pending)
    }

    /// MailALM's own rules of the account, in the order they run.
    pub fn rules(&self) -> Vec<Rule> {
        read_json(&self.root.join("rules.json")).unwrap_or_default()
    }

    pub fn save_rules(&self, rules: &[Rule]) -> io::Result<()> {
        let _open = self.gate.open()?;
        write_json(&self.root.join("rules.json"), &rules)
    }

    /// Where MailALM's own rules stand in the Inbox; `None` before they first ran.
    pub fn rules_mark(&self) -> Option<RulesMark> {
        read_json(&self.root.join("rules-mark.json"))
    }

    pub fn save_rules_mark(&self, mark: &RulesMark) -> io::Result<()> {
        let _open = self.gate.open()?;
        write_json(&self.root.join("rules-mark.json"), mark)
    }

    /// The snoozed messages and the follow-ups.
    pub fn later(&self) -> Later {
        read_json(&self.root.join("later.json")).unwrap_or_default()
    }

    pub fn save_later(&self, later: &Later) -> io::Result<()> {
        let _open = self.gate.open()?;
        write_json(&self.root.join("later.json"), later)
    }
}

/// The name of a folder's cache directory: `f-` and a hash of its path (FNV-1a, 64 bits). Stable
/// from one run to the next; `state.json` keeps the path, checked on reading.
pub fn dir_name(path: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("f-{h:016x}")
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    write_atomic(path, &bytes)
}

/// Writes a file beside the target, flushes it to the disk, then renames it over the target. The
/// file beside has a name of its own for each write (the process and a counter): two writes of
/// the same file at once never write into each other's.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}-{}.tmp", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)));
    let tmp = PathBuf::from(tmp);
    let written = write_then_rename(&tmp, path, bytes);
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

fn write_then_rename(tmp: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    {
        let mut f = fs::File::create(tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(tmp, path)
}

/// The mark left beside an account's cache while it is being removed: a removal cut short (a file
/// in use) is finished at the next start ([`finish_removals`]).
fn removal_mark(base: &Path, account: AccountId) -> PathBuf {
    base.join(format!("{}.removed", account.0))
}

/// Removes the whole cache of an account (its account removed). The engine stopped its worker
/// first. A mark is left beside it until it is all gone, so that a removal that fails half way
/// is finished later ([`finish_removals`]).
pub fn remove_account(base: &Path, account: AccountId) -> io::Result<()> {
    let root = base.join(account.0.to_string());
    if !root.exists() {
        return Ok(());
    }
    let mark = removal_mark(base, account);
    write_atomic(&mark, b"")?;
    match fs::remove_dir_all(&root) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    match fs::remove_file(&mark) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Finishes the removals cut short (see [`remove_account`]); before any worker starts. The
/// accounts whose cache could still not be removed, with why.
pub fn finish_removals(base: &Path) -> Vec<(AccountId, io::Error)> {
    let Ok(entries) = fs::read_dir(base) else { return Vec::new() };
    let mut failed = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".removed").and_then(|n| n.parse::<u32>().ok()) else { continue };
        let account = AccountId(id);
        let root = base.join(id.to_string());
        let done = match fs::remove_dir_all(&root) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => fs::remove_file(entry.path()),
        };
        if let Err(e) = done {
            failed.push((account, e));
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;
    use mailalm_model::{FolderRole, Person};

    /// A fresh directory for one test, under the system's temp folder.
    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mailalm-store-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn folder(path: &str) -> Folder {
        Folder { path: path.into(), wire: path.into(), delimiter: Some('/'), role: FolderRole::Other, total: 0, unread: 0 }
    }

    /// A summary written before MailALM read the DMARC result is "unchecked" (the sync reads it
    /// again); one looked at keeps its "unknown"; a folder state written before is not yet read.
    #[test]
    fn an_older_cache_has_its_dmarc_results_unchecked() {
        let old = r#"{"uid":3,"from":{"name":"","address":"zoe@example.com"},"to":[],"cc":[],"subject":"","date":0,"flags":{"seen":true,"flagged":false,"answered":false,"draft":false},"size":1,"has_attachments":false,"preview":"","message_id":""}"#;
        let old: Summary = serde_json::from_str(old).expect("a summary");
        assert_eq!(old.dmarc, mailalm_model::SenderDmarc::Unchecked);
        let mut looked = old.clone();
        looked.dmarc = mailalm_model::SenderDmarc::Unknown;
        let back: Summary = serde_json::from_str(&serde_json::to_string(&looked).expect("json")).expect("a summary");
        assert_eq!(back.dmarc, mailalm_model::SenderDmarc::Unknown);
        let state: FolderState = serde_json::from_str(r#"{"path":"INBOX","uidvalidity":1,"uidnext":2}"#).expect("a state");
        assert!(!state.dmarc_read);
        assert_eq!(state.dmarc_version, 0, "written before: its unknown results are looked at again");
    }

    #[test]
    fn folders_summaries_and_messages_round_trip() {
        let base = temp("round-trip");
        let s = Store::open(&base, AccountId(3)).expect("open");
        s.save_folders(&[folder("INBOX"), folder("Work/2026")]).expect("folders");
        assert_eq!(s.folders().len(), 2);

        let sum = Summary { uid: 7, subject: "Hello".into(), from: Person { name: "Zoe".into(), address: "z@x.example".into() }, ..Summary::default() };
        s.save_summaries("Work/2026", std::slice::from_ref(&sum)).expect("summaries");
        assert_eq!(s.summaries("Work/2026"), vec![sum]);
        assert!(s.summaries("INBOX").is_empty());

        s.save_message("Work/2026", 7, b"raw", "text").expect("message");
        assert!(s.has_message("Work/2026", 7));
        assert_eq!(s.message("Work/2026", 7).as_deref(), Some(&b"raw"[..]));
        assert_eq!(s.text("Work/2026", 7).as_deref(), Some("text"));
        s.remove_messages("Work/2026", &[7, 8]).expect("remove");
        assert!(!s.has_message("Work/2026", 7));

        let state = FolderState { path: "Work/2026".into(), uidvalidity: 5, uidnext: 9, delta: Some("https://graph.example/delta".into()), dmarc_read: true, dmarc_version: 2, resume: None };
        s.save_ids("Work/2026", &[(1, "AAMk-1".into())]).expect("ids");
        assert_eq!(s.ids("Work/2026"), vec![(1, "AAMk-1".to_string())]);
        s.save_folder_state(&state).expect("state");
        assert_eq!(s.folder_state("Work/2026"), Some(state));
        s.clear_folder("Work/2026").expect("clear");
        assert_eq!(s.folder_state("Work/2026"), None);

        s.save_folders(&[folder("INBOX")]).expect("folders");
        s.save_summaries("Gone", &[]).expect("summaries");
        s.forget_folders_except(&s.folders()).expect("forget");
        assert!(!s.root().join(dir_name("Gone")).exists());

        s.delete_all().expect("delete");
        assert!(!base.join("3").exists());
        let _ = fs::remove_dir_all(&base);
    }

    /// Rules, where they stand, snoozed messages and follow-ups are kept; a cache written before
    /// summaries had their thread reads as it was.
    #[test]
    fn rules_and_later_are_kept() {
        use mailalm_model::later::{Mark, Snoozed};
        use mailalm_model::rules::{Action, Condition, Where};
        let base = temp("rules-later");
        let s = Store::open(&base, AccountId(5)).expect("open");
        assert!(s.rules().is_empty() && s.rules_mark().is_none() && s.later() == Later::default());
        let rule = Rule::new("News", Where::Local, vec![Condition::From(vec!["news@".into()])], vec![Action::MarkRead]);
        s.save_rules(std::slice::from_ref(&rule)).expect("rules");
        assert_eq!(s.rules(), vec![rule]);
        let mark = RulesMark { inbox: "INBOX".into(), uid: 42, returned: vec![Mark { message_id: "m@x".into(), ..Mark::default() }] };
        s.save_rules_mark(&mark).expect("mark");
        assert_eq!(s.rules_mark(), Some(mark));
        let mut later = Later::default();
        later.snooze(Snoozed { mark: Mark { message_id: "m@x".into(), ..Mark::default() }, until: 10, since: 1 });
        s.save_later(&later).expect("later");
        assert_eq!(s.later(), later);

        let old = r#"[{"uid":3,"from":{"name":"","address":"a@b"},"to":[],"cc":[],"subject":"s","date":1,"flags":{"seen":true,"flagged":false,"answered":false,"draft":false},"size":0,"has_attachments":false,"preview":"","message_id":"m@x"}]"#;
        fs::create_dir_all(s.root().join(dir_name("INBOX"))).expect("dir");
        fs::write(s.root().join(dir_name("INBOX")).join("index.json"), old).expect("old index");
        let read = s.summaries("INBOX");
        assert_eq!(read.len(), 1);
        assert!(read[0].in_reply_to.is_empty() && read[0].references.is_empty() && read[0].thread.is_empty() && read[0].categories.is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn imported_messages_take_the_next_uids() {
        let base = temp("import");
        let s = Store::open(&base, AccountId(4)).expect("open");
        let old = Summary { uid: 5, date: 100, ..Summary::default() };
        s.save_summaries("Imported/Old", std::slice::from_ref(&old)).expect("summaries");
        let one = s.import_message("Imported/Old", b"one", Summary { uid: 99, date: 300, ..Summary::default() }, "one").expect("import");
        assert_eq!(one, 6, "after the highest UID the folder has");
        let more = s
            .import_messages("Imported/Old", vec![(b"two".to_vec(), Summary { date: 200, ..Summary::default() }, "two".into()), (b"three".to_vec(), Summary::default(), "three".into())])
            .expect("batch");
        assert_eq!(more, vec![7, 8]);
        assert_eq!(s.message("Imported/Old", 7).as_deref(), Some(&b"two"[..]));
        assert_eq!(s.text("Imported/Old", 8).as_deref(), Some("three"));
        let order: Vec<u32> = s.summaries("Imported/Old").iter().map(|m| m.uid).collect();
        assert_eq!(order, vec![6, 7, 5, 8], "newest first");
        assert_eq!(s.folder_state("Imported/Old").map(|st| st.uidnext), Some(9));
        // A new folder starts at 1.
        assert_eq!(s.import_message("New", b"x", Summary::default(), "").expect("new"), 1);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn pending_changes_keep_their_order() {
        let base = temp("pending");
        let s = Store::open(&base, AccountId(1)).expect("open");
        let changes = vec![
            Change::SetSeen { folder: "INBOX".into(), uids: vec![1, 2], seen: true },
            Change::Move { folder: "INBOX".into(), uids: vec![2], to: "Archive".into() },
        ];
        for c in &changes {
            s.push_pending(c.clone()).expect("push");
        }
        assert_eq!(s.pending(), changes);
        let _ = fs::remove_dir_all(&base);
    }

    /// Each change keeps its folder's numbering; a file written before (bare changes) reads as
    /// changes of no known numbering.
    #[test]
    fn pending_changes_keep_their_folders_numbering() {
        let base = temp("pending-generation");
        let s = Store::open(&base, AccountId(2)).expect("open");
        s.save_folder_state(&FolderState { path: "INBOX".into(), uidvalidity: 77, uidnext: 5, ..FolderState::default() }).expect("state");
        let seen = Change::SetSeen { folder: "INBOX".into(), uids: vec![3], seen: true };
        let moved = Change::Move { folder: "Other".into(), uids: vec![1], to: "INBOX".into() };
        s.push_pending(seen.clone()).expect("push");
        s.push_pending(moved.clone()).expect("push");
        assert_eq!(s.pending_entries(), vec![Pending { change: seen.clone(), generation: Some(77) }, Pending { change: moved.clone(), generation: None }]);
        let before = serde_json::to_vec(&[seen.clone(), moved]).expect("json");
        fs::write(s.root().join("pending.json"), before).expect("write");
        assert_eq!(s.pending_entries().first(), Some(&Pending { change: seen, generation: None }));
        assert_eq!(s.pending().len(), 2);
        // The Inbox started over: so do the rules' mark, not another folder's.
        s.save_rules_mark(&RulesMark { inbox: "INBOX".into(), uid: 42, returned: Vec::new() }).expect("mark");
        s.clear_folder("Other").expect("clear");
        assert!(s.rules_mark().is_some());
        s.clear_folder("INBOX").expect("clear");
        assert_eq!(s.rules_mark(), None);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn folder_names_never_reach_the_disk() {
        for hostile in ["../../Windows", "CON", "a\\b", "名前", ""] {
            let d = dir_name(hostile);
            assert!(d.starts_with("f-") && d.len() == 18 && d[2..].chars().all(|c| c.is_ascii_hexdigit()));
        }
        assert_ne!(dir_name("INBOX"), dir_name("Inbox"));
    }

    /// A closed cache refuses every write and makes no folder again; reads go on.
    #[test]
    fn a_closed_cache_writes_nothing() {
        let base = temp("closed");
        let gate = CacheGate::new();
        let s = Store::open_with(&base, AccountId(6), gate.clone()).expect("open");
        s.save_folders(&[folder("INBOX")]).expect("folders");
        assert_eq!(s.while_open(|| 7), Some(7));
        gate.close();
        assert!(s.is_closed() && s.clone().is_closed());
        assert!(s.save_summaries("INBOX", &[Summary::default()]).is_err());
        assert!(s.save_message("Work", 1, b"raw", "text").is_err());
        assert!(!s.root().join(dir_name("Work")).exists(), "no folder made");
        assert!(s.save_pim_pending(&[]).is_err());
        assert_eq!(s.while_open(|| 7), None);
        assert_eq!(s.folders().len(), 1, "still read");
        fs::remove_dir_all(s.root()).expect("removed");
        assert!(Store::open_with(&base, AccountId(6), gate).is_err());
        assert!(!base.join("6").exists(), "a closed cache is never made again");
        let _ = fs::remove_dir_all(&base);
    }

    /// A removed account's cache goes whole; a removal cut short is finished later. Every write
    /// leaves only its file.
    #[test]
    fn a_removed_accounts_cache_goes() {
        let base = temp("removed");
        let s = Store::open(&base, AccountId(8)).expect("open");
        s.save_folders(&[folder("INBOX")]).expect("folders");
        s.save_folders(&[folder("INBOX"), folder("Sent")]).expect("again");
        let names: Vec<String> = fs::read_dir(s.root()).expect("dir").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["folders.json"], "nothing left beside it");
        remove_account(&base, AccountId(8)).expect("remove");
        assert!(!base.join("8").exists() && !removal_mark(&base, AccountId(8)).exists());
        remove_account(&base, AccountId(8)).expect("already gone");
        // A removal cut short: the mark is there, the cache too.
        let s = Store::open(&base, AccountId(9)).expect("open");
        s.save_folders(&[folder("INBOX")]).expect("folders");
        fs::write(removal_mark(&base, AccountId(9)), b"").expect("mark");
        let kept = Store::open(&base, AccountId(10)).expect("open");
        assert!(finish_removals(&base).is_empty());
        assert!(!base.join("9").exists() && !removal_mark(&base, AccountId(9)).exists());
        assert!(kept.folders().is_empty());
        assert!(base.join("10").exists(), "another account's cache stays");
        let _ = fs::remove_dir_all(&base);
    }

    /// A first pass cut short keeps the messages it listed as ranges; damaged ranges start it over.
    #[test]
    fn a_pass_cut_short_keeps_what_it_listed() {
        let listed: HashSet<u32> = [1, 2, 3, 7, 9, 10, u32::MAX].into_iter().collect();
        let r = Resume { link: "https://graph.example/next".into(), listed: Resume::ranges(&listed) };
        assert_eq!(r.listed, vec![(1, 3), (7, 7), (9, 10), (u32::MAX, u32::MAX)]);
        assert_eq!(r.numbers(), Some(listed));
        assert_eq!(Resume { listed: vec![(5, 4)], ..r.clone() }.numbers(), None);
        assert_eq!(Resume { listed: vec![(1, u32::MAX)], ..r.clone() }.numbers(), None);
        let state = FolderState { path: "Inbox".into(), uidvalidity: 2, uidnext: 11, resume: Some(r), ..FolderState::default() };
        let back: FolderState = serde_json::from_str(&serde_json::to_string(&state).expect("json")).expect("state");
        assert_eq!(back, state);
    }

    #[test]
    fn a_damaged_file_reads_as_empty() {
        let base = temp("damaged");
        let s = Store::open(&base, AccountId(1)).expect("open");
        fs::write(s.root().join("folders.json"), b"{not json").expect("write");
        assert!(s.folders().is_empty());
        let _ = fs::remove_dir_all(&base);
    }
}
