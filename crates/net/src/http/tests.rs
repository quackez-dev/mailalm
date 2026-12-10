// Adapted from MailCraft (https://github.com/ZIDAN44/mailcraft), commit c3510d13, crates/net/src/http/tests.rs. MIT OR Apache-2.0.
// Changed: the local test server can answer several requests on one connection; tests for what MailALM keeps (no redirects, https only, kept connections); no measurements, no event streams.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use super::*;

/// How long a test's server waits for its next connection, and for each read or write on one,
/// before it gives up: a client that never comes fails the test that waits on the server, rather
/// than hanging the whole run.
pub(crate) const TEST_SERVER_WAIT: Duration = Duration::from_secs(60);

/// The next connection to `l` within `wait`, its reads and writes timing out after as long;
/// `None` when none came in that time.
pub(crate) fn accept_within(l: &TcpListener, wait: Duration) -> Option<TcpStream> {
    l.set_nonblocking(true).ok()?;
    let end = Instant::now() + wait;
    loop {
        match l.accept() {
            Ok((s, _)) => {
                // Taken from a listener that doesn't block, it wouldn't either (on Windows).
                s.set_nonblocking(false).ok()?;
                s.set_read_timeout(Some(wait)).ok()?;
                s.set_write_timeout(Some(wait)).ok()?;
                return Some(s);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => return None,
        }
    }
}

/// One request off `reader`: its head and body as text; `None` when the connection ends first.
pub(crate) fn read_request<R: BufRead>(reader: &mut R) -> Option<String> {
    let mut req = String::new();
    let mut len = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
        req.push_str(&line);
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).ok()?;
    req.push_str("\r\n");
    req.push_str(&String::from_utf8_lossy(&body));
    Some(req)
}

/// Serve `responses` (one per connection, in order) on 127.0.0.1; returns the base URL and the
/// requests received (head, an empty line, then the body).
pub(crate) fn serve(responses: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    serve_sessions(responses.into_iter().map(|r| vec![r]).collect())
}

/// Serve `sessions` on 127.0.0.1: each is a connection, answering its requests in turn with its
/// responses, then closed. A request that doesn't come within [`TEST_SERVER_WAIT`] fails the
/// server's thread, and so whoever joins it, saying how many came.
pub(crate) fn serve_sessions(sessions: Vec<Vec<Vec<u8>>>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let h = std::thread::spawn(move || {
        let mut seen = Vec::new();
        let all: usize = sessions.iter().map(Vec::len).sum();
        for session in sessions {
            let Some(mut s) = accept_within(&l, TEST_SERVER_WAIT) else {
                panic!("the test server was sent {} of its {all} requests: no other came", seen.len());
            };
            let mut reader = BufReader::new(s.try_clone().unwrap());
            for r in session {
                let Some(req) = read_request(&mut reader) else {
                    panic!("the test server was sent {} of its {all} requests: a connection ended", seen.len());
                };
                seen.push(req);
                // The client may have hung up on an answer it refused.
                let _ = s.write_all(&r);
            }
        }
        seen
    });
    (base, h)
}

fn get(url: &str, max: usize) -> Result<Response> {
    send(&Request::get(url, max))
}

#[test]
fn urls() {
    let u = Url::parse("HTTPS://Graph.Microsoft.com/v1.0/me?x=1#frag").unwrap();
    assert_eq!((u.https, u.host.as_str(), u.port, u.path.as_str()), (true, "graph.microsoft.com", 443, "/v1.0/me?x=1"));
    assert_eq!(Url::parse("http://h:8080").unwrap().path, "/");
    assert_eq!(Url::parse("http://localhost:8080?code=a").unwrap().path, "/?code=a");
    assert_eq!(Url::parse("http://[::1]:99/x").unwrap().host, "::1");
    // Inside the path: at its end, `trim` takes U+0085 (white space) off first.
    assert_eq!(Url::parse("https://h/a b\u{85}c").unwrap().path, "/a%20b%C2%85c");
    // Graph's links name folders this way.
    assert_eq!(Url::parse("https://graph.microsoft.com/v1.0/me/mailfolders('AQ=')/messages/delta?$skiptoken=G").unwrap().host, "graph.microsoft.com");
    for bad in ["ftp://h/", "http://", "http://user@h/", "http://h:0/", "http://h:x/", "javascript:alert(1)", "http://h h/", "https://h\r\nX: y/"] {
        assert!(Url::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(pct("a b&c=é~-._"), "a%20b%26c%3D%C3%A9~-._");
    assert_eq!(form(&[("a", "1 2"), ("b", "/")]), b"a=1%202&b=%2F".to_vec());
}

/// Plain http goes nowhere but to this computer, and only in tests.
#[test]
fn plain_http_is_for_this_computer_only() {
    assert!(matches!(get("http://example.com/", 10), Err(NetError::Tls(_))));
    assert!(is_loopback("127.0.0.1") && is_loopback("::1") && !is_loopback("127.0.0.2"));
}

#[test]
fn lengths_chunks_and_limits() {
    let (base, h) = serve(vec![
        b"HTTP/1.1 302 Found\r\nLocation: https://elsewhere.example/\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Type: text/plain\r\n\r\nhello".to_vec(),
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5;ext=1\r\npedia\r\n0\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 999999\r\n\r\nxx".to_vec(),
        b"HTTP/1.0 200 OK\r\n\r\nuntil the end".to_vec(),
        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\nok".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\nabc".to_vec(),
        b"garbage\r\n\r\n".to_vec(),
    ]);
    // A redirect is an answer: nothing follows it.
    let r = get(&format!("{base}/one"), 1000).unwrap();
    assert_eq!((r.status, r.header("location")), (302, Some("https://elsewhere.example/")));
    let r = get(&base, 1000).unwrap();
    assert_eq!((r.status, r.body.as_slice(), r.header("content-type")), (200, &b"hello"[..], Some("text/plain")));
    assert_eq!(get(&base, 1000).unwrap().body, b"Wikipedia");
    assert!(matches!(get(&base, 1000), Err(NetError::TooLarge(m)) if m.contains("larger")));
    assert_eq!(get(&base, 1000).unwrap().body, b"until the end");
    let r = send(
        &Request::post(&format!("{base}/token"), "application/x-www-form-urlencoded", form(&[("code", "x y")]), 100)
            .header("Authorization", "Bearer t"),
    )
    .unwrap();
    assert!(r.ok() && r.status == 201 && r.body == b"ok", "the interim answer skipped");
    assert!(matches!(get(&base, 1000), Err(NetError::Protocol(m)) if m.contains("Content-Length")));
    assert!(get(&base, 1000).is_err());
    let seen = h.join().unwrap();
    assert!(seen[0].starts_with("GET /one HTTP/1.1\r\nHost: 127.0.0.1:"), "{}", seen[0]);
    assert!(seen[0].contains("Connection: close\r\n"), "{}", seen[0]);
    assert!(seen[5].starts_with("POST /token ") && seen[5].contains("Authorization: Bearer t") && seen[5].ends_with("code=x%20y"), "{}", seen[5]);
    // Header injection is refused before anything is sent.
    assert!(matches!(send(&Request::get(&base, 10).header("X", "a\r\nEvil: 1")), Err(NetError::Invalid(_))));
    assert!(send(&Request::get(&base, 10).header("X: y", "a")).is_err());
}

/// A chunked answer carrying `n` bytes of `x`, in chunks of `size`.
fn chunked(n: usize, size: usize) -> Vec<u8> {
    let mut v = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    let mut left = n;
    while left > 0 {
        let c = left.min(size);
        v.extend(format!("{c:x}\r\n").as_bytes());
        v.extend(std::iter::repeat_n(b'x', c));
        v.extend(b"\r\n");
        left -= c;
    }
    v.extend(b"0\r\n\r\n");
    v
}

/// A chunked body is capped on its own bytes, not its framing: a body under the cap sent in small
/// chunks is taken whole, one byte more is refused.
#[test]
fn a_chunked_body_is_capped_by_its_size_not_its_framing() {
    let max = 100_000;
    let (base, h) = serve(vec![chunked(max, 1), chunked(max + 1, 1)]);
    let r = get(&base, max).unwrap();
    assert!(r.body.len() == max && r.body.iter().all(|b| *b == b'x'), "{} bytes", r.body.len());
    assert!(matches!(get(&base, max), Err(NetError::TooLarge(m)) if m.contains("larger")), "one byte past the cap");
    let _ = h.join();
}

#[test]
fn chunk_framing_is_checked() {
    assert_eq!(body::chunk_size(b"1aF;name=value").unwrap(), 0x1af);
    assert_eq!(body::chunk_size(b"10 ").unwrap(), 16);
    for bad in [&b""[..], b"+7", b" 7", b"0x7", b"g", b"ffffffffffffffffff"] {
        assert!(body::chunk_size(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
    }
    // A chunk without its CRLF, and a size line that never ends.
    let (base, h) = serve(vec![
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabcXY0\r\n\r\n".to_vec(),
        [&b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n"[..], &[b'0'; 2000]].concat(),
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nab".to_vec(),
    ]);
    assert!(matches!(get(&base, 100), Err(NetError::Protocol(m)) if m.contains("chunk end")));
    assert!(matches!(get(&base, 100), Err(NetError::Protocol(_))));
    assert!(matches!(get(&base, 100), Err(NetError::Closed(_))));
    let _ = h.join();
}

/// A chunked answer whose connection ends before its trailer does is whole, but nothing more
/// goes on that connection: the next request would be read from the middle of nothing.
#[test]
fn a_connection_cut_in_the_trailer_isnt_used_again() {
    let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n";
    for (end, usable) in [("0\r\n", false), ("0\r\nX-Sum: 1\r\n", false), ("0\r\n\r\n", true)] {
        let (base, h) = serve(vec![format!("{head}{end}").into_bytes()]);
        let url = Url::parse(&base).unwrap();
        let mut conn = Conn::open(&url).unwrap();
        assert_eq!(conn.send(&Request::get(&base, 100), &url, true).unwrap().body, b"abc", "{end:?}");
        assert_eq!(conn.usable(), usable, "{end:?}");
        h.join().unwrap();
    }
}

/// A kept connection carries the next request; when the server has closed it in between, the
/// request goes again on a new one, unless it must never go twice.
#[test]
fn a_kept_connection_is_reused_and_opened_again_once() {
    let ok = |body: &str| format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes();
    let (base, h) = serve_sessions(vec![vec![ok("one"), ok("two")], vec![ok("three")]]);
    let mut agent = Agent::default();
    assert_eq!(agent.send(&Request::get(&format!("{base}/1"), 100), true).unwrap().body, b"one");
    assert_eq!(agent.send(&Request::get(&format!("{base}/2"), 100), true).unwrap().body, b"two");
    // The server closed the first connection after its two answers.
    assert_eq!(agent.send(&Request::get(&format!("{base}/3"), 100), true).unwrap().body, b"three");
    let seen = h.join().unwrap();
    assert_eq!(seen.len(), 3);
    assert!(seen[0].contains("Connection: keep-alive\r\n"), "{}", seen[0]);

    // A request that must not go twice: the failure is reported, saying it went out.
    let (base, h) = serve_sessions(vec![vec![ok("one")]]);
    let mut agent = Agent::default();
    assert_eq!(agent.send(&Request::get(&base, 100), true).unwrap().body, b"one");
    h.join().unwrap();
    let f = agent.send(&Request::post(&base, "text/plain", b"mail".to_vec(), 100), false).unwrap_err();
    assert!(f.stale, "{:?}", f.error);

    // A request written whole that isn't idempotent (making an event): not sent again, even
    // where a GET would be; the next request goes on a new connection. Its body is empty, so it
    // goes in one write, which the closed connection still takes.
    let (base, h) = serve_sessions(vec![vec![ok("one")], vec![ok("two")]]);
    let mut agent = Agent::default();
    assert_eq!(agent.send(&Request::get(&base, 100), true).unwrap().body, b"one");
    let f = agent.send(&Request::new("POST", &format!("{base}/events"), 100), true).unwrap_err();
    assert!(f.sent && f.stale, "{:?}", f.error);
    assert_eq!(agent.send(&Request::get(&format!("{base}/2"), 100), true).unwrap().body, b"two");
    let seen = h.join().unwrap();
    assert_eq!(seen.len(), 2, "the POST went once, on the closed connection");
    assert!(seen[1].starts_with("GET /2 "), "{}", seen[1]);
    assert!(idempotent("GET") && idempotent("DELETE") && !idempotent("POST") && !idempotent("PATCH"));
}

/// A request's `Debug` shows no header value and no body: a token never reaches a log.
#[test]
fn a_requests_debug_hides_its_secrets() {
    let r = Request::post("https://h/token", "application/x-www-form-urlencoded", b"refresh_token=r-secret".to_vec(), 10)
        .header("Authorization", "Bearer t-secret");
    let d = format!("{r:?}");
    assert!(!d.contains("secret") && d.contains("Authorization"), "{d}");
}

/// A test server that takes a request and closes without a word.
#[test]
fn a_silent_server_is_a_closed_connection() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let h = std::thread::spawn(move || {
        let s = accept_within(&l, TEST_SERVER_WAIT).unwrap();
        let mut reader = BufReader::new(s);
        let _ = read_request(&mut reader);
    });
    assert!(matches!(get(&base, 10), Err(NetError::Closed(_)) | Err(NetError::Io(_))));
    h.join().unwrap();
}

/// A server that sends its answer a byte now and then, each well within a read's own timeout,
/// can't hold a request past its time: the whole of it has a deadline.
#[test]
fn a_request_has_a_deadline_for_its_whole_answer() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let h = std::thread::spawn(move || {
        let mut s = accept_within(&l, TEST_SERVER_WAIT).unwrap();
        let mut reader = BufReader::new(s.try_clone().unwrap());
        let _ = read_request(&mut reader);
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n");
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(50));
            if s.write_all(b"x").is_err() {
                break;
            }
        }
    });
    let started = Instant::now();
    let r = send(&Request { time: Duration::from_millis(400), ..Request::get(&base, 1000) });
    assert!(matches!(r, Err(NetError::Io(_))), "{r:?}");
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    h.join().unwrap();
    // A picture and a provider's service have their own times.
    assert_eq!((PICTURE_TIME, Request::get("https://h/", 1).time), (Duration::from_secs(15), API_TIME));
}

/// RFC 8058's one-click unsubscription: exactly its body, POSTed once, nothing else sent; a
/// redirect is an error, never followed.
#[test]
fn one_click_unsubscription() {
    let (base, h) = serve(vec![
        b"HTTP/1.1 200 OK\r\nSet-Cookie: id=1\r\nContent-Length: 2\r\n\r\nok".to_vec(),
        b"HTTP/1.1 302 Found\r\nLocation: https://elsewhere.example/\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 500 Oops\r\nContent-Length: 0\r\n\r\n".to_vec(),
    ]);
    assert_eq!(one_click_unsubscribe(&format!("{base}/u?t=abc")).unwrap(), 200);
    assert!(matches!(one_click_unsubscribe(&format!("{base}/u")), Err(NetError::Server(m)) if m.contains("redirect")));
    assert!(matches!(one_click_unsubscribe(&format!("{base}/u")), Err(NetError::Server(m)) if m.contains("500")));
    let seen = h.join().unwrap();
    assert_eq!(seen.len(), 3, "each sent once, the redirect not followed");
    let first = &seen[0];
    assert!(first.starts_with("POST /u?t=abc HTTP/1.1\r\n"), "{first}");
    assert!(first.contains("Content-Type: application/x-www-form-urlencoded\r\n") && first.ends_with("\r\n\r\nList-Unsubscribe=One-Click"), "{first}");
    let lower = first.to_ascii_lowercase();
    assert!(!lower.contains("cookie") && !lower.contains("authorization"), "{first}");
    // Nothing is sent to an address that isn't one.
    assert!(matches!(one_click_unsubscribe("https://x.example/a b"), Err(NetError::Invalid(_))));
    assert!(one_click_unsubscribe("mailto:a@b.example").is_err());
    assert!(matches!(one_click_unsubscribe(&format!("https://x.example/{}", "a".repeat(3000))), Err(NetError::Invalid(_))));
}

/// The hosts a one-click unsubscription never goes to (outside tests).
#[test]
fn local_hosts() {
    for h in ["127.0.0.1", "192.168.1.1", "::1", "localhost", "router", "printer.local", "nas.lan", "x.home.arpa", "LOCALHOST."] {
        assert!(local_host(h), "{h}");
    }
    for h in ["lists.example.com", "click.mailer.example"] {
        assert!(!local_host(h), "{h}");
    }
}

/// A web picture: one GET, nothing of the user's in it, only a 200 taken, the size capped, a
/// redirect not followed; nothing is sent to an address that isn't one.
#[test]
fn a_web_picture_is_fetched_plainly() {
    let (base, h) = serve(vec![
        b"HTTP/1.1 200 OK\r\nSet-Cookie: id=1\r\nContent-Type: image/png\r\nContent-Length: 4\r\n\r\nPNG!".to_vec(),
        b"HTTP/1.1 302 Found\r\nLocation: https://elsewhere.example/\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123456789".to_vec(),
    ]);
    assert_eq!(fetch_picture(&format!("{base}/p.png?u=1"), 100).unwrap(), b"PNG!");
    assert!(matches!(fetch_picture(&format!("{base}/p.png"), 100), Err(NetError::Server(m)) if m.contains("redirect")));
    assert!(matches!(fetch_picture(&format!("{base}/p.png"), 100), Err(NetError::Server(m)) if m.contains("404")));
    assert!(matches!(fetch_picture(&format!("{base}/big.png"), 5), Err(NetError::TooLarge(_))));
    let seen = h.join().unwrap();
    assert_eq!(seen.len(), 4, "each fetched once, the redirect not followed");
    let first = &seen[0];
    assert!(first.starts_with("GET /p.png?u=1 HTTP/1.1\r\n"), "{first}");
    let lower = first.to_ascii_lowercase();
    for word in ["cookie", "referer", "authorization", "origin"] {
        assert!(!lower.contains(word), "{word} in {first}");
    }
    assert!(matches!(fetch_picture("https://x.example/a b.png", 100), Err(NetError::Invalid(_))));
    assert!(fetch_picture("cid:abc", 100).is_err());
    assert!(fetch_picture("https://user@x.example/p.png", 100).is_err(), "no credentials in an address");
    assert!(matches!(fetch_picture(&format!("https://x.example/{}", "a".repeat(5000)), 100), Err(NetError::Invalid(_))));
    // Port 443 only, for a host a message chose: refused before any lookup or connection.
    assert!(matches!(fetch_picture("https://x.example:8443/p.png", 100), Err(NetError::Invalid(_))));
    assert!(matches!(one_click_unsubscribe("https://x.example:25/u"), Err(NetError::Invalid(_))));
}

/// A BIMI logo: one GET asking for SVG, nothing of the user's in it, capped at 32 KB.
#[test]
fn a_bimi_logo_is_fetched_plainly_and_capped() {
    let big = format!("HTTP/1.1 200 OK\r\nContent-Type: image/svg+xml\r\nContent-Length: {}\r\n\r\n{}", MAX_BIMI_LOGO + 1, "x".repeat(MAX_BIMI_LOGO + 1));
    let (base, h) = serve(vec![
        b"HTTP/1.1 200 OK\r\nContent-Type: image/svg+xml\r\nContent-Length: 6\r\n\r\n<svg/>".to_vec(),
        big.into_bytes(),
    ]);
    assert_eq!(fetch_bimi_logo(&format!("{base}/logo.svg")).unwrap(), b"<svg/>");
    assert!(matches!(fetch_bimi_logo(&format!("{base}/big.svg")), Err(NetError::TooLarge(_))));
    let seen = h.join().unwrap();
    let first = &seen[0];
    assert!(first.starts_with("GET /logo.svg HTTP/1.1\r\n"), "{first}");
    let lower = first.to_ascii_lowercase();
    assert!(lower.contains("accept: image/svg+xml\r\n"), "{first}");
    for word in ["cookie", "referer", "authorization", "origin"] {
        assert!(!lower.contains(word), "{word} in {first}");
    }
    assert!(matches!(fetch_bimi_logo("https://x.example/a logo.svg"), Err(NetError::Invalid(_))));
}

/// Gravatar is told the SHA-256 of the address (trimmed, lower case), never the address; nothing
/// is asked about what isn't an address, nor of a website that isn't a public name.
#[test]
fn gravatar_is_told_a_fingerprint_only() {
    assert_eq!(sha256_hex("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    let url = gravatar_url("  Zoe@Example.COM ").unwrap();
    assert_eq!(url, format!("https://gravatar.com/avatar/{}?s=96&d=404", sha256_hex("zoe@example.com")));
    assert!(!url.to_ascii_lowercase().contains("zoe"));
    assert_eq!(gravatar_url("no address"), None);
    assert_eq!(gravatar_url("@example.com"), None);
    assert!(matches!(fetch_gravatar("nobody"), Err(NetError::Invalid(_))), "nothing sent");
    for (domain, path) in [("localhost", "/favicon.ico"), ("10.0.0.1", "/favicon.ico"), ("printer.local", "/favicon.ico"), ("example.com", "favicon.ico"), ("example.com", "/a b")] {
        assert!(matches!(fetch_site_icon(domain, path), Err(NetError::Invalid(_))), "{domain}{path}");
    }
}

/// A redirect is followed to the same site only (a name under it too), and only to an address
/// it names plainly.
#[test]
fn sites_and_redirect_targets() {
    let u = Url::parse("https://example.com/favicon.ico").unwrap();
    assert_eq!(redirect_target(&u, "/i/f.ico").as_deref(), Some("https://example.com/i/f.ico"));
    assert_eq!(redirect_target(&u, "//www.example.com/f.ico").as_deref(), Some("https://www.example.com/f.ico"));
    assert_eq!(redirect_target(&u, "HTTPS://www.example.com/f.ico").as_deref(), Some("HTTPS://www.example.com/f.ico"));
    assert_eq!(redirect_target(&u, "f.ico"), None, "a relative path");
    assert_eq!(redirect_target(&u, "/a b"), None);
    let on = |s: &str| within_site(&Url::parse(s).unwrap(), "example.com");
    assert!(on("https://www.example.com/f.ico") && on("https://example.com/f.ico"));
    assert!(!on("https://evilexample.com/f.ico") && !on("https://example.com.evil.example/f.ico") && !on("https://elsewhere.example/"));
}

/// A website's icon or a Gravatar picture: a redirect within the site followed, nothing there
/// (a 4xx) is none, a redirect elsewhere is never followed, a busy server is an error; nothing of
/// the user's goes.
#[test]
fn a_sender_picture_follows_redirects_only_within_its_site() {
    let (base, h) = serve(vec![
        b"HTTP/1.1 301 Moved Permanently\r\nLocation: /icons/apple-touch-icon.png\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nSet-Cookie: id=1\r\nContent-Type: image/png\r\nContent-Length: 4\r\n\r\nPNG!".to_vec(),
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 302 Found\r\nLocation: https://elsewhere.example/x.png\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n".to_vec(),
    ]);
    let site = "127.0.0.1";
    assert_eq!(fetch_within(&format!("{base}/apple-touch-icon.png"), site, 100, "image/png").unwrap().as_deref(), Some(&b"PNG!"[..]));
    assert_eq!(fetch_within(&format!("{base}/favicon.ico"), site, 100, "image/png").unwrap(), None);
    assert!(matches!(fetch_within(&format!("{base}/favicon.ico"), site, 100, "image/png"), Err(NetError::Invalid(_))), "another site");
    assert!(matches!(fetch_within(&format!("{base}/favicon.ico"), site, 100, "image/png"), Err(NetError::Server(_))));
    let seen = h.join().unwrap();
    assert_eq!(seen.len(), 5, "the redirect elsewhere was not followed");
    assert!(seen[1].starts_with("GET /icons/apple-touch-icon.png HTTP/1.1\r\n"), "{}", seen[1]);
    for req in &seen {
        let lower = req.to_ascii_lowercase();
        for word in ["cookie", "referer", "authorization", "origin"] {
            assert!(!lower.contains(word), "{word} in {req}");
        }
    }
}

/// A body past the cap, for a request that keeps its first bytes: cut to the cap and taken,
/// whether it comes with its length, in chunks (the cap inside a chunk) or to the end of the
/// connection, and that connection is never used again. A body exactly at the cap is whole, and
/// its connection can carry the next request.
#[test]
fn a_body_past_the_cap_is_cut_when_its_start_is_kept() {
    let (n, max) = (300, 100);
    let long = format!("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\n\r\n{}", "x".repeat(n)).into_bytes();
    let to_close = format!("HTTP/1.0 200 OK\r\n\r\n{}", "x".repeat(n)).into_bytes();
    let exact = format!("HTTP/1.1 200 OK\r\nContent-Length: {max}\r\n\r\n{}", "x".repeat(max)).into_bytes();
    for (i, (answer, usable)) in [(long, false), (chunked(n, 64), false), (chunked(n, 7), false), (to_close, false), (exact, true)].into_iter().enumerate() {
        let (base, h) = serve(vec![answer]);
        let url = Url::parse(&base).unwrap();
        let mut conn = Conn::open(&url).unwrap();
        let r = conn.send(&Request { keep_first: true, ..Request::get(&base, max) }, &url, true).unwrap();
        assert!(r.status == 200 && r.body.len() == max && r.body.iter().all(|b| *b == b'x'), "answer {i}: {} bytes", r.body.len());
        assert_eq!(conn.usable(), usable, "answer {i}");
        drop(conn);
        h.join().unwrap();
    }
}

/// A home page past [`MAX_SITE_PAGE`] (some run past a megabyte, their icon declared in the first
/// few KB) is cut there, not refused, with a length or in chunks; without keeping its start, the
/// same page is still too large. It is asked as HTML, with nothing of the user's.
#[test]
fn a_long_home_page_is_cut_not_refused() {
    let head = "<!doctype html><html><head><link rel=\"icon\" type=\"image/x-icon\" href=\"/favicon\" /></head><body>";
    let page = format!("{head}{}", "x".repeat(MAX_SITE_PAGE + 600_000));
    let with_length = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: id=1\r\nContent-Length: {}\r\n\r\n{page}", page.len()).into_bytes();
    let (base, h) = serve(vec![
        with_length.clone(),
        chunked(MAX_SITE_PAGE * 2, 16 << 10),
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
        with_length,
    ]);
    let site = "127.0.0.1";
    let first = follow_within(&format!("{base}/"), site, MAX_SITE_PAGE, "text/html", true).unwrap().unwrap();
    assert!(first.len() == MAX_SITE_PAGE && first.starts_with(head.as_bytes()), "{} bytes", first.len());
    let chunks = follow_within(&format!("{base}/"), site, MAX_SITE_PAGE, "text/html", true).unwrap().unwrap();
    assert_eq!(chunks.len(), MAX_SITE_PAGE);
    assert_eq!(follow_within(&format!("{base}/"), site, MAX_SITE_PAGE, "text/html", true).unwrap(), None, "no page");
    assert!(matches!(fetch_within(&format!("{base}/"), site, MAX_SITE_PAGE, "text/html"), Err(NetError::TooLarge(_))), "not cut");
    let seen = h.join().unwrap();
    assert_eq!(seen.len(), 4);
    for req in &seen {
        assert!(req.starts_with("GET / HTTP/1.1\r\n"), "{req}");
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains("accept: text/html\r\n"), "{req}");
        for word in ["cookie", "referer", "authorization", "origin"] {
            assert!(!lower.contains(word), "{word} in {req}");
        }
    }
}

/// An icon or a home page is asked of the site or a name under it only (`www.`), never of another
/// domain, nor of what isn't a public name: nothing is sent then. An icon's path may carry a
/// query, but no white space, no control, nothing but printable ASCII, at most 512 characters.
#[test]
fn a_sites_icon_is_asked_of_the_site_or_a_name_under_it_only() {
    let pair = |s: &str, h: &str| Some((s.to_owned(), h.to_owned()));
    assert_eq!(site_and_host("maker.example", "www.maker.example"), pair("maker.example", "www.maker.example"));
    assert_eq!(site_and_host(" Maker.EXAMPLE. ", "WWW.Maker.example."), pair("maker.example", "www.maker.example"));
    assert_eq!(site_and_host("maker.example", "maker.example"), pair("maker.example", "maker.example"));
    let refused = [
        ("maker.example", "evil.com"),
        ("maker.example", "notmaker.example"),
        ("maker.example", "maker.example.evil.com"),
        ("www.maker.example", "maker.example"),
        ("maker.example", "127.0.0.1"),
        ("maker.example", "www.maker.example:8080"),
        ("maker.example", "printer.local"),
        ("localhost", "www.localhost"),
        ("com", "maker.example"),
    ];
    for (site, host) in refused {
        assert_eq!(site_and_host(site, host), None, "{site} {host}");
        assert!(matches!(fetch_site_icon_on(site, host, "/favicon"), Err(NetError::Invalid(_))), "{site} {host}");
        assert!(matches!(fetch_site_page(site, host), Err(NetError::Invalid(_))), "{site} {host}");
    }
    let longest = format!("/{}", "a".repeat(MAX_ICON_PATH - 1));
    for path in ["/favicon", "/favicon?v=2", "/_next/image?url=%2Ficon.png&w=64&q=75", "/i/f.ico;v=1", longest.as_str()] {
        assert!(icon_path_ok(path), "{path}");
    }
    let too_long = format!("/{}", "a".repeat(MAX_ICON_PATH));
    for path in ["favicon", "", "/a b", "/a\tb", "/caf\u{e9}.ico", "/x\r\nHost: evil.com", too_long.as_str()] {
        assert!(!icon_path_ok(path), "{path:?}");
        assert!(matches!(fetch_site_icon_on("maker.example", "www.maker.example", path), Err(NetError::Invalid(_))), "{path:?}");
    }
}

/// A redirect from a name under the site (`www.<site>`) is followed on the site only, never to
/// another one. Here the test server's `127.0.0.1`, read as a name, is one under `0.0.1`: it
/// stands for `www.` of that site.
#[test]
fn a_redirect_from_www_to_another_site_is_refused() {
    let (base, h) = serve(vec![
        b"HTTP/1.1 301 Moved Permanently\r\nLocation: /home\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n<html>".to_vec(),
        b"HTTP/1.1 302 Found\r\nLocation: https://evil.example/\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 302 Found\r\nLocation: https://0.0.1.evil.example/favicon\r\nContent-Length: 0\r\n\r\n".to_vec(),
    ]);
    let site = "0.0.1";
    assert_eq!(follow_within(&format!("{base}/"), site, 100, "text/html", true).unwrap().as_deref(), Some(&b"<html>"[..]));
    assert!(matches!(follow_within(&format!("{base}/"), site, 100, "text/html", true), Err(NetError::Invalid(_))), "another site");
    assert!(matches!(fetch_within(&format!("{base}/favicon"), site, 100, "image/png"), Err(NetError::Invalid(_))), "a name that only starts like the site");
    let seen = h.join().unwrap();
    assert_eq!(seen.len(), 4, "the redirects elsewhere were not followed");
    assert!(seen[1].starts_with("GET /home HTTP/1.1\r\n"), "{}", seen[1]);
    // As outside tests: from `www.` of the site to another domain.
    let on = |s: &str| within_site(&Url::parse(s).unwrap(), "maker.example");
    assert!(on("https://www.maker.example/favicon") && on("https://maker.example/"));
    assert!(!on("https://evil.com/") && !on("https://notmaker.example/") && !on("https://www.maker.example.evil.com/"));
}

/// An icon a home page declares on another domain (a CDN) is asked of a plain DNS name only: no
/// IP address, no port, no credentials, nothing of the local network; its path as for a site's
/// icon. Nothing is sent otherwise.
#[test]
fn an_icon_elsewhere_is_asked_of_a_plain_name_only() {
    assert_eq!(elsewhere_host("cdn.example.net").as_deref(), Some("cdn.example.net"));
    assert_eq!(elsewhere_host(" Static.CDN.example.NET. ").as_deref(), Some("static.cdn.example.net"));
    assert_eq!(elsewhere_host("irp_cdn.example-host.net").as_deref(), Some("irp_cdn.example-host.net"));
    let refused =
        ["", "net", "127.0.0.1", "203.0.113.7", "::1", "[::1]", "cdn.example.net:8443", "user@cdn.example.net", "localhost", "printer.local", "nas.lan", "cdn.example.net/x", "cdn example.net"];
    for host in refused {
        assert_eq!(elsewhere_host(host), None, "{host:?}");
        assert!(matches!(fetch_icon_elsewhere(host, "/favicon.ico"), Err(NetError::Invalid(_))), "{host:?}");
    }
    for path in ["favicon.ico", "", "/a b", "/x\r\nHost: evil.com"] {
        assert!(matches!(fetch_icon_elsewhere("cdn.example.net", path), Err(NetError::Invalid(_))), "{path:?}");
    }
}

/// An icon hosted elsewhere: one GET, nothing of the user's in it, asked as an icon; a `200`
/// taken, a 4xx is nothing there, a redirect is never followed (not even on the same host), a busy
/// server is an error, the size capped.
#[test]
fn an_icon_elsewhere_follows_no_redirect() {
    let (base, h) = serve(vec![
        b"HTTP/1.1 200 OK\r\nSet-Cookie: id=1\r\nContent-Type: image/x-icon\r\nContent-Length: 4\r\n\r\nICO!".to_vec(),
        b"HTTP/1.1 301 Moved Permanently\r\nLocation: /other.ico\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 302 Found\r\nLocation: https://elsewhere.example/x.ico\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123456789".to_vec(),
    ]);
    assert_eq!(fetch_once(&format!("{base}/site_favicon_16.ico"), 100, ICON_TYPES).unwrap().as_deref(), Some(&b"ICO!"[..]));
    assert!(matches!(fetch_once(&format!("{base}/f.ico"), 100, ICON_TYPES), Err(NetError::Invalid(m)) if m.contains("redirect")), "the same host");
    assert!(matches!(fetch_once(&format!("{base}/f.ico"), 100, ICON_TYPES), Err(NetError::Invalid(m)) if m.contains("redirect")), "another host");
    assert_eq!(fetch_once(&format!("{base}/f.ico"), 100, ICON_TYPES).unwrap(), None, "nothing there");
    assert!(matches!(fetch_once(&format!("{base}/f.ico"), 100, ICON_TYPES), Err(NetError::Server(_))));
    assert!(matches!(fetch_once(&format!("{base}/big.ico"), 5, ICON_TYPES), Err(NetError::TooLarge(_))));
    let seen = h.join().unwrap();
    assert_eq!(seen.len(), 6, "each asked once, no redirect followed");
    assert!(seen[0].starts_with("GET /site_favicon_16.ico HTTP/1.1\r\n"), "{}", seen[0]);
    for req in &seen {
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains("accept: image/png,image/x-icon"), "{req}");
        for word in ["cookie", "referer", "authorization", "origin"] {
            assert!(!lower.contains(word), "{word} in {req}");
        }
    }
}
