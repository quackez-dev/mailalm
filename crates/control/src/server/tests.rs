// Partly adapted from WordCraft (https://github.com/storytold/wordcraft), commit ca7f262a597c75da4a157b730c68aa2db8d12734, the tests of apps/wordcraft/src/control_server.rs. MIT OR Apache-2.0.
// Changed: MailALM's server, client and request format; one request per connection; the control file and the handshake; the confirmation timeouts.

use super::*;
use crate::client::{Cancel, Client, ClientError};
use crate::journal::Outcome;
use serde_json::json;
use std::io::BufRead;
use std::sync::Mutex;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mailalm-control-server-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn small() -> Limits {
    Limits { first_line: Duration::from_secs(5), queue: Duration::from_millis(400), run: Duration::from_millis(900), max_connections: 8 }
}

fn boot(name: &str, limits: Limits) -> (ControlServer, PathBuf) {
    let dir = temp_dir(name);
    let server = ControlServer::start_with(&dir, Arc::new(|| {}), limits).unwrap();
    (server, dir)
}

/// A stand-in for MailALM's UI thread: every request goes to `answer`. Returns the number of
/// requests that reached it, and a handle that stops it (and the server) when dropped.
struct App {
    seen: Arc<AtomicUsize>,
    refused: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl App {
    fn run(server: ControlServer, answer: impl Fn(Incoming) + Send + 'static) -> App {
        let seen = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let refused = server.refused.clone();
        let (s, st) = (seen.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                if let Some(i) = server.next_timeout(Duration::from_millis(20)) {
                    s.fetch_add(1, Ordering::SeqCst);
                    answer(i);
                }
            }
        });
        App { seen, refused, stop, thread: Some(thread) }
    }

    fn seen(&self) -> usize {
        self.seen.load(Ordering::SeqCst)
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Answers every request with its tool's name.
fn echo(i: Incoming) {
    assert!(i.start() && i.begin_run());
    let name = i.tool().name();
    i.answer(Ok(json!({"tool": name})));
}

/// One raw connection: send `bytes` in place of a hello, read the answer line (`None` if the
/// server closed without one).
fn raw(port: u16, bytes: &[u8]) -> Option<Value> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(bytes).unwrap();
    // Nothing more comes: the server reads no more after it.
    let _ = s.shutdown(std::net::Shutdown::Write);
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

/// A connection that says hello as `mailalm-mcp` does and checks MailALM's proof with `key`,
/// then sends what `request` makes of the client's proof (made with `key`), and reads the answer
/// line.
fn signed_bytes(port: u16, key: &Key, request: impl FnOnce(String) -> Vec<u8>) -> Option<Value> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let client = Nonce::generate().unwrap();
    s.write_all(format!("{}\n", json!({"hello": crate::wire::PROTOCOL, "nonce": client.to_hex()})).as_bytes()).unwrap();
    let mut reader = BufReader::new(s.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let hello: Value = serde_json::from_str(&line).unwrap();
    let server = Nonce::parse(hello["nonce"].as_str().unwrap()).unwrap();
    assert!(key.verify(Side::Server, &client, &server, hello["proof"].as_str().unwrap()), "MailALM proves it holds the key");
    s.write_all(&request(key.proof(Side::Client, &client, &server))).unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

/// [`signed_bytes`] with a JSON request, its `proof` added.
fn signed(port: u16, key: &Key, request: Value) -> Option<Value> {
    signed_bytes(port, key, |proof| {
        let mut request = request;
        request["proof"] = json!(proof);
        format!("{request}\n").into_bytes()
    })
}

fn key_of(dir: &Path) -> Key {
    key::read_channel(dir).unwrap().1
}

#[test]
fn a_request_with_the_key_reaches_the_app_and_gets_its_answer() {
    let (server, dir) = boot("good", Limits::DEFAULT);
    let port = server.port();
    assert_eq!(key::read_channel(&dir).unwrap().0, port);
    let app = App::run(server, echo);
    let mut client = Client::new(dir.clone());
    assert_eq!(client.call(Tool::ListAccounts, &json!({})).unwrap(), json!({"tool": "list_accounts"}));
    assert_eq!(client.call(Tool::Search, &json!({"query": "x"})).unwrap(), json!({"tool": "search"}));
    assert_eq!(app.seen(), 2);
    // A request of our own: the answer carries the request's id.
    let request = json!({"id": 42, "tool": "list_folders", "args": {"account": 1}});
    assert_eq!(signed(port, &key_of(&dir), request).unwrap(), json!({"id": 42, "ok": {"tool": "list_folders"}}));
    assert_eq!(app.refused.load(Ordering::SeqCst), 0);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_client_name_reaches_the_app_cleaned() {
    let (server, dir) = boot("named", Limits::DEFAULT);
    let names = Arc::new(Mutex::new(Vec::new()));
    let seen = names.clone();
    let app = App::run(server, move |i| {
        seen.lock().unwrap().push(i.client().to_owned());
        echo(i);
    });
    let mut client = Client::new(dir.clone());
    client.call(Tool::ListAccounts, &json!({})).unwrap();
    client.set_name("Claude\u{202e} Desktop\n");
    client.call(Tool::ListAccounts, &json!({})).unwrap();
    assert_eq!(*names.lock().unwrap(), vec![String::new(), "Claude Desktop".to_owned()]);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wrong_or_missing_proof_is_refused_and_counted() {
    let (server, dir) = boot("wrong", Limits::DEFAULT);
    let port = server.port();
    let app = App::run(server, echo);
    let good = key_of(&dir);
    let request = |proof: Value| json!({"proof": proof, "id": 5, "tool": "list_accounts", "args": {}});
    // Another key's proof, MailALM's own proof given back, the key itself, no proof.
    let other = Key::generate().unwrap();
    let mine = Nonce::generate().unwrap();
    let answer = signed_bytes(port, &good, |_| format!("{}\n", request(json!(other.proof(Side::Client, &mine, &mine)))).into_bytes()).unwrap();
    assert_eq!((answer["error"]["code"].as_str(), answer["id"].as_u64()), (Some("unauthorized"), Some(5)));
    for proof in [json!(good.to_hex()), json!(""), json!(7), Value::Null] {
        let answer = signed_bytes(port, &good, |_| format!("{}\n", request(proof.clone())).into_bytes()).unwrap();
        assert_eq!(answer["error"]["code"], "unauthorized", "{proof}");
    }
    let answer = signed_bytes(port, &good, |p| format!("{}\n", json!({"id": 6, "tool": "list_accounts", "args": {"proof": p}})).into_bytes()).unwrap();
    assert_eq!(answer["error"]["code"], "unauthorized", "the proof in the arguments does not count");
    // A proof is worth one connection: given again on the next, it is refused.
    let mut kept = String::new();
    assert!(signed_bytes(port, &good, |p| {
        kept = p.clone();
        format!("{}\n", request(json!(p))).into_bytes()
    })
    .is_some_and(|a| a["ok"].is_object()));
    let answer = signed_bytes(port, &good, |_| format!("{}\n", request(json!(kept))).into_bytes()).unwrap();
    assert_eq!(answer["error"]["code"], "unauthorized", "replayed");
    assert_eq!(app.seen(), 1, "only the right proof reached the app");
    assert_eq!(app.refused.load(Ordering::SeqCst), 7);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_program_on_a_stale_port_learns_nothing() {
    let dir = temp_dir("stale");
    std::fs::create_dir_all(&dir).unwrap();
    // A program listens on the port of a control file left by a MailALM that stopped.
    let squatter = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = squatter.local_addr().unwrap().port();
    let key = key::write_channel(&dir, 1).unwrap();
    std::fs::write(dir.join(key::CHANNEL_FILE), format!("{port}\n{}", key.to_hex())).unwrap();
    let heard = std::thread::spawn(move || {
        let (mut s, _) = squatter.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut reader = BufReader::new(s.try_clone().unwrap());
        let mut hello = String::new();
        reader.read_line(&mut hello).unwrap();
        // It answers as MailALM would, without the key.
        let fake = Key::generate().unwrap();
        let (client, server) = (Nonce::generate().unwrap(), Nonce::generate().unwrap());
        let _ = s.write_all(format!("{}\n", json!({"nonce": server.to_hex(), "proof": fake.proof(Side::Server, &client, &server)})).as_bytes());
        let mut rest = Vec::new();
        let _ = reader.read_to_end(&mut rest);
        (hello, rest)
    });
    let mut client = Client::new(dir.clone());
    let e = client.call(Tool::SendMessage, &json!({"account": 1, "to": ["a@b.example"], "body": "the secret text"})).unwrap_err();
    assert!(matches!(e, ClientError::NotRunning(_)), "{e:?}");
    assert!(e.to_string().contains("nothing was sent"), "{e}");
    let (hello, rest) = heard.join().unwrap();
    assert!(hello.contains("nonce") && !hello.contains(&key.to_hex()), "{hello}");
    assert!(rest.is_empty(), "nothing after the hello: {}", String::from_utf8_lossy(&rest));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_oversize_line_is_refused() {
    let (server, dir) = boot("oversize", Limits::DEFAULT);
    let port = server.port();
    let app = App::run(server, echo);
    let answer = signed_bytes(port, &key_of(&dir), |proof| {
        let mut big = format!(r#"{{"proof":"{proof}","id":1,"tool":"search","args":{{"query":""#).into_bytes();
        big.resize(MAX_REQUEST_LINE + 10, b'x');
        big.extend_from_slice(b"\"}}\n");
        big
    })
    .unwrap();
    assert_eq!(answer["error"]["code"], "line_too_long");
    assert_eq!(app.seen(), 0);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_answer_longer_than_the_client_reads_becomes_an_error() {
    let (server, dir) = boot("big-answer", Limits::DEFAULT);
    let app = App::run(server, |i| {
        assert!(i.start() && i.begin_run());
        i.answer(Ok(json!({"text": "x".repeat(crate::wire::MAX_ANSWER_LINE)})));
    });
    let mut client = Client::new(dir.clone());
    match client.call(Tool::ReadThread, &json!({"message": {"account": 1, "folder": "INBOX", "uid": 1}})) {
        Err(ClientError::Tool(e)) => {
            assert_eq!(e.code, ErrorCode::Failed, "{e}");
            assert!(e.message.contains("ask for less"), "{e}");
        }
        other => panic!("{other:?}"),
    }
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn malformed_requests_are_refused() {
    let (server, dir) = boot("malformed", Limits::DEFAULT);
    let port = server.port();
    let app = App::run(server, echo);
    let key = key_of(&dir);
    // Not a hello.
    assert_eq!(raw(port, b"not json\n").unwrap()["error"]["code"], "bad_request");
    assert_eq!(raw(port, b"\xff\xfe\n").unwrap()["error"]["code"], "bad_request");
    let nonce = Nonce::generate().unwrap().to_hex();
    for hello in [json!({"hello": "mailalm-control/0", "nonce": nonce}), json!({"hello": crate::wire::PROTOCOL, "nonce": "short"}), json!({"nonce": nonce})] {
        assert_eq!(raw(port, format!("{hello}\n").as_bytes()).unwrap()["error"]["code"], "bad_request", "{hello}");
    }
    // What a web page's fetch() to this port sends.
    let body = format!("{}\n", json!({"hello": crate::wire::PROTOCOL, "nonce": nonce}));
    let http = format!("POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    // The server closes after the first line: the error may be lost in the reset.
    if let Some(answer) = raw(port, http.as_bytes()) {
        assert_eq!(answer["error"]["code"], "bad_request");
    }
    // After the handshake: not JSON, a missing field, an unknown field, an unknown tool.
    assert_eq!(signed_bytes(port, &key, |_| b"not json\n".to_vec()).unwrap()["error"]["code"], "bad_request");
    assert_eq!(signed(port, &key, json!({"id": 2, "args": {}})).unwrap()["error"]["code"], "bad_request");
    assert_eq!(signed(port, &key, json!({"id": 3, "tool": "search", "args": {}, "extra": 1})).unwrap()["error"]["code"], "bad_request");
    let answer = signed(port, &key, json!({"id": 4, "tool": "run_program", "args": {}})).unwrap();
    assert_eq!((answer["id"].clone(), answer["error"]["code"].clone()), (json!(4), json!("unknown_tool")));
    // A connection that closes without a line gets nothing, and harms nothing.
    assert_eq!(raw(port, b""), None);
    assert_eq!(app.seen(), 0);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refusals_go_to_the_journal() {
    let (server, dir) = boot("journal", Limits::DEFAULT);
    let port = server.port();
    let key = key_of(&dir);
    assert_eq!(raw(port, b"GET / HTTP/1.1\r\n\r\n").unwrap()["error"]["code"], "bad_request");
    let other = Key::generate().unwrap();
    let wrong = signed_bytes(port, &key, |_| format!("{}\n", json!({"proof": other.to_hex(), "id": 1, "tool": "search", "args": {}})).into_bytes());
    assert_eq!(wrong.unwrap()["error"]["code"], "unauthorized");
    assert_eq!(signed(port, &key, json!({"id": 2, "tool": "run_program", "args": {}})).unwrap()["error"]["code"], "unknown_tool");
    let refused = server.refusals();
    let codes: Vec<Outcome> = refused.iter().map(|e| e.outcome).collect();
    assert_eq!(codes, vec![Outcome::Error(ErrorCode::BadRequest), Outcome::Error(ErrorCode::Unauthorized), Outcome::Error(ErrorCode::UnknownTool)]);
    assert!(refused.iter().all(|e| e.tool.is_none() && e.accounts.is_none()), "{refused:?}");
    assert!(refused[2].detail.contains("run_program"), "{refused:?}");
    assert!(server.refusals().is_empty(), "each refusal is taken once");
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_127_0_0_1_is_a_peer() {
    let peer = |s: &str| peer_allowed(s.parse::<SocketAddr>().unwrap());
    assert!(peer("127.0.0.1:50000"));
    assert!(peer("[::ffff:127.0.0.1]:50000"));
    for other in ["127.0.0.2:50000", "[::1]:50000", "192.168.1.10:50000", "10.0.0.1:50000", "0.0.0.0:50000", "[fe80::1]:50000"] {
        assert!(!peer(other), "{other}");
    }
}

#[test]
fn a_request_the_app_never_takes_is_never_run() {
    let (server, dir) = boot("queue-timeout", small());
    let mut client = Client::new(dir.clone());
    match client.call(Tool::MarkMessages, &json!({})) {
        Err(ClientError::Tool(e)) => assert_eq!(e.code, ErrorCode::TimeoutNotRun, "{e}"),
        other => panic!("{other:?}"),
    }
    // The app gets to it late: it must not run it.
    let late = server.next_timeout(Duration::from_secs(5)).unwrap();
    assert!(!late.start());
    assert!(late.is_cancelled());
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_confirmation_left_unanswered_is_never_run() {
    let (server, dir) = boot("confirm-timeout", small());
    let held: Arc<Mutex<Vec<Incoming>>> = Arc::new(Mutex::new(Vec::new()));
    let h = held.clone();
    // The app takes the request (shows the dialog) and the user never decides.
    let app = App::run(server, move |i| {
        assert!(i.start());
        h.lock().unwrap().push(i);
    });
    let mut client = Client::new(dir.clone());
    match client.call(Tool::SendMessage, &json!({"account": 1, "to": ["a@b.ca"]})) {
        Err(ClientError::Tool(e)) => {
            assert_eq!(e.code, ErrorCode::TimeoutNotRun, "{e}");
            assert!(e.message.contains("confirm"), "{e}");
        }
        other => panic!("{other:?}"),
    }
    // The user says yes too late: it must not run.
    let i = held.lock().unwrap().pop().unwrap();
    assert!(!i.begin_run());
    assert!(i.is_cancelled());
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_agent_that_gives_up_withdraws_its_dialog() {
    let (server, dir) = boot("cancel", Limits::DEFAULT);
    let held: Arc<Mutex<Vec<Incoming>>> = Arc::new(Mutex::new(Vec::new()));
    let h = held.clone();
    // The app takes the request (shows the dialog) and the user has not decided yet.
    let app = App::run(server, move |i| {
        assert!(i.start());
        h.lock().unwrap().push(i);
    });
    let cancel = Cancel::default();
    let (c, d) = (cancel.clone(), dir.clone());
    let call = std::thread::spawn(move || Client::new(d).call_cancellable(Tool::SendMessage, &json!({"account": 1, "to": ["a@b.example"]}), &c));
    let t0 = Instant::now();
    while held.lock().unwrap().is_empty() {
        assert!(t0.elapsed() < Duration::from_secs(10), "the dialog never came");
        std::thread::sleep(Duration::from_millis(10));
    }
    // The agent gives up: the call ends at once.
    cancel.cancel();
    assert!(matches!(call.join().unwrap(), Err(ClientError::Cancelled)));
    // MailALM sees the connection close: the request is withdrawn (the dialog goes), and a yes
    // given afterwards does nothing.
    let i = held.lock().unwrap().pop().unwrap();
    let t0 = Instant::now();
    while !i.is_cancelled() {
        assert!(t0.elapsed() < Duration::from_secs(5), "MailALM still waits for the user");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!i.begin_run());
    // A call cancelled before it starts sends nothing.
    let mut client = Client::new(dir.clone());
    assert!(matches!(client.call_cancellable(Tool::ListAccounts, &json!({}), &cancel), Err(ClientError::Cancelled)));
    assert_eq!(app.seen(), 1);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_request_dropped_while_running_has_an_unknown_outcome() {
    let (server, dir) = boot("dropped", small());
    let app = App::run(server, |i| {
        assert!(i.start() && i.begin_run());
        drop(i);
    });
    let mut client = Client::new(dir.clone());
    match client.call(Tool::DeleteMessages, &json!({})) {
        Err(ClientError::Tool(e)) => assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{e}"),
        other => panic!("{other:?}"),
    }
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stopping_removes_the_files_and_the_client_says_mailalm_is_not_running() {
    let (server, dir) = boot("stop", Limits::DEFAULT);
    let port = server.port();
    server.stop();
    assert!(!dir.join(key::CHANNEL_FILE).exists());
    assert!(TcpStream::connect_timeout(&SocketAddr::new(LOOPBACK, port), Duration::from_millis(500)).is_err(), "still listening");
    let mut client = Client::new(dir.clone());
    let e = client.call(Tool::ListAccounts, &json!({})).unwrap_err();
    assert!(matches!(e, ClientError::NotRunning(_)), "{e:?}");
    assert!(e.to_string().contains("MailALM is not running"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn each_start_writes_a_new_key() {
    let (first, dir) = boot("rotate", Limits::DEFAULT);
    let old = key_of(&dir);
    let second = ControlServer::start_with(&dir, Arc::new(|| {}), Limits::DEFAULT).unwrap();
    let new = key_of(&dir);
    assert_ne!(old, new);
    // The first server stops without removing the second one's file.
    drop(first);
    assert_eq!(key::read_channel(&dir).unwrap(), (second.port(), new));
    drop(second);
    assert!(!dir.join(key::CHANNEL_FILE).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn connections_are_limited() {
    let (server, dir) = boot("limit", Limits { max_connections: 2, ..Limits::DEFAULT });
    let port = server.port();
    let app = App::run(server, echo);
    let idle: Vec<TcpStream> = (0..2).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(300));
    let third = TcpStream::connect(("127.0.0.1", port)).unwrap();
    third.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut buf = [0u8; 1];
    assert!(matches!((&third).read(&mut buf), Ok(0) | Err(_)), "the third connection was served");
    drop(idle);
    std::thread::sleep(Duration::from_millis(300));
    let mut client = Client::new(dir.clone());
    assert_eq!(client.call(Tool::ListAccounts, &json!({})).unwrap(), json!({"tool": "list_accounts"}));
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_silent_connection_is_closed() {
    let (server, dir) = boot("silent", Limits { first_line: Duration::from_millis(300), ..Limits::DEFAULT });
    let port = server.port();
    let app = App::run(server, echo);
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let t0 = Instant::now();
    // A slow drip of bytes does not keep it open.
    let mut w = s.try_clone().unwrap();
    let drip = std::thread::spawn(move || {
        for _ in 0..30 {
            if w.write_all(b" ").is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let mut buf = [0u8; 16];
    assert!(matches!((&s).read(&mut buf), Ok(0) | Err(_)));
    assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
    let _ = drip.join();
    assert_eq!(app.seen(), 0);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}
