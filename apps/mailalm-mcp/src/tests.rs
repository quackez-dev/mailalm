use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mailalm_control::types::EXTERNAL_NOTICE;
use mailalm_control::{Cancel, ClientError, ErrorCode, Tool, ToolError};
use serde_json::{Value, json};

use crate::rpc::{PROTOCOL_VERSION, Server};
use crate::tools::Forward;

type Seen = Arc<Mutex<Vec<(Tool, Value)>>>;

/// A stand-in for MailALM: records the calls, answers with `reply`.
struct Fake {
    seen: Seen,
    reply: fn(Tool) -> Result<Value, ClientError>,
}

impl Forward for Fake {
    fn forward(&mut self, tool: Tool, args: &Value, _: &Cancel) -> Result<Value, ClientError> {
        self.seen.lock().unwrap().push((tool, args.clone()));
        (self.reply)(tool)
    }
}

/// A stand-in for MailALM that holds every call until it is cancelled (a confirmation the user
/// has not answered yet), and says when one has started.
struct Holds {
    started: Sender<Value>,
    cancelled: Arc<AtomicUsize>,
}

impl Forward for Holds {
    fn forward(&mut self, _: Tool, args: &Value, cancel: &Cancel) -> Result<Value, ClientError> {
        let _ = self.started.send(args.clone());
        let t0 = Instant::now();
        while !cancel.is_cancelled() {
            if t0.elapsed() > Duration::from_secs(10) {
                return Ok(json!({"summary": "never cancelled"}));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.cancelled.fetch_add(1, Ordering::SeqCst);
        Err(ClientError::Cancelled)
    }
}

fn holding() -> (Server, Receiver<Value>, Arc<AtomicUsize>) {
    let (started, calls) = channel();
    let cancelled = Arc::new(AtomicUsize::new(0));
    (Server::new(Box::new(Holds { started, cancelled: cancelled.clone() })), calls, cancelled)
}

fn send_line(id: u64, body: &str) -> String {
    let args = json!({"account": 1, "to": ["a@b.example"], "subject": "s", "body": body});
    format!("{}\n", json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "send_message", "arguments": args}}))
}

fn server(reply: fn(Tool) -> Result<Value, ClientError>) -> (Server, Seen) {
    let seen = Seen::default();
    (Server::new(Box::new(Fake { seen: seen.clone(), reply })), seen)
}

fn echo(tool: Tool) -> Result<Value, ClientError> {
    Ok(json!({"external_content": {"notice": EXTERNAL_NOTICE, "data": []}, "tool": tool.name()}))
}

fn ask(s: &mut Server, msg: Value) -> Value {
    serde_json::from_str(&s.handle_line(&msg.to_string()).unwrap()).unwrap()
}

fn call(s: &mut Server, name: &str, arguments: Value) -> Value {
    ask(s, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}))
}

#[test]
fn initialize_negotiates_the_version() {
    let (mut s, _) = server(echo);
    let r = ask(&mut s, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}}}));
    assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(r["result"]["serverInfo"]["name"], "mailalm");
    assert!(r["result"]["capabilities"]["tools"].is_object());
    assert!(r["result"]["instructions"].as_str().unwrap().contains("untrusted"));
    let r = ask(&mut s, json!({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {"protocolVersion": "1999-01-01"}}));
    assert_eq!((r["id"].clone(), r["result"]["protocolVersion"].clone()), (json!("a"), json!(PROTOCOL_VERSION)));
    let r = ask(&mut s, json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}));
    assert_eq!(r["result"], json!({}));
}

/// A stand-in for MailALM that keeps the name the client gave itself.
struct Named(Arc<Mutex<Vec<String>>>);

impl Forward for Named {
    fn forward(&mut self, tool: Tool, _: &Value, _: &Cancel) -> Result<Value, ClientError> {
        echo(tool)
    }

    fn client_named(&mut self, name: &str) {
        self.0.lock().unwrap().push(name.to_owned());
    }
}

#[test]
fn initialize_hands_the_client_name_to_mailalm() {
    let names = Arc::new(Mutex::new(Vec::new()));
    let mut s = Server::new(Box::new(Named(names.clone())));
    let init = |info: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": PROTOCOL_VERSION, "clientInfo": info}});
    ask(&mut s, init(json!({"name": "claude-ai", "title": "Claude Desktop", "version": "1"})));
    ask(&mut s, init(json!({"name": "some-client", "version": "1"})));
    ask(&mut s, init(json!({"name": " ", "title": ""})));
    assert_eq!(*names.lock().unwrap(), vec!["Claude Desktop".to_owned(), "some-client".to_owned()]);
}

#[test]
fn notifications_and_responses_get_no_answer() {
    let (mut s, seen) = server(echo);
    for msg in [
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}),
        json!({"jsonrpc": "2.0", "method": "tools/call", "params": {"name": "list_accounts"}}),
        json!({"jsonrpc": "2.0", "id": 9, "result": {}}),
    ] {
        assert_eq!(s.handle_line(&msg.to_string()), None, "{msg}");
    }
    assert_eq!(s.handle_line("   "), None);
    assert!(seen.lock().unwrap().is_empty(), "a notification never runs a tool");
}

#[test]
fn malformed_messages_get_json_rpc_errors() {
    let (mut s, _) = server(echo);
    let r: Value = serde_json::from_str(&s.handle_line("{nope").unwrap()).unwrap();
    assert_eq!((r["id"].clone(), r["error"]["code"].clone()), (Value::Null, json!(-32700)));
    assert_eq!(ask(&mut s, json!([]))["error"]["code"], -32600);
    assert_eq!(ask(&mut s, json!(3))["error"]["code"], -32600);
    assert_eq!(ask(&mut s, json!({"jsonrpc": "2.0", "id": {"x": 1}, "method": "ping"}))["error"]["code"], -32600);
    assert_eq!(ask(&mut s, json!({"jsonrpc": "2.0", "id": 4}))["error"]["code"], -32600);
    assert_eq!(ask(&mut s, json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"}))["error"]["code"], -32601);
    let r = ask(&mut s, json!([{"jsonrpc": "2.0", "id": 6, "method": "ping"}, {"jsonrpc": "2.0", "method": "notifications/initialized"}]));
    assert_eq!(r, json!([{"jsonrpc": "2.0", "id": 6, "result": {}}]));
}

#[test]
fn tools_list_is_the_catalog() {
    let (mut s, _) = server(echo);
    let r = ask(&mut s, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let tools = r["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), Tool::ALL.len());
    for (t, entry) in Tool::ALL.iter().zip(tools) {
        assert_eq!(entry["name"], t.name());
        assert_eq!(entry["inputSchema"]["type"], "object");
        assert_eq!(entry["annotations"]["readOnlyHint"], t.is_read_only());
    }
    let send = tools.iter().find(|t| t["name"] == "send_message").unwrap();
    assert_eq!((send["annotations"]["readOnlyHint"].clone(), send["annotations"]["destructiveHint"].clone()), (json!(false), json!(true)));
    assert!(send["description"].as_str().unwrap().contains("confirms"));
}

#[test]
fn a_call_is_forwarded_and_mail_content_is_marked() {
    let (mut s, seen) = server(echo);
    let r = call(&mut s, "search", json!({"query": "invoice"}));
    assert_eq!(r["result"]["isError"], false);
    let content = r["result"]["content"].as_array().unwrap();
    assert_eq!(content[0]["text"], EXTERNAL_NOTICE, "the notice comes first");
    let body: Value = serde_json::from_str(content[1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["tool"], "search");
    assert_eq!(seen.lock().unwrap().as_slice(), &[(Tool::Search, json!({"query": "invoice"}))]);
    // A tool without mail content: just the answer. No arguments counts as {}.
    let r = call(&mut s, "list_accounts", Value::Null);
    assert_eq!(r["result"]["content"].as_array().unwrap().len(), 1);
    assert_eq!(seen.lock().unwrap().last().unwrap(), &(Tool::ListAccounts, json!({})));
}

#[test]
fn invalid_arguments_never_reach_mailalm() {
    let (mut s, seen) = server(echo);
    for (name, args) in [
        ("search", json!({})),
        ("list_folders", json!({"account": -1})),
        ("send_message", json!({"account": 1, "to": ["not an address"]})),
        ("send_message", json!({"account": 1, "to": ["a@b.ca"], "subject": "x\r\nBcc: spy@example.org"})),
        ("move_messages", json!({"messages": [], "folder": "Archive"})),
        ("change_rule", json!({"account": 1, "change": {"operation": "create", "rule": {"name": "f", "conditions": [{"field": "from", "contains": "a"}], "actions": [{"kind": "forward", "to": "x@y.ca"}]}}})),
    ] {
        let r = call(&mut s, name, args);
        assert_eq!(r["result"]["isError"], true, "{name}");
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("invalid arguments"), "{r}");
    }
    assert!(seen.lock().unwrap().is_empty());
    // An unknown tool is a JSON-RPC error.
    assert_eq!(call(&mut s, "run_program", json!({}))["error"]["code"], -32602);
}

#[test]
fn mailalm_not_running_is_said_clearly() {
    let (mut s, _) = server(|_| Err(ClientError::NotRunning("no port file".into())));
    let r = call(&mut s, "list_accounts", json!({}));
    assert_eq!(r["result"]["isError"], true);
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("MailALM is not running") && text.contains("MCP access"), "{text}");
}

#[test]
fn mailalm_errors_come_through() {
    let (mut s, _) = server(|_| Err(ClientError::Tool(ToolError::new(ErrorCode::Declined, "the user declined this in MailALM; nothing was done"))));
    let r = call(&mut s, "send_message", json!({"account": 1, "to": ["a@b.ca"], "subject": "s", "body": "b"}));
    assert_eq!(r["result"]["isError"], true);
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().starts_with("declined: the user declined"), "{r}");
    let (mut s, _) = server(|_| Err(ClientError::Tool(ToolError::new(ErrorCode::AccountHidden, "account 3 is not available to the MCP"))));
    let r = call(&mut s, "list_folders", json!({"account": 3}));
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("account_hidden"), "{r}");
}

#[test]
fn serve_answers_line_by_line() {
    let (mut s, _) = server(echo);
    let mut input = Vec::new();
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\r\n");
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n");
    input.extend_from_slice(&vec![b'x'; mailalm_control::wire::MAX_REQUEST_LINE + 5]);
    input.extend_from_slice(b"\n\xff\n");
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}");
    let mut output = Vec::new();
    s.serve(&input[..], &mut output).unwrap();
    let lines: Vec<Value> = String::from_utf8(output).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let summary: Vec<(Value, Value)> = lines.iter().map(|l| (l["id"].clone(), l["error"]["code"].clone())).collect();
    assert_eq!(summary, vec![(json!(1), Value::Null), (Value::Null, json!(-32600)), (Value::Null, json!(-32700)), (json!(2), Value::Null)]);
}

#[test]
fn a_cancelled_call_is_given_up_at_once_and_gets_no_answer() {
    let (mut s, started, cancelled) = holding();
    let (input, mut to_server) = std::io::pipe().unwrap();
    let (from_server, output) = std::io::pipe().unwrap();
    let serving = std::thread::spawn(move || s.serve(BufReader::new(input), output));
    to_server.write_all(send_line(1, "first").as_bytes()).unwrap();
    assert_eq!(started.recv_timeout(Duration::from_secs(10)).unwrap()["body"], "first");
    // The agent gives up while MailALM waits for the user.
    let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1, "reason": "stopped"}});
    to_server.write_all(format!("{cancel}\n").as_bytes()).unwrap();
    to_server.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n").unwrap();
    let mut replies = BufReader::new(from_server);
    let mut line = String::new();
    replies.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], 2, "no answer to the cancelled call: {reply}");
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
    drop(to_server);
    serving.join().unwrap().unwrap();
    let mut rest = String::new();
    replies.read_to_string(&mut rest).unwrap();
    assert!(rest.is_empty(), "{rest}");
}

#[test]
fn when_the_agent_leaves_its_calls_are_given_up() {
    let (mut s, started, cancelled) = holding();
    let (input, mut to_server) = std::io::pipe().unwrap();
    let serving = std::thread::spawn(move || {
        let mut output = Vec::new();
        let result = s.serve(BufReader::new(input), &mut output);
        (result, output)
    });
    to_server.write_all(send_line(1, "first").as_bytes()).unwrap();
    to_server.write_all(send_line(2, "second").as_bytes()).unwrap();
    assert_eq!(started.recv_timeout(Duration::from_secs(10)).unwrap()["body"], "first");
    // stdin closes: the agent has gone.
    drop(to_server);
    let (result, output) = serving.join().unwrap();
    result.unwrap();
    assert!(output.is_empty(), "{}", String::from_utf8_lossy(&output));
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
    assert!(started.try_recv().is_err(), "the second call never started");
}

#[test]
fn a_call_cancelled_before_it_starts_never_reaches_mailalm() {
    let (mut s, seen) = server(echo);
    assert!(s.hear_cancel(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": "c"}}).to_string()));
    assert!(!s.hear_cancel(&json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}).to_string()));
    let call = |id: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "list_accounts", "arguments": {}}}).to_string();
    assert_eq!(s.handle_line(&call(json!("c"))), None);
    assert!(seen.lock().unwrap().is_empty());
    // Another call goes through.
    assert!(s.handle_line(&call(json!(4))).is_some());
    assert_eq!(seen.lock().unwrap().len(), 1);
}
