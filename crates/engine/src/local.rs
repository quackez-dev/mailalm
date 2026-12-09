//! What every kind of account does the same way with its cache: changes shown before the server
//! has them, and the search.

use mailalm_mime::{Parsed, Verifier};
use mailalm_model::pim::ZoneRules;
use mailalm_model::pim::ical::{self, Invitation};
use mailalm_model::{AccountId, Change, DMARC_RULES, Folder, Query, SenderDmarc, Summary};
use mailalm_store::Store;

use crate::{Event, Reviewed};

/// The most results a search returns per account.
const MAX_HITS: usize = 1_000;

/// A change as the message list shows it: flags changed, or messages gone from the folder.
pub(crate) fn apply_to(summaries: &mut Vec<Summary>, change: &Change) {
    match change {
        Change::SetSeen { uids, seen, .. } => summaries.iter_mut().filter(|s| uids.contains(&s.uid)).for_each(|s| s.flags.seen = *seen),
        Change::SetFlagged { uids, flagged, .. } => summaries.iter_mut().filter(|s| uids.contains(&s.uid)).for_each(|s| s.flags.flagged = *flagged),
        Change::Move { uids, .. } | Change::Delete { uids, .. } | Change::MarkJunk { uids, .. } => summaries.retain(|s| !uids.contains(&s.uid)),
    }
}

/// The summaries made before MailALM read the DMARC result ([`SenderDmarc::Unchecked`]) given
/// it from their message's header, for those whose whole text is in the cache, by the checks
/// `verifier` writes (the account's provider). Whether any changed.
pub(crate) fn dmarc_from_cache(store: &Store, path: &str, summaries: &mut [Summary], verifier: &mailalm_mime::Verifier) -> bool {
    let mut changed = false;
    for s in summaries.iter_mut().filter(|s| s.dmarc == SenderDmarc::Unchecked) {
        if let Some(raw) = store.message(path, s.uid) {
            s.dmarc = mailalm_mime::sender_dmarc_of_source(&raw, verifier);
            changed = true;
        }
    }
    changed
}

/// When the folder's DMARC results were worked out with older rules than [`DMARC_RULES`]: they
/// are all made `Unchecked`, to be looked at again; a pass or a failure too, as the rules of 3
/// can take either back (a header the account's provider didn't write, several senders).
/// Whether they were.
pub(crate) fn dmarc_outdated(version: u32, summaries: &mut [Summary]) -> bool {
    if version >= DMARC_RULES {
        return false;
    }
    for s in summaries.iter_mut() {
        s.dmarc = SenderDmarc::Unchecked;
    }
    true
}

/// The summaries still without their DMARC result, newest first: their numbers.
pub(crate) fn dmarc_unchecked(summaries: &[Summary]) -> Vec<u32> {
    let mut wanted: Vec<(i64, u32)> = summaries.iter().filter(|s| s.dmarc == SenderDmarc::Unchecked).map(|s| (s.date, s.uid)).collect();
    wanted.sort_unstable_by(|a, b| b.cmp(a));
    wanted.into_iter().map(|(_, uid)| uid).collect()
}

/// The messages a change takes out of its folder.
pub(crate) fn removed_by(change: &Change) -> &[u32] {
    match change {
        Change::Move { uids, .. } | Change::Delete { uids, .. } | Change::MarkJunk { uids, .. } => uids,
        Change::SetSeen { .. } | Change::SetFlagged { .. } => &[],
    }
}

/// What the user hears of a change dropped because the folder's messages were numbered again
/// since it was made (a new UIDVALIDITY, an Outlook folder synced again from the start).
pub(crate) fn renumbered(path: &str) -> String {
    format!("A change made in {path} was not sent: that folder's messages were numbered again since, so it would have touched other messages. Make it again if it is still wanted.")
}

/// Whether a change waiting for the server was made under the folder's numbering now (its
/// state's generation): one made under another names other messages. A change or a folder
/// without one is taken as it is.
pub(crate) fn same_numbering(store: &Store, entry: &mailalm_store::Pending) -> bool {
    match (entry.generation, store.folder_state(entry.change.folder())) {
        (Some(made), Some(now)) => made == now.uidvalidity,
        // The folder was started over (its state cleared) since the change was made.
        (Some(_), None) => false,
        (None, _) => true,
    }
}

/// Makes the next sync of a folder list it whole (Outlook) or again (Gmail): its kept delta link
/// or history mark is forgotten, the numbers given to its messages kept. After the server refused
/// a change the cache shows already, which only a listing undoes.
pub(crate) fn relist(store: &Store, path: &str) {
    if let Some(state) = store.folder_state(path).filter(|s| s.delta.is_some()) {
        let _ = store.save_folder_state(&mailalm_store::FolderState { delta: None, ..state });
    }
}

/// Changes not yet on the server, applied over what it just said.
pub(crate) fn overlay_pending(store: &Store, path: &str, summaries: &mut Vec<Summary>) {
    for change in store.pending().iter().filter(|c| c.folder() == path) {
        apply_to(summaries, change);
    }
}

/// Searches the cache of an account, newest first. `who`: the account's name and address, which
/// the query's `account:` terms choose by.
pub(crate) fn search(store: &Store, folders: &[Folder], query: &str, who: (&str, &str)) -> Vec<(String, Summary)> {
    let q = Query::parse(query);
    if !q.wants_account(who.0, who.1) {
        return Vec::new();
    }
    search_parsed(store, folders, &q)
}

/// Searches these folders of the cache for a query read already, newest first.
pub(crate) fn search_parsed(store: &Store, folders: &[Folder], q: &Query) -> Vec<(String, Summary)> {
    let mut hits = Vec::new();
    if !q.is_empty() {
        let needs_text = q.needs_text();
        'folders: for f in folders {
            for s in store.summaries(&f.path) {
                let text = if needs_text { store.text(&f.path, s.uid) } else { None };
                if q.matches(&s, &f.path, text.as_deref()) {
                    hits.push((f.path.clone(), s));
                    if hits.len() >= MAX_HITS {
                        break 'folders;
                    }
                }
            }
        }
    }
    hits.sort_by(|a, b| b.1.date.cmp(&a.1.date));
    hits
}

/// An attachment the user asked to review: decoded from the message in the cache (the reading
/// pane opened it, so it is there) and looked at. Nothing else ever decodes an attachment.
pub(crate) fn review(store: &Store, account: AccountId, folder: &str, uid: u32, index: usize) -> Event {
    review_of(store.message(folder, uid).as_deref(), account, folder, uid, index)
}

/// [`review`], from the message's source (`None`: not in the cache).
pub(crate) fn review_of(raw: Option<&[u8]>, account: AccountId, folder: &str, uid: u32, index: usize) -> Event {
    let result = match raw {
        None => Err("This message is no longer in the cache: open it again, then review the attachment.".to_owned()),
        Some(raw) => mailalm_mime::attachment(raw, index).map(|data| {
            let report = mailalm_safety::assess(&mailalm_safety::Input {
                raw_name: &data.raw_name,
                name: &data.info.name,
                declared_type: &data.info.declared_type,
                bytes: &data.bytes,
            });
            Box::new(Reviewed { data, report })
        }),
    };
    Event::Attachment { account, folder: folder.to_owned(), uid, index, result }
}

/// The largest calendar part read as an invitation.
const MAX_INVITATION: usize = 1 << 20;

/// Whether a part of a message, as listed, is a calendar (an invitation, an answer, a
/// cancellation): `text/calendar`, `application/ics`, or a name ending in `.ics`.
pub fn is_calendar_part(declared_type: &str, name: &str) -> bool {
    matches!(declared_type.trim().to_ascii_lowercase().as_str(), "text/calendar" | "application/ics") || name.trim().to_ascii_lowercase().ends_with(".ics")
}

/// The calendar part of a message the reading pane shows, decoded (that part only, at most
/// [`MAX_INVITATION`] bytes) and read as an invitation with MailALM's own iCalendar reader, which
/// caps and cleans everything it keeps. Nothing else of the message is decoded.
pub(crate) fn invitation(store: &Store, account: AccountId, folder: &str, uid: u32, index: usize, zones: &dyn ZoneRules) -> Event {
    invitation_of(store.message(folder, uid).as_deref(), account, folder, uid, index, zones)
}

/// [`invitation`], from the message's source (`None`: not in the cache).
pub(crate) fn invitation_of(raw: Option<&[u8]>, account: AccountId, folder: &str, uid: u32, index: usize, zones: &dyn ZoneRules) -> Event {
    let read = || -> Result<Box<Invitation>, String> {
        let raw = raw.ok_or("This message is no longer in the cache: open it again.")?;
        let parsed = mailalm_mime::parse(raw).ok_or("This message could not be read.")?;
        let info = parsed.attachments.get(index).ok_or("This part is no longer in the message.")?;
        if !is_calendar_part(&info.declared_type, &info.name) {
            return Err("This part of the message is not a calendar.".to_owned());
        }
        if info.size > MAX_INVITATION {
            return Err(format!("The calendar in this message is larger than {} KB: MailALM does not read it.", MAX_INVITATION >> 10));
        }
        let data = mailalm_mime::attachment(raw, index)?;
        let bytes = data.bytes.get(..MAX_INVITATION.min(data.bytes.len())).unwrap_or_default();
        let invitation = ical::parse(&String::from_utf8_lossy(bytes), zones);
        if invitation.events.is_empty() {
            return Err("The calendar in this message has no event MailALM can read.".to_owned());
        }
        Ok(Box::new(invitation))
    };
    Event::Invitation { account, folder: folder.to_owned(), uid, index, result: read() }
}

/// Keeps a message downloaded to be shown (by the account's reader, or its worker) in the cache,
/// with its text for the search, and completes its summary (`verifier`: the account's
/// provider): only while its number still names it there (`id`, the server's), and once. The
/// folder's summaries when they changed, to show them. Only the worker calls it: the cache has
/// one writer.
pub(crate) fn keep_message(store: &Store, path: &str, uid: u32, id: &str, raw: &[u8], parsed: &Parsed, verifier: &Verifier) -> Option<Vec<Summary>> {
    // Gone from the folder, or the folder numbered again, since it was asked for.
    if !store.ids(path).iter().any(|(u, i)| *u == uid && i == id) || store.has_message(path, uid) {
        return None;
    }
    store.save_message(path, uid, raw, &parsed.text).ok()?;
    let mut summaries = store.summaries(path);
    let s = summaries.iter_mut().find(|s| s.uid == uid)?;
    mailalm_mime::complete_summary(s, parsed, verifier);
    store.save_summaries(path, &summaries).ok()?;
    Some(summaries)
}

/// Completes again, in a sync's own copy of a folder's summaries, those of the messages kept in
/// the cache while it ran (`kept`: folder, number; [`keep_message`]): the sync saves its copy over
/// the cache's, which it read before.
pub(crate) fn complete_kept(store: &Store, path: &str, summaries: &mut [Summary], kept: &[(String, u32)], verifier: &Verifier) {
    for (_, uid) in kept.iter().filter(|(p, _)| p == path) {
        let Some(s) = summaries.iter_mut().find(|s| s.uid == *uid) else { continue };
        if let Some(parsed) = store.message(path, *uid).and_then(|raw| mailalm_mime::parse(&raw)) {
            mailalm_mime::complete_summary(s, &parsed, verifier);
        }
    }
}

pub(crate) fn sort_newest_first(s: &mut [Summary]) {
    s.sort_by(|a, b| b.date.cmp(&a.date).then(b.uid.cmp(&a.uid)));
}

/// The counts the folder list shows, from the summaries.
pub(crate) fn counts(summaries: &[Summary]) -> (u32, u32) {
    let total = u32::try_from(summaries.len()).unwrap_or(u32::MAX);
    let unread = u32::try_from(summaries.iter().filter(|s| !s.flags.seen).count()).unwrap_or(u32::MAX);
    (total, unread)
}
