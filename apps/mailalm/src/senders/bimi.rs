//! A sender's BIMI logo: where it is (its organization's DNS records), and whether the
//! organization may show one at all (its DMARC policy enforced, as BIMI requires).
//!
//! Only the sender's organizational domain is ever asked about (from the Public Suffix List:
//! [`org_domain`]), never the From address's own name: a name made for each recipient
//! (`r1234.news.example.com`) would otherwise tell the sender, through its DNS server and the
//! logo's, when the message was shown and from where. The records asked for, through the
//! system's resolver, in this order: `_dmarc.<organizational domain>`, then
//! `default._bimi.<organizational domain>`. Nothing else is asked; nothing is asked at all for
//! an organization whose mail never passed DMARC (the caller sees to it).

/// The longest logo address taken.
const MAX_URL: usize = 2048;

/// The domain of an address, lower case, when it is one DNS can be asked about.
pub(crate) fn domain_of(address: &str) -> Option<String> {
    let (_, domain) = address.trim().rsplit_once('@')?;
    let domain = domain.trim_end_matches('>').trim().trim_end_matches('.').to_ascii_lowercase();
    mailalm_net::dns::name_ok(&domain).then_some(domain)
}

/// The organizational domain of a domain, from the Public Suffix List
/// ([`mailalm_safety::psl::organizational_domain`]): `mail.example.co.uk` → `example.co.uk`, a
/// shared host's customer its own (`shop.example.myshopify.com` → `example.myshopify.com`).
/// `None` for a public suffix itself (`co.uk`, `github.io`): such a domain gets no picture from
/// the internet.
pub(crate) fn org_domain(domain: &str) -> Option<String> {
    mailalm_safety::psl::organizational_domain(domain).filter(|org| mailalm_net::dns::name_ok(org))
}

/// The organizational domain of an address's domain ([`domain_of`], [`org_domain`]).
pub(crate) fn org_of(address: &str) -> Option<String> {
    org_domain(&domain_of(address)?)
}

/// A record's tags, `name=value; …`: names in lower case, values trimmed; `None` when its first
/// tag isn't `v=<version>` (case aside).
fn tags(record: &str, version: &str) -> Option<Vec<(String, String)>> {
    let tags: Vec<(String, String)> = record
        .split(';')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .take(32)
        .map(|t| match t.split_once('=') {
            Some((k, v)) => (k.trim().to_ascii_lowercase(), v.trim().to_owned()),
            None => (t.to_ascii_lowercase(), String::new()),
        })
        .collect();
    let (k, v) = tags.first()?;
    (k == "v" && v.eq_ignore_ascii_case(version)).then_some(tags)
}

/// The one record of a version among a name's TXT records; `None` when there is none, or more
/// than one (which, for DMARC and BIMI alike, counts as none).
fn the_record<'a>(records: &'a [String], version: &str) -> Option<&'a str> {
    let mut found = records.iter().filter(|r| tags(r, version).is_some());
    let first = found.next()?;
    found.next().is_none().then_some(first.as_str())
}

/// What a BIMI record says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Bimi {
    /// The logo's `https://` address.
    Logo(String),
    /// `l=` is empty: the domain declines to show a logo.
    Declined,
}

/// A BIMI record (`v=BIMI1; l=<https address>; a=…`): `None` when it is not one, has no `l=`, or
/// its logo is not at an `https://` address MailALM takes. `a=` (the mark certificate) is not
/// read: MailALM shows the logo on the DMARC result alone, never as a verified trademark.
pub(crate) fn parse_bimi(record: &str) -> Option<Bimi> {
    let tags = tags(record, "BIMI1")?;
    let (_, l) = tags.iter().find(|(k, _)| k == "l")?;
    // Older drafts allowed several addresses, comma separated: the first is taken.
    let url = l.split(',').next().unwrap_or("").trim();
    if url.is_empty() {
        return Some(Bimi::Declined);
    }
    let https = url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) && url.len() > 8;
    if !https || url.len() > MAX_URL || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(Bimi::Logo(url.to_owned()))
}

/// A DMARC record's policy: for the domain (`p=`), for its subdomains (`sp=`, else `p=`), and
/// the share of mail it applies to (`pct=`, 100 by default).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Dmarc {
    pub(crate) p: String,
    pub(crate) sp: Option<String>,
    pub(crate) pct: u32,
}

/// A DMARC record (`v=DMARC1; p=…`), `None` when it is not one or has no `p=`.
pub(crate) fn parse_dmarc(record: &str) -> Option<Dmarc> {
    let tags = tags(record, "DMARC1")?;
    let get = |name: &str| tags.iter().find(|(k, _)| k == name).map(|(_, v)| v.to_ascii_lowercase());
    let p = get("p")?;
    let pct = match get("pct") {
        Some(v) => v.parse::<u32>().ok()?,
        None => 100,
    };
    Some(Dmarc { p, sp: get("sp"), pct })
}

/// Whether a DMARC policy is enforced, as BIMI requires: `quarantine` or `reject`, for all the
/// mail (`pct=100`), for the organizational domain (`p=`) and its subdomains alike (`sp=`, when
/// given): its logo stands for the mail of both, so a subdomain left at `none` leaves it out.
pub(crate) fn enforced(d: &Dmarc) -> bool {
    let strict = |policy: &str| matches!(policy, "quarantine" | "reject");
    strict(d.p.as_str()) && d.sp.as_deref().is_none_or(strict) && d.pct == 100
}

/// An organization's logo address (`org`: an organizational domain, [`org_domain`]), when it
/// publishes one and its DMARC policy is enforced; `Ok(None)` when it has none (or no enforced
/// policy); an error when DNS could not answer. `txt` asks for a name's TXT records (the
/// system's resolver; the tests' own).
pub(crate) fn find_logo(org: &str, txt: &mut dyn FnMut(&str) -> Result<Vec<String>, String>) -> Result<Option<String>, String> {
    let records = txt(&format!("_dmarc.{org}"))?;
    if !the_record(&records, "DMARC1").and_then(parse_dmarc).is_some_and(|d| enforced(&d)) {
        return Ok(None);
    }
    let records = txt(&format!("default._bimi.{org}"))?;
    Ok(match the_record(&records, "BIMI1").and_then(parse_bimi) {
        Some(Bimi::Logo(url)) => Some(url),
        Some(Bimi::Declined) | None => None,
    })
}
