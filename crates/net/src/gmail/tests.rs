//! Gmail against a local test server answering canned JSON.

use std::time::{Duration, Instant};

use mailalm_model::Person;
use serde_json::{Value, json};

use super::*;
use crate::http::tests::serve;

/// An answer the client won't keep its connection for (each canned answer is a connection).
fn answer(status: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
}

/// [`answer`], with a `Retry-After` of one second.
fn busy_answer(status: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\nRetry-After: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
        .into_bytes()
}

fn ok(body: &Value) -> Vec<u8> {
    answer("200 OK", &body.to_string())
}

/// A client for a test server, with a token that must never show in an error.
fn client(base: &str) -> GmailClient {
    GmailClient::with_base(base, "tok-secret-xyz")
}

/// The JSON body of a request the test server saw.
fn body_of(request: &str) -> Value {
    serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap()
}

#[test]
fn profile_labels_and_ids() {
    let (base, seen) = serve(vec![
        ok(&json!({"emailAddress": "zoe@gmail.example", "messagesTotal": 12, "historyId": "987654321"})),
        ok(&json!({"labels": [
            {"id": "INBOX", "name": "INBOX", "type": "system"},
            {"id": "Label_12", "name": "Work\u{202e}/Q1\r\n", "type": "user"},
            {"id": "bad id", "name": "dropped", "type": "user"},
            {"id": "Label_12", "name": "twice", "type": "user"},
            {"name": "no id"},
            {"id": "Label_13", "name": " \u{200b} "},
            {"id": "CATEGORY_SOCIAL", "name": "CATEGORY_SOCIAL", "type": "system"},
        ]})),
        // Two pages: an id that isn't one dropped, one that came twice kept once, the limit
        // reached before the next page.
        ok(&json!({"messages": [{"id": "18c1"}, {"id": "18c0"}, {"id": "not/an id"}], "nextPageToken": "08123456789/+="})),
        ok(&json!({"messages": [{"id": "18c0"}, {"id": "18bf"}, {"id": "18be"}, {"id": "18bd"}], "nextPageToken": "p3"})),
        // The spam: nothing in it, so no list at all.
        ok(&json!({"resultSizeEstimate": 0})),
        // A page token that isn't one.
        ok(&json!({"messages": [{"id": "1"}], "nextPageToken": "bad token\r\n"})),
    ]);
    let mut c = client(&base);
    assert_eq!(c.profile().unwrap(), Profile { address: "zoe@gmail.example".into(), history_id: 987_654_321 });
    let labels = c.labels().unwrap();
    let got: Vec<(&str, &str, LabelKind)> = labels.iter().map(|l| (l.id.as_str(), l.name.as_str(), l.kind)).collect();
    assert_eq!(
        got,
        [
            ("INBOX", "INBOX", LabelKind::System),
            ("Label_12", "Work/Q1", LabelKind::User),
            ("Label_13", "Label_13", LabelKind::User),
            ("CATEGORY_SOCIAL", "CATEGORY_SOCIAL", LabelKind::System),
        ]
    );
    assert_eq!(c.list_ids(&["INBOX", "Label_12"], 4).unwrap(), ["18c1", "18c0", "18bf", "18be"]);
    assert!(c.list_ids(&["SPAM"], 100).unwrap().is_empty());
    assert!(matches!(c.list_ids(&[], 10), Err(NetError::Protocol(m)) if m.contains("page token")));
    // Nothing sent for a label id that isn't one, or for no message at all.
    assert!(matches!(c.list_ids(&["INBOX", "a&b=c"], 10), Err(NetError::Invalid(_))));
    assert!(c.list_ids(&["INBOX"], 0).unwrap().is_empty());
    assert_eq!(format!("{c:?}"), "GmailClient(<redacted>)");

    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 6);
    assert!(seen[0].starts_with("GET /gmail/v1/users/me/profile HTTP/1.1\r\n"), "{}", seen[0]);
    assert!(seen[0].contains("Authorization: Bearer tok-secret-xyz\r\n") && seen[0].contains("Accept: application/json\r\n"), "{}", seen[0]);
    assert!(seen[1].starts_with("GET /gmail/v1/users/me/labels "), "{}", seen[1]);
    let list = "GET /gmail/v1/users/me/messages?maxResults=";
    assert!(seen[2].starts_with(&format!("{list}4&fields=messages/id,nextPageToken&labelIds=INBOX&labelIds=Label_12 ")), "{}", seen[2]);
    assert!(
        seen[3].starts_with(&format!("{list}2&fields=messages/id,nextPageToken&labelIds=INBOX&labelIds=Label_12&pageToken=08123456789%2F%2B%3D ")),
        "{}",
        seen[3]
    );
    assert!(seen[4].starts_with(&format!("{list}100&fields=messages/id,nextPageToken&labelIds=SPAM&includeSpamTrash=true ")), "{}", seen[4]);
    assert!(seen[5].starts_with(&format!("{list}10&fields=messages/id,nextPageToken ")), "{}", seen[5]);
}

/// The history since a mark: nothing, changes over two pages, a mark too old (404), answers that
/// aren't what they say.
#[test]
fn history_since_a_mark() {
    let gone = r#"{"error":{"code":404,"message":"Requested entity was not found.","status":"NOT_FOUND"}}"#;
    let (base, seen) = serve(vec![
        // Nothing changed: no list at all.
        ok(&json!({"historyId": "1200"})),
        ok(&json!({"history": [
            {"id": "1201", "messages": [{"id": "18c1"}], "messagesAdded": [{"message": {"id": "18c1", "threadId": "18c1", "labelIds": ["UNREAD", "INBOX", "bad label!"]}}]},
            // A message id that isn't one is left out.
            {"id": "1202", "labelsAdded": [{"message": {"id": "bad id"}, "labelIds": ["STARRED"]}], "labelsRemoved": [{"message": {"id": "18b0", "labelIds": ["INBOX"]}, "labelIds": ["UNREAD"]}]},
        ], "nextPageToken": "p2/+=", "historyId": "1210"})),
        // Labels not given: unknown, not none.
        ok(&json!({"history": [
            {"id": "1205", "messagesDeleted": [{"message": {"id": "18a0"}}], "labelsAdded": [{"message": {"id": "18a1", "labelIds": []}}], "messagesAdded": "not a list"},
        ], "historyId": "1210"})),
        answer("404 Not Found", gone),
        ok(&json!({"history": [], "nextPageToken": "bad token\r\n"})),
        ok(&json!([1, 2])),
        ok(&json!({"history": {"id": "1"}})),
    ]);
    let mut c = client(&base);
    assert_eq!(c.history_since(1200).unwrap(), Some(History { changes: Vec::new(), whole: true }));
    let change = |kind, message: &str, labels: Option<&[&str]>, changed: Option<&[&str]>| HistoryChange {
        kind,
        message: message.into(),
        labels: labels.map(|l| l.iter().map(|s| s.to_string()).collect()),
        changed: changed.map(|l| l.iter().map(|s| s.to_string()).collect()),
    };
    let h = c.history_since(1200).unwrap().unwrap();
    assert!(h.whole);
    assert_eq!(
        h.changes,
        [
            change(HistoryKind::Added, "18c1", Some(&["UNREAD", "INBOX"]), Some(&[])),
            change(HistoryKind::LabelsRemoved, "18b0", Some(&["INBOX"]), Some(&["UNREAD"])),
            change(HistoryKind::Deleted, "18a0", None, Some(&[])),
            change(HistoryKind::LabelsAdded, "18a1", Some(&[]), None),
        ]
    );
    assert_eq!(c.history_since(5).unwrap(), None, "too old");
    assert!(matches!(c.history_since(1200), Err(NetError::Protocol(m)) if m.contains("page token")));
    assert!(matches!(c.history_since(1200), Err(NetError::Protocol(_))));
    assert!(matches!(c.history_since(1200), Err(NetError::Protocol(_))));

    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 7);
    let types = "historyTypes=messageAdded&historyTypes=messageDeleted&historyTypes=labelAdded&historyTypes=labelRemoved";
    assert!(seen[0].starts_with(&format!("GET /gmail/v1/users/me/history?startHistoryId=1200&maxResults=500&{types} HTTP/1.1\r\n")), "{}", seen[0]);
    assert!(seen[0].contains("Authorization: Bearer tok-secret-xyz\r\n"), "{}", seen[0]);
    assert!(seen[2].starts_with(&format!("GET /gmail/v1/users/me/history?startHistoryId=1200&maxResults=500&{types}&pageToken=p2%2F%2B%3D ")), "{}", seen[2]);
    assert!(seen[3].starts_with("GET /gmail/v1/users/me/history?startHistoryId=5&"), "{}", seen[3]);
}

/// A history longer than MailALM reads at once is not whole: the caller lists the folder.
#[test]
fn history_cut_is_not_whole() {
    let (base, seen) = serve((0..MAX_HISTORY_PAGES).map(|_| ok(&json!({"historyId": "9", "nextPageToken": "more"}))).collect());
    let mut c = client(&base);
    assert_eq!(c.history_since(1).unwrap(), Some(History { changes: Vec::new(), whole: false }));
    assert_eq!(seen.join().unwrap().len(), MAX_HISTORY_PAGES);

    // Past the most changes taken; labels past the most taken are unknown.
    let record = json!({"messagesAdded": [
        {"message": {"id": "a1", "labelIds": ["INBOX"]}},
        {"message": {"id": "a2", "labelIds": vec!["Label_1"; 501]}},
    ]});
    let mut out = Vec::new();
    assert!(!convert::history_changes(&record, &mut out, 1));
    assert_eq!(out.len(), 1);
    let mut out = Vec::new();
    assert!(convert::history_changes(&record, &mut out, 10));
    assert_eq!((out[0].labels.as_deref(), out[1].labels.as_deref()), (Some(&["INBOX".to_string()][..]), None));
}

#[test]
fn metadata_makes_a_summary() {
    let first = json!({
        "id": "18c1",
        "threadId": "18c1",
        "labelIds": ["INBOX", "STARRED", "CATEGORY_PERSONAL", "bad label!"],
        "snippet": "Tom &amp; Jerry&#39;s &lt;b&gt;plan&lt;/b&gt; &quot;now&quot; &#x263A; &#8212; &bogus; &#xD800; & done\u{202e}",
        "sizeEstimate": 5_000_000_000u64,
        "internalDate": "1763906700000",
        "payload": {"mimeType": "multipart/mixed", "headers": [
            // A line end in a value starts no field of its own.
            {"name": "Subject", "value": "=?utf-8?q?R=C3=A9union?= du\r\nFrom: evil@x.example\r\n lundi"},
            {"name": "from", "value": "=?utf-8?q?Zo=C3=A9_Park?= <zoe@studio.example>"},
            {"name": "To", "value": "me@gmail.example, \"Ann B\" <ann@x.example>"},
            {"name": "Cc", "value": "=?UTF-8?B?w4lyaWM=?= <eric@y.example>"},
            {"name": "Date", "value": "Sun, 23 Nov 2025 14:05:00 +0000"},
            {"name": "Message-ID", "value": "<abc@x.example>"},
            {"name": "Reply-To", "value": "not asked for <r@x.example>"},
        ]},
    });
    let second = json!({
        "id": "18c0",
        "labelIds": ["UNREAD", "DRAFT"],
        "sizeEstimate": 2048,
        "internalDate": "1763906700000",
        "snippet": "",
        "payload": {"mimeType": "text/plain", "headers": [
            {"name": "CONTENT-TYPE", "value": "multipart/mixed; boundary=\"b1\""},
            {"name": "Subject", "value": "Hi"},
        ]},
    });
    let (base, seen) = serve(vec![
        ok(&first),
        ok(&second),
        answer("404 Not Found", r#"{"error":{"code":404,"message":"Requested entity was not found.","status":"NOT_FOUND"}}"#),
        answer("401 Unauthorized", r#"{"error":{"code":401,"message":"Invalid Credentials tok-secret-xyz","status":"UNAUTHENTICATED"}}"#),
        ok(&json!([1, 2])),
    ]);
    let mut c = client(&base);
    let m = c.metadata("18c1").unwrap().unwrap();
    assert_eq!(m.id, "18c1");
    assert_eq!(m.labels, ["INBOX", "STARRED", "CATEGORY_PERSONAL"]);
    let s = &m.summary;
    assert_eq!(s.from, Person { name: "Zoé Park".into(), address: "zoe@studio.example".into() });
    assert_eq!(s.to, [Person { name: String::new(), address: "me@gmail.example".into() }, Person { name: "Ann B".into(), address: "ann@x.example".into() }]);
    assert_eq!(s.cc, [Person { name: "Éric".into(), address: "eric@y.example".into() }]);
    assert!(s.subject.starts_with("Réunion du") && s.subject.contains("From: evil@x.example") && !s.subject.contains('\r'), "{}", s.subject);
    assert_eq!(s.date, mailalm_model::query::days_from_civil(2025, 11, 23) * 86_400 + 14 * 3600 + 5 * 60);
    assert!(s.flags.seen && s.flags.flagged && !s.flags.draft && !s.flags.answered);
    assert!(s.has_attachments && s.uid == 0 && s.size == u32::MAX);
    assert_eq!(s.preview, "Tom & Jerry's <b>plan</b> \"now\" \u{263a} \u{2014} &bogus; &#xD800; & done");
    assert_eq!(s.message_id, "abc@x.example");

    let m = c.metadata("18c0").unwrap().unwrap();
    let s = &m.summary;
    assert_eq!((s.subject.as_str(), s.date, s.size, s.preview.as_str()), ("Hi", 1_763_906_700, 2048, ""));
    assert!(!s.flags.seen && s.flags.draft && !s.flags.flagged && s.has_attachments, "{s:?}");
    assert_eq!(s.from, Person::default());

    assert_eq!(c.metadata("18bf").unwrap(), None);
    let e = c.metadata("18be").unwrap_err();
    assert!(matches!(&e, NetError::Auth(m) if m.contains("Invalid Credentials ***") && !m.contains("tok-secret")), "{e}");
    assert!(matches!(c.metadata("18bd"), Err(NetError::Protocol(_))));
    // Nothing sent for an id that isn't one.
    let long = "a".repeat(300);
    for bad in ["", "18c1/../x", "18c1?format=raw", long.as_str()] {
        assert!(matches!(c.metadata(bad), Err(NetError::Invalid(_))), "{bad}");
    }

    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 5);
    let fields = "metadataHeaders=From&metadataHeaders=To&metadataHeaders=Cc&metadataHeaders=Subject&metadataHeaders=Date&metadataHeaders=Message-ID&metadataHeaders=In-Reply-To&metadataHeaders=References&metadataHeaders=Content-Type&metadataHeaders=Authentication-Results";
    assert!(seen[0].starts_with(&format!("GET /gmail/v1/users/me/messages/18c1?format=metadata&{fields} HTTP/1.1\r\n")), "{}", seen[0]);
}

#[test]
fn downloads_and_changes() {
    let mime = b"From: a@b.example\r\nSubject: hi\r\n\r\nbody \xfb\xff\xbf!!\r\n";
    let raw = crate::base64::encode_url(mime);
    // Gmail's base64url, unpadded, with both of its own characters.
    assert!(raw.len() % 4 != 0 && raw.contains("-_-_"), "{raw}");
    let too_large = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", 60 << 20);
    let gone = r#"{"error":{"code":404,"message":"Requested entity was not found.","status":"NOT_FOUND"}}"#;
    let (base, seen) = serve(vec![
        ok(&json!({ "raw": raw })),
        answer("404 Not Found", gone),
        ok(&json!({"raw": "not base64!"})),
        too_large.into_bytes(),
        answer("204 No Content", ""),
        answer("204 No Content", ""),
        // The bin: one gone already, one moved.
        answer("404 Not Found", gone),
        ok(&json!({"id": "a2", "labelIds": ["TRASH"]})),
        ok(&json!({"id": "a1", "labelIds": ["INBOX"]})),
        answer("400 Bad Request", r#"{"error":{"code":400,"message":"Invalid label: Label_9","status":"INVALID_ARGUMENT"}}"#),
    ]);
    let mut c = client(&base);
    assert_eq!(c.download("18c1").unwrap().as_deref(), Some(&mime[..]));
    assert_eq!(c.download("18c2").unwrap(), None);
    assert!(matches!(c.download("18c3"), Err(NetError::Protocol(m)) if m.contains("base64url")));
    assert!(matches!(c.download("18c4"), Err(NetError::TooLarge(_))));
    let ids: Vec<String> = (0..1001).map(|i| format!("{i:x}")).collect();
    c.modify(&ids, &["STARRED"], &["UNREAD", "INBOX"]).unwrap();
    c.trash(&["a1".to_string(), "a2".to_string()]).unwrap();
    c.untrash(&["a1".to_string()]).unwrap();
    let e = c.modify(&["a1".to_string()], &["Label_9"], &[]).unwrap_err();
    assert!(matches!(&e, NetError::Server(m) if m == "HTTP 400: Invalid label: Label_9"), "{e}");
    // Nothing sent for nothing to do, or for an id that isn't one (not even for the good ones).
    c.modify(&[], &["STARRED"], &[]).unwrap();
    c.modify(&ids, &[], &[]).unwrap();
    assert!(matches!(c.modify(&["a1".to_string()], &["bad label"], &[]), Err(NetError::Invalid(_))));
    assert!(matches!(c.modify(&["a1".to_string(), "a 2".to_string()], &["STARRED"], &[]), Err(NetError::Invalid(_))));
    assert!(matches!(c.trash(&["ok".to_string(), "bad id".to_string()]), Err(NetError::Invalid(_))));
    assert!(matches!(c.download(""), Err(NetError::Invalid(_))));

    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 10);
    assert!(seen[0].starts_with("GET /gmail/v1/users/me/messages/18c1?format=raw&fields=raw "), "{}", seen[0]);
    assert!(seen[4].starts_with("POST /gmail/v1/users/me/messages/batchModify ") && seen[4].contains("Content-Type: application/json\r\n"), "{}", seen[4]);
    let first = body_of(&seen[4]);
    assert_eq!(first["ids"].as_array().unwrap().len(), 1000);
    assert_eq!((&first["ids"][0], &first["addLabelIds"], &first["removeLabelIds"]), (&json!("0"), &json!(["STARRED"]), &json!(["UNREAD", "INBOX"])));
    assert_eq!(body_of(&seen[5])["ids"], json!(["3e8"]));
    assert!(seen[6].starts_with("POST /gmail/v1/users/me/messages/a1/trash "), "{}", seen[6]);
    assert!(seen[6].contains("Content-Length: 0\r\n") && !seen[6].contains("Content-Type"), "{}", seen[6]);
    assert!(seen[7].starts_with("POST /gmail/v1/users/me/messages/a2/trash "), "{}", seen[7]);
    assert!(seen[8].starts_with("POST /gmail/v1/users/me/messages/a1/untrash "), "{}", seen[8]);
    assert_eq!(body_of(&seen[9]), json!({"ids": ["a1"], "addLabelIds": ["Label_9"], "removeLabelIds": []}));
}

/// Only MailALM's own filters are read: from one address, into the spam, into the bin, or never
/// into the spam, and nothing else that does anything.
#[test]
fn filters() {
    let mine = |id: &str, from: &str, action: Value| json!({"id": id, "criteria": {"from": from}, "action": action});
    let spam = json!({"addLabelIds": ["SPAM"]});
    let (base, seen) = serve(vec![
        ok(&json!({"filter": [
            mine("ANe1Bmj1", "spam@bad.example", spam.clone()),
            mine("ANe1Bmj2", " x@bad.example ", json!({"addLabelIds": ["TRASH"], "removeLabelIds": []})),
            mine("ANe1Bmj3", "@friends.example", json!({"removeLabelIds": ["SPAM"]})),
            // Fields that say nothing don't count.
            {"id": "ANe1Bmj4", "criteria": {"from": "q@bad.example", "hasAttachment": false, "size": 0}, "action": spam},
            // Not MailALM's: another criterion, another label, a search for a sender, a
            // forward, another action, a search instead of a sender, an id that isn't one, a
            // sender that would be a negation.
            {"id": "X1", "criteria": {"from": "a@b.example", "subject": "hi"}, "action": spam},
            mine("X2", "a@b.example", json!({"addLabelIds": ["SPAM", "Label_1"]})),
            mine("X3", "a@b.example OR c@d.example", json!({"addLabelIds": ["TRASH"]})),
            mine("X4", "a@b.example", json!({"addLabelIds": ["TRASH"], "forward": "me@x.example"})),
            mine("X5", "a@b.example", json!({"removeLabelIds": ["INBOX"]})),
            {"id": "X6", "criteria": {"query": "from:a@b.example"}, "action": spam},
            mine("bad id!", "a@b.example", spam.clone()),
            mine("X7", "-a@b.example", spam.clone()),
            {"id": "X8", "action": spam},
        ]})),
        // No filter at all: no list.
        ok(&json!({})),
        answer("400 Bad Request", r#"{"error":{"code":400,"message":"Invalid label SPAM in AddLabelIds","status":"INVALID_ARGUMENT","errors":[{"reason":"invalidArgument"}]}}"#),
        ok(&json!({"id": "ANe1New", "criteria": {"from": "spam@bad.example"}, "action": {"addLabelIds": ["TRASH"]}})),
        ok(&json!({"id": "ANe1Ok", "criteria": {"from": "ok@good.example"}, "action": {"removeLabelIds": ["SPAM"]}})),
        answer("204 No Content", ""),
        answer("404 Not Found", r#"{"error":{"code":404,"message":"Filter not found","status":"NOT_FOUND"}}"#),
    ]);
    let mut c = client(&base);
    let filter = |id: &str, from: &str, action: FilterAction| Filter { id: id.into(), from: from.into(), action };
    assert_eq!(
        c.filters().unwrap(),
        [
            filter("ANe1Bmj1", "spam@bad.example", FilterAction::Spam),
            filter("ANe1Bmj2", "x@bad.example", FilterAction::Trash),
            filter("ANe1Bmj3", "@friends.example", FilterAction::NeverSpam),
            filter("ANe1Bmj4", "q@bad.example", FilterAction::Spam),
        ]
    );
    assert!(c.filters().unwrap().is_empty());
    // Gmail refusing the spam: a refusal, so the engine can ask for the bin instead.
    let e = c.create_filter(" spam@bad.example ", FilterAction::Spam).unwrap_err();
    assert!(matches!(&e, NetError::Server(m) if m == "HTTP 400: Invalid label SPAM in AddLabelIds"), "{e}");
    assert_eq!(c.create_filter("spam@bad.example", FilterAction::Trash).unwrap(), filter("ANe1New", "spam@bad.example", FilterAction::Trash));
    assert_eq!(c.create_filter("ok@good.example", FilterAction::NeverSpam).unwrap(), filter("ANe1Ok", "ok@good.example", FilterAction::NeverSpam));
    c.delete_filter("ANe1New").unwrap();
    c.delete_filter("ANe1Gone").unwrap();
    // Nothing sent for an address a filter can't name, or an id that isn't one.
    let long = format!("{}@x.example", "a".repeat(320));
    for bad in ["", "a b@x.example", "\"q\"@x.example", "nobody", "a@", "x@y@z.example", "-a@b.example", "a@b.example)", "é@x.example", "a@b\r\n.example", long.as_str()] {
        assert!(matches!(c.create_filter(bad, FilterAction::Spam), Err(NetError::Invalid(_))), "{bad}");
    }
    assert!(matches!(c.delete_filter("bad id"), Err(NetError::Invalid(_))));

    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 7);
    assert!(seen[0].starts_with("GET /gmail/v1/users/me/settings/filters "), "{}", seen[0]);
    assert!(seen[2].starts_with("POST /gmail/v1/users/me/settings/filters "), "{}", seen[2]);
    assert_eq!(body_of(&seen[2]), json!({"criteria": {"from": "spam@bad.example"}, "action": {"addLabelIds": ["SPAM"]}}));
    assert_eq!(body_of(&seen[3])["action"], json!({"addLabelIds": ["TRASH"]}));
    assert_eq!(body_of(&seen[4])["action"], json!({"removeLabelIds": ["SPAM"]}));
    assert!(seen[5].starts_with("DELETE /gmail/v1/users/me/settings/filters/ANe1New "), "{}", seen[5]);
    assert!(seen[6].starts_with("DELETE /gmail/v1/users/me/settings/filters/ANe1Gone "), "{}", seen[6]);
}

/// Sending never goes twice once it may have gone: only an answer that turned it away lets it go
/// again.
#[test]
fn sending() {
    let mime = b"From: me@gmail.example\r\nTo: a@b.example\r\nBcc: c@d.example\r\nSubject: hi\r\n\r\nbody\r\n";
    let sent = json!({"id": "18d0", "threadId": "18d0", "labelIds": ["SENT"]});
    let (base, seen) = serve(vec![
        ok(&sent),
        busy_answer("429 Too Many Requests", r#"{"error":{"code":429,"message":"Too many requests","status":"RESOURCE_EXHAUSTED"}}"#),
        ok(&sent),
        answer("500 Internal Server Error", r#"{"error":{"code":500,"message":"Backend Error","status":"INTERNAL"}}"#),
        // Gone without a word once the message went: it may have been sent.
        Vec::new(),
        answer("400 Bad Request", r#"{"error":{"code":400,"message":"Invalid To header","status":"INVALID_ARGUMENT"}}"#),
    ]);
    let mut c = client(&base);
    c.send_mime(mime).unwrap();
    let started = Instant::now();
    c.send_mime(mime).unwrap();
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(matches!(c.send_mime(mime), Err(NetError::Unconfirmed(m)) if m.contains("500")));
    assert!(matches!(c.send_mime(mime), Err(NetError::Unconfirmed(_))));
    assert!(matches!(c.send_mime(mime), Err(NetError::Server(m)) if m == "HTTP 400: Invalid To header"));
    assert!(matches!(c.send_mime(b""), Err(NetError::Invalid(_))));
    assert!(matches!(c.send_mime(&vec![b'a'; MAX_SEND + 1]), Err(NetError::TooLarge(_))));

    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 6);
    for s in &seen {
        assert!(s.starts_with("POST /upload/gmail/v1/users/me/messages/send?uploadType=media HTTP/1.1\r\n"), "{s}");
        assert!(s.contains("Content-Type: message/rfc822\r\n") && s.contains("Authorization: Bearer tok-secret-xyz\r\n"), "{s}");
        assert!(s.ends_with(std::str::from_utf8(mime).unwrap()), "{s}");
    }
}

/// Busy answers (429, 503, a 403 for a rate limit) go again after `Retry-After`; a refusal and a
/// refused token don't.
#[test]
fn busy_and_refused() {
    let (base, seen) = serve(vec![
        busy_answer("403 Forbidden", r#"{"error":{"code":403,"message":"User-rate limit exceeded.","errors":[{"reason":"userRateLimitExceeded"}]}}"#),
        ok(&json!({"emailAddress": "zoe@gmail.example", "historyId": 5})),
        answer("403 Forbidden", r#"{"error":{"code":403,"message":"Request had insufficient authentication scopes.","status":"PERMISSION_DENIED","errors":[{"reason":"insufficientPermissions"}]}}"#),
        answer("401 Unauthorized", r#"{"error":{"code":401,"message":"Request had invalid authentication credentials.","status":"UNAUTHENTICATED"}}"#),
        busy_answer("503 Service Unavailable", ""),
        ok(&json!({"labels": []})),
    ]);
    let mut c = client(&base);
    let started = Instant::now();
    assert_eq!(c.profile().unwrap(), Profile { address: "zoe@gmail.example".into(), history_id: 5 });
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(matches!(c.labels(), Err(NetError::Server(m)) if m == "HTTP 403: Request had insufficient authentication scopes."));
    let e = c.profile().unwrap_err();
    assert!(e.is_auth() && e.to_string().contains("Google refused the access token"), "{e}");
    c.set_token("tok-two");
    assert!(c.labels().unwrap().is_empty());
    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 6);
    assert!(seen[5].contains("Authorization: Bearer tok-two\r\n"), "{}", seen[5]);

    // What each status means.
    let rate = json!({"error": {"code": 403, "errors": [{"reason": "rateLimitExceeded"}]}});
    assert!(matches!(status_error(401, None), Err(NetError::Auth(_))));
    for status in [429, 500, 502, 503, 504] {
        assert!(matches!(status_error(status, None), Err(NetError::Protocol(m)) if m.contains("busy")), "{status}");
    }
    assert!(matches!(status_error(403, Some(&rate)), Err(NetError::Protocol(m)) if m.contains("busy")));
    assert!(matches!(status_error(403, None), Err(NetError::Server(m)) if m == "HTTP 403"));
    assert!(matches!(status_error(404, Some(&json!({"error": {"status": "NOT_FOUND"}}))), Err(NetError::Server(m)) if m == "HTTP 404: NOT_FOUND"));
    assert!(status_error(204, None).is_ok());
    let resp = |status: u16, body: &Value| Response { status, headers: Vec::new(), body: body.to_string().into_bytes() };
    assert_eq!(busy(&resp(503, &Value::Null)), Some(Busy::TurnedAway));
    assert_eq!(busy(&resp(403, &rate)), Some(Busy::TurnedAway));
    assert_eq!(busy(&resp(502, &Value::Null)), Some(Busy::Failed));
    assert_eq!(busy(&resp(403, &json!({"error": {"errors": [{"reason": "dailyLimitExceeded"}]}}))), None);
    assert_eq!(busy(&resp(400, &Value::Null)), None);
    assert_eq!((backoff_secs(Some("90"), 1), backoff_secs(Some("0"), 1), backoff_secs(None, 3), backoff_secs(Some("x"), 1)), (20, 1, 6, 2));
}

#[test]
fn ids_text_and_numbers() {
    for good in ["18c1a2b3c4d5e6f7", "INBOX", "Label_12", "CATEGORY_SOCIAL", "a-b"] {
        assert!(convert::id_ok(good), "{good}");
    }
    let long = "a".repeat(257);
    for bad in ["", "a b", "a/b", "a%2F", "é", "a\r\n", long.as_str()] {
        assert!(!convert::id_ok(bad), "{bad}");
    }
    assert!(convert::filter_id_ok("ANe1Bmj=.x-_") && !convert::filter_id_ok("a b") && !convert::filter_id_ok("a/b"));
    assert!(convert::page_token_ok("0812/+=") && !convert::page_token_ok("") && !convert::page_token_ok("a b") && !convert::page_token_ok(&"a".repeat(1025)));
    for good in ["zoe.park+news@x.example", "a_b-c@mail.x-y.example", "@domain.example"] {
        assert!(convert::address_ok(good), "{good}");
    }
    // Nothing Gmail's search could read as more than one address: a wildcard, an operator, a
    // negation, a quote, a space.
    for bad in ["*@gmail.example", "a|b@x.example", "a%b@x.example", "a!b@x.example", "o'brien@x.example", "-a@x.example", "a@", "a@-x.example", "a@x.example OR b", "a@x*.example", "a@b@x.example", "zoé@x.example"] {
        assert!(!convert::address_ok(bad), "{bad}");
    }
    assert_eq!(convert::entities("&amp;amp; &#128512; &#x; &#1114112; a&b &AMP; &"), "&amp; \u{1f600} &#x; &#1114112; a&b &AMP; &");
    assert_eq!(convert::entities("&lt;&gt;&quot;&apos;&nbsp;&#39;&#X41;é&amp;"), "<>\"' 'Aé&");
    assert_eq!(convert::clean("  a\u{200f}b\u{0}c\u{1b}[31m  ", 100), "ab c [31m");
    assert_eq!(convert::clean(&"é".repeat(50), 10), "é".repeat(10));
    assert_eq!((convert::number(Some(&json!("123"))), convert::number(Some(&json!(5)))), (Some(123), Some(5)));
    for bad in [json!("-1"), json!("x"), json!(-1), json!(null)] {
        assert_eq!(convert::number(Some(&bad)), None, "{bad}");
    }
}

/// Drafts: made by an upload, replaced in place (or made again when the old one is gone), and
/// deleted (one already gone counts as done).
#[test]
fn drafts_are_saved_replaced_and_deleted() {
    let mime = b"From: a@b.example\r\nSubject: draft\r\n\r\nbody\r\n";
    let (base, seen) = serve(vec![
        ok(&json!({"id": "r-1", "message": {"id": "m1", "labelIds": ["DRAFT"]}})),
        ok(&json!({"id": "r-1", "message": {"id": "m2"}})),
        answer("404 Not Found", r#"{"error":{"code":404,"message":"Requested entity was not found."}}"#),
        ok(&json!({"id": "r-2"})),
        ok(&json!({"message": {}})),
        answer("204 No Content", ""),
        answer("404 Not Found", ""),
    ]);
    let mut c = client(&base);
    assert_eq!(c.save_draft(mime, None).unwrap(), "r-1");
    assert_eq!(c.save_draft(mime, Some("r-1")).unwrap(), "r-1");
    assert_eq!(c.save_draft(mime, Some("r-1")).unwrap(), "r-2", "gone: made again");
    assert!(matches!(c.save_draft(mime, None), Err(NetError::Protocol(_))));
    c.delete_draft("r-2").unwrap();
    c.delete_draft("r-2").unwrap();
    assert!(matches!(c.save_draft(mime, Some("../x")), Err(NetError::Invalid(_))));
    assert!(matches!(c.delete_draft("a b"), Err(NetError::Invalid(_))));
    assert!(matches!(c.save_draft(b"", None), Err(NetError::Invalid(_))));
    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 7);
    assert!(seen[0].starts_with("POST /upload/gmail/v1/users/me/drafts?uploadType=media HTTP/1.1\r\n"), "{}", seen[0]);
    assert!(seen[0].contains("Content-Type: message/rfc822\r\n") && seen[0].ends_with(std::str::from_utf8(mime).unwrap()), "{}", seen[0]);
    assert!(seen[1].starts_with("PUT /upload/gmail/v1/users/me/drafts/r-1?uploadType=media HTTP/1.1\r\n"), "{}", seen[1]);
    assert!(seen[1].contains("Content-Type: message/rfc822\r\n") && seen[1].ends_with(std::str::from_utf8(mime).unwrap()), "{}", seen[1]);
    assert!(seen[2].starts_with("PUT ") && seen[3].starts_with("POST /upload/gmail/v1/users/me/drafts?uploadType=media "), "{}", seen[3]);
    assert!(seen[5].starts_with("DELETE /gmail/v1/users/me/drafts/r-2 HTTP/1.1\r\n"), "{}", seen[5]);
}

/// A batch answer: `multipart/mixed` with this boundary (as Gmail names it in `Content-Type`).
fn batch_answer(content_type: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
}

/// One part of a batch answer, as Gmail writes it: request `n`'s answer.
fn batch_part(boundary: &str, n: usize, status: &str, body: &str) -> String {
    format!(
        "--{boundary}\r\nContent-Type: application/http\r\nContent-ID: <response-item-{n}>\r\n\r\nHTTP/1.1 {status}\r\nContent-Type: application/json; charset=UTF-8\r\nVary: Origin\r\n\r\n{body}\r\n"
    )
}

/// The boundary of a batch answer, quoted or not; nothing else is taken for one.
#[test]
fn batch_boundaries() {
    assert_eq!(batch::boundary_of("multipart/mixed; boundary=batch_Ab-1").as_deref(), Some("batch_Ab-1"));
    assert_eq!(batch::boundary_of("Multipart/Mixed;charset=utf-8; BOUNDARY=\"==x y==\"").as_deref(), Some("==x y=="));
    for bad in [
        "application/json; boundary=x",
        "multipart/mixed",
        "multipart/mixed; boundary=",
        "multipart/mixed; boundary=\"\"",
        "multipart/mixed; boundary=a\u{7f}b",
        "multipart/mixed; boundary=\"ends with space \"",
    ] {
        assert_eq!(batch::boundary_of(bad), None, "{bad}");
    }
    let long = format!("multipart/mixed; boundary={}", "b".repeat(71));
    assert_eq!(batch::boundary_of(&long), None);
}

/// The parts of a multipart body: between delimiter lines only (CRLF or LF), the line end before
/// a delimiter left out, a preamble and an epilogue ignored; a body cut short gives nothing.
#[test]
fn batch_parts_are_cut_at_their_delimiters() {
    let body = b"preamble --b not one\r\n--b\r\nA: 1\r\n\r\none\r\n--bX\r\nstill one\r\n--b  \r\n\r\ntwo\n--b--\r\nepilogue\r\n--b\r\nnot taken";
    let parts = batch::parts(body, "b").unwrap();
    assert_eq!(parts, [&b"A: 1\r\n\r\none\r\n--bX\r\nstill one"[..], &b"\r\ntwo"[..]]);
    // LF only.
    assert_eq!(batch::parts(b"--b\nx\n--b\ny\n--b--", "b").unwrap(), [&b"x"[..], &b"y"[..]]);
    // An empty part.
    assert_eq!(batch::parts(b"--b\r\n\r\n--b--\r\n", "b").unwrap(), [&b""[..]]);
    // Cut short: no closing delimiter, or a delimiter line without its end.
    assert_eq!(batch::parts(b"--b\r\nx\r\n--b\r\ny", "b"), None);
    assert_eq!(batch::parts(b"--b\r\nx\r\n--b", "b"), None);
    assert_eq!(batch::parts(b"", "b"), None);
    assert_eq!(batch::parts(b"--b--", "b").unwrap(), Vec::<&[u8]>::new());
}

/// A part as the answer it holds: the request it answers by its `Content-ID`, the status, the
/// headers and the body.
#[test]
fn batch_answers_inside_parts() {
    let (n, r) = batch::answer_of(b"Content-Type: application/http\r\ncontent-id: <response-item-7>\r\n\r\nHTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\n\r\n{\"error\":{}}").unwrap();
    assert_eq!((n, r.status, r.header("content-type"), r.body.as_slice()), (7, 404, Some("application/json"), &b"{\"error\":{}}"[..]));
    // LF only, no body.
    let (n, r) = batch::answer_of(b"Content-ID: <response-item-0>\n\nHTTP/1.1 204 No Content\n").unwrap();
    assert_eq!((n, r.status, r.body.len()), (0, 204, 0));
    for bad in [
        &b"Content-Type: application/http\r\n\r\nHTTP/1.1 200 OK\r\n\r\n{}"[..],
        b"Content-ID: <item-1>\r\n\r\nHTTP/1.1 200 OK\r\n\r\n{}",
        b"Content-ID: <response-item-x>\r\n\r\nHTTP/1.1 200 OK\r\n\r\n{}",
        b"Content-ID: <response-item-1>\r\n\r\nHTTP/1.1 2000 OK\r\n\r\n{}",
        b"Content-ID: <response-item-1>\r\n\r\nSMTP 200 OK\r\n\r\n{}",
        b"Content-ID: <response-item-1>\r\n\r\n",
    ] {
        assert!(batch::answer_of(bad).is_none(), "{}", String::from_utf8_lossy(bad));
    }
}

/// Several messages' metadata in one batch: each answer matched by its `Content-ID`, in any
/// order; a message gone, turned away, refused, answered for another message or not answered at
/// all is told as such; the request asks each message as `metadata` does.
#[test]
fn metadata_in_a_batch() {
    let message = |id: &str, subject: &str| {
        json!({
            "id": id,
            "labelIds": ["INBOX", "UNREAD"],
            "payload": {"headers": [
                {"name": "From", "value": "Zoe <zoe@studio.example>"},
                {"name": "Subject", "value": subject},
                {"name": "Authentication-Results", "value": "mx.google.com; dmarc=pass (p=REJECT) header.from=studio.example"},
            ]},
        })
        .to_string()
    };
    let b = "batch_Zx9";
    let body = [
        batch_part(b, 2, "404 Not Found", r#"{"error":{"code":404,"message":"Requested entity was not found."}}"#),
        batch_part(b, 0, "200 OK", &message("18c1", "Plans")),
        batch_part(b, 3, "429 Too Many Requests", r#"{"error":{"code":429,"message":"Too many concurrent requests for user"}}"#),
        batch_part(b, 4, "400 Bad Request", r#"{"error":{"code":400,"message":"Invalid id value"}}"#),
        // Request 5's answer names another message.
        batch_part(b, 5, "200 OK", &message("18aa", "Other")),
        batch_part(b, 1, "200 OK", &message("18c0", "Lunch")),
        // Request 0 answered twice: the first answer is kept.
        batch_part(b, 0, "200 OK", &message("18c1", "Twice")),
        // Not one of the batch's.
        batch_part(b, 40, "200 OK", &message("18c1", "Far")),
        batch_part(b, 7, "503 Service Unavailable", ""),
        format!("--{b}--\r\n"),
    ]
    .concat();
    let (base, seen) = serve(vec![batch_answer(&format!("multipart/mixed; boundary={b}"), &body)]);
    let mut c = client(&base);
    let ids: Vec<String> = ["18c1", "18c0", "18bf", "18be", "18bd", "18bc", "18bb", "18ba"].iter().map(|s| s.to_string()).collect();
    let got = c.metadata_batch(&ids).unwrap();
    assert_eq!(got.len(), 8);
    let Batched::Found(first) = &got[0] else { panic!("{:?}", got[0]) };
    assert_eq!((first.id.as_str(), first.summary.subject.as_str(), first.summary.flags.seen), ("18c1", "Plans", false));
    assert_eq!(first.summary.dmarc, mailalm_model::SenderDmarc::Passed);
    assert!(matches!(&got[1], Batched::Found(m) if m.id == "18c0" && m.summary.subject == "Lunch"), "{:?}", got[1]);
    assert_eq!(got[2], Batched::Gone);
    assert_eq!(got[3], Batched::Busy);
    assert!(matches!(&got[4], Batched::Failed(m) if m.contains("HTTP 400")), "{:?}", got[4]);
    assert!(matches!(&got[5], Batched::Failed(m) if m.contains("another message")), "{:?}", got[5]);
    assert!(matches!(&got[6], Batched::Failed(m) if m.contains("nothing for this message")), "{:?}", got[6]);
    assert_eq!(got[7], Batched::Busy);

    let seen = seen.join().unwrap();
    assert_eq!(seen.len(), 1);
    let req = &seen[0];
    assert!(req.starts_with("POST /batch/gmail/v1 HTTP/1.1\r\n"), "{req}");
    assert!(req.contains("Content-Type: multipart/mixed; boundary=\"mailalm.batch.1\"\r\n"), "{req}");
    assert!(req.contains("Authorization: Bearer tok-secret-xyz\r\n"), "{req}");
    let fields = "metadataHeaders=From&metadataHeaders=To&metadataHeaders=Cc&metadataHeaders=Subject&metadataHeaders=Date&metadataHeaders=Message-ID&metadataHeaders=In-Reply-To&metadataHeaders=References&metadataHeaders=Content-Type&metadataHeaders=Authentication-Results";
    assert!(
        req.contains(&format!(
            "\r\n\r\n--mailalm.batch.1\r\nContent-Type: application/http\r\nContent-ID: <item-0>\r\n\r\nGET /gmail/v1/users/me/messages/18c1?format=metadata&{fields} HTTP/1.1\r\n\r\n--mailalm.batch.1\r\n"
        )),
        "{req}"
    );
    assert!(req.contains("Content-ID: <item-7>\r\n\r\nGET /gmail/v1/users/me/messages/18ba?format=metadata&"), "{req}");
    assert!(req.ends_with("--mailalm.batch.1--\r\n"), "{req}");
}

/// A batch: a refused token in it is the batch's error (token hidden); an answer cut short or not
/// multipart is an error; nothing is sent for an id that isn't one or for too many.
#[test]
fn metadata_batch_failures() {
    let b = "bb";
    let refused = [
        batch_part(b, 0, "401 Unauthorized", r#"{"error":{"code":401,"message":"Invalid Credentials tok-secret-xyz"}}"#),
        format!("--{b}--\r\n"),
    ]
    .concat();
    let cut = batch_part(b, 0, "200 OK", r#"{"id":"18c1"}"#);
    let (base, seen) = serve(vec![
        batch_answer(&format!("multipart/mixed; boundary=\"{b}\""), &refused),
        batch_answer(&format!("multipart/mixed; boundary={b}"), &cut),
        answer("200 OK", r#"{"id":"18c1"}"#),
    ]);
    let mut c = client(&base);
    let one = vec!["18c1".to_string()];
    let e = c.metadata_batch(&one).unwrap_err();
    assert!(matches!(&e, NetError::Auth(m) if m.contains("***") && !m.contains("tok-secret")), "{e}");
    assert!(matches!(c.metadata_batch(&one), Err(NetError::Protocol(m)) if m.contains("cut short")));
    assert!(matches!(c.metadata_batch(&one), Err(NetError::Protocol(m)) if m.contains("multipart")));
    assert!(c.metadata_batch(&[]).unwrap().is_empty());
    assert!(matches!(c.metadata_batch(&["18c1".to_string(), "a/b".to_string()]), Err(NetError::Invalid(_))));
    let many: Vec<String> = (0..=MAX_BATCH).map(|n| format!("18{n:x}")).collect();
    assert!(matches!(c.metadata_batch(&many), Err(NetError::Invalid(_))));
    assert_eq!(seen.join().unwrap().len(), 3);
}
