//! The reader: what the cache has is read without the worker; a message it hasn't, without a
//! token, goes to the worker; a message downloaded lately is read until the cache has it; the
//! worker keeps what the reader downloaded once, where it belongs, and a sync under way doesn't
//! save its folder over it.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use mailalm_mime::Verifier;
use mailalm_model::Summary;
use mailalm_model::pim::UtcOnly;

use super::*;

const RAW: &[u8] = b"From: Zoe <zoe@studio.example>\r\nTo: me@example.com\r\nSubject: Plans\r\nMessage-ID: <m1@studio.example>\r\n\
Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nSee the list.\r\n--b\r\n\
Content-Type: text/plain; name=\"list.txt\"\r\nContent-Disposition: attachment; filename=\"list.txt\"\r\n\r\nbread\r\n--b--\r\n";

struct Setup {
    seed: Seed,
    store: Store,
    events: Receiver<Event>,
    worker: Receiver<Command>,
}

/// An account's cache with the Inbox's messages 1 (in the cache) and 2 (not), and what its
/// reader is started with.
fn setup(name: &str) -> Setup {
    let base = std::env::temp_dir().join(format!("mailalm-reader-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let account = AccountId(7);
    let gate = CacheGate::new();
    let store = Store::open_with(&base, account, gate.clone()).expect("store");
    store.save_ids("INBOX", &[(1, "18c1".into()), (2, "18c2".into())]).expect("ids");
    store.save_summaries("INBOX", &[Summary { uid: 1, ..Summary::default() }, Summary { uid: 2, ..Summary::default() }]).expect("summaries");
    store.save_message("INBOX", 1, RAW, "See the list.").expect("message");
    let (events_tx, events) = mpsc::channel();
    let (worker_tx, worker) = mpsc::channel();
    let seed = Seed {
        api: Api::Gmail,
        account,
        base,
        gate,
        access: Access::default(),
        worker: worker_tx,
        events: events_tx,
        wake: Arc::new(|| {}),
        zones: Arc::new(UtcOnly),
    };
    Setup { seed, store, events, worker }
}

fn next(events: &Receiver<Event>) -> Event {
    events.recv_timeout(Duration::from_secs(10)).expect("an event")
}

#[test]
fn what_the_cache_has_is_read_without_the_worker() {
    let s = setup("cache");
    let reader = start(s.seed.clone()).expect("a reader");
    reader.send(Read::Open { folder: "INBOX".into(), uid: 1 }).expect("sent");
    match next(&s.events) {
        Event::Message { uid: 1, parsed, .. } => assert_eq!(parsed.subject, "Plans"),
        other => panic!("{other:?}"),
    }
    reader.send(Read::Attachment { folder: "INBOX".into(), uid: 1, index: 0 }).expect("sent");
    assert!(matches!(next(&s.events), Event::Attachment { uid: 1, index: 0, result: Ok(_), .. }));
    reader.send(Read::Invitation { folder: "INBOX".into(), uid: 1, index: 0 }).expect("sent");
    assert!(matches!(next(&s.events), Event::Invitation { uid: 1, result: Err(_), .. }), "not a calendar");
    // No longer in the folder: said so.
    reader.send(Read::Open { folder: "INBOX".into(), uid: 9 }).expect("sent");
    assert!(matches!(next(&s.events), Event::MessageUnavailable { uid: 9, .. }));
    // Not in the cache, and no token yet: the worker signs in and opens it.
    reader.send(Read::Open { folder: "INBOX".into(), uid: 2 }).expect("sent");
    match s.worker.recv_timeout(Duration::from_secs(10)).expect("handed over") {
        Command::Open { folder, uid: 2 } => assert_eq!(folder, "INBOX"),
        other => panic!("{other:?}"),
    }
    assert!(s.events.try_recv().is_err(), "nothing else said");
}

#[test]
fn a_message_downloaded_lately_is_read_until_the_cache_has_it() {
    let s = setup("recent");
    let mut r = Reader { seed: s.seed.clone(), store: s.store.clone(), client: None, recent: VecDeque::new() };
    assert_eq!(r.source("INBOX", 2), None);
    r.remember(Recent { folder: "INBOX".into(), uid: 2, id: "18c2".into(), raw: RAW.to_vec() });
    assert_eq!(r.source("INBOX", 2).as_deref(), Some(RAW));
    // The folder numbered again since (number 2 is another message now): not taken for it.
    s.store.save_ids("INBOX", &[(1, "18c1".into()), (2, "18ff".into())]).expect("ids");
    assert_eq!(r.source("INBOX", 2), None);
    for uid in 10..20 {
        r.remember(Recent { folder: "INBOX".into(), uid, id: format!("1{uid}"), raw: Vec::new() });
    }
    assert_eq!(r.recent.len(), RECENT);
    assert_eq!(r.recent.back().map(|m| m.uid), Some(19));
}

#[test]
fn the_token_is_shared_while_it_lasts() {
    let tokens = |access: &str, expires_at: i64| Tokens { access: access.into(), refresh: None, expires_at, user: None, scope: None };
    let a = Access::default();
    assert_eq!(a.get(), None);
    a.set(&tokens("t1", now_unix() + 600));
    assert_eq!(a.get().as_deref(), Some("t1"));
    assert_eq!(format!("{a:?}"), "Access(<redacted>)");
    a.refused("t0");
    assert_eq!(a.get().as_deref(), Some("t1"), "another token refused: this one kept");
    a.refused("t1");
    assert_eq!(a.get(), None);
    a.set(&tokens("t2", now_unix() - 1));
    assert_eq!(a.get(), None, "ran out");
    a.set(&tokens("t3", now_unix() + 600));
    a.clear();
    assert_eq!(a.get(), None);
}

#[test]
fn reads_are_the_commands_the_reader_takes() {
    assert!(matches!(Read::of(Command::Open { folder: "A".into(), uid: 3 }), Ok(Read::Open { uid: 3, .. })));
    assert!(matches!(Read::of(Command::Attachment { folder: "A".into(), uid: 3, index: 1 }), Ok(Read::Attachment { index: 1, .. })));
    assert!(matches!(Read::of(Command::Pim(PimCommand::Invitation { folder: "A".into(), uid: 3, index: 2 })), Ok(Read::Invitation { index: 2, .. })));
    assert!(matches!(Read::of(Command::SyncAll), Err(Command::SyncAll)));
    assert!(matches!(Read::of(Command::Pim(PimCommand::Sync)), Err(Command::Pim(PimCommand::Sync))));
    assert!(matches!(Read::Open { folder: "A".into(), uid: 4 }.into_command(), Command::Open { uid: 4, .. }));
    assert!(matches!(Read::Invitation { folder: "A".into(), uid: 4, index: 5 }.into_command(), Command::Pim(PimCommand::Invitation { index: 5, .. })));
}

#[test]
fn the_worker_keeps_what_the_reader_downloaded_once_where_it_belongs() {
    let s = setup("keep");
    let parsed = mailalm_mime::parse(RAW).expect("a message");
    // The folder numbered again since it was asked for: not kept.
    assert!(local::keep_message(&s.store, "INBOX", 2, "18ff", RAW, &parsed, &Verifier::Gmail).is_none());
    assert!(!s.store.has_message("INBOX", 2));
    let summaries = local::keep_message(&s.store, "INBOX", 2, "18c2", RAW, &parsed, &Verifier::Gmail).expect("kept");
    assert!(s.store.has_message("INBOX", 2));
    let two = summaries.iter().find(|m| m.uid == 2).expect("its summary").clone();
    assert!(two.has_attachments && !two.preview.is_empty(), "{two:?}");
    assert_eq!(s.store.summaries("INBOX").iter().find(|m| m.uid == 2), Some(&two));
    // Once.
    assert!(local::keep_message(&s.store, "INBOX", 2, "18c2", RAW, &parsed, &Verifier::Gmail).is_none());
    // A sync's own copy of the summaries, read before: completed again before it is saved; only
    // the messages kept in that folder.
    let mut copy = vec![Summary { uid: 2, ..Summary::default() }, Summary { uid: 3, ..Summary::default() }];
    local::complete_kept(&s.store, "INBOX", &mut copy, &[("INBOX".into(), 2), ("Other".into(), 3)], &Verifier::Gmail);
    assert!(copy[0].has_attachments && copy[0].preview == two.preview);
    assert!(!copy[1].has_attachments && copy[1].preview.is_empty());
}
