//! Gmail's batch answers: one `multipart/mixed` body, with one `application/http` part per
//! request of the batch, in any order, each an HTTP answer named by its `Content-ID`
//! (`<response-item-N>` answers the request `<item-N>`).
//!
//! Everything here came from the server: a part is only what lies between two delimiter lines, a
//! body without its closing delimiter is cut short (none of it is taken), header lines are
//! capped, and an answer inside a part is read only as far as its part goes.

use crate::http::Response;

/// Longest boundary (RFC 2046, section 5.1.1).
const MAX_BOUNDARY: usize = 70;
/// Parts taken from one answer (a batch has at most [`super::MAX_BATCH`] requests).
const MAX_PARTS: usize = 2 * super::MAX_BATCH;
/// Header lines read in a part, or in the answer inside it.
const MAX_HEAD_LINES: usize = 100;
/// Longest header line kept (in bytes).
const MAX_HEAD_LINE: usize = 8 << 10;

/// The boundary a `multipart/mixed` answer's `Content-Type` names, quoted or not; `None` for
/// another type, no boundary, or one RFC 2046 doesn't allow.
pub(super) fn boundary_of(content_type: &str) -> Option<String> {
    let mut params = content_type.split(';');
    if !params.next()?.trim().eq_ignore_ascii_case("multipart/mixed") {
        return None;
    }
    for p in params {
        let Some((name, value)) = p.split_once('=') else { continue };
        if !name.trim().eq_ignore_ascii_case("boundary") {
            continue;
        }
        let value = value.trim();
        let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
        let allowed = |c: char| c.is_ascii_alphanumeric() || "'()+_,-./:=? ".contains(c);
        let ok = (1..=MAX_BOUNDARY).contains(&value.len()) && value.chars().all(allowed) && !value.ends_with(' ');
        return ok.then(|| value.to_owned());
    }
    None
}

/// Where `needle` is in `hay` from `from` on.
fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

/// The parts of a `multipart/mixed` body, in order, each without the line end before the next
/// delimiter (that line end is the delimiter's). A delimiter is `--boundary` at the start of a
/// line, then only white space to the line's end; `--boundary--` closes. Line ends may be CRLF
/// or LF. `None` when the body is cut short (no closing delimiter, or a delimiter line without
/// its end), or has more than [`MAX_PARTS`] parts.
pub(super) fn parts<'a>(body: &'a [u8], boundary: &str) -> Option<Vec<&'a [u8]>> {
    let delimiter = format!("--{boundary}");
    let delimiter = delimiter.as_bytes();
    let mut parts: Vec<&[u8]> = Vec::new();
    // Where the part under way starts (none before the first delimiter: the preamble).
    let mut start: Option<usize> = None;
    let mut from = 0;
    while let Some(at) = find(body, delimiter, from) {
        from = at + 1;
        if at > 0 && body.get(at - 1) != Some(&b'\n') {
            continue;
        }
        let after = body.get(at + delimiter.len()..).unwrap_or_default();
        let close = after.starts_with(b"--");
        let next = if close {
            None
        } else {
            // A delimiter line without its end: the body was cut short.
            let end = after.iter().position(|&b| b == b'\n')?;
            // `--boundaryX…`: not a delimiter, only text that starts like one.
            if !after.get(..end).unwrap_or_default().iter().all(|b| matches!(b, b' ' | b'\t' | b'\r')) {
                continue;
            }
            Some(at + delimiter.len() + end + 1)
        };
        if let Some(s) = start {
            let mut end = at;
            if end > s && body.get(end - 1) == Some(&b'\n') {
                end -= 1;
                if end > s && body.get(end - 1) == Some(&b'\r') {
                    end -= 1;
                }
            }
            parts.push(body.get(s..end).unwrap_or_default());
            if parts.len() > MAX_PARTS {
                return None;
            }
        }
        match next {
            None => return Some(parts),
            Some(n) => start = Some(n),
        }
    }
    None
}

/// A head (header lines up to the first empty line) and what follows it. Without an empty line,
/// all of it is the head.
fn split_head(b: &[u8]) -> (&[u8], &[u8]) {
    let mut i = 0;
    while let Some(p) = b.get(i..).and_then(|rest| rest.iter().position(|&c| c == b'\n')) {
        let end = i + p;
        let line = b.get(i..end).unwrap_or_default();
        if line.strip_suffix(b"\r").unwrap_or(line).is_empty() {
            return (b.get(..i).unwrap_or_default(), b.get(end + 1..).unwrap_or_default());
        }
        i = end + 1;
    }
    // A last line without its end: part of the head too.
    let nothing: &[u8] = &[];
    (b, nothing)
}

/// A head's lines, without their line ends, at most [`MAX_HEAD_LINES`], each at most
/// [`MAX_HEAD_LINE`] bytes.
fn lines(head: &[u8]) -> Vec<String> {
    head.split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .filter(|l| !l.is_empty())
        .take(MAX_HEAD_LINES)
        .map(|l| String::from_utf8_lossy(l.get(..MAX_HEAD_LINE.min(l.len())).unwrap_or_default()).into_owned())
        .collect()
}

/// A header line as its name and value (`Name: value`); `None` for a line that isn't one.
fn field(line: &str) -> Option<(String, String)> {
    let (name, value) = line.split_once(':')?;
    let name = name.trim();
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    Some((name.to_owned(), value.trim().to_owned()))
}

/// The request a part answers: `N` of its `Content-ID: <response-item-N>`.
fn item_of(content_id: &str) -> Option<usize> {
    let id = content_id.trim().strip_prefix('<')?.strip_suffix('>')?;
    let n = id.strip_prefix("response-item-")?;
    if n.is_empty() || n.len() > 6 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok()
}

/// The status of an answer's first line (`HTTP/1.1 200 OK`).
fn status_of(line: &str) -> Option<u16> {
    let mut words = line.split_whitespace();
    if !words.next()?.starts_with("HTTP/") {
        return None;
    }
    let code = words.next()?;
    if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    code.parse().ok().filter(|s| (100..=599).contains(s))
}

/// One part of a batch answer: the request it answers (its number) and the answer itself (its
/// body all that follows its head in the part). `None` for a part that isn't one.
pub(super) fn answer_of(part: &[u8]) -> Option<(usize, Response)> {
    let (head, rest) = split_head(part);
    let n = lines(head).iter().filter_map(|l| field(l)).find(|(k, _)| k.eq_ignore_ascii_case("Content-ID")).and_then(|(_, v)| item_of(&v))?;
    let (inner, body) = split_head(rest);
    let inner = lines(inner);
    let status = status_of(inner.first()?)?;
    let headers = inner.iter().skip(1).filter_map(|l| field(l)).collect();
    Some((n, Response { status, headers, body: body.to_vec() }))
}
