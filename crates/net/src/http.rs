// Adapted from MailCraft (https://github.com/ZIDAN44/mailcraft), commit c3510d13, crates/net/src/http.rs. MIT OR Apache-2.0.
// Changed: https only (plain http to this computer in tests alone); no redirects followed, no event streams, no downloads into files, no "internet only" connections; one kept connection opened again once when the server had closed it, never for a request that may have been acted on (written whole and not idempotent); a percent-encoder of our own; interim (1xx) answers skipped; RFC 8058's one-click unsubscription (MailALM's own, phase 8); the sender pictures' Gravatar and website icons, which follow a redirect within the same site only, and the start of a website's home page, cut at a cap rather than refused, and an icon that home page declares on another domain, fetched with no redirect at all (MailALM's own); a deadline for each request, its connection and its whole answer, and a host a message chose reached only at an address on the internet, on port 443 (MailALM's own).

//! A small blocking HTTP/1.1 client (RFC 9112) for the web services MailALM talks to: Microsoft's
//! and Google's sign-in services (OAuth), Microsoft Graph and the Gmail API.
//!
//! Every connection is TLS through the same strict setup as IMAP ([`stream::tls`]); plain
//! `http://` exists only in tests, to a server on this computer. `Content-Length` and `chunked`
//! bodies; no redirect is followed (a 3xx is an answer like any other), but for the sender
//! pictures' Gravatar and website icons (and the home page that declares one), which follow one
//! within the same site only (an icon the home page declares on another domain follows none).
//! Answers are hostile input: the head and the body are capped, every
//! number is checked, and each request has a deadline for the whole of it (its connection when
//! it opens one, the TLS handshake, the request and its answer), checked before every read and
//! write, so a server sending a byte now and then can't hold it: [`API_TIME`] for the providers'
//! services, [`PICTURE_TIME`] for a picture.

use std::io::{self, ErrorKind, Read, Write};
use std::time::{Duration, Instant};

use crate::stream::{self, ReadTimeout, Stream};
use crate::{NetError, Result};

mod body;

/// Longest header block accepted.
const MAX_HEAD: usize = 64 << 10;
/// Most header fields kept from one answer.
const MAX_HEADERS: usize = 200;
/// Most interim (1xx) answers skipped before the real one.
const MAX_INTERIM: usize = 5;
/// The most a request to a provider's service (sign-in, Graph, Gmail, Google) may take, as an
/// IMAP command may: a large message or attachment over a slow line.
pub(crate) const API_TIME: Duration = Duration::from_secs(15 * 60);
/// The most a request for a picture may take (a message's, a sender's, a contact's photo; a
/// website's home page), its redirects included.
pub(crate) const PICTURE_TIME: Duration = Duration::from_secs(15);
/// The most a one-click unsubscription may take.
const ONE_CLICK_TIME: Duration = Duration::from_secs(30);

/// A parsed `https://host[:port]/path?query` address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Url {
    pub(crate) https: bool,
    pub(crate) host: String,
    pub(crate) port: u16,
    /// Path and query, starting with `/`.
    pub(crate) path: String,
}

impl Url {
    pub(crate) fn parse(s: &str) -> Result<Url> {
        let s = s.trim();
        let bad = || NetError::Protocol(format!("not a web address: {}", s.chars().take(80).collect::<String>()));
        let (https, rest) = if let Some(r) = strip_prefix_ci(s, "https://") {
            (true, r)
        } else if let Some(r) = strip_prefix_ci(s, "http://") {
            (false, r)
        } else {
            return Err(bad());
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        if authority.is_empty() || authority.contains('@') {
            return Err(bad());
        }
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (h, after) = v6.split_once(']').ok_or_else(bad)?;
            let port = match after.strip_prefix(':') {
                Some(p) => p.parse().map_err(|_| bad())?,
                None if after.is_empty() => default_port(https),
                None => return Err(bad()),
            };
            (h.to_string(), port)
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), p.parse().map_err(|_| bad())?),
                None => (authority.to_string(), default_port(https)),
            }
        };
        // A host name or an IP address: nothing that could change the request it goes into.
        if host.is_empty() || port == 0 || !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':')) {
            return Err(bad());
        }
        let tail = tail.split('#').next().unwrap_or("");
        let path = if tail.is_empty() {
            "/".to_string()
        } else if tail.starts_with('?') {
            format!("/{tail}")
        } else {
            tail.to_string()
        };
        Ok(Url { https, host: host.to_ascii_lowercase(), port, path: spaces_escaped(path) })
    }
}

/// A path with its spaces and controls percent-encoded rather than sent raw (each of their UTF-8
/// bytes); the path itself, untouched, when it has none.
fn spaces_escaped(path: String) -> String {
    let raw = |c: char| c == ' ' || c.is_control();
    if !path.contains(raw) {
        return path;
    }
    let mut out = String::with_capacity(path.len().saturating_add(16));
    let mut utf8 = [0u8; 4];
    for c in path.chars() {
        if raw(c) {
            // Neither is unreserved: every byte comes out as `%XX`.
            out.push_str(&pct(c.encode_utf8(&mut utf8)));
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether a [`Url`]'s host is this computer: the one place plain http is let through, to a
/// test server.
#[cfg(test)]
pub(crate) fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

fn default_port(https: bool) -> u16 {
    if https { 443 } else { 80 }
}

fn strip_prefix_ci<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    s.get(..p.len()).filter(|h| h.eq_ignore_ascii_case(p)).and_then(|_| s.get(p.len()..))
}

/// An answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Response {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        header_in(&self.headers, name)
    }

    pub(crate) fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

fn header_in<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// A request. Its `Debug` leaves out the header values and the body: an `Authorization` header
/// or a form with a code or refresh token in it never goes into a log.
#[derive(Clone)]
pub(crate) struct Request {
    pub(crate) method: &'static str,
    pub(crate) url: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
    /// Largest body accepted in the answer.
    pub(crate) max: usize,
    /// A larger body is no error: its first `max` bytes are kept, the rest is never read, and the
    /// connection carries no other request (where the next answer would start is unknown). False
    /// unless set: a body larger than `max` is then [`NetError::TooLarge`].
    pub(crate) keep_first: bool,
    /// The most the request may take, from opening its connection (when it opens one) to the
    /// end of its answer: [`API_TIME`] unless set.
    pub(crate) time: Duration,
    /// The host is one a message or a sender chose (a picture's, a list's, a sender's site): it
    /// is reached only on port 443, at an address on the internet ([`stream::public_ip`]: never
    /// this computer or its network, whatever its name resolves to). False unless set (the
    /// providers' own services).
    pub(crate) public: bool,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("Request").field("method", &self.method).field("headers", &names).field("body_len", &self.body.len()).finish()
    }
}

impl Request {
    pub(crate) fn new(method: &'static str, url: &str, max: usize) -> Request {
        Request { method, url: url.into(), headers: Vec::new(), body: Vec::new(), max, keep_first: false, time: API_TIME, public: false }
    }

    pub(crate) fn get(url: &str, max: usize) -> Request {
        Request::new("GET", url, max)
    }

    pub(crate) fn post(url: &str, content_type: &str, body: Vec<u8>, max: usize) -> Request {
        Request { body, ..Request::new("POST", url, max) }.header("Content-Type", content_type)
    }

    pub(crate) fn header(mut self, name: &str, value: &str) -> Request {
        self.headers.push((name.into(), value.into()));
        self
    }
}

/// Why a request failed, and how far it got: whether the whole request went out (the server
/// may have acted on it), and whether the connection turned out to be closed before any answer
/// came (a kept connection the server had let go while it was idle).
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) error: NetError,
    pub(crate) sent: bool,
    pub(crate) stale: bool,
}

impl Failure {
    fn unsent(error: NetError) -> Failure {
        Failure { error, sent: false, stale: false }
    }
}

impl From<Failure> for NetError {
    fn from(f: Failure) -> NetError {
        f.error
    }
}

/// A connection to `url`'s server, through TLS, open by `deadline`; with `public` (a host a
/// message chose: [`Request::public`]), only on port 443 and at an address on the internet. Plain
/// http only in tests, to this computer.
fn connect(url: &Url, deadline: Option<Instant>, public: bool) -> Result<Stream> {
    if !url.https {
        return plain(url);
    }
    if public && url.port != 443 {
        return Err(NetError::Invalid("a host a message chose is reached on port 443 only".into()));
    }
    let sock = stream::tcp_until(&url.host, url.port, deadline, public)?;
    stream::tls_until(sock, &url.host, deadline)
}

/// When a request starting now must be done ([`Request::time`]).
fn deadline_of(req: &Request) -> Option<Instant> {
    Instant::now().checked_add(req.time)
}

#[cfg(not(test))]
fn plain(_url: &Url) -> Result<Stream> {
    Err(NetError::Tls("MailALM goes to the web over https only".into()))
}

#[cfg(test)]
fn plain(url: &Url) -> Result<Stream> {
    if !is_loopback(&url.host) {
        return Err(NetError::Tls("plain http, in tests, goes to this computer only".into()));
    }
    Ok(Stream::Plain(stream::tcp(&url.host, url.port)?))
}

/// Send a request on a connection of its own (`Connection: close`), all of it within its time.
pub(crate) fn send(req: &Request) -> Result<Response> {
    let url = checked(req)?;
    let deadline = deadline_of(req);
    let mut conn = Conn::open_until(&url, deadline, req.public)?;
    Ok(conn.exchange(req, &url, false, deadline)?)
}

/// A connection that can carry several requests to one server, one after the other.
pub(crate) struct Conn {
    s: Stream,
    url: Url,
    /// No other request can go on it: the server said it closes it, an answer had no end but the
    /// connection's, or an exchange failed part-way.
    closing: bool,
}

impl Conn {
    #[cfg(test)]
    pub(crate) fn open(url: &Url) -> Result<Conn> {
        Conn::open_until(url, None, false)
    }

    /// A connection to `url`'s server, open by `deadline` (its TLS handshake done); `public`: as
    /// [`Request::public`] says.
    fn open_until(url: &Url, deadline: Option<Instant>, public: bool) -> Result<Conn> {
        Ok(Conn { s: connect(url, deadline, public)?, url: url.clone(), closing: false })
    }

    /// Whether this connection reaches `u`'s server.
    pub(crate) fn reaches(&self, u: &Url) -> bool {
        u.https == self.url.https && u.host == self.url.host && u.port == self.url.port
    }

    /// Whether another request can go on it.
    pub(crate) fn usable(&self) -> bool {
        !self.closing
    }

    /// Send `req` (for `url`, which this connection reaches) and read its answer, within the
    /// request's time. With `keep`, the connection is asked to stay open for the next one.
    #[cfg(test)]
    pub(crate) fn send(&mut self, req: &Request, url: &Url, keep: bool) -> std::result::Result<Response, Failure> {
        self.exchange(req, url, keep, deadline_of(req))
    }

    /// [`Conn::send`], all of it done by `deadline`: past it, the exchange fails (a read or a
    /// write timed out) and the connection carries nothing more.
    fn exchange(&mut self, req: &Request, url: &Url, keep: bool, deadline: Option<Instant>) -> std::result::Result<Response, Failure> {
        if self.closing || !self.reaches(url) {
            return Err(Failure::unsent(NetError::Protocol("internal: a request on the wrong connection".into())));
        }
        // The worst is assumed until a whole answer has been read: after an error part-way, where
        // the next answer would start is unknown.
        self.closing = true;
        self.s.set_deadline(deadline);
        let mut watch = Watch { s: &mut self.s, got: false, closed: false, deadline };
        if let Err(e) = write_request(&mut watch, req, url, keep) {
            return Err(Failure { error: e, sent: false, stale: watch.closed });
        }
        match read_answer(&mut watch, req.max, req.keep_first, req.method == "HEAD") {
            Ok((resp, cut)) => {
                let length_known = resp.header("Content-Length").is_some() || resp.header("Transfer-Encoding").is_some();
                self.closing = !keep
                    || cut
                    || resp.header("Connection").is_some_and(|c| c.eq_ignore_ascii_case("close"))
                    || (!length_known && resp.status != 204 && resp.status != 304);
                Ok(resp)
            }
            Err(e) => Err(Failure { error: e, sent: true, stale: watch.closed && !watch.got }),
        }
    }
}

/// One kept connection, for a client that sends many requests to one server (Graph): the next
/// request goes on it while it can carry one, else on a new one.
#[derive(Default)]
pub(crate) struct Agent {
    conn: Option<Conn>,
}

impl Agent {
    /// Send `req`. When a kept connection turns out to have been closed by the server before any
    /// answer came, and `again` allows it, the request goes once more, on a new connection: when
    /// it wasn't written whole, or when its method is idempotent ([`idempotent`]). A request
    /// written whole may have been acted on (an event, a task, a rule made): one that isn't
    /// idempotent fails rather than being made twice. `again` is false for a request that must
    /// never go twice (sending mail).
    pub(crate) fn send(&mut self, req: &Request, again: bool) -> std::result::Result<Response, Failure> {
        let url = checked(req).map_err(Failure::unsent)?;
        let deadline = deadline_of(req);
        let kept = self.conn.take().filter(|c| c.usable() && c.reaches(&url));
        let reused = kept.is_some();
        let mut conn = match kept {
            Some(c) => c,
            None => Conn::open_until(&url, deadline, req.public).map_err(Failure::unsent)?,
        };
        let answer = match conn.exchange(req, &url, true, deadline) {
            Err(f) if reused && again && f.stale && (!f.sent || idempotent(req.method)) => {
                log::debug!("{}: the kept connection had been closed; sending again on a new one", url.host);
                conn = Conn::open_until(&url, deadline, req.public).map_err(Failure::unsent)?;
                conn.exchange(req, &url, true, deadline)
            }
            other => other,
        };
        if answer.is_ok() && conn.usable() {
            self.conn = Some(conn);
        }
        answer
    }

    /// Let the kept connection go: the next request opens a new one.
    pub(crate) fn close(&mut self) {
        self.conn = None;
    }
}

/// Whether a request of this method may go twice with the effect of once (RFC 9110, section
/// 9.2.2), as MailALM sends them: `GET`, `HEAD`, `DELETE`.
fn idempotent(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "DELETE")
}

/// A connection watched for whether any of an answer came, and whether it was found closed
/// (end of stream, reset) before that; and kept to its deadline: checked before every read and
/// write, each read waiting no longer than what is left (as IMAP's `Conn::read_more` does).
struct Watch<'a, S> {
    s: &'a mut S,
    got: bool,
    closed: bool,
    deadline: Option<Instant>,
}

fn is_closed(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof)
}

impl<S: Read + ReadTimeout> Read for Watch<'_, S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.deadline.is_some() {
            let left = stream::time_left(self.deadline)?;
            self.s.set_read_timeout(left)?;
        }
        match self.s.read(buf) {
            Ok(0) => {
                self.closed = true;
                Ok(0)
            }
            Ok(n) => {
                self.got = true;
                Ok(n)
            }
            Err(e) => {
                self.closed |= is_closed(&e);
                Err(e)
            }
        }
    }
}

impl<S: Write> Write for Watch<'_, S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        stream::time_left(self.deadline)?;
        let r = self.s.write(buf);
        if let Err(e) = &r {
            self.closed |= is_closed(e);
        }
        r
    }
    fn flush(&mut self) -> io::Result<()> {
        let r = self.s.flush();
        if let Err(e) = &r {
            self.closed |= is_closed(e);
        }
        r
    }
}

/// A header field name as RFC 9110 has them (a token), and a value without line ends.
fn header_ok(name: &str, value: &str) -> bool {
    let token = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    !name.is_empty() && name.chars().all(token) && !value.contains(['\r', '\n', '\0'])
}

/// The request's address, once its headers are known to be headers: checked before any
/// connection is opened.
fn checked(req: &Request) -> Result<Url> {
    if !req.headers.iter().all(|(k, v)| header_ok(k, v)) {
        return Err(NetError::Invalid("a request header that isn't one".into()));
    }
    Url::parse(&req.url)
}

fn write_request<S: Write>(s: &mut S, req: &Request, url: &Url, keep: bool) -> Result<()> {
    let host = if url.host.contains(':') { format!("[{}]", url.host) } else { url.host.clone() };
    let host = if url.port == default_port(url.https) { host } else { format!("{host}:{}", url.port) };
    let mut head = format!("{} {} HTTP/1.1\r\nHost: {host}\r\nConnection: {}\r\n", req.method, url.path, if keep { "keep-alive" } else { "close" });
    head.push_str(&format!("User-Agent: MailALM/{}\r\n", env!("CARGO_PKG_VERSION")));
    if header_in(&req.headers, "Accept").is_none() {
        head.push_str("Accept: */*\r\n");
    }
    for (k, v) in &req.headers {
        if !header_ok(k, v) {
            return Err(NetError::Invalid("a request header that isn't one".into()));
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if !req.body.is_empty() || matches!(req.method, "POST" | "PUT" | "PATCH") {
        head.push_str(&format!("Content-Length: {}\r\n", req.body.len()));
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes())?;
    s.write_all(&req.body)?;
    s.flush()?;
    Ok(())
}

/// One answer's status and headers, read on from `buf` (what came before), and whatever came
/// after them.
#[allow(clippy::type_complexity)]
fn read_head<S: Read>(s: &mut S, mut buf: Vec<u8>) -> Result<(u16, Vec<(String, String)>, Vec<u8>)> {
    let mut tmp = [0u8; 16 << 10];
    let mut from = 0;
    let head_end = loop {
        if let Some(p) = buf.get(from..).and_then(|b| b.windows(4).position(|w| w == b"\r\n\r\n")) {
            break from + p;
        }
        if buf.len() > MAX_HEAD {
            return Err(NetError::TooLarge("the answer's header is too long".into()));
        }
        from = buf.len().saturating_sub(3);
        let n = s.read(&mut tmp)?;
        if n == 0 {
            return Err(NetError::Closed("the server closed the connection before answering".into()));
        }
        buf.extend_from_slice(tmp.get(..n).unwrap_or_default());
    };
    let head = String::from_utf8_lossy(buf.get(..head_end).unwrap_or_default()).into_owned();
    let rest: Vec<u8> = buf.get(head_end + 4..).map(<[u8]>::to_vec).unwrap_or_default();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") {
        return Err(NetError::Protocol(format!("not an HTTP/1.x answer: {}", crate::clip(&status_line.chars().take(60).collect::<String>()))));
    }
    let status: u16 = parts
        .next()
        .and_then(|c| c.parse().ok())
        .filter(|c| (100..600).contains(c))
        .ok_or_else(|| NetError::Protocol(format!("bad status line: {}", crate::clip(&status_line.chars().take(60).collect::<String>()))))?;
    let headers: Vec<(String, String)> =
        lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).take(MAX_HEADERS).collect();
    Ok((status, headers, rest))
}

/// The answer and its body (at most `max` bytes), read whole, and whether the connection can
/// carry no other answer though this one came whole. With `keep_first`, a larger body is cut to
/// its first `max` bytes, and the connection then carries no other answer.
fn read_answer<S: Read>(s: &mut S, max: usize, keep_first: bool, head_only: bool) -> Result<(Response, bool)> {
    let mut rest = Vec::new();
    for _ in 0..=MAX_INTERIM {
        let (status, headers, after) = read_head(s, rest)?;
        rest = after;
        if status == 101 {
            return Err(NetError::Protocol("the server switched protocols".into()));
        }
        // An interim answer (100 Continue, 103 Early Hints): the real one follows.
        if (100..200).contains(&status) {
            continue;
        }
        let mut resp = Response { status, headers, body: Vec::new() };
        if head_only || status == 204 || status == 304 {
            return Ok((resp, !rest.is_empty()));
        }
        let mut ahead = body::Ahead::new(s, rest);
        let both = resp.header("Content-Length").is_some() && resp.header("Transfer-Encoding").is_some();
        body::copy_body(&mut ahead, &resp.headers, u64::try_from(max).unwrap_or(u64::MAX), keep_first, &mut resp.body)?;
        // A body cut (its trailer lost, or its end left unread on purpose), both lengths (RFC 9112
        // §6.3: the chunks count, and the connection is closed after), or bytes after the answer
        // that nobody asked for.
        let cut = ahead.cut() || ahead.leftover() || both;
        return Ok((resp, cut));
    }
    Err(NetError::Protocol("too many interim answers".into()))
}

/// The body of a one-click unsubscription (RFC 8058, section 3.1), and the most of the answer read.
const ONE_CLICK_BODY: &[u8] = b"List-Unsubscribe=One-Click";
const MAX_ONE_CLICK_ANSWER: usize = 64 << 10;
/// The longest address a one-click unsubscription goes to.
const MAX_ONE_CLICK_URL: usize = 2048;

/// RFC 8058's one-click unsubscription: `POST` of exactly `List-Unsubscribe=One-Click`
/// (`application/x-www-form-urlencoded`) to the `https://` address a message's
/// `List-Unsubscribe` gave. **Only ever called after the user confirmed it**, for that message:
/// the address is any domain a sender chose (docs/domaines.md).
///
/// What goes out is that body and the usual headers, nothing else: no cookie (MailALM keeps none),
/// no token, no address of the user's. The request goes on a connection of its own and is never
/// sent again; a redirect is not followed (it is an answer: the error says to use the browser);
/// the answer is read up to 64 KB and only its status kept. Plain `http://`, an IP address, a
/// port other than 443, and `localhost` or a `.local` name are refused before anything is sent,
/// as is a name that resolves to this computer or its network (a message can't make MailALM post
/// to a device of the local network). The status is returned when it is a success.
pub fn one_click_unsubscribe(url: &str) -> Result<u16> {
    if url.len() > MAX_ONE_CLICK_URL || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(NetError::Invalid("not an unsubscribe address MailALM uses".into()));
    }
    let u = Url::parse(url)?;
    if !u.https && !cfg!(test) {
        return Err(NetError::Invalid("a one-click unsubscription goes over https only".into()));
    }
    if !cfg!(test) && local_host(&u.host) {
        return Err(NetError::Invalid("a one-click unsubscription never goes to this computer or its network".into()));
    }
    let req = Request { time: ONE_CLICK_TIME, public: true, ..Request::post(url, "application/x-www-form-urlencoded", ONE_CLICK_BODY.to_vec(), MAX_ONE_CLICK_ANSWER) };
    let resp = send(&req)?;
    match resp.status {
        200..=299 => Ok(resp.status),
        300..=399 => Err(NetError::Server(format!(
            "the list answered with a redirect (HTTP {}), which MailALM doesn't follow: use its web page instead",
            resp.status
        ))),
        s => Err(NetError::Server(format!("the list refused the unsubscription (HTTP {s})"))),
    }
}

/// The longest web picture address fetched.
const MAX_PICTURE_URL: usize = 4096;

/// A picture a received message names on the web (`<img src="https://…">`), fetched only when
/// the user asked to load that message's pictures or approved its sender (PLAN.md section 10.2,
/// docs/domaines.md): any domain the sender chose.
///
/// What goes out is a `GET` of that address and the usual headers (`Host`, `User-Agent`,
/// `Accept`), nothing else: no cookie (MailALM keeps none), no `Referer`, no credentials, no
/// address of the user's. On a connection of its own; a redirect is not followed (an error); only
/// a `200` is taken; the body is read up to `max` bytes, more is [`NetError::TooLarge`]. Plain
/// `http://`, an IP address, a port other than 443, and `localhost` or a name of the local
/// network are refused before anything is sent, as is a name that resolves to this computer or
/// its network. What comes back is hostile: the caller checks its type from its content and
/// decodes it with limits.
pub fn fetch_picture(url: &str, max: usize) -> Result<Vec<u8>> {
    fetch_public(url, max, "image/png,image/jpeg,image/gif")
}

/// The largest BIMI logo fetched: 32 KB, as the BIMI draft caps an SVG Tiny PS logo.
pub const MAX_BIMI_LOGO: usize = 32 << 10;

/// The logo a sender's domain names in its BIMI record (`l=`, an SVG Tiny PS file), fetched for
/// the sender pictures, only for a domain whose mail passed DMARC (the caller sees to it): a
/// domain the sender chose, as for [`fetch_picture`], with the same guards and the same headers
/// (no cookie, no `Referer`, no credentials, a connection of its own, no redirect followed, only
/// a `200` taken), `Accept: image/svg+xml`, at most [`MAX_BIMI_LOGO`] bytes. What comes back is
/// hostile: the caller reads it with its own capped SVG reader, never with a web engine.
pub fn fetch_bimi_logo(url: &str) -> Result<Vec<u8>> {
    fetch_public(url, MAX_BIMI_LOGO, "image/svg+xml")
}

/// The largest Gravatar picture or website icon fetched for the sender pictures: 1 MB.
pub const MAX_SENDER_PICTURE: usize = 1 << 20;
/// The most redirects followed to a Gravatar picture or a website icon (each within its site).
const MAX_HOPS: usize = 3;

/// The SHA-256 of a text, in lower-case hex.
fn sha256_hex(text: &str) -> String {
    ring::digest::digest(&ring::digest::SHA256, text.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The Gravatar address of an email address's picture: the SHA-256 of the address trimmed and
/// in lower case (what Gravatar is told: never the address itself), 96 pixels, and `d=404` (a
/// 404 when the person has no picture, rather than a generated one). `None` for what isn't an
/// address.
pub fn gravatar_url(address: &str) -> Option<String> {
    let a = address.trim().to_lowercase();
    let (local, domain) = a.rsplit_once('@')?;
    if local.is_empty() || domain.is_empty() || a.len() > 320 || a.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(format!("https://gravatar.com/avatar/{}?s=96&d=404", sha256_hex(&a)))
}

/// A sender's Gravatar picture, for the sender pictures (only for a message whose DMARC passed:
/// the caller sees to it): a `GET` of [`gravatar_url`], which tells Gravatar the address's
/// SHA-256 and nothing else (no cookie, no `Referer`, no credentials, a connection of its own),
/// at most [`MAX_SENDER_PICTURE`] bytes; a redirect is followed only within `gravatar.com`.
/// `Ok(None)`: the person has none (404). What comes back is hostile: the caller checks its type
/// from its content and decodes it with limits.
pub fn fetch_gravatar(address: &str) -> Result<Option<Vec<u8>>> {
    let url = gravatar_url(address).ok_or_else(|| NetError::Invalid("not an address Gravatar is asked about".into()))?;
    fetch_within(&url, "gravatar.com", MAX_SENDER_PICTURE, "image/png,image/jpeg")
}

/// An icon of a sender's own website, for the sender pictures (only for a message whose DMARC
/// passed, never for a public mail service's domain: the caller sees to it): a `GET` of
/// `https://<domain><path>` (`/apple-touch-icon.png`, `/favicon.ico`), with the usual headers
/// only (no cookie, no `Referer`, no credentials, a connection of its own), at most
/// [`MAX_SENDER_PICTURE`] bytes. A redirect is followed only to `https://` on `domain` or a name
/// under it (`www.`), never elsewhere. `Ok(None)`: the site has none (a 4xx). Nothing is asked of
/// a domain that isn't a name, nor of this computer or its network. What comes back is hostile:
/// the caller checks its type from its content (no SVG, no HTML read) and decodes it with limits.
/// [`fetch_site_icon_on`] with `domain` as both the site and the host.
pub fn fetch_site_icon(domain: &str, path: &str) -> Result<Option<Vec<u8>>> {
    fetch_site_icon_on(domain, domain, path)
}

/// What a website's icon is asked as.
const ICON_TYPES: &str = "image/png,image/x-icon,image/vnd.microsoft.icon,image/jpeg,image/gif,image/svg+xml";

/// The longest path asked of a website for its icon. A path the site's home page declares
/// (`<link rel="icon" href="…">`) may carry a version query (`/favicon?v=2`) or, on some sites, an
/// image service's address percent-encoded in its query (`/_next/image?url=%2F_next%2F…&w=64`),
/// longer than the 256 characters fixed paths needed; 512 still keeps the request line short.
const MAX_ICON_PATH: usize = 512;

/// Whether `path` may be asked of a website for its icon: it starts with `/` (so it can't name
/// another host: the address's host ends at that `/`), is at most [`MAX_ICON_PATH`] long, and
/// holds printable ASCII only (the usual URL characters, `?`, `&`, `=`, `%`…): no white space, no
/// control, nothing that could change the request line it goes into. Anything else is to be
/// percent-encoded by the caller.
fn icon_path_ok(path: &str) -> bool {
    path.starts_with('/') && path.len() <= MAX_ICON_PATH && path.chars().all(|c| c.is_ascii_graphic())
}

/// `site` and `host` as MailALM asks a website for its icon: each a DNS name (never an IP
/// address), not this computer or its network, in lower case without a final dot, and `host`
/// either `site` itself or a name under it (`www.<site>`), never another domain. `None` for
/// anything else.
fn site_and_host(site: &str, host: &str) -> Option<(String, String)> {
    let normal = |n: &str| n.trim().trim_end_matches('.').to_ascii_lowercase();
    let (site, host) = (normal(site), normal(host));
    let public = |n: &str| crate::dns::name_ok(n) && !local_host(n);
    let under = host == site || host.strip_suffix(site.as_str()).is_some_and(|rest| rest.ends_with('.'));
    if public(site.as_str()) && public(host.as_str()) && under { Some((site, host)) } else { None }
}

/// An icon of a sender's own website, as [`fetch_site_icon`], asked of `host`: `site` itself or a
/// name under it (`www.<site>`, for a site whose bare domain doesn't answer), never another
/// domain. A `GET` of `https://<host><path>`, where `path` is a fixed one or the one the site's
/// home page declares ([`fetch_site_page`]), query included (`/favicon?v=2`); printable ASCII
/// only, at most 512 characters. The same headers only (no cookie, no `Referer`, no credentials,
/// a connection of its own), at most [`MAX_SENDER_PICTURE`] bytes; a redirect is followed only to
/// `https://` on `site` or a name under it. `Ok(None)`: nothing there (a 4xx). Nothing is sent
/// for a site or host that isn't a public name, nor for a host outside the site. What comes back
/// is hostile: the caller checks its type from its content and decodes it with limits.
pub fn fetch_site_icon_on(site: &str, host: &str, path: &str) -> Result<Option<Vec<u8>>> {
    let (site, host) = site_and_host(site, host)
        .filter(|_| icon_path_ok(path))
        .ok_or_else(|| NetError::Invalid("not a website MailALM asks for its icon".into()))?;
    fetch_within(&format!("https://{host}{path}"), &site, MAX_SENDER_PICTURE, ICON_TYPES)
}

/// The most of a website's home page read: 512 KB. The `<link rel="icon">` tags sit in its
/// `<head>`, in the first few KB; some home pages run past a megabyte.
pub const MAX_SITE_PAGE: usize = 512 << 10;

/// The start of a sender's website's home page, for the sender pictures: where the site declares
/// its icon (`<link rel="icon" href="…">`), for a site with none at the usual paths (same
/// conditions as [`fetch_site_icon`]: the caller sees to them). A `GET` of `https://<host>/`,
/// `host` being `site` itself or a name under it (`www.<site>`), never another domain, with the
/// usual headers and `Accept: text/html` only (no cookie, no `Referer`, no credentials, a
/// connection of its own); a redirect is followed only to `https://` on `site` or a name under
/// it. A `200` gives the first [`MAX_SITE_PAGE`] bytes of the page: a longer page is cut there,
/// not refused, the rest never read and that connection closed. `Ok(None)`: no page (a 4xx).
/// Nothing is sent for a site or host that isn't a public name, nor for a host outside the site.
/// What comes back is hostile: the caller only looks in it for the icon's path, with its own
/// limits, never with a web engine (nothing in it is run, nothing else it names is fetched).
pub fn fetch_site_page(site: &str, host: &str) -> Result<Option<Vec<u8>>> {
    let (site, host) = site_and_host(site, host).ok_or_else(|| NetError::Invalid("not a website MailALM reads for its icon".into()))?;
    follow_within(&format!("https://{host}/"), &site, MAX_SITE_PAGE, "text/html", true)
}

/// `host` as MailALM asks it for an icon a sender's home page declares on another domain
/// ([`fetch_icon_elsewhere`]): a plain DNS name (labels of letters, digits, `-` and `_`, at
/// least two, the last not all digits: never an IP address, a port, credentials or anything else
/// in it), not this computer or its network, in lower case without a final dot. `None` for
/// anything else.
fn elsewhere_host(host: &str) -> Option<String> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    (crate::dns::name_ok(&host) && !local_host(&host)).then_some(host)
}

/// An icon a sender's website declares on its home page ([`fetch_site_page`]) on another domain
/// (a content delivery network: `<link rel="icon" href="https://cdn.example.net/f.ico">`), for
/// the sender pictures, only when the user turned that on (Settings, Security; off at a new
/// install: the user's choice of 2026-12-10), and only an address that home page names, never
/// one that comes from a message: the caller reads the page itself and takes `host` and `path`
/// from it. `host` is a plain DNS name ([`elsewhere_host`]: no IP address, no port, no
/// credentials), not this computer or its network; `path` as [`fetch_site_icon_on`] takes it
/// (printable ASCII, from `/`, at most 512 characters). A `GET` of `https://<host><path>` on port
/// 443, reached only at an address on the internet whatever the name resolves to, with the usual
/// headers only (no cookie, no `Referer`, no credentials, a connection of its own), within 15 s,
/// at most [`MAX_SENDER_PICTURE`] bytes; **no redirect at all**, not even within that host (a 3xx
/// is [`NetError::Invalid`]: what it points to is an address the page didn't name). `Ok(None)`:
/// nothing there (a 4xx). That host sees the user's IP address and which site's icon is asked.
/// What comes back is hostile: the caller checks its type from its content and decodes it with
/// limits.
pub fn fetch_icon_elsewhere(host: &str, path: &str) -> Result<Option<Vec<u8>>> {
    let host = elsewhere_host(host)
        .filter(|_| icon_path_ok(path))
        .ok_or_else(|| NetError::Invalid("not an icon host MailALM asks".into()))?;
    fetch_once(&format!("https://{host}{path}"), MAX_SENDER_PICTURE, ICON_TYPES)
}

/// A `GET` of `url`, no redirect followed: `https://` on port 443, not this computer or its
/// network (plain http to this computer only in tests), with only the usual headers and
/// `Accept`, within [`PICTURE_TIME`]. A `200` gives its body, at most `max` bytes; a redirect is
/// [`NetError::Invalid`] (never followed); a 4xx but 408 and 429 gives `Ok(None)` (nothing
/// there); anything else is an error, tried again later.
fn fetch_once(url: &str, max: usize, accept: &str) -> Result<Option<Vec<u8>>> {
    let u = Url::parse(url)?;
    if !cfg!(test) && !(u.https && u.port == 443 && !local_host(&u.host)) {
        return Err(NetError::Invalid("an icon hosted elsewhere is asked over https, on port 443, of a host on the internet only".into()));
    }
    let resp = send(&Request { time: PICTURE_TIME, public: true, ..Request::get(url, max) }.header("Accept", accept))?;
    match resp.status {
        200 => Ok(Some(resp.body)),
        300..=399 => Err(NetError::Invalid(format!("a redirect (HTTP {}), which MailALM doesn't follow for an icon hosted elsewhere", resp.status))),
        408 | 429 => Err(NetError::Server(format!("the server answered HTTP {}", resp.status))),
        400..=499 => Ok(None),
        s => Err(NetError::Server(format!("the server answered HTTP {s}"))),
    }
}

/// Whether an address may be fetched for `site`: `https://` (plain http only in tests), on the
/// default port, at `site` or a name under it, not this computer or its network.
fn within_site(u: &Url, site: &str) -> bool {
    let on_site = u.host == site || u.host.strip_suffix(site).is_some_and(|rest| rest.ends_with('.'));
    if cfg!(test) {
        return on_site;
    }
    u.https && u.port == 443 && on_site && !local_host(&u.host)
}

/// Where a redirect's `Location` points, from the address answered: an absolute address, one
/// without its scheme (`//host/…`, the same scheme), or a path on the same server (`/…`). `None`
/// for anything else (a relative path, which no icon or picture server sends).
fn redirect_target(from: &Url, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() || location.len() > MAX_PICTURE_URL || location.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let scheme = if from.https { "https" } else { "http" };
    if strip_prefix_ci(location, "https://").is_some() || strip_prefix_ci(location, "http://").is_some() {
        Some(location.to_owned())
    } else if let Some(rest) = location.strip_prefix("//") {
        Some(format!("{scheme}://{rest}"))
    } else if location.starts_with('/') {
        let host = if from.host.contains(':') { format!("[{}]", from.host) } else { from.host.clone() };
        let port = if from.port == default_port(from.https) { String::new() } else { format!(":{}", from.port) };
        Some(format!("{scheme}://{host}{port}{location}"))
    } else {
        None
    }
}

/// A `GET` of `url` (on `site`), following at most [`MAX_HOPS`] redirects, each within `site`
/// ([`within_site`]); one elsewhere is [`NetError::Invalid`]. A `200` gives its body, at most
/// `max` bytes; a 4xx but 408 and 429 gives `Ok(None)` (nothing there); anything else is an
/// error, tried again later.
fn fetch_within(url: &str, site: &str, max: usize, accept: &str) -> Result<Option<Vec<u8>>> {
    follow_within(url, site, max, accept, false)
}

/// [`fetch_within`], where with `keep_first` a body larger than `max` is cut to its first `max`
/// bytes rather than refused ([`Request::keep_first`]).
fn follow_within(url: &str, site: &str, max: usize, accept: &str, keep_first: bool) -> Result<Option<Vec<u8>>> {
    let mut url = url.to_owned();
    // One [`PICTURE_TIME`] for the picture, whatever redirects it takes.
    let started = Instant::now();
    for _ in 0..=MAX_HOPS {
        let u = Url::parse(&url)?;
        if !within_site(&u, site) {
            return Err(NetError::Invalid("a redirect to another site, which MailALM doesn't follow".into()));
        }
        let time = PICTURE_TIME.saturating_sub(started.elapsed());
        if time.is_zero() {
            return Err(NetError::Io("the site took too long to answer".into()));
        }
        let resp = send(&Request { keep_first, time, public: true, ..Request::get(&url, max) }.header("Accept", accept))?;
        match resp.status {
            200 => return Ok(Some(resp.body)),
            301 | 302 | 303 | 307 | 308 => {
                url = resp.header("Location").and_then(|l| redirect_target(&u, l)).ok_or_else(|| NetError::Server(format!("HTTP {} without a usable address", resp.status)))?;
            }
            408 | 429 => return Err(NetError::Server(format!("the server answered HTTP {}", resp.status))),
            400..=499 => return Ok(None),
            s => return Err(NetError::Server(format!("the server answered HTTP {s}"))),
        }
    }
    Err(NetError::Server("too many redirects".into()))
}

/// A `GET` of a public `https://` address a message or a domain chose, with only the usual
/// headers and `Accept`: refused before anything is sent when the address is long, holds spaces
/// or controls, is plain http (outside tests), names this computer or its network or resolves
/// to it, or has a port other than 443.
fn fetch_public(url: &str, max: usize, accept: &str) -> Result<Vec<u8>> {
    if url.len() > MAX_PICTURE_URL || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(NetError::Invalid("not a picture address MailALM fetches".into()));
    }
    let u = Url::parse(url)?;
    if !u.https && !cfg!(test) {
        return Err(NetError::Invalid("pictures are fetched over https only".into()));
    }
    if !cfg!(test) && local_host(&u.host) {
        return Err(NetError::Invalid("a picture is never fetched from this computer or its network".into()));
    }
    let req = Request { time: PICTURE_TIME, public: true, ..Request::get(url, max) }.header("Accept", accept);
    let resp = send(&req)?;
    match resp.status {
        200 => Ok(resp.body),
        300..=399 => Err(NetError::Server(format!("the picture's server answered with a redirect (HTTP {}), which MailALM doesn't follow", resp.status))),
        s => Err(NetError::Server(format!("the picture's server answered HTTP {s}"))),
    }
}

/// Whether a host is an IP address, `localhost`, or a name of the local network (`.local`,
/// `.localhost`, `.internal`, `.lan`, `.home.arpa`): never one a list's server has.
fn local_host(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h.parse::<std::net::IpAddr>().is_ok()
        || h == "localhost"
        || !h.contains('.')
        || [".local", ".localhost", ".internal", ".lan", ".home.arpa"].iter().any(|s| h.ends_with(s))
}

/// `application/x-www-form-urlencoded` (for OAuth token requests).
pub(crate) fn form(pairs: &[(&str, &str)]) -> Vec<u8> {
    pairs.iter().map(|(k, v)| format!("{}={}", pct(k), pct(v))).collect::<Vec<_>>().join("&").into_bytes()
}

/// Percent-encode everything but the unreserved characters (RFC 3986 §2.3), byte by byte of the
/// UTF-8, in upper-case hex.
pub(crate) fn pct(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len().saturating_mul(3));
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(HEX.get(usize::from(b >> 4)).copied().unwrap_or(b'0')));
            out.push(char::from(HEX.get(usize::from(b & 15)).copied().unwrap_or(b'0')));
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests;
