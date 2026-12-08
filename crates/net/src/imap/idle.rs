// Adapted from MailCraft (https://github.com/ZIDAN44/mailcraft), commit c3510d13, crates/net/src/protocols/imap/idle.rs. MIT OR Apache-2.0.
// Changed: ends with why (a change, a waiting command, the time up), the time an absolute deadline capped at 25 minutes; the wait reads a response at a time in half-second slices, under its own small limits (lines, responses, bytes); an `EXISTS` that repeats the count known is no change; a tagged completion during the wait (the server ending IDLE by itself) is taken as the end, `BYE` as the connection closed; the read timeout is put back whatever happened.

//! IDLE (RFC 2177): waiting on the selected folder for the server to say it changed.
//!
//! The wait reads in short slices ([`SLICE`]) so that between two the caller can say a command is
//! waiting; a read that times out halfway through a line leaves the line in the buffer, framed from
//! where it stopped ([`Conn::read_waiting`](super::conn::Conn::read_waiting)).

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use imap_proto::{Response, Status};

use super::conn::{Limits, check_unknown};
use super::{Client, info};
use crate::stream::{IO_TIMEOUT, ReadTimeout};
use crate::{NetError, Result};

/// The longest one IDLE lasts. A server may end a connection quiet for 30 minutes (RFC 2177
/// asks clients to IDLE again at least every 29).
pub const MAX_IDLE: Duration = Duration::from_secs(25 * 60);

/// How long one read waits while idling: how soon a waiting command is seen.
const SLICE: Duration = Duration::from_millis(500);

/// What the wait takes in, from the server's `+` to the end: a server says little while idling
/// (a count, a flag change, an `OK Still here`). Lines of 64 KiB at most, a thousand responses,
/// 1 MiB in all, and a minute past [`MAX_IDLE`] as the last resort.
const LIMITS: Limits = Limits { bytes: 1 << 20, responses: 1_000, time: Duration::from_secs(26 * 60), line: 64 << 10 };

/// Why an IDLE ended, the connection ready for the next command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleEnd {
    /// The server said the folder changed: new mail, a message gone, flags changed.
    Changed,
    /// The caller's `wake` said a command is waiting.
    Woken,
    /// The time given ran out, or the server ended IDLE by itself, with nothing said.
    TimeUp,
}

/// How the wait ended: with `DONE` to send, or already over by the server's completion.
enum Waited {
    Ended(IdleEnd),
    Over,
}

impl<S: Read + Write + ReadTimeout> Client<S> {
    /// See [`super::ImapSession::idle`].
    pub(super) fn idle(&mut self, until: Instant, wake: &mut dyn FnMut() -> bool) -> Result<IdleEnd> {
        if !self.has("IDLE") {
            return Err(NetError::Invalid("the server does not offer IDLE".into()));
        }
        let until = Instant::now().checked_add(MAX_IDLE).map_or(until, |most| until.min(most));
        let tag = self.conn.next_tag();
        self.conn.begin();
        self.conn.send(format!("{tag} IDLE\r\n").as_bytes())?;
        // A refusal (`NO`, `BAD`) is the server's: the connection stays good, not idling.
        let mut before = Vec::new();
        self.conn.wait_continue(&tag, &mut before)?;
        let mut changed = false;
        for r in &before {
            changed |= self.heard(r);
        }

        // From here until `DONE` is answered, any error leaves the connection idling: each is
        // one that drops it (`NetError::is_fatal`).
        self.conn.stream_mut().set_read_timeout(SLICE)?;
        let usual = self.conn.set_limits(LIMITS);
        let waited = if changed { Ok(Waited::Ended(IdleEnd::Changed)) } else { self.wait_idling(&tag, until, wake) };
        self.conn.set_limits(usual);
        let restored = self.conn.stream_mut().set_read_timeout(IO_TIMEOUT);
        let waited = waited?;
        restored?;

        let end = match waited {
            Waited::Over => return Ok(IdleEnd::TimeUp),
            Waited::Ended(end) => end,
        };
        self.conn.begin();
        self.conn.send(b"DONE\r\n")?;
        let rs = self.conn.finish(&tag, Vec::new())?;
        let mut changed = end == IdleEnd::Changed;
        for r in &rs {
            changed |= self.heard(r);
        }
        Ok(if changed { IdleEnd::Changed } else { end })
    }

    /// Reads what the server says while idling, a response at a time, until it tells of a
    /// change, `wake` says yes, or `until`.
    fn wait_idling(&mut self, tag: &str, until: Instant, wake: &mut dyn FnMut() -> bool) -> Result<Waited> {
        loop {
            if wake() {
                return Ok(Waited::Ended(IdleEnd::Woken));
            }
            if Instant::now() >= until {
                return Ok(Waited::Ended(IdleEnd::TimeUp));
            }
            match self.conn.read_waiting()? {
                None => {}
                Some(Ok(Response::Done { tag: t, status, outcome })) if t.0 == tag => {
                    return match status {
                        Status::Ok => Ok(Waited::Over),
                        _ => Err(NetError::Server(info(&outcome))),
                    };
                }
                Some(Ok(Response::Data { status: Status::Bye, outcome })) => return Err(NetError::Closed(info(&outcome))),
                Some(Ok(r)) => {
                    if self.heard(&r) {
                        return Ok(Waited::Ended(IdleEnd::Changed));
                    }
                }
                Some(Err(raw)) => check_unknown(tag, &raw)?,
            }
        }
    }
}
