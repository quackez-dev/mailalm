//! The organizational ("registrable") domain of a host name, from the **Public Suffix List**
//! (<https://publicsuffix.org>), as DMARC's relaxed alignment (RFC 7489, section 3.2) and the
//! sender pictures need it: `mail.bbc.co.uk` → `bbc.co.uk`, `shop.myshopify.com` → itself,
//! `user.github.io` → itself.
//!
//! The list is embedded as published (`crates/safety/data/public_suffix_list.dat`, Mozilla Public
//! License 2.0; its version and SHA-256 are in `ATTRIBUTION.md`, the build checks the sum). It is
//! read once, on first use, by the few lines below: no crate, nothing fetched. Both its ICANN and
//! its private sections are used, so a customer of a shared host (`*.myshopify.com`,
//! `*.github.io`) is its own organization, never the host's.
//!
//! Rules written in Unicode (a few internationalized top-level domains) are left out: host names
//! here are ASCII (punycode), and such a name falls back to the default rule (its last label is the
//! public suffix).

use std::collections::HashSet;
use std::sync::OnceLock;

/// The list, as published.
const LIST: &str = include_str!("../data/public_suffix_list.dat");
/// The longest host name read, in bytes (DNS allows 253).
const MAX_HOST: usize = 253;

struct Rules {
    /// Plain rules (`co.uk`) and wildcard ones (`*.ck`), lowercase.
    rules: HashSet<&'static str>,
    /// Exception rules, without their `!` (`www.ck`).
    exceptions: HashSet<&'static str>,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| {
        let mut rules = HashSet::new();
        let mut exceptions = HashSet::new();
        for line in LIST.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with("//") || !line.is_ascii() {
                continue;
            }
            // A rule is the line's first word.
            let Some(rule) = line.split_whitespace().next() else { continue };
            match rule.strip_prefix('!') {
                Some(e) => {
                    exceptions.insert(e);
                }
                None => {
                    rules.insert(rule);
                }
            }
        }
        Rules { rules, exceptions }
    })
}

/// The host's labels, lowercase, without a final dot; `None` when it is no host name (empty, too
/// long, an empty label, a character DNS names don't have).
fn labels(host: &str) -> Option<Vec<String>> {
    let host = host.trim().trim_end_matches('.');
    if host.is_empty() || host.len() > MAX_HOST {
        return None;
    }
    let labels: Vec<String> = host.split('.').map(str::to_ascii_lowercase).collect();
    let ok = labels.iter().all(|l| !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    ok.then_some(labels)
}

/// How many of the last labels form the public suffix (at least one: the default rule `*`).
fn suffix_labels(labels: &[String]) -> usize {
    let r = rules();
    let n = labels.len();
    // Longest candidate first: the first rule found is the longest match; at one length an
    // exception wins over the wildcard it is an exception to.
    for i in 0..n {
        let candidate = labels[i..].join(".");
        if r.exceptions.contains(candidate.as_str()) {
            return n - i - 1;
        }
        if r.rules.contains(candidate.as_str()) {
            return n - i;
        }
        if i + 1 < n {
            let wildcard = format!("*.{}", labels[i + 1..].join("."));
            if r.rules.contains(wildcard.as_str()) {
                return n - i;
            }
        }
    }
    1
}

/// The public suffix of a host (`co.uk` for `mail.bbc.co.uk`), lowercase; `None` for no host name.
pub fn public_suffix(host: &str) -> Option<String> {
    let labels = labels(host)?;
    let s = suffix_labels(&labels).min(labels.len());
    Some(labels[labels.len() - s..].join("."))
}

/// The organizational domain of a host: its public suffix and one label more, lowercase
/// (`mail.bbc.co.uk` → `bbc.co.uk`). `None` when the host is a public suffix itself (`co.uk`,
/// `com`, `github.io`) or no host name.
pub fn organizational_domain(host: &str) -> Option<String> {
    let labels = labels(host)?;
    let s = suffix_labels(&labels);
    (labels.len() > s).then(|| labels[labels.len() - s - 1..].join("."))
}

/// Whether two hosts have the same organizational domain (DMARC's relaxed alignment). A public
/// suffix aligns with nothing.
pub fn same_organization(a: &str, b: &str) -> bool {
    match (organizational_domain(a), organizational_domain(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn org(host: &str) -> Option<String> {
        organizational_domain(host)
    }

    #[test]
    fn the_list_is_read() {
        let r = rules();
        assert!(r.rules.len() > 5000, "{} rules", r.rules.len());
        assert!(r.rules.contains("com") && r.rules.contains("co.uk") && r.rules.contains("*.ck"));
        assert!(r.exceptions.contains("www.ck"));
    }

    #[test]
    fn organizational_domains() {
        assert_eq!(org("example.com").as_deref(), Some("example.com"));
        assert_eq!(org("Mail.Example.COM.").as_deref(), Some("example.com"));
        assert_eq!(org("mail.bbc.co.uk").as_deref(), Some("bbc.co.uk"));
        assert_eq!(org("a.b.c.example.qc.ca").as_deref(), Some("example.qc.ca"));
        assert_eq!(org("shop.com.co").as_deref(), Some("shop.com.co"));
        // A shared host's customers are their own organizations.
        assert_eq!(org("user.github.io").as_deref(), Some("user.github.io"));
        assert_eq!(org("a.store.myshopify.com").as_deref(), Some("store.myshopify.com"));
        // Wildcard and exception rules.
        assert_eq!(org("foo.bar.ck").as_deref(), Some("foo.bar.ck"));
        assert_eq!(org("www.ck").as_deref(), Some("www.ck"));
        assert_eq!(org("a.www.ck").as_deref(), Some("www.ck"));
        // An unknown top-level domain: the default rule.
        assert_eq!(org("news.shop.example").as_deref(), Some("shop.example"));
        // A public suffix, or no host name.
        for none in ["com", "co.uk", "github.io", "bar.ck", "localhost", "", ".", "a..b", "exa mple.com", "ex@mple.com"] {
            assert_eq!(org(none), None, "{none:?}");
        }
    }

    #[test]
    fn public_suffixes() {
        assert_eq!(public_suffix("mail.bbc.co.uk").as_deref(), Some("co.uk"));
        assert_eq!(public_suffix("user.github.io").as_deref(), Some("github.io"));
        assert_eq!(public_suffix("x.example").as_deref(), Some("example"));
        assert_eq!(public_suffix("www.ck").as_deref(), Some("ck"));
    }

    #[test]
    fn relaxed_alignment() {
        assert!(same_organization("news.shop.example", "shop.example"));
        assert!(same_organization("a.example.com", "b.example.com"));
        assert!(!same_organization("bank.co.uk", "evil.co.uk"));
        assert!(!same_organization("victim.github.io", "attacker.github.io"));
        assert!(!same_organization("co.uk", "co.uk"));
    }
}
