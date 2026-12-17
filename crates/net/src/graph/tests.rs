//! Graph against a local test server answering canned JSON.

use serde_json::json;

use super::*;
use crate::http::tests::{serve, serve_sessions};

/// An answer the client won't keep its connection for (each canned answer is a connection).
fn answer(status: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
}

fn ok(body: &Value) -> Vec<u8> {
    answer("200 OK", &body.to_string())
}

/// A test server's address, and a client for it as for Graph (`…/v1.0`).
fn client(base: &str) -> (String, GraphClient) {
    let graph = format!("{base}/v1.0");
    let c = GraphClient::with_base(&graph, "tok-secret-xyz");
    (graph, c)
}

/// A `$batch` answer: (status, body) per request, numbered from 1.
fn batch_reply(entries: &[(u16, Value)]) -> Vec<u8> {
    let responses: Vec<Value> =
        entries.iter().enumerate().map(|(i, (status, body))| json!({"id": (i + 1).to_string(), "status": status, "body": body})).collect();
    ok(&json!({ "responses": responses }))
}

fn folder(id: &str, name: &str, children: u64, total: u64, unread: u64) -> Value {
    json!({"id": id, "displayName": name, "childFolderCount": children, "totalItemCount": total, "unreadItemCount": unread})
}

/// The whole folder list: roles from the well-known names, paths through the children, names
/// cleaned, a name taken twice made unique, and the pane's order.
#[test]
fn folders_map_to_the_model() {
    let not_found = json!({"error": {"code": "ErrorFolderNotFound", "message": "not found"}});
    let (base, seen) = serve_with_links(move |base| {
        vec![
            batch_reply(&[
                (200, json!({"id": "IN"})),
                (200, json!({"id": "DR"})),
                (200, json!({"id": "SE"})),
                (200, json!({"id": "DE"})),
                (200, json!({"id": "JU"})),
                (404, not_found.clone()),
            ]),
            ok(&json!({"value": [
                folder("IN", "Inbox", 1, 120, 3),
                folder("DR", "Drafts", 0, 2, 0),
                folder("SE", "Sent Items", 0, 50, 0),
                folder("DE", "Deleted Items", 0, 7, 1),
                folder("JU", "Junk Email", 0, 9, 9),
                folder("PR", "Projects/2026", 1, 0, 0),
                folder("BIDI", "\u{202e}evil\r\n", 0, 0, 0),
                {"displayName": "no id"},
            ], "@odata.nextLink": format!("{base}/v1.0/me/mailFolders?$skiptoken=2")})),
            ok(&json!({"value": [folder("EMPTY", " \u{200b} ", 0, 0, 0), folder("DUP", "Drafts", 0, 1, 0)]})),
            ok(&json!({"value": [folder("WK", "Work", 0, 4, 2)]})),
            ok(&json!({"value": [folder("Q1", "Q1", 0, 0, 0)]})),
        ]
    });
    let (_, mut c) = client(&base);
    let folders = c.folders().unwrap();
    let got: Vec<(&str, &str, FolderRole, u32, u32)> = folders.iter().map(|f| (f.path.as_str(), f.wire.as_str(), f.role, f.total, f.unread)).collect();
    assert_eq!(
        got,
        [
            ("Inbox", "IN", FolderRole::Inbox, 120, 3),
            ("Drafts", "DR", FolderRole::Drafts, 2, 0),
            ("Sent Items", "SE", FolderRole::Sent, 50, 0),
            ("Junk Email", "JU", FolderRole::Junk, 9, 9),
            ("Deleted Items", "DE", FolderRole::Trash, 7, 1),
            ("(unnamed)", "EMPTY", FolderRole::Other, 0, 0),
            ("Drafts (2)", "DUP", FolderRole::Other, 1, 0),
            ("evil", "BIDI", FolderRole::Other, 0, 0),
            ("Inbox/Work", "WK", FolderRole::Other, 4, 2),
            ("Projects\u{2215}2026", "PR", FolderRole::Other, 0, 0),
            ("Projects\u{2215}2026/Q1", "Q1", FolderRole::Other, 0, 0),
        ]
    );
    assert!(folders.iter().all(|f| f.delimiter == Some('/')));
    assert_eq!(folders.iter().find(|f| f.wire == "Q1").map(|f| (f.name(), f.depth())), Some(("Q1", 1)));
    let seen = seen.join().unwrap();
    assert!(seen[0].starts_with("POST /v1.0/$batch HTTP/1.1"), "{}", seen[0]);
    assert!(seen[0].contains("\"url\":\"/me/mailFolders/inbox?$select=id\"") && seen[0].contains("ImmutableId"), "{}", seen[0]);
    assert!(seen[1].starts_with(&format!("GET /v1.0/me/mailFolders?$top=100&$select={FOLDER_FIELDS} ")), "{}", seen[1]);
    assert!(seen[1].contains("Authorization: Bearer tok-secret-xyz\r\n") && seen[1].contains("Prefer: IdType=\"ImmutableId\"\r\n"), "{}", seen[1]);
    assert!(seen[2].starts_with("GET /v1.0/me/mailFolders?$skiptoken=2 "), "{}", seen[2]);
    assert!(seen[3].starts_with("GET /v1.0/me/mailFolders/IN/childFolders?$top=100"), "{}", seen[3]);
    assert!(seen[4].starts_with("GET /v1.0/me/mailFolders/PR/childFolders?$top=100"), "{}", seen[4]);
}

/// [`serve`], with answers that can name the server's own address (a nextLink).
fn serve_with_links(make: impl FnOnce(&str) -> Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let answers = make(&base);
    let h = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for a in answers {
            let s = crate::http::tests::accept_within(&l, crate::http::tests::TEST_SERVER_WAIT).expect("a request");
            let mut reader = std::io::BufReader::new(s.try_clone().unwrap());
            seen.push(crate::http::tests::read_request(&mut reader).expect("a whole request"));
            let _ = std::io::Write::write_all(&mut &s, &a);
        }
        seen
    });
    (base, h)
}

fn message() -> Value {
    json!({
        "id": "M1",
        "subject": "Hello\u{202e}\r\nworld",
        "from": {"emailAddress": {"name": "Zoe Park", "address": "zoe@studio.example"}},
        "toRecipients": [{"emailAddress": {"name": "", "address": "me@outlook.example"}}, {"emailAddress": {}}],
        "ccRecipients": [{"emailAddress": {"name": "Ann", "address": "ann@x.example"}}],
        "receivedDateTime": "2026-11-23T14:05:00Z",
        "sentDateTime": "2026-11-23T14:04:00Z",
        "isRead": true,
        "flag": {"flagStatus": "flagged"},
        "isDraft": "false",
        "hasAttachments": true,
        "bodyPreview": "Line one\r\n\r\n  Line\ttwo",
        "internetMessageId": "<abc@x.example>",
    })
}

#[test]
fn delta_pages() {
    let (base, seen) = serve_with_links(|base| {
        let graph = format!("{base}/v1.0");
        vec![
            ok(&json!({"value": [
                message(),
                {"id": "GONE", "@removed": {"reason": "deleted"}},
                {"id": "bad id", "subject": "dropped"},
                {"id": "M2", "sender": {"emailAddress": {"address": "s@x.example"}}, "sentDateTime": "2026-11-23T09:04:00-05:00", "isRead": "true"},
            ], "@odata.nextLink": format!("{graph}/me/mailfolders('IN')/messages/delta?$skiptoken=abc")})),
            ok(&json!({"value": [], "@odata.deltaLink": format!("{graph}/me/mailfolders('IN')/messages/delta?$deltatoken=xyz")})),
            ok(&json!({"value": [], "@odata.nextLink": "https://evil.example/v1.0/me/messages"})),
            answer("410 Gone", ""),
            answer("400 Bad Request", r#"{"error":{"code":"SyncStateNotFound","message":"The sync state was not found."}}"#),
            answer("401 Unauthorized", r#"{"error":{"code":"InvalidAuthenticationToken","message":"Token tok-secret-xyz has expired."}}"#),
            ok(&json!({"value": []})),
        ]
    });
    let (graph, mut c) = client(&base);
    let page = c.delta("IN", None).unwrap();
    assert_eq!(page.removed, ["GONE"]);
    assert_eq!(page.changed.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["M1", "M2"]);
    let s = &page.changed[0].summary;
    assert_eq!((s.from.name.as_str(), s.from.address.as_str()), ("Zoe Park", "zoe@studio.example"));
    assert_eq!(s.to.iter().map(|p| p.address.as_str()).collect::<Vec<_>>(), ["me@outlook.example"]);
    assert_eq!(s.cc.len(), 1);
    assert_eq!(s.subject, "Hello  world");
    assert_eq!(s.date, mailalm_model::query::days_from_civil(2026, 11, 23) * 86_400 + 14 * 3600 + 5 * 60);
    assert!(s.flags.seen && s.flags.flagged && !s.flags.draft && !s.flags.answered);
    assert!(s.has_attachments && s.uid == 0 && s.size == 0);
    assert_eq!(s.preview, "Line one Line two");
    assert_eq!(s.message_id, "abc@x.example");
    let s = &page.changed[1].summary;
    assert_eq!(s.from.address, "s@x.example", "the sender, without a from");
    assert_eq!(s.date, mailalm_model::query::days_from_civil(2026, 11, 23) * 86_400 + 14 * 3600 + 4 * 60, "the sent date, its offset applied");
    assert!(s.flags.seen);
    let next = match &page.next {
        DeltaNext::More(next) => next.clone(),
        other => panic!("{other:?}"),
    };
    assert!(next.ends_with("$skiptoken=abc"));

    let page = c.delta("IN", Some(&next)).unwrap();
    assert_eq!(page.next, DeltaNext::Done(format!("{graph}/me/mailfolders('IN')/messages/delta?$deltatoken=xyz")));
    // A link that leads elsewhere is neither followed nor given back.
    assert!(matches!(c.delta("IN", Some(&next)), Err(NetError::Protocol(m)) if m.contains("lead back")));
    assert!(matches!(c.delta("IN", Some("https://evil.example/v1.0/x")), Err(NetError::Protocol(_))));
    assert!(matches!(c.delta("IN", Some(&format!("{graph}evil.example/x"))), Err(NetError::Protocol(_))));
    // An expired delta link: the pass starts again; not a broken connection.
    let e = c.delta("IN", Some(&next)).unwrap_err();
    assert!(matches!(&e, NetError::Resync(m) if m.contains("410")) && !e.is_fatal(), "{e}");
    assert!(matches!(c.delta("IN", Some(&next)), Err(NetError::Resync(m)) if m.contains("sync state")));
    // The token refused: an Auth error that doesn't repeat it.
    let e = c.delta("IN", Some(&next)).unwrap_err();
    assert!(matches!(&e, NetError::Auth(m) if m.contains("***") && !m.contains("tok-secret")), "{e}");
    assert!(matches!(c.delta("IN", Some(&next)), Err(NetError::Protocol(m)) if m.contains("neither")));
    assert!(matches!(c.delta("bad id", None), Err(NetError::Invalid(_))));

    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 7);
    assert!(seen[0].starts_with(&format!("GET /v1.0/me/mailFolders/IN/messages/delta?$select={DELTA_FIELDS}&$orderby=receivedDateTime%20desc ")), "{}", seen[0]);
    assert!(seen[0].contains("Prefer: IdType=\"ImmutableId\", odata.maxpagesize=200\r\n"), "{}", seen[0]);
    assert!(seen[1].starts_with("GET /v1.0/me/mailfolders('IN')/messages/delta?$skiptoken=abc "), "{}", seen[1]);
}

/// An updated message given with only its id and its read mark (as Outlook.com does once it is
/// read elsewhere): the fields it left out keep the cached ones, they are not emptied.
#[test]
fn a_partial_entry_keeps_the_cached_fields() {
    let (base, seen) = serve_with_links(|base| {
        vec![ok(&json!({"value": [
            message(),
            {"id": "M1", "isRead": false},
            {"id": "M1", "flag": {"flagStatus": "notFlagged"}, "categories": ["Blue"]},
        ], "@odata.deltaLink": format!("{base}/v1.0/me/mailfolders('IN')/messages/delta?$deltatoken=xyz")}))]
    });
    let (_, mut c) = client(&base);
    let mut page = c.delta("IN", None).unwrap();
    assert!(matches!(page.next, DeltaNext::Done(_)));
    assert_eq!(page.changed.len(), 3);
    let flags_only = page.changed.pop().unwrap();
    let read_only = page.changed.pop().unwrap();
    let whole = page.changed.pop().unwrap();
    // The sample message has no conversation id and no categories.
    assert_eq!(whole.present, Present { thread: false, categories: false, ..Present::ALL });
    assert!(whole.present.whole());
    assert_eq!(read_only.present, Present { is_read: true, ..Present::default() });
    assert!(!read_only.present.whole());

    let mut cached = whole.summary.clone();
    cached.uid = 7;
    cached.preview = "A longer preview, taken from the whole message".into();
    cached.flags.answered = true;
    cached.in_reply_to = "parent@x.example".into();
    let after_read = read_only.merged(&cached);
    assert_eq!(after_read.uid, 7);
    assert!(!after_read.flags.seen, "the read mark changed");
    assert!(after_read.flags.flagged && after_read.flags.answered, "the marks it didn't give stay");
    assert_eq!((after_read.from.address.as_str(), after_read.subject.as_str()), ("zoe@studio.example", "Hello  world"));
    assert_eq!(after_read.date, cached.date);
    assert_eq!(after_read.to, cached.to);
    assert_eq!(after_read.preview, cached.preview);
    assert_eq!(after_read.message_id, cached.message_id);
    assert_eq!(after_read.in_reply_to, "parent@x.example");
    assert!(after_read.has_attachments);

    let after_flag = flags_only.merged(&after_read);
    assert!(!after_flag.flags.flagged && !after_flag.flags.seen);
    assert_eq!(after_flag.categories, ["Blue"]);
    assert_eq!(after_flag.subject, "Hello  world");

    // The whole entry replaces every field it has, its preview too; an empty preview from Graph
    // doesn't replace one the cache has.
    let mut old = cached.clone();
    old.subject = "Old subject".into();
    let again = whole.clone().merged(&old);
    assert_eq!(again.subject, "Hello  world");
    assert_eq!(again.preview, "Line one Line two");
    let mut no_preview = whole.clone();
    no_preview.summary.preview.clear();
    assert_eq!(no_preview.merged(&cached).preview, cached.preview);
    assert_eq!(seen.join().unwrap().len(), 1);
}

/// One message's fields, read whole for a message the cache has only in part.
#[test]
fn one_message_read_whole() {
    let (base, seen) = serve_with_links(|_| {
        vec![ok(&message()), answer("404 Not Found", r#"{"error":{"code":"ErrorItemNotFound","message":"gone"}}"#), ok(&json!([1, 2]))]
    });
    let (_, mut c) = client(&base);
    let m = c.message("M1").unwrap().unwrap();
    assert_eq!(m.id, "M1");
    assert!(m.present.whole());
    assert_eq!(m.summary.from.address, "zoe@studio.example");
    assert_eq!(c.message("M2").unwrap(), None);
    assert!(matches!(c.message("M3"), Err(NetError::Protocol(_))));
    assert!(matches!(c.message("bad id"), Err(NetError::Invalid(_))));
    let seen = seen.join().unwrap();
    assert!(seen[0].starts_with(&format!("GET /v1.0/me/messages/M1?$select={DELTA_FIELDS} ")), "{}", seen[0]);
    assert!(seen[0].contains("Prefer: IdType=\"ImmutableId\"\r\n"), "{}", seen[0]);
}

#[test]
fn dates_from_graph() {
    let day = mailalm_model::query::days_from_civil(2026, 11, 23) * 86_400;
    for (text, at) in [
        ("2026-11-23T14:05:00Z", day + 50_700),
        ("2026-11-23T14:05:00.0000000Z", day + 50_700),
        ("2026-11-23T14:05:00", day + 50_700),
        ("2026-11-23T09:05:00-05:00", day + 50_700),
        ("2026-11-23T15:35:00+0130", day + 50_700),
    ] {
        assert_eq!(convert::utc_seconds(text), Some(at), "{text}");
    }
    for bad in ["", "2026-11-23", "2026-13-01T00:00:00Z", "2026-11-23T24:00:00Z", "2026-11-23T14:05:00.Z", "2026-11-23T14:05:00+5", "２０２６-11-23T14:05:00Z", "0000-01-01T00:00:00Z"] {
        assert_eq!(convert::utc_seconds(bad), None, "{bad}");
    }
}

#[test]
fn text_from_graph_is_cleaned() {
    assert_eq!(convert::clean_text("  a\u{200f}b\u{0}c\u{1b}[31m  ", 100), "ab c [31m");
    assert_eq!(convert::clean_text(&"é".repeat(50), 10), "é".repeat(10));
    assert_eq!(convert::folder_name("a/b"), "a\u{2215}b");
    assert_eq!(convert::folder_name("\u{feff}"), "(unnamed)");
    assert!(convert::id_ok("AAMkAD-_=+/") && !convert::id_ok("") && !convert::id_ok("a b") && !convert::id_ok(&"a".repeat(2000)));
}

/// Changes go as `$batch`es of at most 20; a message gone counts as done for a delete, a move or
/// a junk report, not for a mark; entries Graph was busy for go again on their own.
#[test]
fn batches() {
    let gone = json!({"error": {"code": "ErrorItemNotFound", "message": "The specified object was not found in the store."}});
    let busy = |after: &str| json!({"id": "2", "status": 429, "headers": {"retry-after": after}, "body": {}});
    let ids = |n: usize| (0..n).map(|i| format!("M{i}")).collect::<Vec<String>>();
    let (base, seen) = serve(vec![
        // delete: one gone.
        batch_reply(&[(204, Value::Null), (404, gone.clone())]),
        // set_read: one gone, refused.
        batch_reply(&[(200, json!({})), (404, gone.clone()), (200, json!({}))]),
        // move_to: 21 messages, two batches.
        batch_reply(&vec![(201, json!({})); 20]),
        batch_reply(&[(201, json!({}))]),
        // mark_junk: the second busy, then done on its own.
        ok(&json!({"responses": [{"id": "1", "status": 200, "body": {}}, busy("1")]})),
        ok(&json!({"responses": [{"id": "2", "status": 200, "body": {}}]})),
        // set_flagged: an answer missing.
        ok(&json!({"responses": [{"id": "1", "status": 200, "body": {}}]})),
        // delete: the token refused in an entry.
        batch_reply(&[(401, json!({"error": {"code": "InvalidAuthenticationToken", "message": "expired"}}))]),
    ]);
    let (_, mut c) = client(&base);
    c.delete(&ids(2)).unwrap();
    let e = c.set_read(&ids(3), true).unwrap_err();
    assert!(matches!(&e, NetError::Server(m) if m.starts_with("1 of 3 changes were refused: HTTP 404")), "{e}");
    c.move_to(&ids(21), "ARCHIVE").unwrap();
    c.mark_junk(&ids(2), true).unwrap();
    assert!(matches!(c.set_flagged(&ids(2), true), Err(NetError::Protocol(m)) if m.contains("unanswered")));
    assert!(matches!(c.delete(&ids(1)), Err(NetError::Auth(_))));
    // Nothing sent for nothing, or for an id that isn't one.
    c.delete(&[]).unwrap();
    assert!(matches!(c.delete(&["a b".to_string()]), Err(NetError::Invalid(_))));
    assert!(matches!(c.move_to(&ids(1), ""), Err(NetError::Invalid(_))));

    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 8);
    let body = |i: usize| -> Value { serde_json::from_str(seen[i].split("\r\n\r\n").nth(1).unwrap()).unwrap() };
    assert_eq!(body(0)["requests"][1], json!({"id": "2", "method": "DELETE", "url": "/me/messages/M1", "headers": {"Prefer": "IdType=\"ImmutableId\""}}));
    assert_eq!(body(1)["requests"][0]["body"], json!({"isRead": true}));
    assert_eq!(body(1)["requests"][0]["headers"]["Content-Type"], "application/json");
    assert_eq!(body(2)["requests"].as_array().unwrap().len(), 20);
    assert_eq!(body(2)["requests"][0]["url"], "/me/messages/M0/move");
    assert_eq!(body(2)["requests"][0]["body"], json!({"destinationId": "ARCHIVE"}));
    assert_eq!(body(3)["requests"][0]["url"], "/me/messages/M20/move");
    assert_eq!(body(4)["requests"][1]["url"], "/me/messages/M1/reportMessage");
    assert_eq!(body(4)["requests"][1]["body"], json!({"IsMessageMoveRequested": true, "ReportAction": "junk"}));
    // Only the busy one went again.
    assert_eq!(body(5)["requests"].as_array().unwrap().len(), 1);
    assert_eq!(body(5)["requests"][0]["id"], "2");
    assert_eq!(body(6)["requests"][0]["body"], json!({"flag": {"flagStatus": "flagged"}}));
}

#[test]
fn downloads_me_and_sending() {
    let mime = b"From: a@b.example\r\nSubject: hi\r\n\r\nbody\r\n";
    let (base, seen) = serve_sessions(vec![
        vec![[format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", mime.len()).as_bytes(), &mime[..]].concat()],
        vec![answer("404 Not Found", r#"{"error":{"code":"ErrorItemNotFound","message":"gone"}}"#)],
        vec![answer("503 Service Unavailable", "")],
        vec![answer("200 OK", r#"{"mail":null,"userPrincipalName":"zoe@outlook.example","displayName":"Zoe\u0007 Park"}"#)],
        vec![answer("202 Accepted", "")],
        vec![answer("400 Bad Request", r#"{"error":{"code":"ErrorMimeContentInvalidBase64String","message":"Invalid base64 string for MIME content."}}"#)],
        // Gone without a word once the message went: it may have been sent.
        vec![Vec::new()],
        vec![answer("403 Forbidden", r#"{"error":{"code":"ErrorAccessDenied","message":"Access is denied."}}"#)],
        // Failing inside Graph or at its gateway once the message went: it may have been sent.
        vec![answer("500 Internal Server Error", "")],
        vec![answer("502 Bad Gateway", "")],
    ]);
    let (_, mut c) = client(&base);
    assert_eq!(c.download("M1").unwrap().as_deref(), Some(&mime[..]));
    assert_eq!(c.download("M2").unwrap(), None);
    // Busy, then the user (the 503's Retry-After is absent: two seconds' wait).
    let started = std::time::Instant::now();
    let me = c.me().unwrap();
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(me, Me { address: "zoe@outlook.example".into(), name: "Zoe  Park".into() });
    c.send_mime(mime).unwrap();
    assert!(matches!(c.send_mime(mime), Err(NetError::Server(m)) if m.contains("Invalid base64")));
    assert!(matches!(c.send_mime(mime), Err(NetError::Unconfirmed(_))));
    assert!(matches!(c.send_mime(b""), Err(NetError::Invalid(_))));
    assert!(matches!(c.me(), Err(NetError::Server(m)) if m == "HTTP 403: Access is denied."));
    assert!(matches!(c.send_mime(mime), Err(NetError::Unconfirmed(m)) if m.contains("500")));
    assert!(matches!(c.send_mime(mime), Err(NetError::Unconfirmed(m)) if m.contains("502")));
    assert_eq!(format!("{c:?}"), "GraphClient(<redacted>)");

    let seen = seen.join().unwrap();
    assert!(seen[0].starts_with("GET /v1.0/me/messages/M1/$value ") && seen[0].contains("Accept: */*\r\n"), "{}", seen[0]);
    assert!(seen[3].starts_with("GET /v1.0/me?$select=mail,userPrincipalName,displayName "), "{}", seen[3]);
    assert!(seen[4].starts_with("POST /v1.0/me/sendMail ") && seen[4].contains("Content-Type: text/plain\r\n"), "{}", seen[4]);
    assert!(seen[4].ends_with(&crate::base64::encode(mime)), "{}", seen[4]);
}

#[test]
fn errors_from_statuses() {
    assert!(matches!(status_error(401, None), Err(NetError::Auth(_))));
    for busy in [429, 503, 504, 500] {
        assert!(matches!(status_error(busy, None), Err(NetError::Protocol(_))), "{busy}");
    }
    let denied = json!({"error": {"code": "ErrorAccessDenied", "message": "Access is denied."}});
    assert!(matches!(status_error(403, Some(&denied)), Err(NetError::Server(m)) if m == "HTTP 403: Access is denied."));
    assert!(matches!(status_error(409, Some(&json!({"error": {"code": "Conflict"}}))), Err(NetError::Server(m)) if m == "HTTP 409: Conflict"));
    assert!(status_error(204, None).is_ok());
    for headers in [json!({"Retry-after": "7"}), json!({"RETRY-AFTER": 7}), json!({"retry-After": "7"})] {
        assert_eq!(entry_retry_after(&json!({ "headers": headers })).as_deref(), Some("7"));
    }
    assert_eq!((backoff_secs(Some("90"), 1), backoff_secs(Some("0"), 1), backoff_secs(None, 3), backoff_secs(Some("x"), 1)), (20, 1, 6, 2));
    let nested = json!({"error": {"code": "BadRequest", "innerError": {"code": "syncStateInvalid"}}});
    assert!(convert::error_codes(Some(&nested)).iter().any(|c| resync_code(c)));
    assert!(!resync_code("ErrorItemNotFound"));
}

/// A draft from MIME: posted once in base64 to `/me/messages`, its immutable id kept; refused or
/// without an id, an error.
#[test]
fn drafts_are_made_from_mime() {
    let mime = b"From: a@b.example\r\nSubject: draft\r\n\r\nbody\r\n";
    let (base, seen) = serve(vec![
        answer("201 Created", r#"{"id":"AAMk-draft_1=","isDraft":true}"#),
        answer("201 Created", r#"{"isDraft":true}"#),
        answer("400 Bad Request", r#"{"error":{"code":"ErrorMimeContentInvalid","message":"Invalid MIME."}}"#),
    ]);
    let (_, mut c) = client(&base);
    assert_eq!(c.create_draft(mime).unwrap(), "AAMk-draft_1=");
    assert!(matches!(c.create_draft(mime), Err(NetError::Protocol(_))));
    assert!(matches!(c.create_draft(mime), Err(NetError::Server(m)) if m == "HTTP 400: Invalid MIME."));
    assert!(matches!(c.create_draft(b""), Err(NetError::Invalid(_))));
    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 3);
    assert!(seen[0].starts_with("POST /v1.0/me/messages HTTP/1.1\r\n") && seen[0].contains("Content-Type: text/plain\r\n"), "{}", seen[0]);
    assert!(seen[0].contains("Prefer: IdType=\"ImmutableId\"\r\n"), "{}", seen[0]);
    assert!(seen[0].ends_with(&crate::base64::encode(mime)), "{}", seen[0]);
}

/// A well-known folder Graph failed to find (not a 404) fails the folder list: never a list
/// without its Inbox or Junk roles.
#[test]
fn folder_roles_not_read_fail_the_list() {
    let (base, seen) = serve(vec![batch_reply(&[
        (200, json!({"id": "IN"})),
        (200, json!({"id": "DR"})),
        (200, json!({"id": "SE"})),
        (200, json!({"id": "DE"})),
        (500, json!({"error": {"code": "InternalServerError", "message": "oops"}})),
        (404, json!({"error": {"code": "ErrorFolderNotFound"}})),
    ])]);
    let (_, mut c) = client(&base);
    assert!(matches!(c.folders(), Err(NetError::Protocol(m)) if m.contains("junkemail")));
    assert_eq!(seen.join().unwrap().len(), 1, "the folders are not listed");
}

/// A listing longer than the pages followed is an error, not a list cut short.
#[test]
fn a_listing_too_long_is_an_error() {
    let (base, _seen) = serve_with_links(|base| {
        let page = |n: u32| ok(&json!({"value": [{"id": n}], "@odata.nextLink": format!("{base}/v1.0/me/contacts?$skip={n}")}));
        vec![page(1), page(2), page(1), ok(&json!({"value": [{"id": 2}]}))]
    });
    let (graph, mut c) = client(&base);
    let first = format!("{graph}/me/contacts");
    assert!(matches!(c.pages(&first, 100, PREFER, 2), Err(NetError::TooLarge(_))));
    assert_eq!(c.pages(&first, 100, PREFER, 2).unwrap().len(), 2, "two pages, the last one");
}

/// A message put together in Drafts: small files whole, large ones in pieces to the address Graph
/// gives, without the access token; a file Graph counts as small goes whole; then Bcc and the
/// sending.
#[test]
fn large_files_go_through_an_upload_session() {
    let (base, seen) = serve_with_links(|base| {
        let session = json!({"uploadUrl": format!("{base}/api/AttachmentSessions('s1')?authtoken=upload-permission-1"), "expirationDateTime": "2026-12-16T20:00:00Z"});
        vec![
            answer("201 Created", "{}"),
            // An answer that lets the client keep its connection, which the server then closes
            // during the upload: the next file goes on a new one.
            String::from_utf8(answer("201 Created", &session.to_string())).unwrap().replace("Connection: close\r\n", "").into_bytes(),
            answer("200 OK", r#"{"nextExpectedRanges":["3145728"]}"#),
            answer("201 Created", ""),
            answer("400 Bad Request", r#"{"error":{"code":"ErrorAttachmentSizeShouldNotBeLessThanMinimumSize","message":"too small"}}"#),
            answer("201 Created", "{}"),
            answer("200 OK", "{}"),
            answer("202 Accepted", ""),
        ]
    });
    let (_, mut c) = client(&base);
    let small = Part { name: "pic.png", content_type: "image/png", content_id: Some("p1@mailalm"), bytes: b"png" };
    c.attach("AAMk_1=", &small).unwrap();
    let bytes = vec![b'x'; 3_500_000];
    let large = Part { name: "Présentation.pptx", content_type: "application/octet-stream", content_id: None, bytes: &bytes };
    c.attach("AAMk_1=", &large).unwrap();
    c.attach("AAMk_1=", &large).unwrap();
    c.set_bcc("AAMk_1=", &[mailalm_model::Person { name: String::new(), address: "boss@example.com".into() }]).unwrap();
    c.send_draft("AAMk_1=").unwrap();
    assert!(matches!(c.attach("not an id", &small), Err(NetError::Invalid(_))));

    let seen = seen.join().unwrap();
    assert!(seen[0].starts_with("POST /v1.0/me/messages/AAMk_1%3D/attachments HTTP/1.1\r\n"), "{}", seen[0]);
    assert!(seen[0].contains("\"contentBytes\":\"cG5n\"") && seen[0].contains("\"isInline\":true") && seen[0].contains("\"contentId\":\"p1@mailalm\""), "{}", seen[0]);
    assert!(seen[1].starts_with("POST /v1.0/me/messages/AAMk_1%3D/attachments/createUploadSession "), "{}", seen[1]);
    assert!(seen[1].contains("\"size\":3500000") && seen[1].contains("Présentation.pptx") && !seen[1].contains("isInline"), "{}", seen[1]);
    for (piece, range, len) in [(&seen[2], "bytes 0-3145727/3500000", 3_145_728), (&seen[3], "bytes 3145728-3499999/3500000", 354_272)] {
        let (head, body) = piece.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("PUT /api/AttachmentSessions('s1')?authtoken=upload-permission-1 HTTP/1.1\r\n"), "{head}");
        assert!(head.contains(&format!("Content-Range: {range}\r\n")) && head.contains(&format!("Content-Length: {len}")), "{head}");
        assert!(!head.to_ascii_lowercase().contains("authorization") && !head.contains("tok-secret-xyz"), "{head}");
        assert_eq!(body.len(), len);
    }
    assert!(seen[5].starts_with("POST /v1.0/me/messages/AAMk_1%3D/attachments HTTP/1.1\r\n"));
    assert!(seen[6].starts_with("PATCH /v1.0/me/messages/AAMk_1%3D ") && seen[6].contains("boss@example.com"), "{}", seen[6]);
    assert!(seen[7].starts_with("POST /v1.0/me/messages/AAMk_1%3D/send HTTP/1.1\r\n") && seen[7].contains("Content-Length: 0\r\n"), "{}", seen[7]);
}

/// An upload that can't be done as expected is an error that shows no part of the address's
/// permission, and never a sign-in refused.
#[test]
fn an_upload_gone_wrong_is_an_error() {
    let (base, seen) = serve_with_links(|base| {
        let session = json!({"uploadUrl": format!("{base}/up?authtoken=upload-permission-1")}).to_string();
        vec![
            answer("201 Created", r#"{"uploadUrl":"https://files.example/up?authtoken=upload-permission-1"}"#),
            answer("201 Created", &session),
            answer("401 Unauthorized", r#"{"error":{"code":"InvalidAudience","message":"authtoken=upload-permission-1"}}"#),
            answer("201 Created", &session),
            answer("200 OK", r#"{"nextExpectedRanges":["0"]}"#),
            answer("201 Created", "{}"),
            answer("500 Internal Server Error", "{}"),
        ]
    });
    let (_, mut c) = client(&base);
    let bytes = vec![b'x'; 3_000_000];
    let large = Part { name: "a.bin", content_type: "application/octet-stream", content_id: None, bytes: &bytes };
    let elsewhere = c.attach("M1", &large).unwrap_err();
    assert!(matches!(&elsewhere, NetError::Protocol(m) if m.contains("files.example") && !m.contains("permission")), "{elsewhere}");
    let refused = c.attach("M1", &large).unwrap_err();
    assert!(matches!(&refused, NetError::Server(m) if m.contains("HTTP 401 InvalidAudience") && !m.contains("permission")), "{refused}");
    assert!(matches!(c.attach("M1", &large), Err(NetError::Protocol(_))), "not the whole file");
    assert!(matches!(c.attach("M1", &large), Err(NetError::Protocol(_))), "no address");
    assert!(matches!(c.send_draft("M1"), Err(NetError::Unconfirmed(_))), "it may have gone");
    assert_eq!(seen.join().unwrap().len(), 7, "nothing went elsewhere");
}
