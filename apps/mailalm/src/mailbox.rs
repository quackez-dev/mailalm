//! What the interface knows of each account, kept up to date from the engine's events.

use std::collections::{HashMap, HashSet};

use mailalm_engine::{Event, Link, Reviewed, SenderRule};
use mailalm_mime::{HtmlBody, Parsed};
use mailalm_model::later::{FollowUp, Snoozed};
use mailalm_model::rules::Rule;
use mailalm_model::{AccountId, Folder, FolderRole, Person, Summary};

/// One account, as the interface shows it.
#[derive(Debug)]
pub struct AccountState {
    pub folders: Vec<Folder>,
    /// Each folder's summaries, newest first.
    pub summaries: HashMap<String, Vec<Summary>>,
    pub link: Link,
    pub link_detail: String,
    pub activity: Option<String>,
    /// The senders blocked or allowed on the server (Gmail filters), once listed.
    pub sender_rules: Option<Vec<SenderRule>>,
    /// The account's rules (the server's, then MailALM's own), once listed (C5).
    pub rules: Option<Vec<Rule>>,
    /// The snoozed messages and follow-ups, once listed (C2).
    pub snoozed: Vec<Snoozed>,
    pub follow_ups: Vec<FollowUp>,
}

impl Default for AccountState {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            summaries: HashMap::new(),
            link: Link::Idle,
            link_detail: String::new(),
            activity: None,
            sender_rules: None,
            rules: None,
            snoozed: Vec::new(),
            follow_ups: Vec::new(),
        }
    }
}

impl AccountState {
    pub fn folder_with_role(&self, role: FolderRole) -> Option<&Folder> {
        self.folders.iter().find(|f| f.role == role)
    }

    pub fn inbox(&self) -> Option<&Folder> {
        self.folder_with_role(FolderRole::Inbox)
    }

    pub fn folder(&self, path: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.path == path)
    }

    pub fn summary(&self, folder: &str, uid: u32) -> Option<&Summary> {
        self.summaries.get(folder).and_then(|v| v.iter().find(|s| s.uid == uid))
    }

    pub fn unread_inbox(&self) -> u32 {
        self.inbox().map_or(0, |f| f.unread)
    }

    /// CraftTools: UI-4. Whether `address` corresponds with this account, as its cached mail
    /// shows: a message from it in any folder, or one to it (To, Cc) in the Sent folder. Changing
    /// a message's sender asks first when a recipient doesn't (PLAN 4.3). Mail not cached yet
    /// counts as never written: the question is asked rather than skipped.
    pub fn knows(&self, address: &str) -> bool {
        let address = address.trim();
        if address.is_empty() {
            return true;
        }
        let same = |p: &Person| p.address.trim().eq_ignore_ascii_case(address);
        self.summaries.iter().any(|(path, list)| {
            let sent = self.folder(path).is_some_and(|f| f.role == FolderRole::Sent);
            list.iter().any(|s| same(&s.from) || (sent && s.to.iter().chain(&s.cc).any(same)))
        })
    }
}

/// The message open in the reading pane.
#[derive(Debug)]
pub struct Reading {
    pub key: MessageKey,
    pub parsed: Option<Box<Parsed>>,
    /// Its HTML version, until the reading pane takes it.
    pub html: Option<Box<HtmlBody>>,
    pub error: Option<String>,
}

/// A message: its account, its folder and its UID.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MessageKey {
    pub account: AccountId,
    pub folder: String,
    pub uid: u32,
}

/// Every account's state, from the events.
#[derive(Debug, Default)]
pub struct Mailboxes {
    pub accounts: HashMap<AccountId, AccountState>,
    /// Goes up at every change of folders or summaries: the message list is rebuilt then.
    pub generation: u64,
}

/// What an event means for the rest of the interface, beyond the state kept here.
pub enum Outcome {
    None,
    Message { key: MessageKey, parsed: Box<Parsed>, html: Option<Box<HtmlBody>> },
    MessageUnavailable { key: MessageKey, reason: String },
    Notice(String),
    Error(String),
    /// A message sent by an account's worker (named by its subject).
    Sent { account: AccountId, subject: String },
    SendFailed { account: AccountId, text: String, message: Box<mailalm_mime::Outgoing> },
    SearchResults { account: AccountId, id: u64, hits: Vec<(String, Summary)> },
    /// An attachment the user asked to review.
    Attachment { key: MessageKey, index: usize, result: Result<Box<Reviewed>, String> },
    /// A draft saved on the server, or not: the account, and the save's request.
    Draft { account: AccountId, request: u64, result: Result<String, String> },
    /// The cached messages a rule being edited would touch.
    RulePreview { account: AccountId, id: u64, hits: Vec<(String, Summary)> },
    /// No answer came to a followed message by its date.
    FollowUpDue { account: AccountId, follow_up: Box<FollowUp> },
    /// What a server's search found, or why it couldn't search.
    ServerResults { account: AccountId, id: u64, result: Result<Vec<(String, Summary)>, String> },
    /// The outcome of a rule change or listing an MCP call waits for.
    RuleDone { account: AccountId, ticket: u64, result: Result<mailalm_engine::RulesDone, String> },
    /// Unread messages new in an account's Inbox (see [`arrivals`]), newest first.
    NewMail { account: AccountId, folder: String, summaries: Vec<Summary> },
}

/// How old a new message may be and still be announced: mail that waited on the server while
/// MailALM was closed, a few days at most. A message dated earlier (one moved back to the Inbox,
/// one the server lists again) is not news.
const ANNOUNCED_WITHIN: i64 = 3 * 86_400;

/// The messages of a folder's new listing that are news: unread, recent, neither their
/// Message-ID nor their UID in the listing before (a UIDVALIDITY change keeps the Message-IDs; an
/// Outlook message repaired from a partial entry keeps its UID). A first listing of the folder
/// (`old` empty: the cache of a new account) announces nothing.
pub(crate) fn arrivals(old: &[Summary], new: &[Summary], now: i64) -> Vec<Summary> {
    if old.is_empty() {
        return Vec::new();
    }
    let ids: HashSet<&str> = old.iter().map(|s| s.message_id.as_str()).filter(|id| !id.is_empty()).collect();
    let uids: HashSet<u32> = old.iter().map(|s| s.uid).collect();
    let mut fresh: Vec<Summary> = new
        .iter()
        .filter(|s| !s.flags.seen && !s.flags.draft && s.date >= now - ANNOUNCED_WITHIN)
        .filter(|s| !uids.contains(&s.uid) && (s.message_id.is_empty() || !ids.contains(s.message_id.as_str())))
        .cloned()
        .collect();
    fresh.sort_by(|a, b| b.date.cmp(&a.date));
    fresh
}

impl Mailboxes {
    pub fn account(&self, id: AccountId) -> Option<&AccountState> {
        self.accounts.get(&id)
    }

    pub fn forget(&mut self, id: AccountId) {
        self.accounts.remove(&id);
        self.generation += 1;
    }

    pub fn apply(&mut self, e: Event) -> Outcome {
        let account = e.account();
        let state = self.accounts.entry(account).or_default();
        match e {
            Event::Folders { folders, .. } => {
                state.summaries.retain(|path, _| folders.iter().any(|f| &f.path == path));
                state.folders = folders;
                self.generation += 1;
                Outcome::None
            }
            Event::Summaries { folder, summaries, .. } => {
                // New mail in the Inbox, for the popup (Settings, Notifications).
                let fresh = match state.summaries.get(&folder) {
                    Some(old) if state.inbox().is_some_and(|f| f.path == folder) => arrivals(old, &summaries, crate::time::now()),
                    _ => Vec::new(),
                };
                state.summaries.insert(folder.clone(), summaries);
                self.generation += 1;
                if fresh.is_empty() {
                    Outcome::None
                } else {
                    Outcome::NewMail { account, folder, summaries: fresh }
                }
            }
            Event::Message { folder, uid, parsed, html, .. } => Outcome::Message { key: MessageKey { account, folder, uid }, parsed, html },
            Event::Draft { compose, result, .. } => Outcome::Draft { account, request: compose, result },
            Event::MessageUnavailable { folder, uid, reason, .. } => Outcome::MessageUnavailable { key: MessageKey { account, folder, uid }, reason },
            Event::Link { link, detail, .. } => {
                state.link = link;
                state.link_detail = detail;
                Outcome::None
            }
            Event::Activity { text, .. } => {
                state.activity = text;
                Outcome::None
            }
            // The engine writes in English; the texts the table knows are shown translated (a
            // meeting message refused: `crate::invitation::ENGINE_REFUSALS`).
            Event::Error { text, .. } => Outcome::Error(crate::i18n::tr_text(text)),
            Event::Sent { subject, .. } => Outcome::Sent { account, subject },
            Event::SendFailed { text, message, .. } => Outcome::SendFailed { account, text, message },
            Event::SearchResults { id, hits, .. } => Outcome::SearchResults { account, id, hits },
            Event::SenderRules { rules, .. } => {
                state.sender_rules = Some(rules);
                Outcome::None
            }
            Event::Attachment { folder, uid, index, result, .. } => Outcome::Attachment { key: MessageKey { account, folder, uid }, index, result },
            Event::Notice { text, .. } => Outcome::Notice(text),
            // Calendars, tasks, contacts and invitations are the agenda's (`agenda::Pim::take`).
            // What a Google account was granted is the settings' (`ui.rs`, `poll`).
            Event::Calendars { .. } | Event::Tasks { .. } | Event::Contacts { .. } | Event::ContactPhoto { .. } | Event::GoogleGrants { .. } | Event::Invitation { .. } => {
                Outcome::None
            }
            Event::Rules { rules, .. } => {
                state.rules = Some(rules);
                Outcome::None
            }
            Event::Later { snoozed, follow_ups, .. } => {
                state.snoozed = snoozed;
                state.follow_ups = follow_ups;
                // The list shows the follow-ups that came without an answer ("No reply yet").
                self.generation += 1;
                Outcome::None
            }
            Event::RulePreview { id, hits, .. } => Outcome::RulePreview { account, id, hits },
            Event::RuleDone { ticket, result, .. } => Outcome::RuleDone { account, ticket, result },
            Event::FollowUpDue { follow_up, .. } => Outcome::FollowUpDue { account, follow_up },
            Event::ServerResults { id, result, .. } => Outcome::ServerResults { account, id, result },
        }
    }
}

#[cfg(test)]
mod tests {
    use mailalm_model::Flags;

    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn mail(uid: u32, id: &str, date: i64, seen: bool) -> Summary {
        Summary { uid, message_id: id.to_owned(), date, flags: Flags { seen, ..Flags::default() }, ..Summary::default() }
    }

    #[test]
    fn only_unread_recent_unknown_messages_are_news() {
        let old = vec![mail(1, "a@x", NOW - 600, false)];
        let new = vec![
            mail(1, "a@x", NOW - 600, false),
            mail(2, "b@x", NOW - 60, false),
            mail(3, "c@x", NOW - 30, true),
            mail(4, "d@x", NOW - 10 * 86_400, false),
            mail(5, "e@x", NOW - 5, false),
        ];
        let uids: Vec<u32> = arrivals(&old, &new, NOW).iter().map(|s| s.uid).collect();
        assert_eq!(uids, vec![5, 2], "newest first; read and old messages are not news");
    }

    /// CraftTools: UI-4. Who wrote to an account, or was written to from it, is known to it.
    #[test]
    fn an_account_knows_who_corresponds_with_it() {
        let folder = |path: &str, role: FolderRole| Folder { path: path.to_owned(), wire: path.to_owned(), delimiter: Some('/'), role, total: 0, unread: 0 };
        let person = |address: &str| Person { name: String::new(), address: address.to_owned() };
        let mut state = AccountState { folders: vec![folder("INBOX", FolderRole::Inbox), folder("Sent", FolderRole::Sent), folder("Notes", FolderRole::Other)], ..AccountState::default() };
        state.summaries.insert("INBOX".into(), vec![Summary { from: person("Ana@Client.example"), to: vec![person("me@example.com")], ..Summary::default() }]);
        state.summaries.insert("Sent".into(), vec![Summary { from: person("me@example.com"), cc: vec![person("sam@example.com")], ..Summary::default() }]);
        state.summaries.insert("Notes".into(), vec![Summary { from: person("me@example.com"), to: vec![person("zoe@studio.example")], ..Summary::default() }]);
        assert!(state.knows(" ana@client.example "), "wrote to it, whatever the case");
        assert!(state.knows("sam@example.com"), "written to from its Sent folder");
        assert!(!state.knows("zoe@studio.example"), "a recipient elsewhere than in Sent doesn't count");
        assert!(!state.knows("bob@example.com"));
        assert!(!AccountState::default().knows("ana@client.example"), "nothing cached: never written");
    }

    #[test]
    fn a_first_listing_announces_nothing() {
        assert!(arrivals(&[], &[mail(1, "a@x", NOW, false)], NOW).is_empty());
    }

    #[test]
    fn a_message_known_by_its_id_or_its_uid_is_not_news() {
        let old = vec![mail(1, "a@x", NOW, false), mail(2, "", NOW, false)];
        // New UIDs after a UIDVALIDITY change; the Message-ID filled in by a repair.
        let new = vec![mail(10, "a@x", NOW, false), mail(2, "b@x", NOW, false)];
        assert!(arrivals(&old, &new, NOW).is_empty());
    }
}
