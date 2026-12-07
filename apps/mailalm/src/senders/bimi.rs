//! A sender domain's BIMI logo: where it is (its DNS records), and whether the domain may show
//! one at all (its DMARC policy enforced, as BIMI requires).
//!
//! The records asked for, through the system's resolver, in this order: `_dmarc.<domain>` (else
//! `_dmarc.<organizational domain>`), then `default._bimi.<domain>` (else
//! `default._bimi.<organizational domain>`). Nothing else is asked; nothing is asked at all for a
//! domain whose mail never passed DMARC (the caller sees to it).

/// The longest logo address taken.
const MAX_URL: usize = 2048;

/// Public suffixes of two labels under which an organization's domain has three (`bbc.co.uk`):
/// the common ones, not the whole Public Suffix List. A domain under one not listed here is
/// taken as having two labels, which at worst asks a needless DNS question and finds no logo.
const TWO_LABEL_SUFFIXES: [&str; 72] = [
    "co.uk", "org.uk", "ac.uk", "gov.uk", "me.uk", "ltd.uk", "plc.uk", "net.uk", "sch.uk", "nhs.uk", "police.uk", "com.au", "net.au", "org.au",
    "edu.au", "gov.au", "asn.au", "id.au", "co.nz", "org.nz", "net.nz", "govt.nz", "ac.nz", "co.jp", "ne.jp", "or.jp", "ac.jp", "go.jp", "com.br",
    "net.br", "org.br", "gov.br", "com.mx", "org.mx", "gob.mx", "com.ar", "com.cn", "net.cn", "org.cn", "gov.cn", "edu.cn", "com.hk", "com.sg",
    "com.tw", "co.in", "net.in", "org.in", "gov.in", "ac.in", "co.za", "org.za", "gov.za", "co.kr", "or.kr", "co.il", "org.il", "ac.il", "com.tr",
    "gov.tr", "co.th", "com.my", "com.ph", "com.vn", "com.pk", "com.sa", "com.ua", "co.id", "qc.ca", "on.ca", "bc.ca", "ab.ca", "gc.ca",
];

/// The domain of an address, lower case, when it is one DNS can be asked about.
pub(crate) fn domain_of(address: &str) -> Option<String> {
    let (_, domain) = address.trim().rsplit_once('@')?;
    let domain = domain.trim_end_matches('>').trim().trim_end_matches('.').to_ascii_lowercase();
    mailalm_net::dns::name_ok(&domain).then_some(domain)
}

/// The organizational domain of a domain: its last two labels, or three under a public suffix
/// of two (`mail.bbc.co.uk` → `bbc.co.uk`).
pub(crate) fn org_domain(domain: &str) -> String {
    let labels: Vec<&str> = domain.split('.').collect();
    let n = labels.len();
    if n <= 2 {
        return domain.to_owned();
    }
    let suffix = labels[n - 2..].join(".");
    let keep = if TWO_LABEL_SUFFIXES.contains(&suffix.as_str()) { 3 } else { 2 };
    labels[n.saturating_sub(keep)..].join(".")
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
/// mail (`pct=100`). `subdomain`: the record is the organizational domain's, for a subdomain.
pub(crate) fn enforced(d: &Dmarc, subdomain: bool) -> bool {
    let policy = if subdomain { d.sp.as_deref().unwrap_or(&d.p) } else { d.p.as_str() };
    matches!(policy, "quarantine" | "reject") && d.pct == 100
}

/// A domain's logo address, when it publishes one and its DMARC policy is enforced; `Ok(None)`
/// when it has none (or no enforced policy); an error when DNS could not answer. `txt` asks for
/// a name's TXT records (the system's resolver; the tests' own).
pub(crate) fn find_logo(domain: &str, txt: &mut dyn FnMut(&str) -> Result<Vec<String>, String>) -> Result<Option<String>, String> {
    let org = org_domain(domain);
    let sub = org != domain;
    // DMARC: the domain's own record, else its organizational domain's.
    let own = txt(&format!("_dmarc.{domain}"))?;
    let policy = match the_record(&own, "DMARC1") {
        Some(r) => parse_dmarc(r).is_some_and(|d| enforced(&d, false)),
        None if sub => {
            let records = txt(&format!("_dmarc.{org}"))?;
            the_record(&records, "DMARC1").and_then(parse_dmarc).is_some_and(|d| enforced(&d, true))
        }
        None => false,
    };
    if !policy {
        return Ok(None);
    }
    // BIMI: the domain's own record, else its organizational domain's.
    let own = txt(&format!("default._bimi.{domain}"))?;
    let record = match the_record(&own, "BIMI1") {
        Some(r) => Some(r.to_owned()),
        None if sub => {
            let records = txt(&format!("default._bimi.{org}"))?;
            the_record(&records, "BIMI1").map(str::to_owned)
        }
        None => None,
    };
    Ok(match record.as_deref().and_then(parse_bimi) {
        Some(Bimi::Logo(url)) => Some(url),
        Some(Bimi::Declined) | None => None,
    })
}
