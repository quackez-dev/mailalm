//! What an agent's request waiting for the user will do, in MailALM's own words (PLAN.md,
//! section 11; McpConfirm mockup): every reference the agent gave is looked up once, when its
//! dialog first shows (MCP-2). The messages to delete as a table (account, sender, subject,
//! folder, date), the first [`ROWS_SHOWN`] of them; the invitation answered (its title, time,
//! organizer, and the answer in words); the rule changed, before and after side by side, with a
//! warning when it would catch every message; the message sent, with the subject and sender of
//! the one it answers; the address blocked. The title names the MCP client by the name it gives
//! itself, else "An agent".
//!
//! Also the two guards of the dialog (MCP-4): one request at a time, the others counted
//! ([`more_waiting`]), and Approve held for [`APPROVE_DELAY`] after each request shows
//! ([`Gate`]), so a click meant for the request before cannot approve the next one unread.

use std::collections::{BTreeMap, HashMap};

use mailalm_control::Call;
use mailalm_control::types::{self as ct, InvitationResponse, RuleChange};
use mailalm_model::rules::{self as mr, LOCAL_PREFIX, Where};
use mailalm_model::{Account, AccountId, Rgb, Summary};

use crate::agenda::AccountPim;
use crate::i18n::{tr, trf};
use crate::mcp::{MailSource, rule_of, tool_title};

/// The messages shown in a request's table; the others are counted.
pub const ROWS_SHOWN: usize = 50;
/// Seconds Approve stays off after a request shows.
pub const APPROVE_DELAY: f64 = 1.0;

/// An account as a request names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// "Work (me@example.com)", or "account 3" for one MailALM no longer has.
    pub label: String,
    pub color: Option<Rgb>,
}

/// A message of a request, from the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub account: Tag,
    /// The sender's name (its address when it has none), and its address.
    pub from: String,
    pub address: String,
    pub subject: String,
    pub folder: String,
    pub date: String,
    /// Found in MailALM's cache; else only its folder and number are known.
    pub known: bool,
}

/// How a value is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Strong,
    Ok,
    Warn,
    Danger,
}

/// One line of a request: what (`label`), and its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub label: &'static str,
    pub value: String,
    pub tone: Tone,
    /// An account's colour, before the value.
    pub color: Option<Rgb>,
}

impl Field {
    fn new(label: &'static str, value: impl Into<String>, tone: Tone) -> Field {
        Field { label, value: value.into(), tone, color: None }
    }

    fn account(tag: Tag) -> Field {
        Field { label: tr("Account"), value: tag.label, tone: Tone::Plain, color: tag.color }
    }
}

/// One side of a rule change: the rule's lines, or a note instead (a new rule, a rule MailALM
/// does not know, a rule deleted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Side {
    pub lines: Vec<String>,
    pub note: bool,
}

impl Side {
    fn note(text: &str) -> Side {
        Side { lines: vec![text.to_owned()], note: true }
    }
}

/// A rule change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleView {
    pub name: String,
    pub account: Tag,
    pub before: Side,
    pub after: Side,
    /// The rule as changed would catch every message.
    pub every_message: bool,
    /// The account's rules are not listed yet: the view is made again once they are.
    pub waits_for_rules: bool,
}

/// What a request shows between its lead and its buttons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    /// The messages it acts on: the first [`ROWS_SHOWN`], how many more, and how many of those
    /// shown are not in the cache.
    Messages { rows: Vec<Row>, more: usize, unknown: usize },
    Fields(Vec<Field>),
    Rule(RuleView),
    /// A triage, which the dialog lists line by line itself.
    Triage,
    /// Words only (a tool that never waits for the user).
    Text(String),
}

/// A request waiting for the user, as its dialog shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub title: String,
    /// What follows from it, under the title; may be empty.
    pub lead: String,
    pub body: Body,
    /// The text of a message to send.
    pub text: Option<String>,
    /// The Approve button's words.
    pub approve: String,
}

/// What a view is made from.
pub struct Sources<'a> {
    pub accounts: &'a [Account],
    pub mail: &'a dyn MailSource,
    pub pim: &'a BTreeMap<AccountId, AccountPim>,
    /// The rules of the account a rule change is for, once listed.
    pub rules: Option<&'a [mr::Rule]>,
    /// A message's date as the list shows it.
    pub date: fn(i64) -> String,
    /// An event's time as the calendar shows it.
    pub span: fn(i64, i64, bool) -> String,
}

/// Who asks: the MCP client's name as it gives it, else "An agent".
pub fn who(client: &str) -> String {
    if client.trim().is_empty() { tr("An agent").to_owned() } else { client.to_owned() }
}

/// The chip of the requests waiting behind the one shown; `None` when there are none.
pub fn more_waiting(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some(tr("1 more request waiting").to_owned()),
        n => Some(trf!("{count} more requests waiting", count = n)),
    }
}

/// Approve's delay: it works [`APPROVE_DELAY`] seconds after the request shown first showed, and
/// the delay starts again with each new request.
#[derive(Debug, Default)]
pub struct Gate {
    /// The request shown (its number) and when it first showed.
    shown: Option<(u64, f64)>,
}

impl Gate {
    /// Request `serial` is on screen at `now` (seconds, egui's clock): the seconds left before
    /// Approve works, zero once it does.
    pub fn wait(&mut self, serial: u64, now: f64) -> f64 {
        match self.shown {
            Some((s, since)) if s == serial => (APPROVE_DELAY - (now - since)).max(0.0),
            _ => {
                self.shown = Some((serial, now));
                APPROVE_DELAY
            }
        }
    }
}

fn tag(s: &Sources<'_>, account: u32) -> Tag {
    match s.accounts.iter().find(|a| a.id.0 == account) {
        Some(a) => Tag { label: format!("{} ({})", a.name, a.address), color: Some(a.color) },
        None => Tag { label: trf!("account {id}", id = account), color: None },
    }
}

/// "Name <address>", or the address alone.
fn person(name: &str, address: &str) -> String {
    if name.trim().is_empty() { address.to_owned() } else { format!("{name} <{address}>") }
}

fn subject_of(subject: &str) -> String {
    if subject.is_empty() { tr("(no subject)").to_owned() } else { subject.to_owned() }
}

fn quoted(text: &str) -> String {
    trf!("“{text}”", text = text)
}

/// The first letter in capitals (the rules page's texts start in lower case).
fn capital(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The messages of a request, each folder's index read once.
fn messages(list: &[ct::MessageRef], s: &Sources<'_>) -> Body {
    let mut indexes: HashMap<(u32, String), Vec<Summary>> = HashMap::new();
    let mut rows = Vec::new();
    for m in list.iter().take(ROWS_SHOWN) {
        let index = indexes.entry((m.account, m.folder.clone())).or_insert_with(|| s.mail.summaries(AccountId(m.account), &m.folder));
        let row = match index.iter().find(|x| x.uid == m.uid) {
            Some(x) => Row {
                account: tag(s, m.account),
                from: x.from.display().to_owned(),
                address: x.from.address.clone(),
                subject: subject_of(&x.subject),
                folder: m.folder.clone(),
                date: (s.date)(x.date),
                known: true,
            },
            None => Row {
                account: tag(s, m.account),
                from: tr("Not in MailALM's cache").to_owned(),
                address: String::new(),
                subject: trf!("message {uid}", uid = m.uid),
                folder: m.folder.clone(),
                date: String::new(),
                known: false,
            },
        };
        rows.push(row);
    }
    let unknown = rows.iter().filter(|r| !r.known).count();
    Body::Messages { rows, more: list.len().saturating_sub(ROWS_SHOWN), unknown }
}

/// A rule's lines: each condition, its actions, whether the later rules still run.
fn side_of(r: &mr::Rule) -> Side {
    use mr::{Action, Condition};
    fn words(w: &[String]) -> String {
        w.iter().map(|x| quoted(x)).collect::<Vec<_>>().join(", ")
    }
    let mut lines: Vec<String> = if r.conditions.is_empty() {
        vec![tr("every message").to_owned()]
    } else {
        r.conditions
            .iter()
            .map(|c| match c {
                Condition::From(w) => trf!("from {words}", words = words(w)),
                Condition::To(w) => trf!("to {words}", words = words(w)),
                Condition::Subject(w) => trf!("subject has {words}", words = words(w)),
                Condition::Body(w) => trf!("text has {words}", words = words(w)),
                Condition::Words(w) => trf!("subject or text has {words}", words = words(w)),
                Condition::HasAttachment => tr("has an attachment").to_owned(),
            })
            .collect()
    };
    let actions: Vec<String> = r
        .actions
        .iter()
        .map(|a| match a {
            Action::MoveTo(folder) => trf!("move to {folder}", folder = quoted(folder)),
            Action::MarkRead => tr("mark as read").to_owned(),
            Action::Flag => tr("flag").to_owned(),
            Action::Category(c) => trf!("category {category}", category = quoted(c)),
            Action::Delete => tr("move to the Trash").to_owned(),
            Action::Forward(to) => trf!("forward to {addresses}", addresses = to.join(", ")),
        })
        .collect();
    if !actions.is_empty() {
        lines.push(actions.join(", "));
    }
    if r.stop {
        lines.push(tr("Then stop: the rules after it don't run on these messages").to_owned());
    }
    Side { lines: lines.iter().map(|l| capital(l)).collect(), note: false }
}

/// Whether a rule would catch every message: each of its conditions has a word every message
/// holds (nothing but spaces; for a sender or a recipient, nothing but `@`, `.` or `*`). A rule
/// without conditions catches everything too.
pub fn matches_every_message(r: &mr::Rule) -> bool {
    use mr::Condition;
    fn blank(w: &str) -> bool {
        w.trim().chars().all(|c| c == '*')
    }
    fn any_address(w: &str) -> bool {
        w.trim().chars().all(|c| matches!(c, '@' | '.' | '*'))
    }
    r.conditions.iter().all(|c| match c {
        Condition::From(w) | Condition::To(w) => w.iter().any(|x| any_address(x)),
        Condition::Subject(w) | Condition::Body(w) | Condition::Words(w) => w.iter().any(|x| blank(x)),
        Condition::HasAttachment => false,
    })
}

/// A rule change: the rule before (from the account's rules, once listed) and after.
fn rule_view(c: &ct::ChangeRule, s: &Sources<'_>) -> Option<RuleView> {
    let provider = s.accounts.iter().find(|a| a.id.0 == c.account)?.provider;
    let id = match &c.change {
        RuleChange::Create { .. } => None,
        RuleChange::Update { id, .. } | RuleChange::Delete { id } => Some(id.as_str()),
    };
    let known = id.and_then(|id| s.rules.and_then(|list| list.iter().find(|r| r.id == id)));
    let (before, waits_for_rules) = match (id, known) {
        (None, _) => (Side::note(tr("None: this is a new rule.")), false),
        (Some(_), Some(r)) => (side_of(r), false),
        (Some(_), None) if s.rules.is_none() => (Side::note(tr("MailALM is reading this account's rules…")), true),
        (Some(_), None) => (Side::note(tr("MailALM doesn't know this rule: it may have been deleted.")), false),
    };
    let (mut after, every_message, new_name) = match &c.change {
        RuleChange::Create { rule } => {
            let place = if crate::rule_form::host_of(provider).is_some() { Where::Server } else { Where::Local };
            let r = rule_of(rule, "", place, provider);
            (side_of(&r), matches_every_message(&r), Some(rule.name.clone()))
        }
        RuleChange::Update { id, rule } => {
            let place = known.map_or_else(|| if id.starts_with(LOCAL_PREFIX) { Where::Local } else { Where::Server }, |k| k.place);
            let r = rule_of(rule, id, place, provider);
            (side_of(&r), matches_every_message(&r), Some(rule.name.clone()))
        }
        RuleChange::Delete { .. } => (Side::note(tr("Deleted: the rule no longer runs.")), false, None),
    };
    let old_name = known.map(mr::Rule::title);
    if let (Some(old), Some(new)) = (&old_name, &new_name)
        && old != new
    {
        after.lines.insert(0, trf!("Renamed {name}", name = quoted(new)));
    }
    let name = old_name.or(new_name).unwrap_or_default();
    Some(RuleView { name, account: tag(s, c.account), before, after, every_message, waits_for_rules })
}

/// An invitation answered: the event (its occurrence, if one is named), the account, the answer.
fn invitation_fields(i: &ct::AnswerInvitation, s: &Sources<'_>) -> Vec<Field> {
    let events = s.pim.get(&AccountId(i.account)).map(|d| d.events.as_slice()).unwrap_or_default();
    let exact = events.iter().find(|e| e.uid == i.event_uid && e.recurrence_id == i.occurrence);
    let series = events.iter().find(|e| e.uid == i.event_uid && e.recurrence_id.is_none());
    let mut fields = Vec::new();
    let found = match (exact, series, i.occurrence) {
        (Some(e), _, _) => Some((e, (s.span)(e.start, e.end, e.all_day))),
        (None, Some(e), Some(o)) => Some((e, (s.span)(o, o.saturating_add(e.end.saturating_sub(e.start)), e.all_day))),
        _ => None,
    };
    match found {
        Some((e, when)) => {
            let title = if e.title.trim().is_empty() { tr("(no title)").to_owned() } else { e.title.clone() };
            fields.push(Field::new(tr("Event"), title, Tone::Strong));
            fields.push(Field::new(tr("When"), when, Tone::Plain));
            if let Some(o) = &e.organizer {
                fields.push(Field::new(tr("Organizer"), person(&o.name, &o.email), Tone::Plain));
            }
            if i.occurrence.is_some() {
                fields.push(Field::new(tr("Applies to"), tr("This occurrence only"), Tone::Plain));
            } else if e.recurrence.is_some() {
                fields.push(Field::new(tr("Applies to"), tr("The whole series"), Tone::Warn));
            }
        }
        None => fields.push(Field::new(tr("Event"), trf!("Not in MailALM's calendars ({uid})", uid = i.event_uid), Tone::Warn)),
    }
    fields.push(Field::account(tag(s, i.account)));
    let (answer, tone) = match (i.response, i.notify_organizer) {
        (InvitationResponse::Accept, true) => (tr("Accept, the organizer is told"), Tone::Ok),
        (InvitationResponse::Accept, false) => (tr("Accept, without telling the organizer"), Tone::Ok),
        (InvitationResponse::Tentative, true) => (tr("Tentatively accept, the organizer is told"), Tone::Warn),
        (InvitationResponse::Tentative, false) => (tr("Tentatively accept, without telling the organizer"), Tone::Warn),
        (InvitationResponse::Decline, true) => (tr("Decline, the organizer is told"), Tone::Danger),
        (InvitationResponse::Decline, false) => (tr("Decline, without telling the organizer"), Tone::Danger),
    };
    fields.push(Field::new(tr("Answer"), answer, tone));
    if !i.comment.trim().is_empty() {
        fields.push(Field::new(tr("Note to the organizer"), i.comment.clone(), Tone::Plain));
    }
    fields
}

/// A message to send: from which account, to whom, its subject, the message it answers.
fn send_fields(d: &ct::MessageDraft, s: &Sources<'_>) -> Vec<Field> {
    let mut fields = vec![Field::account(tag(s, d.account)), Field::new(tr("To"), d.to.join(", "), Tone::Strong)];
    if !d.cc.is_empty() {
        fields.push(Field::new(tr("Cc"), d.cc.join(", "), Tone::Strong));
    }
    if !d.bcc.is_empty() {
        fields.push(Field::new(tr("Bcc"), d.bcc.join(", "), Tone::Strong));
    }
    fields.push(Field::new(tr("Subject"), subject_of(&d.subject), Tone::Plain));
    if let Some(m) = &d.in_reply_to {
        let answered = s.mail.summaries(AccountId(m.account), &m.folder).into_iter().find(|x| x.uid == m.uid);
        let value = match answered {
            Some(x) => trf!(
                "{subject} from {sender}, {date}",
                subject = quoted(&subject_of(&x.subject)),
                sender = person(&x.from.name, &x.from.address),
                date = (s.date)(x.date)
            ),
            None => trf!("A message of {folder} not in MailALM's cache", folder = quoted(&m.folder)),
        };
        fields.push(Field::new(tr("In reply to"), value, Tone::Plain));
    }
    fields
}

/// What `call`, asked by the MCP client named `client`, will do, from MailALM's own data.
pub fn view(call: &Call, client: &str, s: &Sources<'_>) -> View {
    let who = who(client);
    let plain = |title: String, lead: &str, body: Body, approve: &str| View { title, lead: lead.to_owned(), body, text: None, approve: approve.to_owned() };
    match call {
        Call::DeleteMessages(m) => {
            let n = m.messages.len();
            let (title, lead) = if n == 1 {
                (trf!("{who} asks to delete 1 message", who = who), tr("It goes to the account's Trash, where you can restore it."))
            } else {
                (trf!("{who} asks to delete {count} messages", who = who, count = n), tr("They go to the account's Trash, where you can restore them."))
            };
            plain(title, lead, messages(&m.messages, s), tr("Approve and delete"))
        }
        Call::SendMessage(ct::SendMessage(d)) => {
            let title = if d.in_reply_to.is_some() { trf!("{who} asks to send a reply", who = who) } else { trf!("{who} asks to send a message", who = who) };
            View {
                text: Some(d.body.clone()),
                ..plain(title, tr("MailALM sends exactly this, in plain text, once you approve."), Body::Fields(send_fields(d, s)), tr("Approve and send"))
            }
        }
        Call::BlockSender(b) => {
            let fields = vec![Field::new(tr("Address"), b.address.clone(), Tone::Strong), Field::account(tag(s, b.account))];
            plain(
                trf!("{who} asks to block a sender", who = who),
                tr("A Gmail filter will send every message from this address to Spam, now and later."),
                Body::Fields(fields),
                tr("Approve and block"),
            )
        }
        Call::AnswerInvitation(i) => plain(trf!("{who} asks to answer an invitation", who = who), "", Body::Fields(invitation_fields(i, s)), tr("Approve")),
        Call::ChangeRule(c) => {
            let title = match &c.change {
                RuleChange::Create { .. } => trf!("{who} asks to create a rule", who = who),
                RuleChange::Update { .. } => trf!("{who} asks to change a rule", who = who),
                RuleChange::Delete { .. } => trf!("{who} asks to delete a rule", who = who),
            };
            let body = rule_view(c, s).map_or_else(|| Body::Text(call.describe()), Body::Rule);
            plain(title, "", body, tr("Approve"))
        }
        Call::ProposeTriage(_) => plain(
            trf!("{who} proposes a triage", who = who),
            tr("Tick the lines to apply. Nothing is done until you choose; the subjects and senders below come from the messages, the reasons from the agent."),
            Body::Triage,
            "",
        ),
        other => plain(trf!("{who} asks: {tool}", who = who, tool = tool_title(other.tool())), "", Body::Text(other.describe()), tr("Approve")),
    }
}

#[cfg(test)]
mod tests {
    use mailalm_control::Tool;
    use mailalm_model::pim::{Attendee, Event as CalendarEvent};
    use mailalm_model::{Flags, Folder, Person, Provider};
    use serde_json::json;

    use super::*;

    #[derive(Clone, Default)]
    struct FakeMail(HashMap<(u32, String), Vec<Summary>>);

    impl MailSource for FakeMail {
        fn folders(&self, _: AccountId) -> Vec<Folder> {
            Vec::new()
        }
        fn summaries(&self, account: AccountId, folder: &str) -> Vec<Summary> {
            self.0.get(&(account.0, folder.to_owned())).cloned().unwrap_or_default()
        }
        fn message(&self, _: AccountId, _: &str, _: u32) -> Option<Vec<u8>> {
            None
        }
        fn text(&self, _: AccountId, _: &str, _: u32) -> Option<String> {
            None
        }
        fn detached(&self) -> Box<dyn MailSource + Send> {
            Box::new(self.clone())
        }
    }

    fn account(id: u32, provider: Provider) -> Account {
        Account {
            id: AccountId(id),
            name: format!("Account {id}"),
            address: format!("me{id}@example.com"),
            provider,
            color: Rgb(1, 2, 3),
            username: String::new(),
            imap: None,
            smtp: None,
        }
    }

    fn msg(uid: u32, name: &str, from: &str, subject: &str) -> Summary {
        Summary { uid, from: Person { name: name.into(), address: from.into() }, subject: subject.into(), date: 100 + i64::from(uid), flags: Flags::default(), ..Summary::default() }
    }

    struct World {
        accounts: Vec<Account>,
        mail: FakeMail,
        pim: BTreeMap<AccountId, AccountPim>,
        rules: Option<Vec<mr::Rule>>,
    }

    fn world() -> World {
        let mut mail = FakeMail::default();
        mail.0.insert((1, "INBOX".into()), vec![msg(1, "Sam Okafor", "sam@client.example", "Contract draft v3"), msg(2, "", "news@shop.example", "")]);
        let series = CalendarEvent {
            uid: "plan@x".into(),
            title: "Quarterly planning".into(),
            start: 1_000,
            end: 4_600,
            organizer: Some(Attendee::new("ana@client.example", "Ana Lima")),
            attendees: vec![Attendee::new("me1@example.com", "")],
            ..CalendarEvent::default()
        };
        let mut pim = BTreeMap::new();
        pim.insert(AccountId(1), AccountPim { events: vec![series], ..AccountPim::default() });
        World { accounts: vec![account(1, Provider::Outlook), account(2, Provider::Gmail)], mail, pim, rules: None }
    }

    fn view_of(w: &World, tool: Tool, args: serde_json::Value, client: &str) -> View {
        let call = Call::parse(tool, args).unwrap();
        let s = Sources { accounts: &w.accounts, mail: &w.mail, pim: &w.pim, rules: w.rules.as_deref(), date: |t| format!("day {t}"), span: |a, b, _| format!("{a}..{b}") };
        view(&call, client, &s)
    }

    fn fields(v: &View) -> Vec<(&'static str, String)> {
        match &v.body {
            Body::Fields(f) => f.iter().map(|f| (f.label, f.value.clone())).collect(),
            other => panic!("not fields: {other:?}"),
        }
    }

    #[test]
    fn a_deletion_lists_each_message_from_the_cache() {
        let w = world();
        let list = json!({"messages": [{"account": 1, "folder": "INBOX", "uid": 1}, {"account": 1, "folder": "INBOX", "uid": 2}, {"account": 1, "folder": "Archive", "uid": 7}]});
        let v = view_of(&w, Tool::DeleteMessages, list, "Claude Desktop");
        assert_eq!(v.title, "Claude Desktop asks to delete 3 messages");
        assert_eq!(v.approve, "Approve and delete");
        let Body::Messages { rows, more, unknown } = &v.body else { panic!("{:?}", v.body) };
        assert_eq!((rows.len(), *more, *unknown), (3, 0, 1));
        assert_eq!((rows[0].from.as_str(), rows[0].subject.as_str(), rows[0].date.as_str()), ("Sam Okafor", "Contract draft v3", "day 101"));
        assert_eq!((rows[1].from.as_str(), rows[1].subject.as_str()), ("news@shop.example", "(no subject)"));
        assert_eq!(rows[0].account, Tag { label: "Account 1 (me1@example.com)".into(), color: Some(Rgb(1, 2, 3)) });
        assert!(!rows[2].known);
        assert_eq!((rows[2].folder.as_str(), rows[2].subject.as_str()), ("Archive", "message 7"));
    }

    #[test]
    fn many_messages_show_the_first_ones_and_a_count() {
        let w = world();
        let list: Vec<_> = (0..120).map(|uid| json!({"account": 1, "folder": "INBOX", "uid": uid + 1})).collect();
        let v = view_of(&w, Tool::DeleteMessages, json!({ "messages": list }), "");
        assert_eq!(v.title, "An agent asks to delete 120 messages");
        let Body::Messages { rows, more, unknown } = &v.body else { panic!("{:?}", v.body) };
        assert_eq!((rows.len(), *more, *unknown), (ROWS_SHOWN, 70, ROWS_SHOWN - 2));
    }

    #[test]
    fn an_invitation_names_the_event_and_the_answer_in_words() {
        let w = world();
        let v = view_of(&w, Tool::AnswerInvitation, json!({"account": 1, "event_uid": "plan@x", "response": "decline"}), "");
        assert_eq!(v.title, "An agent asks to answer an invitation");
        let f = fields(&v);
        assert_eq!(f[0], ("Event", "Quarterly planning".to_owned()));
        assert_eq!(f[1], ("When", "1000..4600".to_owned()));
        assert_eq!(f[2], ("Organizer", "Ana Lima <ana@client.example>".to_owned()));
        assert_eq!(f[3], ("Account", "Account 1 (me1@example.com)".to_owned()));
        assert_eq!(f[4], ("Answer", "Decline, the organizer is told".to_owned()));
        let quiet = view_of(&w, Tool::AnswerInvitation, json!({"account": 1, "event_uid": "plan@x", "response": "accept", "notify_organizer": false, "occurrence": 90_000, "comment": "See you"}), "");
        let f = fields(&quiet);
        assert!(f.contains(&("When", "90000..93600".to_owned())));
        assert!(f.contains(&("Applies to", "This occurrence only".to_owned())));
        assert!(f.contains(&("Answer", "Accept, without telling the organizer".to_owned())));
        assert!(f.contains(&("Note to the organizer", "See you".to_owned())));
        let missing = view_of(&w, Tool::AnswerInvitation, json!({"account": 1, "event_uid": "gone@x", "response": "accept"}), "");
        assert_eq!(fields(&missing)[0], ("Event", "Not in MailALM's calendars (gone@x)".to_owned()));
    }

    #[test]
    fn a_reply_names_the_message_it_answers() {
        let w = world();
        let args = json!({"account": 1, "to": ["sam@client.example"], "subject": "Re: Contract", "body": "Fine.", "in_reply_to": {"account": 1, "folder": "INBOX", "uid": 1}});
        let v = view_of(&w, Tool::SendMessage, args, "");
        assert_eq!(v.title, "An agent asks to send a reply");
        assert_eq!(v.text.as_deref(), Some("Fine."));
        let f = fields(&v);
        assert_eq!(f[1], ("To", "sam@client.example".to_owned()));
        assert_eq!(f.last().cloned(), Some(("In reply to", "“Contract draft v3” from Sam Okafor <sam@client.example>, day 101".to_owned())));
        let block = view_of(&w, Tool::BlockSender, json!({"account": 2, "address": "spam@bad.example"}), "");
        assert_eq!(fields(&block), vec![("Address", "spam@bad.example".to_owned()), ("Account", "Account 2 (me2@example.com)".to_owned())]);
    }

    fn rule(conditions: serde_json::Value) -> serde_json::Value {
        json!({"name": "Invoices", "conditions": conditions, "actions": [{"kind": "move_to", "folder": "Invoices"}, {"kind": "mark_read"}]})
    }

    #[test]
    fn a_rule_change_shows_before_and_after_and_warns_when_it_catches_everything() {
        let mut w = world();
        let change = json!({"account": 1, "change": {"operation": "update", "id": "r1", "rule": rule(json!([{"field": "from", "contains": " @ "}]))}});
        // The rules not listed yet: the view says so, and is made again once they are.
        let v = view_of(&w, Tool::ChangeRule, change.clone(), "");
        let Body::Rule(r) = &v.body else { panic!("{:?}", v.body) };
        assert!(r.waits_for_rules && r.before.note && r.every_message);
        let old = mr::Rule {
            id: "r1".into(),
            ..mr::Rule::new("Invoices", Where::Server, vec![mr::Condition::From(vec!["billing@supplier.example".into()])], vec![mr::Action::MoveTo("Invoices".into())])
        };
        w.rules = Some(vec![old]);
        let v = view_of(&w, Tool::ChangeRule, change, "");
        assert_eq!(v.title, "An agent asks to change a rule");
        let Body::Rule(r) = &v.body else { panic!("{:?}", v.body) };
        assert_eq!(r.name, "Invoices");
        assert!(!r.waits_for_rules && !r.before.note && r.every_message);
        assert_eq!(r.before.lines, vec!["From “billing@supplier.example”".to_owned(), "Move to “Invoices”".to_owned()]);
        assert_eq!(r.after.lines, vec!["From “@”".to_owned(), "Move to “Invoices”, mark as read".to_owned()]);
        let narrow = json!({"account": 1, "change": {"operation": "create", "rule": rule(json!([{"field": "from", "contains": "billing@supplier.example"}]))}});
        let Body::Rule(r) = view_of(&w, Tool::ChangeRule, narrow, "").body else { panic!() };
        assert!(!r.every_message && r.before.note);
        let gone = json!({"account": 1, "change": {"operation": "delete", "id": "r9"}});
        let v = view_of(&w, Tool::ChangeRule, gone, "");
        assert_eq!(v.title, "An agent asks to delete a rule");
        let Body::Rule(r) = &v.body else { panic!() };
        assert_eq!(r.before.lines, vec!["MailALM doesn't know this rule: it may have been deleted.".to_owned()]);
        assert!(r.after.note && !r.every_message);
    }

    #[test]
    fn what_catches_every_message() {
        let with = |c: Vec<mr::Condition>| mr::Rule::new("r", Where::Local, c, vec![mr::Action::Flag]);
        assert!(matches_every_message(&with(vec![])));
        assert!(matches_every_message(&with(vec![mr::Condition::To(vec![".".into()])])));
        assert!(matches_every_message(&with(vec![mr::Condition::From(vec!["x@y.example".into(), "@".into()])])));
        assert!(matches_every_message(&with(vec![mr::Condition::Subject(vec!["*".into()])])));
        assert!(!matches_every_message(&with(vec![mr::Condition::Subject(vec!["@".into()])])));
        assert!(!matches_every_message(&with(vec![mr::Condition::From(vec!["@".into()]), mr::Condition::HasAttachment])));
    }

    #[test]
    fn one_request_at_a_time_and_approve_after_a_second() {
        assert_eq!(more_waiting(0), None);
        assert_eq!(more_waiting(1).as_deref(), Some("1 more request waiting"));
        assert_eq!(more_waiting(2).as_deref(), Some("2 more requests waiting"));
        let mut gate = Gate::default();
        assert!((gate.wait(1, 10.0) - APPROVE_DELAY).abs() < 1e-9);
        assert!(gate.wait(1, 10.4) > 0.0);
        assert!(gate.wait(1, 11.0).abs() < 1e-9);
        // The next request shown: its own delay, from when it shows.
        assert!((gate.wait(2, 11.05) - APPROVE_DELAY).abs() < 1e-9);
        assert!(gate.wait(2, 11.5) > 0.0);
        assert!(gate.wait(2, 12.1).abs() < 1e-9);
        assert_eq!(who(" "), "An agent");
    }
}
