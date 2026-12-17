//! What the rules, the snoozed messages and follow-ups, the search and the unsubscribing need of an
//! account's worker, whatever its kind (IMAP, Outlook, Gmail): `rules`, `later`, `find` and
//! `unsubscribe` are written once against it.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use mailalm_mime::Outgoing;
use mailalm_model::rules::{Host, Rule};
use mailalm_model::{AccountId, Change, Folder, FolderRole, Query, Summary};
use mailalm_store::Store;

use crate::{Command, Event, LaterCommand, PimCommand, RuleCommand, SenderCommand};

/// The most messages one server search gives (per account).
pub(crate) const MAX_SERVER_HITS: usize = 200;
/// The most folders searched one by one on the server.
pub(crate) const MAX_SERVER_FOLDERS: usize = 30;
/// The shortest and the longest a worker's loop waits for a command between two looks at its
/// timers: never a busy loop, never a timer much late.
const MIN_WAIT: Duration = Duration::from_millis(500);
const MAX_WAIT: Duration = Duration::from_secs(60);

/// How long a worker's loop may wait for a command at `now` before one of its `timers` (when it
/// last ran, how often it runs) is due: the time left until the first, between [`MIN_WAIT`] and
/// [`MAX_WAIT`]. A command that comes meanwhile ends the wait at once.
pub(crate) fn wait_until_due(now: Instant, timers: &[(Instant, Duration)]) -> Duration {
    timers.iter().map(|(last, every)| every.saturating_sub(now.saturating_duration_since(*last))).fold(MAX_WAIT, Duration::min).max(MIN_WAIT)
}

pub(crate) trait MailWorker {
    fn who(&self) -> AccountId;
    fn cache(&self) -> &Store;
    fn tell(&self, e: Event);
    /// The account's name and address.
    fn me(&self) -> (String, String);
    fn mail_folders(&self) -> Vec<Folder>;
    /// A change made by MailALM (a rule, a snoozed message): in the cache now, sent to the server
    /// now if it is reached, else with the other waiting changes.
    fn change(&mut self, change: Change);
    /// Syncs a folder now (to see messages moved into it).
    fn refresh(&mut self, path: &str, commands: &Receiver<Command>);
    /// Whether the server is reached now (connecting if needed).
    fn reach(&mut self) -> bool;
    /// Who keeps rules on the account's server; `None`: none (IMAP).
    fn rule_host(&self) -> Option<Host>;
    /// The server's rules, read now. The errors are as the user reads them.
    fn server_rules(&mut self) -> Result<Vec<Rule>, String>;
    /// Makes (no id) or changes a rule on the server: the rule as the server keeps it.
    fn save_server_rule(&mut self, rule: &Rule) -> Result<Rule, String>;
    fn delete_server_rule(&mut self, id: &str) -> Result<(), String>;
    /// Makes `MailALM/Snoozed` on the server and reads the folders again: that folder.
    fn make_snooze_folder(&mut self) -> Result<Folder, String>;
    /// The server's search in `folders` (`whole`: the whole account was asked, which a server
    /// may search at once): the messages found, numbered as the cache numbers them, newest first.
    fn server_search(&mut self, query: &Query, folders: &[Folder], whole: bool) -> Result<Vec<(String, Summary)>, String>;
    /// Keeps a draft on the server (the message, its MIME source and its Message-ID), in place of
    /// the draft `replace` saved before: what names the draft now. The errors are as the user
    /// reads them.
    fn store_draft(&mut self, message: &Outgoing, raw: &[u8], message_id: &str, replace: Option<&str>) -> Result<String, String>;
    /// Deletes a draft saved before (what [`MailWorker::store_draft`] gave); one already gone
    /// counts as done.
    fn drop_draft(&mut self, draft: &str) -> Result<(), String>;
}

/// The folder of a role, among the worker's.
pub(crate) fn folder_with_role<W: MailWorker + ?Sized>(w: &W, role: FolderRole) -> Option<Folder> {
    w.mail_folders().into_iter().find(|f| f.role == role)
}

/// Keeps `path` to be synced once the sync under way is over (`stale`, each folder once): a
/// message sent or a draft saved while a sync served the user changed it, and a sync in the
/// middle of another is not started.
pub(crate) fn sync_after(stale: &mut Vec<String>, path: &str) {
    if !stale.iter().any(|p| p == path) {
        stale.push(path.to_owned());
    }
}

/// When a worker stops: every command it will not do is answered, the oldest first (`queued`
/// keeps the oldest last, as the workers queue them behind a sync; then those still in the
/// channel). Nothing typed is lost: a message to send comes back ([`Event::SendFailed`]) for the
/// interface to open again.
pub(crate) fn answer_unserved<W: MailWorker>(w: &W, queued: Vec<Command>, commands: &Receiver<Command>) {
    for c in queued.into_iter().rev().chain(commands.try_iter()) {
        if let Some(e) = not_done(w.who(), c) {
            w.tell(e);
        }
    }
}

/// What tells the interface that a command was not done because its worker stopped (the
/// account's settings were changed or it was removed, or MailALM is closing); `None` for what
/// needs no answer (a sync, a read).
pub(crate) fn not_done(account: AccountId, c: Command) -> Option<Event> {
    const STOPPED: &str = "the account stopped before it could be done (its settings were changed, or MailALM was closing).";
    let error = |what: &str| Some(Event::Error { account, text: format!("{what} was not done: {STOPPED}") });
    match c {
        Command::Send(message) => Some(Event::SendFailed { account, text: format!("The message was not sent: {STOPPED}"), message }),
        Command::SaveDraft { compose, .. } => Some(Event::Draft { account, compose, result: Err(format!("The draft was not saved on the server: {STOPPED}")) }),
        Command::DeleteDraft(_) => error("Deleting a saved draft"),
        Command::Unsubscribe { .. } => error("Leaving a mailing list"),
        Command::Apply(_) => error("A change to messages"),
        Command::Find { id, server: true, .. } => Some(Event::ServerResults { account, id, result: Err(format!("The server was not searched: {STOPPED}")) }),
        Command::Senders(SenderCommand::Block(_) | SenderCommand::Allow(_) | SenderCommand::Remove(_)) => error("A change to the blocked senders"),
        Command::Rules(RuleCommand::Tracked { ticket, .. }) => Some(Event::RuleDone { account, ticket, result: Err(format!("The rules were not changed: {STOPPED}")) }),
        Command::Rules(RuleCommand::Save(_) | RuleCommand::Delete { .. }) => error("A change to the rules"),
        Command::Later(LaterCommand::Snooze { .. } | LaterCommand::Wake(_) | LaterCommand::FollowUp { .. } | LaterCommand::Dismiss(_)) => {
            error("A change to the snoozed messages or follow-ups")
        }
        Command::Pim(
            PimCommand::SaveEvent { .. }
            | PimCommand::DeleteEvent { .. }
            | PimCommand::Respond { .. }
            | PimCommand::ApplyInvitation { .. }
            | PimCommand::SaveTask(_)
            | PimCommand::DeleteTask(_),
        ) => error("A change to the calendar or the tasks"),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
