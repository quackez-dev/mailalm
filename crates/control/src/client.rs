// Adapted from WordCraft (https://github.com/storytold/wordcraft), commit ca7f262a597c75da4a157b730c68aa2db8d12734, crates/mcp/src/backend.rs (Remote: the key looked up from the app's file, only a peer at 127.0.0.1, an unknown outcome never sent again). MIT OR Apache-2.0.
// Changed: always 127.0.0.1 at the port from MailALM's control file (no address to give, no environment key, no lazy connection kept); a new connection and a fresh read of the file for every call; the key never sent: MailALM proves it holds it before the request goes, and the request carries the client's proof; nothing is ever sent twice; MailALM's request and answer format, with the MCP client's name; errors say what to do when MailALM is not running or its MCP access is off.

//! The client side, for `mailalm-mcp`: one call, one connection to `127.0.0.1` at the port in
//! MailALM's control file, with its key (read again for every call, so a restart of MailALM,
//! which writes a new key, needs nothing). The key never travels: the client says hello with a
//! nonce, checks MailALM's proof, and only then sends its request, with its own proof
//! ([`crate::key`]).

use std::fmt;
use std::io::{BufReader, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;

use crate::catalog::Tool;
use crate::key::{self, ControlError, Nonce, Side};
use crate::server::{QUEUE_WAIT, RUN_WAIT, peer_allowed};
use crate::wire::{Answer, ClientHello, Line, MAX_ANSWER_LINE, MAX_HELLO_LINE, PROTOCOL, RequestOut, ServerHello, ToolError, read_line};

/// Time to connect to MailALM.
const CONNECT_WAIT: Duration = Duration::from_secs(2);
/// Time for MailALM's hello (its own threads answer it at once).
const HELLO_WAIT: Duration = Duration::from_secs(10);
/// Time to wait for an answer: MailALM's own limits, with some room.
const ANSWER_WAIT: Duration = Duration::from_secs(QUEUE_WAIT.as_secs() + RUN_WAIT.as_secs() + 30);

/// What to tell the agent when MailALM cannot be reached.
const NOT_RUNNING: &str = "MailALM is not running, or its MCP access is turned off (MailALM settings, MCP). Start MailALM and turn it on, then try again";

/// Why a call failed.
#[derive(Debug)]
pub enum ClientError {
    /// MailALM is not running, or its MCP access is off: no control file, nothing listening, or
    /// what listens cannot prove it holds the key. Nothing was sent.
    NotRunning(String),
    /// The control file is damaged. Nothing was done.
    BadFiles(String),
    /// MailALM answered with an error (wrong arguments, hidden account, declined…).
    Tool(ToolError),
    /// The connection broke after the request was sent: a change may have been made.
    OutcomeUnknown(String),
    /// MailALM's answer could not be read.
    BadAnswer(String),
    /// The call was given up through its [`Cancel`] (the agent cancelled it): MailALM withdrew it
    /// unless it was already doing it.
    Cancelled,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::NotRunning(why) => write!(f, "{NOT_RUNNING} ({why})"),
            ClientError::BadFiles(why) => write!(f, "MailALM's MCP file is damaged ({why}); turning MCP access off and on again in MailALM writes it anew"),
            ClientError::Tool(e) => write!(f, "{e}"),
            ClientError::OutcomeUnknown(why) => write!(f, "outcome unknown: {why}; it may have been done, check in MailALM before trying again"),
            ClientError::BadAnswer(why) => write!(f, "MailALM's answer could not be read: {why}"),
            ClientError::Cancelled => write!(f, "cancelled: MailALM withdrew the call, unless it had already started doing it"),
        }
    }
}

impl std::error::Error for ClientError {}

/// Gives up a call from another thread: its connection is closed, and MailALM withdraws the
/// request (closes its confirmation dialog) unless it is already doing it. Clones share one
/// state; a handle cancelled before the call starts stops it before it connects.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<Mutex<CancelState>>);

#[derive(Debug, Default)]
struct CancelState {
    cancelled: bool,
    /// The connection of the call under way.
    stream: Option<TcpStream>,
}

impl Cancel {
    fn state(&self) -> MutexGuard<'_, CancelState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Give up the call: close its connection (it stops waiting at once).
    pub fn cancel(&self) {
        let mut state = self.state();
        state.cancelled = true;
        if let Some(stream) = state.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.state().cancelled
    }

    /// The call's connection, for [`Cancel::cancel`] to close; false if it was cancelled already.
    fn attach(&self, stream: &TcpStream) -> bool {
        let mut state = self.state();
        if state.cancelled {
            return false;
        }
        state.stream = stream.try_clone().ok();
        true
    }

    fn detach(&self) {
        self.state().stream = None;
    }
}

/// Reaches the running MailALM.
#[derive(Debug)]
pub struct Client {
    dir: PathBuf,
    next_id: u64,
    /// The MCP client's name, sent with every request for MailALM's confirmations.
    name: String,
}

impl Client {
    /// A client for the MailALM whose files are in `dir`.
    pub fn new(dir: PathBuf) -> Client {
        Client { dir, next_id: 1, name: String::new() }
    }

    /// The name the MCP client gave itself (`clientInfo` of `initialize`): MailALM shows it in its
    /// confirmations ([`crate::wire::client_name`] cleans it).
    pub fn set_name(&mut self, name: &str) {
        self.name = crate::wire::client_name(name);
    }

    /// A client for the MailALM of this user (`%LOCALAPPDATA%\MailALM`).
    pub fn from_profile() -> Result<Client, ControlError> {
        key::profile_dir().map(Client::new).ok_or(ControlError::NoProfileDir)
    }

    /// Call `tool` with `args` and return its answer. Never sent twice.
    pub fn call(&mut self, tool: Tool, args: &Value) -> Result<Value, ClientError> {
        self.call_cancellable(tool, args, &Cancel::default())
    }

    /// [`Client::call`], which another thread can give up through `cancel`.
    pub fn call_cancellable(&mut self, tool: Tool, args: &Value, cancel: &Cancel) -> Result<Value, ClientError> {
        let result = self.exchange(tool, args, cancel);
        cancel.detach();
        match result {
            Err(_) if cancel.is_cancelled() => Err(ClientError::Cancelled),
            result => result,
        }
    }

    fn exchange(&mut self, tool: Tool, args: &Value, cancel: &Cancel) -> Result<Value, ClientError> {
        if cancel.is_cancelled() {
            return Err(ClientError::Cancelled);
        }
        let files = |e: ControlError| if e.is_missing_file() { ClientError::NotRunning(e.to_string()) } else { ClientError::BadFiles(e.to_string()) };
        let (port, key) = key::read_channel(&self.dir).map_err(files)?;
        let at = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
        let stream = TcpStream::connect_timeout(&at, CONNECT_WAIT).map_err(|e| ClientError::NotRunning(format!("127.0.0.1:{port}: {e}")))?;
        // MailALM listens on 127.0.0.1 only.
        match stream.peer_addr() {
            Ok(peer) if peer_allowed(peer) => {}
            _ => return Err(ClientError::NotRunning(format!("127.0.0.1:{port} did not answer from 127.0.0.1"))),
        }
        if !cancel.attach(&stream) {
            return Err(ClientError::Cancelled);
        }
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(HELLO_WAIT));
        let _ = stream.set_write_timeout(Some(CONNECT_WAIT));
        let mut out = &stream;
        let mut reader = BufReader::new(&stream);

        // The handshake: our nonce, then MailALM's nonce and its proof. Until it is checked, only
        // our nonce has gone out: whatever listens on a port left in a stale file learns nothing.
        let client = Nonce::generate().map_err(|e| ClientError::NotRunning(e.to_string()))?;
        let mut hello = serde_json::to_string(&ClientHello { hello: PROTOCOL.into(), nonce: client.to_hex() })
            .map_err(|e| ClientError::BadAnswer(format!("the hello could not be encoded: {e}")))?;
        hello.push('\n');
        out.write_all(hello.as_bytes()).and_then(|()| out.flush()).map_err(|e| ClientError::NotRunning(format!("127.0.0.1:{port}: {e}")))?;
        let server = match read_line(&mut reader, MAX_HELLO_LINE) {
            Ok(Line::Text(t)) => match serde_json::from_str::<ServerHello>(&t) {
                Ok(h) => Nonce::parse(&h.nonce).filter(|n| key.verify(Side::Server, &client, n, &h.proof)),
                // MailALM refused the hello: its error.
                Err(_) => match serde_json::from_str::<Answer>(&t) {
                    Ok(a) => return Err(a.into_result().err().map_or_else(|| ClientError::BadAnswer("not a hello".into()), ClientError::Tool)),
                    Err(_) => None,
                },
            },
            Ok(_) => None,
            Err(e) => return Err(ClientError::NotRunning(format!("127.0.0.1:{port} did not say hello: {e}"))),
        };
        let Some(server) = server else {
            return Err(ClientError::NotRunning(format!(
                "127.0.0.1:{port} could not prove it is the MailALM that wrote the control file (one left by a MailALM that stopped?); nothing was sent"
            )));
        };
        let _ = stream.set_read_timeout(Some(ANSWER_WAIT));

        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        let proof = key.proof(Side::Client, &client, &server);
        let request = RequestOut { proof: &proof, id, tool: tool.name(), args, client: &self.name };
        let mut line = serde_json::to_string(&request).map_err(|e| ClientError::BadAnswer(format!("the request could not be encoded: {e}")))?;
        line.push('\n');

        let lost = |what: String| {
            if tool.is_read_only() { ClientError::NotRunning(format!("{what}; nothing was changed")) } else { ClientError::OutcomeUnknown(what) }
        };
        out.write_all(line.as_bytes()).and_then(|()| out.flush()).map_err(|e| lost(format!("the request could not be sent: {e}")))?;
        let text = match read_line(&mut reader, MAX_ANSWER_LINE) {
            Ok(Line::Text(t)) => t,
            Ok(Line::Eof) => return Err(lost("MailALM closed the connection without answering".into())),
            Ok(Line::TooLong) => return Err(ClientError::BadAnswer(format!("longer than {MAX_ANSWER_LINE} bytes"))),
            Ok(Line::NotUtf8) => return Err(ClientError::BadAnswer("not UTF-8".into())),
            Err(e) => return Err(lost(format!("no answer: {e}"))),
        };
        let answer: Answer = serde_json::from_str(&text).map_err(|e| ClientError::BadAnswer(e.to_string()))?;
        if answer.id != id && answer.id != 0 {
            return Err(ClientError::BadAnswer(format!("an answer to request {} instead of {id}", answer.id)));
        }
        answer.into_result().map_err(ClientError::Tool)
    }
}
