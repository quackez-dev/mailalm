//! The icons a sender's website declares on its home page (`<link rel="icon" href="…">`), for
//! the sender pictures when neither `/apple-touch-icon.png` nor `/favicon.ico` gives one (one site
//! names `/favicon`). The page is never shown nor run: its first 512 KB are only scanned here for
//! `<link>` tags. An icon on the sender's own site (its domain or a name under it, `www.`) is
//! tried first; one on another domain (a CDN: a site builder's or a store's static server) only
//! when the user turned that on in Settings, Security (off at a new install: the user's decision
//! of 2026-12-10, which lifts the one of 2026-12-08 that never asked another domain), after every
//! icon on the site, at most [`MAX_ELSEWHERE`] of them, on a plain DNS name over `https://`.

/// The most `<link>` tags looked at.
const MAX_LINKS: usize = 300;
/// The most icons kept from a page on the sender's own site, best first.
pub(crate) const MAX_DECLARED: usize = 3;
/// The most icons kept from a page on another domain (a CDN), best first, after those on the
/// site: each is a request to a host the sender doesn't own, which sees the user's IP address.
pub(crate) const MAX_ELSEWHERE: usize = 2;
/// The longest icon address kept.
const MAX_HREF: usize = 512;

/// An icon a page declares: where it is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Declared {
    /// The name it is asked of: the site or a name under it; or, `elsewhere`, a name on another
    /// domain (a plain DNS name: no IP address, no port, no credentials).
    pub host: String,
    /// Its path, from `/`, with its query.
    pub path: String,
    /// It is on another domain than the sender's (a CDN): asked only when the user allows it,
    /// with `mailalm_net::fetch_icon_elsewhere` (no redirect at all).
    pub elsewhere: bool,
}

/// The icons `html` (the start of `host`'s home page, untrusted) declares, best first: those on
/// `site` (the sender's organizational domain) or a name under it, at most [`MAX_DECLARED`];
/// then those on another domain ([`Declared::elsewhere`]), at most [`MAX_ELSEWHERE`]. Within
/// each, Apple's touch icons (large) first, then the others by their declared size, largest
/// first, and SVG ones last (a picture made at its size draws better than what MailALM's capped
/// SVG reader can). Masks (`mask-icon`, one colour) and compressed SVG (`.svgz`) are left out.
/// The caller leaves out those on another domain unless the user allowed them.
pub(crate) fn declared_icons(html: &[u8], site: &str, host: &str) -> Vec<Declared> {
    let text = String::from_utf8_lossy(html);
    let lower = text.to_ascii_lowercase();
    // (rank: apple first, SVG last, then the declared size), the icon.
    let mut found: Vec<((u8, u8, u32), Declared)> = Vec::new();
    let mut from = 0;
    for _ in 0..MAX_LINKS {
        let Some(at) = lower.get(from..).and_then(|rest| rest.find("<link")) else { break };
        let start = from + at;
        let end = lower.get(start..).and_then(|rest| rest.find('>')).map_or(lower.len(), |e| start + e);
        from = end;
        let (Some(tag), Some(tag_lower)) = (text.get(start + 5..end), lower.get(start + 5..end)) else { continue };
        // `<linkfoo` is another element.
        if !tag.starts_with(|c: char| c.is_ascii_whitespace() || c == '/') {
            continue;
        }
        let attrs = attributes(tag, tag_lower);
        let value = |name: &str| attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        let rel = value("rel").unwrap_or("").to_ascii_lowercase();
        let words: Vec<&str> = rel.split_ascii_whitespace().collect();
        let apple = words.iter().any(|w| w.starts_with("apple-touch-icon"));
        let icon = apple || words.contains(&"icon");
        if !icon || words.contains(&"mask-icon") {
            continue;
        }
        let svg_type = value("type").is_some_and(|t| t.to_ascii_lowercase().contains("svg"));
        let Some(href) = value("href").map(decode_entities) else { continue };
        let Some(place) = place_of(&href, site, host) else { continue };
        let without_query = place.path.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
        if without_query.ends_with(".svgz") {
            continue;
        }
        let svg = svg_type || without_query.ends_with(".svg");
        if found.iter().any(|(_, d)| *d == place) {
            continue;
        }
        let size = value("sizes").map(largest_size).unwrap_or(0);
        found.push(((u8::from(!apple), u8::from(svg), u32::MAX - size), place));
    }
    found.sort_by_key(|(rank, _)| *rank);
    let on_site = found.iter().filter(|(_, d)| !d.elsewhere).take(MAX_DECLARED);
    let elsewhere = found.iter().filter(|(_, d)| d.elsewhere).take(MAX_ELSEWHERE);
    on_site.chain(elsewhere).map(|(_, d)| d.clone()).collect()
}

/// The attributes of a tag's inside (`tag`, and the same in lower case), names in lower case:
/// `name="value"`, `name='value'`, `name=value` or a bare `name`.
fn attributes(tag: &str, lower: &str) -> Vec<(String, String)> {
    let bytes = tag.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() && out.len() < 32 {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'=' | b'/' | b'>') {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = lower.get(name_start..i).unwrap_or("").to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            out.push((name, String::new()));
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = match bytes.get(i) {
            Some(&q) if q == b'"' || q == b'\'' => {
                let start = i + 1;
                let end = bytes.get(start..).and_then(|rest| rest.iter().position(|&b| b == q)).map_or(bytes.len(), |e| start + e);
                i = end + 1;
                tag.get(start..end).unwrap_or("")
            }
            _ => {
                let start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                tag.get(start..i).unwrap_or("")
            }
        };
        out.push((name, value.to_owned()));
    }
    out
}

/// The few character references an icon address carries (`&amp;`, `&#47;`, `&#x2F;`).
fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&").replace("&#47;", "/").replace("&#x2F;", "/").replace("&#x2f;", "/").replace("&quot;", "\"")
}

/// The largest side a `sizes` value declares (`16x16 32x32`, `any`: 0).
fn largest_size(sizes: &str) -> u32 {
    sizes
        .split_ascii_whitespace()
        .filter_map(|s| {
            let (w, h) = s.to_ascii_lowercase().split_once('x').map(|(w, h)| (w.to_owned(), h.to_owned()))?;
            Some(w.parse::<u32>().ok()?.max(h.parse::<u32>().ok()?).min(4096))
        })
        .max()
        .unwrap_or(0)
}

/// Where `href` (as the home page of `host` writes it) points: a path on `host` (from `/`, or
/// relative to the home page); an `https://` address, or one without its scheme (`//…`), on
/// `site` or a name under it; or such an address on another domain, marked
/// [`Declared::elsewhere`], when its name is a plain DNS name (`mailalm_net::dns::name_ok`: no IP
/// address). `None` for anything else: plain `http:`, `data:`, `javascript:`, a port,
/// credentials, an IP address, spaces or control characters.
pub(crate) fn place_of(href: &str, site: &str, host: &str) -> Option<Declared> {
    let href = href.trim();
    if href.is_empty() || href.len() > MAX_HREF || href.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let href = href.split('#').next().unwrap_or("");
    let lower = href.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        href.get(8..)?
    } else if href.starts_with("//") {
        href.get(2..)?
    } else if href.starts_with('/') {
        return Some(Declared { host: host.to_owned(), path: ascii_path(href)?, elsewhere: false });
    } else if lower.contains(':') {
        // Another scheme (http:, data:, javascript:…).
        return None;
    } else {
        // Relative to the home page, `/`.
        return Some(Declared { host: host.to_owned(), path: ascii_path(&format!("/{href}"))?, elsewhere: false });
    };
    let (name, path) = match rest.find(['/', '?']) {
        Some(i) => (rest.get(..i)?, rest.get(i..)?),
        None => (rest, "/"),
    };
    let name = name.to_ascii_lowercase();
    if name.is_empty() || name.contains(['@', ':', '[', ']']) {
        return None;
    }
    let name = name.trim_end_matches('.');
    let under = name == site || name.strip_suffix(site).is_some_and(|before| before.ends_with('.'));
    // Another domain: a plain DNS name only (labels of letters, digits, `-` and `_`; never an IP
    // address), which the network side checks again before anything is sent.
    if !under && !mailalm_net::dns::name_ok(name) {
        return None;
    }
    let path = if path.starts_with('?') { format!("/{path}") } else { path.to_owned() };
    Some(Declared { host: name.to_owned(), path: ascii_path(&path)?, elsewhere: !under })
}

/// `path` as it goes on the request line: each byte of a character outside ASCII
/// percent-encoded (`/icône.png` → `/ic%C3%B4ne.png`), as a browser does. `None` when that makes
/// it longer than [`MAX_HREF`] (the network side refuses longer paths).
fn ascii_path(path: &str) -> Option<String> {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    (out.len() <= MAX_HREF).then_some(out)
}
