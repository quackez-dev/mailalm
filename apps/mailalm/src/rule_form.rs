//! The rule editor's form (C5): what the user types, turned into a [`Rule`] and checked where it
//! is to run before it is sent to the account's worker. Pure: the page is `ui/rules.rs`.
//!
//! - A rule runs on the account's server when the provider keeps rules (Outlook's inbox rules,
//!   Gmail's filters), else in MailALM ([`default_place`]).
//! - Forwarding is only for server rules, and only once the user confirmed it: the editor asks,
//!   with what it means, before the rule is saved ([`RuleForm::needs_forward_confirmation`]).
//!   The confirmation holds for that account and those addresses only: another address, or
//!   another account, asks again.
//! - No action runs a program: the model has none.

use mailalm_model::rules::{Action, Condition, Host, Rule, Where};
use mailalm_model::{AccountId, Provider, Summary};

use crate::i18n::{tr, trf};

/// What a condition looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CondKind {
    From,
    To,
    Subject,
    Body,
    Words,
    HasAttachment,
}

impl CondKind {
    pub const ALL: [CondKind; 6] = [CondKind::From, CondKind::To, CondKind::Subject, CondKind::Body, CondKind::Words, CondKind::HasAttachment];

    pub fn label(self) -> &'static str {
        match self {
            CondKind::From => tr("From contains"),
            CondKind::To => tr("To or Cc contains"),
            CondKind::Subject => tr("Subject contains"),
            CondKind::Body => tr("Text contains"),
            CondKind::Words => tr("Subject or text contains"),
            CondKind::HasAttachment => tr("Has an attachment"),
        }
    }
}

/// What an action does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActKind {
    MoveTo,
    MarkRead,
    Flag,
    Category,
    Delete,
    Forward,
}

impl ActKind {
    pub const ALL: [ActKind; 6] = [ActKind::MoveTo, ActKind::MarkRead, ActKind::Flag, ActKind::Category, ActKind::Delete, ActKind::Forward];

    pub fn label(self) -> &'static str {
        match self {
            ActKind::MoveTo => tr("Move to the folder"),
            ActKind::MarkRead => tr("Mark as read"),
            ActKind::Flag => tr("Flag the message"),
            ActKind::Category => tr("Add the category (Gmail: label)"),
            ActKind::Delete => tr("Move to the Trash"),
            ActKind::Forward => tr("Forward to"),
        }
    }
}

/// One condition as typed: words separated by commas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CondRow {
    pub kind: CondKind,
    pub words: String,
}

/// One action as typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActRow {
    pub kind: ActKind,
    pub value: String,
}

/// The editor's form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleForm {
    /// Empty for a new rule.
    pub id: String,
    pub name: String,
    pub place: Where,
    pub enabled: bool,
    pub stop: bool,
    pub conditions: Vec<CondRow>,
    pub actions: Vec<ActRow>,
    /// The forwarding the user confirmed (asked by the editor), if any.
    pub forward_confirmed: Option<ForwardConsent>,
}

/// A forwarding the user confirmed: from this account, to exactly these addresses (lower case,
/// sorted). A rule changed since asks again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardConsent {
    account: AccountId,
    to: Vec<String>,
}

/// Where a new rule of an account runs: on its server when the provider keeps rules.
pub fn default_place(provider: Provider) -> Where {
    if host_of(provider).is_some() { Where::Server } else { Where::Local }
}

/// Who keeps an account's server rules, if anyone MailALM can reach.
pub fn host_of(provider: Provider) -> Option<Host> {
    match provider {
        Provider::Outlook => Some(Host::Outlook),
        Provider::Gmail => Some(Host::Gmail),
        Provider::Imap(_) => None,
    }
}

/// Where a rule runs, as the list says it.
pub fn place_text(place: Where, provider: Provider) -> &'static str {
    match (place, provider) {
        (Where::Local, _) => tr("In MailALM, on new mail in the Inbox, while MailALM runs"),
        (Where::Server, Provider::Outlook) => tr("On Outlook.com's server (an inbox rule), even when MailALM is closed"),
        (Where::Server, Provider::Gmail) => tr("On Gmail's server (a filter), even when MailALM is closed"),
        (Where::Server, Provider::Imap(_)) => tr("On the server"),
    }
}

/// Comma-separated words, trimmed, empty ones left out.
fn words(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

impl RuleForm {
    /// A new rule for an account of this provider: one empty condition, one empty move.
    pub fn new(provider: Provider) -> RuleForm {
        RuleForm {
            id: String::new(),
            name: String::new(),
            place: default_place(provider),
            enabled: true,
            stop: false,
            conditions: vec![CondRow { kind: CondKind::From, words: String::new() }],
            actions: vec![ActRow { kind: ActKind::MoveTo, value: String::new() }],
            forward_confirmed: None,
        }
    }

    /// A new rule for the messages of this one's sender ("Move ▾ → Create a rule from this
    /// message"): the folder to move them to is left for the user to choose.
    pub fn from_message(provider: Provider, s: &Summary) -> RuleForm {
        let who = if s.from.address.trim().is_empty() { s.from.name.trim() } else { s.from.address.trim() };
        let name = mailalm_model::pim::clean_line(&format!("Messages from {}", s.from.display()), mailalm_model::rules::MAX_TEXT);
        RuleForm { name, conditions: vec![CondRow { kind: CondKind::From, words: who.to_owned() }], ..RuleForm::new(provider) }
    }

    /// A rule of the list, to change it (one made elsewhere that MailALM can't show isn't).
    pub fn from_rule(r: &Rule) -> RuleForm {
        let conditions = r
            .conditions
            .iter()
            .map(|c| {
                let kind = match c {
                    Condition::From(_) => CondKind::From,
                    Condition::To(_) => CondKind::To,
                    Condition::Subject(_) => CondKind::Subject,
                    Condition::Body(_) => CondKind::Body,
                    Condition::Words(_) => CondKind::Words,
                    Condition::HasAttachment => CondKind::HasAttachment,
                };
                CondRow { kind, words: c.words().join(", ") }
            })
            .collect();
        let actions = r
            .actions
            .iter()
            .map(|a| match a {
                Action::MoveTo(p) => ActRow { kind: ActKind::MoveTo, value: p.clone() },
                Action::MarkRead => ActRow { kind: ActKind::MarkRead, value: String::new() },
                Action::Flag => ActRow { kind: ActKind::Flag, value: String::new() },
                Action::Category(c) => ActRow { kind: ActKind::Category, value: c.clone() },
                Action::Delete => ActRow { kind: ActKind::Delete, value: String::new() },
                Action::Forward(to) => ActRow { kind: ActKind::Forward, value: to.join(", ") },
            })
            .collect();
        RuleForm {
            id: r.id.clone(),
            name: r.name.clone(),
            place: r.place,
            enabled: r.enabled,
            stop: r.stop,
            conditions,
            actions,
            // A forwarding read back is confirmed again before it is saved.
            forward_confirmed: None,
        }
    }

    /// The rule forwards mail.
    pub fn forwards(&self) -> bool {
        self.actions.iter().any(|a| a.kind == ActKind::Forward)
    }

    /// The addresses the rule forwards to, in lower case, sorted, each once.
    fn forward_targets(&self) -> Vec<String> {
        let mut to: Vec<String> = self.actions.iter().filter(|a| a.kind == ActKind::Forward).flat_map(|a| words(&a.value)).map(|w| w.to_lowercase()).collect();
        to.sort();
        to.dedup();
        to
    }

    /// The editor must ask the user to confirm the forwarding before the rule is saved from
    /// `account`: it forwards, and what was confirmed (if anything) was for another account or
    /// other addresses.
    pub fn needs_forward_confirmation(&self, account: AccountId) -> bool {
        self.forwards() && self.forward_confirmed.as_ref().is_none_or(|c| c.account != account || c.to != self.forward_targets())
    }

    /// The user confirmed the forwarding, as it is now, from `account`.
    pub fn confirm_forward(&mut self, account: AccountId) {
        self.forward_confirmed = Some(ForwardConsent { account, to: self.forward_targets() });
    }

    /// The confirmation is asked again at the next save (the save failed).
    pub fn forget_forward_confirmation(&mut self) {
        self.forward_confirmed = None;
    }

    /// The rule as typed, without checking it (and without the forwarding's confirmation, which
    /// [`RuleForm::build`] gives).
    pub fn rule(&self) -> Rule {
        let conditions = self
            .conditions
            .iter()
            .map(|c| {
                let w = words(&c.words);
                match c.kind {
                    CondKind::From => Condition::From(w),
                    CondKind::To => Condition::To(w),
                    CondKind::Subject => Condition::Subject(w),
                    CondKind::Body => Condition::Body(w),
                    CondKind::Words => Condition::Words(w),
                    CondKind::HasAttachment => Condition::HasAttachment,
                }
            })
            .collect();
        let actions = self
            .actions
            .iter()
            .map(|a| match a.kind {
                ActKind::MoveTo => Action::MoveTo(a.value.trim().to_owned()),
                ActKind::MarkRead => Action::MarkRead,
                ActKind::Flag => Action::Flag,
                ActKind::Category => Action::Category(a.value.trim().to_owned()),
                ActKind::Delete => Action::Delete,
                ActKind::Forward => Action::Forward(words(&a.value)),
            })
            .collect();
        Rule {
            id: self.id.clone(),
            name: self.name.trim().to_owned(),
            place: self.place,
            enabled: self.enabled,
            conditions,
            actions,
            stop: self.stop,
            forward_confirmed: false,
            unsupported: Vec::new(),
        }
    }

    /// The rule, checked for where it runs on `account`, of this provider; else why not, as the
    /// user reads it.
    pub fn build(&self, account: AccountId, provider: Provider) -> Result<Rule, String> {
        let host = match self.place {
            Where::Local => Host::Local,
            Where::Server => host_of(provider).ok_or(tr("This account's server keeps no rules MailALM can reach: make it a MailALM rule."))?,
        };
        if self.forwards() && self.place == Where::Local {
            return Err(tr("MailALM's own rules never forward mail: forwarding is only for a rule on the server.").to_owned());
        }
        if self.needs_forward_confirmation(account) {
            return Err(tr("Forwarding sends your mail to another address: confirm it first.").to_owned());
        }
        let mut rule = self.rule();
        rule.forward_confirmed = self.forwards();
        rule.check(host)?;
        Ok(rule)
    }
}

/// What the user typed to block (Settings, Junk and rules): an address, or `@domain` for a whole
/// domain, trimmed and in lower case; `None` when it is neither.
pub fn blocked_entry(text: &str) -> Option<String> {
    let typed = text.trim().to_lowercase();
    if let Some(domain) = typed.strip_prefix('@') {
        let ok = domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && !domain.contains("..")
            && domain.len() <= 253
            && domain.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-');
        return ok.then_some(typed);
    }
    mailalm_model::pim::address_ok(&typed).then_some(typed)
}

/// The rule that blocks a sender on an account whose server keeps no list of blocked senders
/// MailALM can change (Outlook.com, IMAP): the sender's messages go to the Junk folder (`junk`,
/// its path). On the server when the provider keeps rules (an Outlook inbox rule), else run by
/// MailALM. `entry` comes from [`blocked_entry`].
pub fn block_rule(entry: &str, junk: &str, provider: Provider) -> Rule {
    let name = mailalm_model::pim::clean_line(&trf!("Blocked sender: {sender}", sender = entry), mailalm_model::rules::MAX_TEXT);
    Rule::new(&name, default_place(provider), vec![Condition::From(vec![entry.to_owned()])], vec![Action::MoveTo(junk.to_owned())])
}

/// The sender a rule blocks, when it is one as [`block_rule`] makes them: one sender, moved to
/// the Junk folder (`junk`), nothing else.
pub fn blocked_by<'a>(rule: &'a Rule, junk: &str) -> Option<&'a str> {
    match (rule.conditions.as_slice(), rule.actions.as_slice()) {
        ([Condition::From(words)], [Action::MoveTo(to)]) if to == junk && words.len() == 1 && !rule.read_only() => words.first().map(String::as_str),
        _ => None,
    }
}

/// The rule turned on or off, as it would be saved; `None` when its host can't keep that: a Gmail
/// filter (Gmail can't turn one off), a rule made elsewhere, or a forwarding read from the server
/// (which MailALM only saves with the confirmation it asks when a rule is made).
pub fn toggled(rule: &Rule, provider: Provider) -> Option<Rule> {
    let host = match rule.place {
        Where::Local => Host::Local,
        Where::Server => host_of(provider)?,
    };
    let mut r = rule.clone();
    r.enabled = !r.enabled;
    r.check(host).ok()?;
    Some(r)
}

#[cfg(test)]
mod tests {
    use mailalm_model::{ImapPreset, Person};

    use super::*;

    const IMAP: Provider = Provider::Imap(ImapPreset::Videotron);
    const A: AccountId = AccountId(1);

    fn news(provider: Provider) -> RuleForm {
        RuleForm {
            name: "News".into(),
            conditions: vec![CondRow { kind: CondKind::From, words: "news@shop.example".into() }],
            actions: vec![ActRow { kind: ActKind::MoveTo, value: " News ".into() }, ActRow { kind: ActKind::MarkRead, value: String::new() }],
            ..RuleForm::new(provider)
        }
    }

    #[test]
    fn rules_run_on_the_server_when_the_provider_keeps_them() {
        assert_eq!(RuleForm::new(Provider::Outlook).place, Where::Server);
        assert_eq!(RuleForm::new(Provider::Gmail).place, Where::Server);
        assert_eq!(RuleForm::new(IMAP).place, Where::Local);
        let r = news(IMAP).build(A, IMAP).expect("a local rule");
        assert_eq!(r.actions.first(), Some(&Action::MoveTo("News".into())));
        assert!(news(Provider::Outlook).build(A, Provider::Outlook).is_ok());
        let server_on_imap = RuleForm { place: Where::Server, ..news(IMAP) };
        assert!(server_on_imap.build(A, IMAP).is_err());
    }

    #[test]
    fn the_editor_refuses_what_the_host_cant_keep() {
        assert!(RuleForm { name: " ".into(), ..news(Provider::Outlook) }.build(A, Provider::Outlook).is_err(), "Outlook needs a name");
        assert!(RuleForm { name: String::new(), ..news(Provider::Gmail) }.build(A, Provider::Gmail).is_ok(), "a Gmail filter has none");
        assert!(RuleForm { conditions: vec![], ..news(IMAP) }.build(A, IMAP).is_err(), "no condition");
        let empty_words = RuleForm { conditions: vec![CondRow { kind: CondKind::Subject, words: " , ".into() }], ..news(IMAP) };
        assert!(empty_words.build(A, IMAP).is_err());
        let two = RuleForm { conditions: vec![CondRow { kind: CondKind::From, words: "a@x.example, b@x.example".into() }], ..news(Provider::Gmail) };
        assert!(two.build(A, Provider::Gmail).is_err(), "Gmail: one word per condition");
        assert!(two.build(A, Provider::Outlook).is_ok());
        let flag = RuleForm { actions: vec![ActRow { kind: ActKind::Flag, value: String::new() }], ..news(Provider::Outlook) };
        assert!(flag.build(A, Provider::Outlook).is_err(), "Outlook's rules don't flag");
        let category = RuleForm { actions: vec![ActRow { kind: ActKind::Category, value: "Red".into() }], ..news(IMAP) };
        assert!(category.build(A, IMAP).is_err(), "MailALM's rules set no category");
        let no_folder = RuleForm { actions: vec![ActRow { kind: ActKind::MoveTo, value: "  ".into() }], ..news(IMAP) };
        assert!(no_folder.build(A, IMAP).is_err());
    }

    #[test]
    fn forwarding_needs_a_server_rule_and_a_confirmation() {
        let fwd = RuleForm { actions: vec![ActRow { kind: ActKind::Forward, value: "me@elsewhere.example".into() }], ..news(Provider::Outlook) };
        assert!(fwd.needs_forward_confirmation(A));
        assert!(fwd.build(A, Provider::Outlook).is_err());
        let mut confirmed = fwd.clone();
        confirmed.confirm_forward(A);
        assert!(!confirmed.needs_forward_confirmation(A));
        let rule = confirmed.build(A, Provider::Outlook).expect("confirmed");
        assert!(rule.forward_confirmed);
        assert_eq!(rule.actions, vec![Action::Forward(vec!["me@elsewhere.example".into()])]);
        assert!(RuleForm { place: Where::Local, ..confirmed.clone() }.build(A, Provider::Outlook).is_err(), "never locally");
        let bad = RuleForm { actions: vec![ActRow { kind: ActKind::Forward, value: "not an address".into() }], ..confirmed };
        assert!(bad.build(A, Provider::Outlook).is_err());
    }

    /// A confirmation holds for the account and the addresses it was given for: another address,
    /// one more, or another account asks again; the same addresses written otherwise don't.
    #[test]
    fn a_forwarding_confirmed_is_asked_again_when_it_changes() {
        let to = |value: &str| RuleForm { actions: vec![ActRow { kind: ActKind::Forward, value: value.into() }], ..news(Provider::Outlook) };
        let mut form = to("me@elsewhere.example, Pal@home.example");
        form.confirm_forward(A);
        assert!(form.build(A, Provider::Outlook).is_ok_and(|r| r.forward_confirmed));
        assert!(form.needs_forward_confirmation(AccountId(2)), "another account");
        assert!(form.build(AccountId(2), Provider::Outlook).is_err());
        let same = RuleForm { forward_confirmed: form.forward_confirmed.clone(), ..to(" pal@home.example,me@elsewhere.example ") };
        assert!(!same.needs_forward_confirmation(A), "the same addresses");
        let other = RuleForm { forward_confirmed: form.forward_confirmed.clone(), ..to("thief@evil.example") };
        assert!(other.needs_forward_confirmation(A), "another address");
        let more = RuleForm { forward_confirmed: form.forward_confirmed.clone(), ..to("me@elsewhere.example, pal@home.example, thief@evil.example") };
        assert!(more.needs_forward_confirmation(A), "one more address");
        form.forget_forward_confirmation();
        assert!(form.needs_forward_confirmation(A), "after a failed save");
        // A rule without forwarding needs nothing, and isn't marked confirmed.
        assert!(!news(Provider::Outlook).needs_forward_confirmation(A));
        assert!(news(Provider::Outlook).build(A, Provider::Outlook).is_ok_and(|r| !r.forward_confirmed));
    }

    #[test]
    fn a_rule_comes_back_as_it_was_typed_and_from_a_message() {
        let form = news(Provider::Outlook);
        let rule = form.build(A, Provider::Outlook).expect("rule");
        let again = RuleForm::from_rule(&rule);
        assert_eq!(again.rule(), rule);
        let s = Summary { from: Person { name: "Shop News".into(), address: "news@shop.example".into() }, ..Summary::default() };
        let from = RuleForm::from_message(Provider::Gmail, &s);
        assert_eq!(from.name, "Messages from Shop News");
        assert_eq!(from.conditions, vec![CondRow { kind: CondKind::From, words: "news@shop.example".into() }]);
        assert_eq!(from.place, Where::Server);
        assert!(from.build(A, Provider::Gmail).is_err(), "the folder is still to choose");
    }

    #[test]
    fn what_is_typed_to_block_is_an_address_or_a_domain() {
        assert_eq!(blocked_entry("  Deals@Promo.Example "), Some("deals@promo.example".into()));
        assert_eq!(blocked_entry("@Cheap-Meds.example"), Some("@cheap-meds.example".into()));
        assert_eq!(blocked_entry("@vidéotron.ca"), Some("@vidéotron.ca".into()));
        for bad in ["", "deals", "@", "@example", "@.example.com", "@example.com.", "@exa mple.com", "@a..b", "a@b@c.com", "@x/y.com"] {
            assert_eq!(blocked_entry(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_blocked_sender_is_a_rule_to_junk_that_is_recognized() {
        let outlook = block_rule("deals@promo.example", "Junk Email", Provider::Outlook);
        assert_eq!(outlook.place, Where::Server);
        assert!(outlook.check(Host::Outlook).is_ok(), "{:?}", outlook.check(Host::Outlook));
        assert_eq!(blocked_by(&outlook, "Junk Email"), Some("deals@promo.example"));
        assert_eq!(blocked_by(&outlook, "Archive"), None, "another folder");
        let imap = block_rule("@cheap.example", "Junk", IMAP);
        assert_eq!(imap.place, Where::Local);
        assert!(imap.check(Host::Local).is_ok());
        assert_eq!(blocked_by(&imap, "Junk"), Some("@cheap.example"));
        let more = Rule { actions: vec![Action::MoveTo("Junk".into()), Action::MarkRead], ..imap.clone() };
        assert_eq!(blocked_by(&more, "Junk"), None, "it does more than block");
        let elsewhere = Rule { unsupported: vec!["exceptions".into()], ..imap };
        assert_eq!(blocked_by(&elsewhere, "Junk"), None, "made elsewhere");
    }

    #[test]
    fn a_rule_turns_off_and_on_where_its_host_allows_it() {
        let outlook = news(Provider::Outlook).build(A, Provider::Outlook).expect("rule");
        let off = toggled(&outlook, Provider::Outlook).expect("Outlook turns rules off");
        assert!(!off.enabled);
        assert!(toggled(&off, Provider::Outlook).is_some_and(|r| r.enabled));
        let local = news(IMAP).build(A, IMAP).expect("rule");
        assert!(toggled(&local, IMAP).is_some_and(|r| !r.enabled));
        let gmail = RuleForm { name: String::new(), ..news(Provider::Gmail) }.build(A, Provider::Gmail).expect("filter");
        assert!(toggled(&gmail, Provider::Gmail).is_none(), "a Gmail filter can't be turned off");
        let read_only = Rule { unsupported: vec!["exceptions".into()], ..outlook.clone() };
        assert!(toggled(&read_only, Provider::Outlook).is_none());
        let forward = Rule { actions: vec![Action::Forward(vec!["me@elsewhere.example".into()])], forward_confirmed: false, ..outlook };
        assert!(toggled(&forward, Provider::Outlook).is_none(), "a forwarding read from the server");
    }
}
