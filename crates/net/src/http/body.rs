// Adapted from MailCraft (https://github.com/ZIDAN44/mailcraft), commit c3510d13, crates/net/src/http/body.rs. MIT OR Apache-2.0.
// Changed: bodies go into memory only; no event-stream helpers; conflicting Content-Length fields refused; bytes after the answer reported, so the connection isn't used again; a body can be cut at its cap rather than refused (a website's home page, MailALM's own), and that connection isn't used again either.

//! An answer's body as it comes off the connection. Hostile input: the body is capped on its
//! own bytes (not on the chunk framing around them), a line of the framing is at most 1 KB, and
//! what has been read is dropped as it goes.

use std::io::Read;

use crate::{NetError, Result};

/// Most fields in a chunked answer's trailer.
const MAX_TRAILERS: usize = 64;

/// Longest line in a chunked body's framing: a size line with its extensions, a trailer field.
const MAX_LINE: usize = 1024;

/// What came with the head, then the connection.
pub(super) struct Ahead<'a, S> {
    s: &'a mut S,
    buf: Vec<u8>,
    pos: usize,
    /// A chunked body came whole but its trailer didn't ([`copy_chunks`]), or a body was cut at
    /// its cap on purpose ([`copy_body`]'s `keep_first`): where the next answer would start isn't
    /// known.
    cut: bool,
}

impl<'a, S: Read> Ahead<'a, S> {
    /// Reading on from `s`, after `buf` (what came with the head).
    pub(super) fn new(s: &'a mut S, buf: Vec<u8>) -> Ahead<'a, S> {
        Ahead { s, buf, pos: 0, cut: false }
    }

    /// Whether the body read was whole though the connection failed or ended before the answer
    /// did, or was cut at its cap with the rest left unread: no other request can go on it.
    pub(super) fn cut(&self) -> bool {
        self.cut
    }

    /// Whether bytes came after the answer: nothing asked for them, so the connection isn't to be
    /// trusted with another request.
    pub(super) fn leftover(&self) -> bool {
        self.pos < self.buf.len()
    }

    /// More bytes from the connection; false at its end.
    fn more(&mut self) -> Result<bool> {
        // What has been read goes first: at most the start of a line is left to keep.
        self.buf.drain(..self.pos.min(self.buf.len()));
        self.pos = 0;
        let mut tmp = [0u8; 16 << 10];
        let n = self.s.read(&mut tmp)?;
        self.buf.extend_from_slice(tmp.get(..n).unwrap_or_default());
        Ok(n > 0)
    }

    /// Up to `n` bytes (fewer when the connection ends first) into `out`: how many.
    fn copy(&mut self, n: u64, out: &mut Vec<u8>) -> Result<u64> {
        let mut done = 0u64;
        while done < n {
            if self.pos >= self.buf.len() && !self.more()? {
                break;
            }
            let have = self.buf.len().saturating_sub(self.pos);
            let take = usize::try_from(n - done).map_or(have, |left| left.min(have));
            out.extend_from_slice(self.buf.get(self.pos..self.pos + take).unwrap_or_default());
            self.pos += take;
            done = done.saturating_add(u64::try_from(take).unwrap_or(u64::MAX));
        }
        Ok(done)
    }

    /// A line ended by CRLF (at most 1 KB), without its end; `None` when the connection ends
    /// first.
    fn line(&mut self) -> Result<Option<&[u8]>> {
        let end = loop {
            if let Some(p) = line_end(self.buf.get(self.pos..).unwrap_or_default())? {
                break p;
            }
            if !self.more()? {
                return Ok(None);
            }
        };
        let start = self.pos;
        self.pos += end + 2;
        Ok(Some(self.buf.get(start..start + end).unwrap_or_default()))
    }
}

/// `max` bytes, in words: "640 KB", "32 MB".
fn size_text(max: u64) -> String {
    if max >= 1 << 20 { format!("{} MB", max >> 20) } else { format!("{} KB", max >> 10) }
}

/// The body of the answer with `headers`, at most `max` bytes, into `out`: by its chunks, its
/// length, or to the end of the connection. A larger body is [`NetError::TooLarge`], unless
/// `keep_first`: then its first `max` bytes are kept and the rest is left unread, which marks the
/// connection as one to send nothing more on ([`Ahead::cut`]).
pub(super) fn copy_body<S: Read>(body: &mut Ahead<'_, S>, headers: &[(String, String)], max: u64, keep_first: bool, out: &mut Vec<u8>) -> Result<u64> {
    let too_big = || NetError::TooLarge(format!("the answer is larger than {}", size_text(max)));
    let ended = || NetError::Closed("the answer ended early".into());
    if fields(headers, "Transfer-Encoding").any(|t| t.to_ascii_lowercase().contains("chunked")) {
        return copy_chunks(body, max, keep_first, out);
    }
    let mut lengths = fields(headers, "Content-Length");
    if let Some(first) = lengths.next() {
        // Two lengths that differ: which one the server meant is unknown (RFC 9112 §6.3).
        if lengths.any(|other| other != first) {
            return Err(NetError::Protocol("conflicting Content-Length".into()));
        }
        let len: u64 = first.parse().map_err(|_| NetError::Protocol("bad Content-Length".into()))?;
        if len > max {
            if !keep_first {
                return Err(too_big());
            }
            // The first `max` bytes only; the rest stays on a connection never used again.
            body.cut = true;
            return if body.copy(max, out)? == max { Ok(max) } else { Err(ended()) };
        }
        return if body.copy(len, out)? == len { Ok(len) } else { Err(ended()) };
    }
    // No length: the body runs to the end of the connection.
    let start = out.len();
    let done = body.copy(max.saturating_add(1), out)?;
    if done <= max {
        return Ok(done);
    }
    if !keep_first {
        return Err(too_big());
    }
    // The byte read past the cap goes; the rest of the body is never read.
    out.truncate(start.saturating_add(usize::try_from(max).unwrap_or(usize::MAX)));
    body.cut = true;
    Ok(max)
}

/// The values of every field called `name`.
fn fields<'a>(headers: &'a [(String, String)], name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    headers.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
}

/// The body of a chunked answer (RFC 9112 §7.1), at most `max` bytes, into `out`: how many.
/// The cap is on the body's bytes, not the framing around them; every chunk is followed by its
/// CRLF. The trailer after the last chunk is read to its end, so a connection kept open is
/// where the next answer starts. The body is whole at its last chunk: a connection that ends,
/// stalls or fails in the trailer has lost nothing of it, and is marked as one to send nothing
/// more on ([`Ahead::cut`]). A trailer that breaks the framing's own limits is still refused.
/// With `keep_first`, a body larger than `max` is cut at `max` bytes (inside the chunk that
/// crosses it), the rest left unread and the connection marked as cut.
fn copy_chunks<S: Read>(body: &mut Ahead<'_, S>, max: u64, keep_first: bool, out: &mut Vec<u8>) -> Result<u64> {
    let ended = || NetError::Closed("the answer ended early".into());
    let mut done = 0u64;
    loop {
        let size = chunk_size(body.line()?.ok_or_else(ended)?)?;
        if size == 0 {
            break;
        }
        if done.saturating_add(size) > max {
            if !keep_first {
                return Err(NetError::TooLarge(format!("the answer is larger than {}", size_text(max))));
            }
            // What is left under the cap, from this chunk; nothing after it is read.
            let left = max.saturating_sub(done);
            body.cut = true;
            return if body.copy(left, out)? == left { Ok(max) } else { Err(ended()) };
        }
        if body.copy(size, out)? < size {
            return Err(ended());
        }
        done += size;
        if !body.line()?.ok_or_else(ended)?.is_empty() {
            return Err(NetError::Protocol("bad chunk end".into()));
        }
    }
    for _ in 0..MAX_TRAILERS {
        match body.line().map(|field| field.map(<[u8]>::is_empty)) {
            Ok(Some(false)) => {}
            Ok(Some(true)) => return Ok(done),
            Err(e @ NetError::Protocol(_)) => return Err(e),
            Ok(None) | Err(_) => {
                body.cut = true;
                return Ok(done);
            }
        }
    }
    Err(NetError::Protocol("too many trailer fields".into()))
}

/// Where the CRLF ending the line `bytes` start with is: `None` while it may still come, an
/// error once the line is longer than [`MAX_LINE`].
fn line_end(bytes: &[u8]) -> Result<Option<usize>> {
    let near = bytes.get(..MAX_LINE + 2).unwrap_or(bytes);
    match near.windows(2).position(|w| w == b"\r\n") {
        Some(p) => Ok(Some(p)),
        None if near.len() < MAX_LINE + 2 => Ok(None),
        None => Err(NetError::Protocol("bad chunk size line".into())),
    }
}

/// The size a chunk's size line (without its CRLF) gives: hex digits, then any `;` extensions
/// (RFC 9112 §7.1). Nothing else is taken: no sign, no space before the digits.
pub(super) fn chunk_size(line: &[u8]) -> Result<u64> {
    let digits = line.split(|b| *b == b';').next().unwrap_or_default();
    let end = digits.iter().rposition(|b| !matches!(b, b' ' | b'\t')).map_or(0, |p| p + 1);
    let digits = digits.get(..end).unwrap_or_default();
    let size = digits.iter().try_fold(0u64, |n, b| n.checked_mul(16)?.checked_add(u64::from(char::from(*b).to_digit(16)?)));
    size.filter(|_| !digits.is_empty()).ok_or_else(|| NetError::Protocol("bad chunk size".into()))
}
