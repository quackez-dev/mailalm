//! The sender checks of a message (SPF, DKIM, DMARC), from its `Authentication-Results` header
//! (RFC 8601).
//!
//! Only the first such header is read: the one on top, added by the provider that received the
//! message. Headers further down were written before, possibly by the sender, and prove nothing.
//! The one on top is believed only when the account's own provider wrote it ([`Verifier`], R-1):
//! a provider that adds none (some IMAP providers) leaves the sender's own, if any, on top, and
//! mail imported or kept on this PC was checked by no provider of the user's. A header not
//! believed gives no result at all, neither pass nor failure ([`Trust`]).

use std::net::IpAddr;

use crate::psl;

/// The most of the header read.
const MAX_HEADER: usize = 16 << 10;
/// The deepest comment nesting followed.
const MAX_DEPTH: usize = 32;
/// The most results read from one header.
const MAX_RESULTS: usize = 64;
/// The most domains of passing DKIM signatures kept (a message rarely carries more than two or
/// three signatures).
const MAX_DKIM_DOMAINS: usize = 8;
/// The longest domain name (RFC 1035).
const MAX_DOMAIN: usize = 253;

/// Whose `Authentication-Results` header MailALM believes for an account's mail (the user's
/// decisions on R-1): the one on top, and only when the account's own provider wrote it, as told
/// by the server it names (its authserv-id, `checked_by`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verifier {
    /// A Gmail account: a header naming `mx.google.com`.
    Gmail,
    /// An Outlook account (Microsoft Graph): a header naming no server (Outlook.com writes it so),
    /// or a server in one of Microsoft's domains (`*.protection.outlook.com`…).
    Microsoft,
    /// An IMAP account: a header naming a server of the same organization (organizational domain,
    /// by the Public Suffix List) as the account's IMAP server, whose host name this is.
    Imap(String),
    /// Nobody: mail imported, or kept on this PC (no account). No header is believed.
    Nobody,
}

/// The organizational domains of Microsoft's mail servers, as a header written by Outlook may
/// name them (`*.prod.outlook.com`, `*.protection.outlook.com`…).
const MICROSOFT_DOMAINS: [&str; 3] = ["outlook.com", "office365.com", "microsoft.com"];

impl Verifier {
    /// How far a message's header on top is believed: `found`, the message has one; `checked_by`,
    /// the server it names.
    fn trust(&self, found: bool, checked_by: Option<&str>) -> Trust {
        let by = checked_by.map(|b| b.trim_end_matches('.'));
        let provider = match (self, by) {
            (Verifier::Nobody, _) => return Trust::Imported,
            (Verifier::Gmail, Some(id)) => id.eq_ignore_ascii_case("mx.google.com"),
            (Verifier::Microsoft, None) => true,
            (Verifier::Microsoft, Some(id)) => psl::organizational_domain(id).is_some_and(|d| MICROSOFT_DOMAINS.contains(&d.as_str())),
            // A server named by its address has no organization.
            (Verifier::Imap(host), Some(id)) => host.parse::<IpAddr>().is_err() && psl::same_organization(id, host),
            (Verifier::Gmail | Verifier::Imap(_), None) => false,
        };
        if found && provider { Trust::Provider } else { Trust::NotProvider }
    }
}

/// Whether a message's sender checks are believed (R-1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trust {
    /// The header on top is the account's provider's: its results count.
    Provider,
    /// The account's provider left none MailALM recognizes on top: no header at all, or one
    /// another server wrote (perhaps the sender). No result counts.
    #[default]
    NotProvider,
    /// The message was checked by no provider of the user's: mail imported, or kept on this PC.
    /// No result counts ("Not verified (imported)").
    Imported,
}

/// A check's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// `pass` (and Microsoft's `bestguesspass`).
    Pass,
    /// `fail`, `softfail`, `permerror`.
    Fail,
    /// Anything else: `neutral`, `temperror`, `policy`…
    Other,
    /// No result for this check (`none`, or not in the header).
    Missing,
}

/// One check: its outcome, and the word the header used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub verdict: Verdict,
    /// Lowercase, letters and digits only; `none` when missing.
    pub word: String,
}

impl Check {
    fn missing() -> Self {
        Check { verdict: Verdict::Missing, word: "none".to_owned() }
    }

    fn of(word: &str) -> Self {
        let word: String = word.chars().filter(char::is_ascii_alphanumeric).take(20).collect::<String>().to_ascii_lowercase();
        let verdict = match word.as_str() {
            "pass" | "bestguesspass" => Verdict::Pass,
            "fail" | "softfail" | "hardfail" | "permerror" => Verdict::Fail,
            "none" | "" => Verdict::Missing,
            _ => Verdict::Other,
        };
        if word.is_empty() { Check::missing() } else { Check { verdict, word } }
    }
}

/// The message's sender checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authentication {
    /// The message has an `Authentication-Results` header.
    pub found: bool,
    /// The server that wrote it (`mx.google.com`), when the header names it.
    pub checked_by: Option<String>,
    /// Whether the results are believed ([`Verifier`]). When they are not, every check below is
    /// missing: nothing passed, nothing failed.
    pub trust: Trust,
    pub spf: Check,
    /// The domain SPF was checked for: the domain of its `smtp.mailfrom` (the envelope sender),
    /// lowercase, when the header says. Never `smtp.helo`: the server's name says nothing of
    /// the From address.
    pub spf_domain: Option<String>,
    pub dkim: Check,
    /// The domains of the DKIM signatures that passed (`header.d`, else the domain of
    /// `header.i`), lowercase, without repeats, at most 8.
    pub dkim_domains: Vec<String>,
    pub dmarc: Check,
    /// The domain DMARC was checked for (its `header.from`), lowercase, when the header says.
    pub dmarc_domain: Option<String>,
    /// What the receiving provider did about a DMARC failure (`action=`, or `policy.dmarc=`:
    /// `quarantine`, `reject`, `none`…), when the header says.
    pub dmarc_action: Option<String>,
}

impl Default for Authentication {
    fn default() -> Self {
        Authentication {
            found: false,
            checked_by: None,
            trust: Trust::default(),
            spf: Check::missing(),
            spf_domain: None,
            dkim: Check::missing(),
            dkim_domains: Vec::new(),
            dmarc: Check::missing(),
            dmarc_domain: None,
            dmarc_action: None,
        }
    }
}

/// The reading pane's alert for a sender that fails DMARC (PLAN.md, section 10.2): the domain of
/// the From address isn't the one that sent the message, by its own published rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmarcAlert {
    /// The From address's domain, lowercase, without a final dot: the one the message claims to
    /// come from. The failure may have been reported for a parent of it (`example.com` for
    /// `news.example.com`): the parent's policy covers its subdomains, so the claim still fails.
    pub domain: String,
    /// The word the header used (`fail`…).
    pub result: String,
    /// What the provider did about it, when the header says.
    pub action: Option<String>,
    /// The server that judged it, when the header names it.
    pub checked_by: Option<String>,
}

/// Whether the reading pane shows the DMARC alert for a message from `from_address`: the
/// provider's DMARC check failed (`fail`, `permerror`…), for the From address's domain, for a
/// parent of it (relaxed alignment: see [`sender_dmarc`]), or for no domain said. A result about
/// another domain proves nothing about this sender, and gives no alert.
///
/// A failure reported for exactly the From address's domain alerts even when that domain has no
/// dot (`localhost`): an alert too many is safer than one missed. Results not believed
/// ([`Trust`]) never alert.
pub fn dmarc_alert(auth: &Authentication, from_address: &str) -> Option<DmarcAlert> {
    if auth.trust != Trust::Provider || auth.dmarc.verdict != Verdict::Fail {
        return None;
    }
    let domain = from_domain(from_address);
    if domain.is_empty() {
        return None;
    }
    if let Some(d) = auth.dmarc_domain.as_deref()
        && d.trim_end_matches('.') != domain
        && !same_or_parent(d, &domain)
    {
        return None;
    }
    Some(DmarcAlert { domain, result: auth.dmarc.word.clone(), action: auth.dmarc_action.clone(), checked_by: auth.checked_by.clone() })
}

/// What a message's sender checks say of its sender (the From address's domain).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SenderCheck {
    /// Passed for the From address's domain: DMARC passed for it (or for a parent of it, or for
    /// no domain said), or, without a DMARC verdict, SPF or DKIM passed for an aligned domain.
    Passed,
    /// Failed, for that domain: the reading pane's red alert ([`dmarc_alert`]).
    Failed,
    /// Anything else: no result, another domain's, a neutral one.
    Unknown,
    /// Not verified: the results are not believed ([`Trust`]), not being the account's
    /// provider's, or the message being kept on this PC. Nothing is known of the sender.
    NotVerified,
}

/// What the provider's sender checks say of the sender of a message from `from_address`. The
/// sender pictures look up a domain's website icon or BIMI logo only for a pass (MailALM's
/// `senders.rs`), and show nothing for a failure; the message list keeps it (`Summary::dmarc`),
/// worked out the same way when the summary is made.
///
/// - **Failed**: exactly when the reading pane shows its alert ([`dmarc_alert`]): the DMARC
///   result is a failure and its `header.from` is the From address's domain or a parent of it,
///   or no domain is said.
/// - **Passed** when the DMARC result is `pass` and its `header.from` is the From address's
///   domain or a parent of it (Gmail reports the organizational domain: `header.from=shop.example`
///   for `news@news.shop.example`), or no domain is said.
/// - **Passed** too when there is no DMARC verdict of pass or fail (missing, `none`, `neutral`,
///   `temperror`…) and an authenticated domain is aligned with the From address's domain: a
///   passing DKIM signature's domain (`header.d`, else the domain of `header.i`), or the domain
///   of `smtp.mailfrom` when SPF passed (never `smtp.helo`). That is DMARC's own pass condition,
///   checked here when the provider wrote no DMARC result (a domain without a DMARC record).
///   An ARC verdict never counts: anyone can seal an ARC claim, and the comments that carry
///   Gmail's (`arc=pass (… dmarc=pass …)`) are dropped before reading.
/// - **Unknown** otherwise: a pass for an unrelated domain, a failure for another domain,
///   nothing aligned.
/// - **NotVerified**, before anything else, when the results are not believed ([`Trust`]).
///
/// "Aligned" is DMARC's relaxed alignment (RFC 7489, section 3.1): the two domains have the same
/// organizational domain, by the Public Suffix List ([`crate::psl`]), so `mail.bbc.co.uk` aligns
/// with `bbc.co.uk` but `a.co.uk` never with `b.co.uk`, nor `shop1.myshopify.com` with
/// `shop2.myshopify.com`; a public suffix (`com`, `co.uk`) aligns with nothing. "A parent of" is
/// the From address's domain or a parent of it, in the same organization: a result reported for a
/// public suffix is about nobody's domain.
pub fn sender_dmarc(auth: &Authentication, from_address: &str) -> SenderCheck {
    if auth.trust != Trust::Provider {
        return SenderCheck::NotVerified;
    }
    if dmarc_alert(auth, from_address).is_some() {
        return SenderCheck::Failed;
    }
    let domain = from_domain(from_address);
    if domain.is_empty() {
        return SenderCheck::Unknown;
    }
    let passed = match auth.dmarc.verdict {
        Verdict::Pass => auth.dmarc_domain.as_deref().is_none_or(|d| same_or_parent(d, &domain)),
        // A failure for another domain: nothing to say of this one.
        Verdict::Fail => false,
        Verdict::Missing | Verdict::Other => {
            let spf = auth.spf.verdict == Verdict::Pass && auth.spf_domain.as_deref().is_some_and(|d| aligned(d, &domain));
            spf || auth.dkim_domains.iter().any(|d| aligned(d, &domain))
        }
    };
    if passed { SenderCheck::Passed } else { SenderCheck::Unknown }
}

/// The domain of an address (`Zoe <zoe@Example.com>`), lowercase, without a final dot; empty
/// when it has none.
fn from_domain(address: &str) -> String {
    address.trim().rsplit_once('@').map(|(_, d)| d.trim_end_matches('>').trim().trim_end_matches('.').to_ascii_lowercase()).unwrap_or_default()
}

/// Whether `parent` is `child` or a parent domain of it (`example.com` of `news.example.com`),
/// within the same organization (by the Public Suffix List): a public suffix (`com`, `co.uk`) is
/// never anyone's domain. Compared lowercase, without a final dot.
fn same_or_parent(parent: &str, child: &str) -> bool {
    let parent = parent.trim().trim_end_matches('.').to_ascii_lowercase();
    let child = child.trim().trim_end_matches('.').to_ascii_lowercase();
    let parent_of = child == parent || child.strip_suffix(parent.as_str()).is_some_and(|rest| rest.ends_with('.'));
    parent_of && psl::same_organization(&parent, &child)
}

/// DMARC's relaxed alignment of two domains (see [`sender_dmarc`]): the same organizational
/// domain.
fn aligned(a: &str, b: &str) -> bool {
    psl::same_organization(a, b)
}

/// The sender checks of a message of an account whose mail `verifier` checks, from the value of
/// the message's first `Authentication-Results` header (`None`: it has none). Believed only when
/// the account's provider wrote it: otherwise only `found`, `checked_by` and `trust` are said,
/// every check missing (R-1).
///
/// DKIM passes when any signature passes (the domains of all those that pass are kept); SPF and
/// DMARC take the first result.
pub fn authentication(header: Option<&str>, verifier: &Verifier) -> Authentication {
    let read = parse(header);
    let trust = verifier.trust(read.found, read.checked_by.as_deref());
    if trust == Trust::Provider {
        return read;
    }
    Authentication { found: read.found, checked_by: read.checked_by, trust, ..Authentication::default() }
}

/// The results of a header as written, believed (`trust` is [`Trust::Provider`] when there is a
/// header): [`authentication`] decides whether they count.
pub(crate) fn parse(header: Option<&str>) -> Authentication {
    let Some(header) = header.filter(|h| !h.trim().is_empty()) else { return Authentication::default() };
    let value: String = header.chars().take(MAX_HEADER).collect();
    let parts = split_results(&without_comments(&value));
    let mut a = Authentication { found: true, trust: Trust::Provider, ..Authentication::default() };
    let mut results = parts.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).peekable();
    // The first part names the server, unless it already is a result (Outlook.com writes none).
    if let Some(first) = results.peek()
        && !first.contains('=')
    {
        a.checked_by = first
            .split_whitespace()
            .next()
            .map(|id| id.chars().filter(char::is_ascii_graphic).take(100).collect::<String>())
            .filter(|id| !id.is_empty());
        results.next();
    }
    for part in results.take(MAX_RESULTS) {
        let Some(token) = words(part).into_iter().next() else { continue };
        let Some((method, result)) = token.split_once('=') else { continue };
        let method = method.split('/').next().unwrap_or("").trim().to_ascii_lowercase();
        let check = Check::of(result.trim().trim_matches('"'));
        match method.as_str() {
            "spf" if a.spf.verdict == Verdict::Missing => {
                a.spf = check;
                a.spf_domain = raw_property(part, "smtp.mailfrom").and_then(address_domain);
            }
            "dmarc" if a.dmarc.verdict == Verdict::Missing => {
                a.dmarc = check;
                a.dmarc_domain = property(part, "header.from").map(|d| d.to_ascii_lowercase());
                a.dmarc_action = property(part, "action").or_else(|| property(part, "policy.dmarc")).map(|v| v.to_ascii_lowercase());
            }
            "dkim" => {
                if check.verdict == Verdict::Pass
                    && a.dkim_domains.len() < MAX_DKIM_DOMAINS
                    && let Some(d) = dkim_domain(part)
                    && !a.dkim_domains.contains(&d)
                {
                    a.dkim_domains.push(d);
                }
                if a.dkim.verdict == Verdict::Missing || (check.verdict == Verdict::Pass && a.dkim.verdict != Verdict::Pass) {
                    a.dkim = check;
                }
            }
            _ => {}
        }
    }
    a
}

/// The domain of a DKIM result's signature: its `header.d`, else the domain of its `header.i`
/// (`@discover.example.com`). A `header.d` that can't be read is not replaced by `header.i`.
fn dkim_domain(part: &str) -> Option<String> {
    match raw_property(part, "header.d") {
        Some(d) => address_domain(d),
        None => raw_property(part, "header.i").and_then(address_domain),
    }
}

/// The words of a result (`dkim=pass header.i="a b"@x.example`), split on whitespace outside
/// quoted strings (RFC 8601: a property's value is a token, a quoted string, or an address whose
/// local part may be one), backslash escapes followed inside them. A space in quotes never starts
/// another property: `header.i="a header.d=bank.example b"@evil.example` is one word, whose
/// domain is `evil.example` (MSG-6).
fn words(part: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut quoted = false;
    let mut escaped = false;
    for (i, c) in part.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c.is_whitespace() && !quoted {
            if let Some(s) = start.take() {
                out.extend(part.get(s..i));
            }
            continue;
        }
        if start.is_none() {
            start = Some(i);
        }
        match c {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            _ => {}
        }
    }
    if let Some(s) = start {
        out.extend(part.get(s..));
    }
    out
}

/// A result's property as written (`smtp.mailfrom="a+b=c@x.example"`), uncut: the first one of
/// that name.
fn raw_property<'a>(part: &'a str, name: &str) -> Option<&'a str> {
    words(part).into_iter().skip(1).find_map(|t| {
        let (k, v) = t.split_once('=')?;
        k.eq_ignore_ascii_case(name).then_some(v)
    })
}

/// The domain of an address or domain property (`"a+b=c@x.example"`, `"a b"@x.example`,
/// `@x.example`, `x.example`), lowercase, without a final dot: what follows the last `@` (of the
/// quoted string, when the whole value is one), or the value itself. `None` unless it is only a
/// domain's characters. A quote anywhere but around a local part or the whole value
/// (`""bank.example`, `a"b"@x.example`) makes it no domain at all.
fn address_domain(value: &str) -> Option<String> {
    let domain = match value.strip_prefix('"') {
        Some(rest) => {
            let end = closing_quote(rest)?;
            let inside = rest.get(..end)?;
            let after = rest.get(end + 1..)?;
            match after.strip_prefix('@') {
                Some(d) => d,
                None if after.is_empty() => inside.rsplit_once('@').map_or(inside, |(_, d)| d),
                None => return None,
            }
        }
        None if value.contains('"') => return None,
        None => value.rsplit_once('@').map_or(value, |(_, d)| d),
    };
    let domain = domain.trim_end_matches('.');
    let ok = !domain.is_empty() && domain.len() <= MAX_DOMAIN && domain.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    ok.then(|| domain.to_ascii_lowercase())
}

/// Where a quoted string ends: the byte index, in `s` (what follows its opening quote), of its
/// closing quote, backslash escapes skipped. `None` when it doesn't end.
fn closing_quote(s: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            return Some(i);
        }
    }
    None
}

/// A result's property (`header.from=example.com`), its value cut to a domain's characters.
fn property(part: &str, name: &str) -> Option<String> {
    words(part).into_iter().skip(1).find_map(|t| {
        let (k, v) = t.split_once('=')?;
        if !k.eq_ignore_ascii_case(name) {
            return None;
        }
        let v: String = v.trim_matches('"').chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).take(MAX_DOMAIN).collect();
        (!v.is_empty()).then_some(v)
    })
}

/// The header without its comments (`(…)`, nested, outside quoted strings), each replaced by a
/// space.
fn without_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for c in s.chars() {
        if escaped {
            escaped = false;
            if depth == 0 {
                out.push(c);
            }
            continue;
        }
        match c {
            '\\' if quoted || depth > 0 => {
                escaped = true;
                if depth == 0 {
                    out.push(c);
                }
            }
            '"' if depth == 0 => {
                quoted = !quoted;
                out.push(c);
            }
            '(' if !quoted => {
                if depth == 0 {
                    out.push(' ');
                }
                depth = (depth + 1).min(MAX_DEPTH);
            }
            ')' if !quoted && depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    out
}

/// The parts between semicolons outside quoted strings (backslash escapes followed inside them).
fn split_results(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for c in s.chars() {
        if escaped {
            escaped = false;
            cur.push(c);
            continue;
        }
        match c {
            '\\' if quoted => {
                escaped = true;
                cur.push(c);
            }
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ';' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}
