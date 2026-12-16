//! Reading and writing mail.
//!
//! - [`parse`] reads a whole message for the reading pane: who, when, the text (HTML converted to
//!   text, PLAN.md section 10.2: no web engine), and the **list** of attachments. It never decodes an
//!   attachment's content: what is done with an attachment is decided by the user (section 10.1).
//! - [`attachment`] decodes one attachment, only when the user asks to review it.
//! - [`summary_from_header`] reads the header block the sync fetches for the message list.
//! - [`build`] writes an outgoing message, with its attachments, with a Message-ID that names the
//!   sender's domain, never this computer's name. A message with an [`HtmlBody`] is written as
//!   `multipart/alternative` (the text, then the HTML), the HTML in a `multipart/related` with the
//!   pictures it shows (`cid:`).
//! - [`html_body`] and [`related_images`] give a received message's HTML and the pictures it
//!   names, for the editor to quote it in a reply or a forward.
//!
//! Everything read here comes from strangers: header text is cleaned of control and direction
//! characters before it is shown ([`clean_line`]), and the HTML converted is capped in size.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use mail_builder::mime::MimePart;
use mail_parser::{AddressList, Message, MessagePart, MessageParser, PartKind};
use mailalm_model::{Account, Flags, Person, Provider, SenderDmarc, Summary};
use mailalm_safety::{Authentication, SenderCheck};

mod unsubscribe;

pub use mailalm_safety::Verifier;

use unsubscribe::unsubscribe_of;
pub use unsubscribe::{Mailto, Unsubscribe, parse_unsubscribe};

/// The most HTML converted to text: a larger body is cut (with a note) before conversion, which
/// keeps a hostile message from holding the reading pane.
pub const MAX_HTML: usize = 2 * 1024 * 1024;
/// The most text kept for the reading pane.
pub const MAX_TEXT: usize = 1024 * 1024;
/// How long a preview in the message list is, in characters.
pub const PREVIEW_CHARS: usize = 160;
/// The width HTML is laid out to as text. The reading pane wraps lines itself, so this only
/// decides where html2text breaks paragraphs it has to break (tables).
const HTML_WIDTH: usize = 200;
/// The largest attachment decoded for a review: a larger one is refused before it is decoded.
pub const MAX_ATTACHMENT: usize = 64 << 20;
/// The most of an `Authentication-Results` header kept.
const MAX_AUTH_HEADER: usize = 16 << 10;
/// The longest announced name kept (for the check on hidden characters).
const MAX_RAW_NAME: usize = 1024;

/// One attachment, as listed: never opened, never decoded here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentInfo {
    /// The name the message gives it (cleaned), or "attachment-<n>".
    pub name: String,
    /// The type the message declares (`application/pdf`…): not trusted, the real type is checked
    /// from the content at approval time (phase 5).
    pub declared_type: String,
    /// The decoded size in bytes.
    pub size: usize,
    /// A picture the message's HTML shows itself (`<img src="cid:…">`, among the pictures
    /// [`related_images`] gives): the reading pane leaves it out of the list of attachments, as
    /// it is in the text, unless the user asks to see them all.
    pub inline: bool,
}

/// A message read for the reading pane.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub from: Person,
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    pub reply_to: Vec<Person>,
    pub subject: String,
    /// Seconds since 1970 (UTC), from the Date header.
    pub date: Option<i64>,
    /// Without angle brackets.
    pub message_id: String,
    /// The message it answers (`In-Reply-To`), without angle brackets; empty without one.
    pub in_reply_to: String,
    pub references: Vec<String>,
    /// The body as text.
    pub text: String,
    /// The text was converted from HTML.
    pub from_html: bool,
    pub attachments: Vec<AttachmentInfo>,
    /// The value of the first (topmost) `Authentication-Results` header: the sender checks the
    /// receiving provider made (read by `mailalm_safety::authentication`, believed only when the
    /// account's provider wrote it: [`verifier_of`]).
    pub authentication_results: Option<String>,
    /// The message names more than one sender: several From headers, or several addresses (or a
    /// group) in its From. The sender checks can't say which one they were about, and the one
    /// shown may not be the one checked: it is treated as a failure ([`sender_check`], MSG-2).
    pub several_senders: bool,
    /// How to leave the mailing list the message came from (`List-Unsubscribe`, RFC 2369 and
    /// 8058), when it says.
    pub unsubscribe: Option<Unsubscribe>,
}

/// One attachment's content, decoded for a review the user asked for.
#[derive(Clone, PartialEq, Eq)]
pub struct AttachmentData {
    pub info: AttachmentInfo,
    /// The name as the message announces it, before cleaning (hidden characters included), at
    /// most 1024 characters; empty when it has none.
    pub raw_name: String,
    pub bytes: Vec<u8>,
}

impl fmt::Debug for AttachmentData {
    /// Without the content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AttachmentData").field("info", &self.info).field("raw_name", &self.raw_name).field("bytes", &self.bytes.len()).finish()
    }
}

/// Reads a whole message. `None` when it is not a message at all.
pub fn parse(raw: &[u8]) -> Option<Parsed> {
    let parser = MessageParser::default();
    let m = parser.parse(raw)?;
    let mut p = Parsed {
        from: m.from().and_then(|l| people(&l).into_iter().next()).unwrap_or_default(),
        to: m.to().map(|l| people(&l)).unwrap_or_default(),
        cc: m.cc().map(|l| people(&l)).unwrap_or_default(),
        reply_to: m.reply_to().map(|l| people(&l)).unwrap_or_default(),
        subject: clean_line(m.subject().unwrap_or("")),
        date: m.date().map(|d| d.to_timestamp()),
        message_id: m.message_id().map(clean_id).unwrap_or_default(),
        in_reply_to: in_reply_to(&m),
        references: references(&m),
        unsubscribe: unsubscribe_of(&m),
        authentication_results: first_authentication_results(&m),
        several_senders: several_senders(&m),
        ..Parsed::default()
    };

    // The text: the first part of the text body; an HTML part is converted with html2text.
    if let Some(part) = m.text_body().next() {
        match part.kind() {
            PartKind::Html => {
                if let Some(html) = part.text() {
                    p.text = html_to_text(&html);
                    p.from_html = true;
                }
            }
            PartKind::Text => p.text = part.text().map(|t| t.into_owned()).unwrap_or_default(),
            _ => {}
        }
    } else if let Some(html) = m.body_html(0) {
        p.text = html_to_text(&html);
        p.from_html = true;
    }
    p.text = clean_text(&p.text);

    // The pictures the HTML shows: named by its `cid:` addresses, and among those the reading
    // pane is given (`related_images`).
    let named = html_text(&m).map(|html| cids_named(&html)).unwrap_or_default();
    let shown: Vec<String> = shown_picture_ids(&m).into_iter().filter(|id| named.contains(id)).collect();
    for (n, part) in m.attachments().enumerate() {
        let mut info = attachment_info(n, &part);
        info.inline = picture_id(&part).is_some_and(|(id, _)| shown.contains(&id));
        p.attachments.push(info);
    }
    Some(p)
}

/// How an attachment is listed: its cleaned name (or `attachment-<n + 1>`), its declared type,
/// its decoded size.
fn attachment_info(n: usize, part: &MessagePart<'_>) -> AttachmentInfo {
    let declared_type = part
        .content_type()
        .map(|c| match c.subtype() {
            Some(sub) => format!("{}/{}", c.ctype(), sub),
            None => c.ctype().to_owned(),
        })
        .unwrap_or_else(|| "application/octet-stream".to_owned())
        .to_ascii_lowercase();
    let name = part.attachment_name().map(clean_file_name).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("attachment-{}", n + 1));
    AttachmentInfo { name, declared_type: clean_line(&declared_type), size: part.decoded_len(), inline: false }
}

/// Decodes attachment `index` (in the order [`parse`] lists them) of a whole message: only when
/// the user asks to review it (PLAN.md, section 10.1). One larger than [`MAX_ATTACHMENT`] is
/// refused before it is decoded. The error is shown to the user as it is.
pub fn attachment(raw: &[u8], index: usize) -> Result<AttachmentData, String> {
    let parser = MessageParser::default();
    let m = parser.parse(raw).ok_or("This message could not be read.")?;
    let part = m.attachments().nth(index).ok_or("This attachment is no longer in the message.")?;
    let info = attachment_info(index, &part);
    if info.size > MAX_ATTACHMENT {
        return Err(format!("This attachment is larger than {} MB: MailALM does not decode it.", MAX_ATTACHMENT >> 20));
    }
    let raw_name = part.attachment_name().map(|n| n.chars().take(MAX_RAW_NAME).collect()).unwrap_or_default();
    let bytes = part.decoded().into_owned();
    if bytes.len() > MAX_ATTACHMENT {
        return Err(format!("This attachment is larger than {} MB: MailALM does not decode it.", MAX_ATTACHMENT >> 20));
    }
    Ok(AttachmentData { info, raw_name, bytes })
}

/// The summary the message list needs, from the header block the sync fetched. `internal_date`
/// (the server's arrival date) stands in for a missing or unreadable Date header; `verifier` says
/// whose sender checks are believed for the account's mail ([`verifier_of`]).
pub fn summary_from_header(uid: u32, header: &[u8], flags: Flags, size: u32, internal_date: Option<i64>, verifier: &Verifier) -> Summary {
    let parser = MessageParser::default();
    // The header was looked at: a result even when it can't be read.
    let mut s = Summary { uid, flags, size, date: internal_date.unwrap_or(0), dmarc: SenderDmarc::Unknown, ..Summary::default() };
    if let Some(m) = parser.parse(header) {
        s.from = m.from().and_then(|l| people(&l).into_iter().next()).unwrap_or_default();
        s.to = m.to().map(|l| people(&l)).unwrap_or_default();
        s.cc = m.cc().map(|l| people(&l)).unwrap_or_default();
        s.subject = clean_line(m.subject().unwrap_or(""));
        if let Some(d) = m.date() {
            s.date = d.to_timestamp();
        }
        s.message_id = m.message_id().map(clean_id).unwrap_or_default();
        s.in_reply_to = in_reply_to(&m);
        s.references = mailalm_model::mail::capped_references(references(&m));
        s.has_attachments = m.content_type().is_some_and(|c| {
            c.ctype().eq_ignore_ascii_case("multipart") && c.subtype().is_some_and(|sub| sub.eq_ignore_ascii_case("mixed"))
        });
        s.dmarc = sender_dmarc(first_authentication_results(&m).as_deref(), &s.from.address, several_senders(&m), verifier);
    }
    s
}

/// The value of a message's first (topmost) `Authentication-Results` header, at most
/// [`MAX_AUTH_HEADER`] characters: the receiving provider's sender checks.
fn first_authentication_results(m: &Message<'_>) -> Option<String> {
    m.headers().all("Authentication-Results").next().map(|h| String::from_utf8_lossy(h.raw_value()).chars().take(MAX_AUTH_HEADER).collect())
}

/// Whether a message names more than one sender (see [`Parsed::several_senders`]).
fn several_senders(m: &Message<'_>) -> bool {
    m.headers().all("From").nth(1).is_some() || m.from().is_some_and(|l| l.has_groups() || l.mailboxes().nth(1).is_some())
}

/// Whose sender checks MailALM believes for an account's mail (R-1): Gmail's for a Gmail
/// account, Microsoft's for an Outlook one, a server of its IMAP server's organization for an
/// IMAP one; nobody's for mail kept on this PC (no account), nor for an IMAP account without a
/// server.
pub fn verifier_of(account: Option<&Account>) -> Verifier {
    let Some(account) = account else { return Verifier::Nobody };
    match account.provider {
        Provider::Gmail => Verifier::Gmail,
        Provider::Outlook => Verifier::Microsoft,
        Provider::Imap(_) => account.imap.as_ref().map_or(Verifier::Nobody, |server| Verifier::Imap(server.host.clone())),
    }
}

/// What a message's sender checks say of its sender, as the message list keeps it: a pass or a
/// failure, or nothing known (another domain's result, a neutral one, or results not believed).
fn listed(check: SenderCheck) -> SenderDmarc {
    match check {
        SenderCheck::Passed => SenderDmarc::Passed,
        SenderCheck::Failed => SenderDmarc::Failed,
        SenderCheck::Unknown | SenderCheck::NotVerified => SenderDmarc::Unknown,
    }
}

/// What a message's sender checks (`auth`) say of its sender, the From address shown
/// (`mailalm_safety::sender_dmarc`); a failure when the message names several senders, whatever
/// the checks say (MSG-2).
pub fn sender_check(auth: &Authentication, from_address: &str, several_senders: bool) -> SenderCheck {
    if several_senders { SenderCheck::Failed } else { mailalm_safety::sender_dmarc(auth, from_address) }
}

/// What a message's DMARC result says of its sender, as the reading pane reads it
/// ([`sender_check`]): its first `Authentication-Results`, believed only when `verifier` wrote it,
/// its From address, and whether it names several senders.
fn sender_dmarc(authentication_results: Option<&str>, from_address: &str, several_senders: bool, verifier: &Verifier) -> SenderDmarc {
    let auth = mailalm_safety::authentication(authentication_results, verifier);
    listed(sender_check(&auth, from_address, several_senders))
}

/// The most of a message's source read for its header in [`sender_dmarc_of_source`].
const MAX_SOURCE_HEADER: usize = 256 << 10;

/// What a message's DMARC result says of its sender, from its source (only its header, at most
/// 256 KB, is read): for the summaries of a cache written before MailALM read it, or by older
/// rules. `verifier`: as for [`summary_from_header`].
pub fn sender_dmarc_of_source(raw: &[u8], verifier: &Verifier) -> SenderDmarc {
    let head = raw.get(..raw.len().min(MAX_SOURCE_HEADER)).unwrap_or_default();
    let end = head
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
        .or_else(|| head.windows(2).position(|w| w == b"\n\n").map(|i| i + 2))
        .unwrap_or(head.len());
    summary_from_header(0, head.get(..end).unwrap_or_default(), Flags::default(), 0, None, verifier).dmarc
}

/// Completes a summary once the whole message is in the cache: its preview, whether it really
/// has attachments, and what its sender checks say of its sender (`verifier`: as for
/// [`summary_from_header`]).
pub fn complete_summary(s: &mut Summary, parsed: &Parsed, verifier: &Verifier) {
    s.preview = preview(&parsed.text);
    // The pictures the text shows are not attachments to the user (as in Outlook or eM Client).
    s.has_attachments = parsed.attachments.iter().any(|a| !a.inline);
    // Graph's listings don't give them: the whole message does.
    if s.in_reply_to.is_empty() {
        s.in_reply_to = parsed.in_reply_to.clone();
    }
    if s.references.is_empty() {
        s.references = mailalm_model::mail::capped_references(parsed.references.clone());
    }
    // What DMARC says of the sender: Graph's listings don't give it, the whole message does.
    s.dmarc = sender_dmarc(parsed.authentication_results.as_deref(), &parsed.from.address, parsed.several_senders, verifier);
}

/// The first identifier of `In-Reply-To`, cleaned, without angle brackets.
fn in_reply_to(m: &Message<'_>) -> String {
    m.in_reply_to().and_then(|l| l.iter().next().map(clean_id)).unwrap_or_default()
}

/// The identifiers of `References`, cleaned, without angle brackets (at most 1000 looked at).
fn references(m: &Message<'_>) -> Vec<String> {
    m.references().map(|l| l.iter().take(1000).map(clean_id).filter(|r| !r.is_empty()).collect()).unwrap_or_default()
}

/// The first words of a text, on one line.
pub fn preview(text: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for word in text.split_whitespace() {
        // Lines of quoted text and separators say little.
        if word.chars().all(|c| matches!(c, '>' | '-' | '_' | '=' | '*')) {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
            count += 1;
        }
        for c in word.chars() {
            if count >= PREVIEW_CHARS {
                out.push('…');
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}

fn people(list: &AddressList<'_>) -> Vec<Person> {
    list.mailboxes()
        .map(|mb| Person { name: clean_line(mb.name().unwrap_or("")), address: clean_line(mb.address().unwrap_or("")) })
        .filter(|p| !p.address.is_empty() || !p.name.is_empty())
        .collect()
}

fn clean_id(id: &str) -> String {
    clean_line(id.trim().trim_start_matches('<').trim_end_matches('>'))
}

/// Whether a character can change how the text around it reads without showing itself: the
/// direction marks and overrides (which can turn `exe.pdf` into `fdp.exe`), and zero-width
/// characters.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{061c}')
}

/// One line of header text as it is shown: no control or invisible characters, spaces collapsed.
pub fn clean_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
            continue;
        }
        if is_invisible(c) {
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    out
}

/// A body text as it is shown: line ends unified, control and invisible characters removed (tabs
/// kept), capped at [`MAX_TEXT`].
pub fn clean_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(MAX_TEXT));
    for c in s.chars() {
        if out.len() >= MAX_TEXT {
            out.push_str("\n\n[MailALM: the rest of this message is too long to show.]");
            break;
        }
        match c {
            '\r' => {}
            '\n' | '\t' => out.push(c),
            c if c.is_control() || is_invisible(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// An attachment's name as it is shown and suggested when it is saved: a file name only (no
/// folder, no drive), without characters Windows forbids in a name.
pub fn clean_file_name(name: &str) -> String {
    let line = clean_line(name);
    let leaf = line.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = leaf.chars().map(|c| if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c }).collect();
    cleaned.trim().trim_end_matches(['.', ' ']).to_owned()
}

/// HTML from a server (an event's description from Google Calendar) as the text shown: converted
/// as a message's HTML part is ([`MAX_HTML`] at most), then cleaned ([`clean_text`]).
pub fn text_of_html(html: &str) -> String {
    clean_text(&html_to_text(html))
}

/// HTML as text, with html2text; a body over [`MAX_HTML`] is cut first.
fn html_to_text(html: &str) -> String {
    let (html, cut) = if html.len() > MAX_HTML {
        let mut end = MAX_HTML;
        while !html.is_char_boundary(end) {
            end -= 1;
        }
        (&html[..end], true)
    } else {
        (html, false)
    };
    let mut text = match html2text::from_read(html.as_bytes(), HTML_WIDTH) {
        Ok(t) => t,
        // html2text could not lay it out: mail-parser's own plain conversion.
        Err(_) => mail_parser::html_to_text(html),
    };
    if cut {
        text.push_str("\n\n[MailALM: the rest of this message is too long to show.]");
    }
    text
}

/// The HTML version of a whole message, if it has one (not a text part standing in for it), for
/// the editor to quote it: at most [`MAX_HTML`], cut on a character boundary.
pub fn html_body(raw: &[u8]) -> Option<String> {
    let m = MessageParser::default().parse(raw)?;
    html_text(&m)
}

/// The HTML of a parsed message, cut at [`MAX_HTML`]; `None` when it has none.
fn html_text(m: &Message<'_>) -> Option<String> {
    let part = m.html_body().next()?;
    if !matches!(part.kind(), PartKind::Html) {
        return None;
    }
    let html = part.text()?;
    let mut end = html.len().min(MAX_HTML);
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    html.get(..end).map(str::to_owned)
}

/// The most `cid:` addresses read from one HTML text.
const MAX_CIDS_NAMED: usize = 256;

/// The content ids an HTML text names with `cid:` addresses (an `<img src>` or any other), as the
/// reading pane looks them up: what follows `cid:` up to a quote, a space or `<>()`, then
/// percent-decoded (RFC 2392). At most [`MAX_CIDS_NAMED`].
fn cids_named(html: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i + 4 <= bytes.len() && out.len() < MAX_CIDS_NAMED {
        if !bytes[i..i + 4].eq_ignore_ascii_case(b"cid:") {
            i += 1;
            continue;
        }
        let start = i + 4;
        let end = bytes[start..].iter().position(|&b| matches!(b, b'"' | b'\'' | b'<' | b'>' | b'(' | b')') || b.is_ascii_whitespace()).map_or(bytes.len(), |n| start + n);
        // `start` and `end` are next to ASCII bytes: both are character boundaries.
        if let Some(id) = html.get(start..end).map(percent_decode).filter(|id| !id.is_empty())
            && !out.contains(&id)
        {
            out.push(id);
        }
        i = end.max(start);
    }
    out
}

/// `%XX` sequences decoded; anything else kept as it is.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| char::from(c).to_digit(16);
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The most pictures [`related_images`] gives.
const MAX_RELATED: usize = 64;
/// The largest picture [`related_images`] gives.
const MAX_RELATED_SIZE: usize = 8 << 20;

/// The pictures of a whole message that have a Content-ID (those its HTML can show with `cid:`):
/// at most 64, of at most 8 MB each, the first one for each content id. Their declared type is
/// only a hint: the editor checks the content.
pub fn related_images(raw: &[u8]) -> Vec<InlineImage> {
    let mut out: Vec<InlineImage> = Vec::new();
    let Some(m) = MessageParser::default().parse(raw) else { return out };
    for part in m.html_body().chain(m.attachments()) {
        if out.len() >= MAX_RELATED {
            break;
        }
        let Some((content_id, content_type)) = picture_id(&part) else { continue };
        if out.iter().any(|i| i.content_id == content_id) {
            continue;
        }
        let name = part.attachment_name().map(clean_file_name).unwrap_or_default();
        let image = InlineImage { content_id, content_type, bytes: part.decoded().into_owned(), name };
        if image.bytes.len() <= MAX_RELATED_SIZE {
            out.push(image);
        }
    }
    out
}

/// The content id and type of a part [`related_images`] may give: a picture with a valid
/// content id and type, of at most [`MAX_RELATED_SIZE`]. Nothing is decoded.
fn picture_id(part: &MessagePart<'_>) -> Option<(String, String)> {
    let content_id = part.content_id().map(|c| c.trim().trim_start_matches('<').trim_end_matches('>').to_owned())?;
    let content_type = part.content_type().map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("")).to_ascii_lowercase()).unwrap_or_default();
    if !content_type.starts_with("image/") || part.decoded_len() > MAX_RELATED_SIZE {
        return None;
    }
    // The check looks at the id and the type only: no content is needed for it.
    let probe = InlineImage { content_id, content_type, ..InlineImage::default() };
    probe.is_valid().then_some((probe.content_id, probe.content_type))
}

/// The content ids of the pictures [`related_images`] gives, in its order and with its limits,
/// without decoding them.
fn shown_picture_ids(m: &Message<'_>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in m.html_body().chain(m.attachments()) {
        if out.len() >= MAX_RELATED {
            break;
        }
        if let Some((id, _)) = picture_id(&part)
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

/// A message to send.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outgoing {
    pub from: Person,
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    pub bcc: Vec<Person>,
    pub subject: String,
    pub text: String,
    /// The message replied to, without angle brackets.
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// Files the user attached.
    pub attachments: Vec<OutgoingAttachment>,
    /// A meeting message's calendar (an invitation, an answer, a cancellation), sent beside the
    /// text as a `text/calendar` part (iMIP, RFC 6047).
    pub calendar: Option<CalendarPart>,
    /// The HTML version, if the message is written in rich text: `text` is then its plain-text
    /// alternative.
    pub html: Option<HtmlBody>,
}

/// The HTML version of a message being written, with the pictures it shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HtmlBody {
    /// A whole HTML document; pictures are named `cid:<content id>`.
    pub html: String,
    pub images: Vec<InlineImage>,
}

/// A picture an HTML body shows, sent as a part of its `multipart/related`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct InlineImage {
    /// Without angle brackets: letters, digits and `.-_@+=$%` only.
    pub content_id: String,
    /// `image/...`.
    pub content_type: String,
    pub bytes: Vec<u8>,
    /// The file name a received message gives it (cleaned), offered when the user saves it; empty
    /// without one. Not written in a message sent.
    pub name: String,
}

impl fmt::Debug for InlineImage {
    /// Without the content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InlineImage").field("content_id", &self.content_id).field("content_type", &self.content_type).field("bytes", &self.bytes.len()).finish()
    }
}

impl InlineImage {
    /// Whether it can be written as it is: a content id of safe characters, an image type.
    pub fn is_valid(&self) -> bool {
        let id_ok = !self.content_id.is_empty() && self.content_id.len() <= 200 && self.content_id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-@+=$%".contains(&b));
        let type_ok = self.content_type.len() <= 100
            && self.content_type.to_ascii_lowercase().starts_with("image/")
            && self.content_type.bytes().all(|b| b.is_ascii_alphanumeric() || b"/.+-".contains(&b));
        id_ok && type_ok
    }
}

/// The calendar of a meeting message sent by mail (iMIP, RFC 6047): its iTIP method and its text,
/// as `mailalm_model::pim::ical` writes them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CalendarPart {
    /// `REQUEST`, `REPLY`, `CANCEL`, `COUNTER`…: the part's `method` parameter, which must say what
    /// the calendar's `METHOD` says.
    pub method: String,
    /// The calendar text (`BEGIN:VCALENDAR`…).
    pub text: String,
}

/// The longest calendar part written.
const MAX_CALENDAR_PART: usize = 4 << 20;

/// A file attached to a message being written.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct OutgoingAttachment {
    /// The file's name, as the recipient sees it.
    pub name: String,
    /// Its type, guessed from its extension ([`content_type_for`]).
    pub content_type: String,
    pub bytes: Vec<u8>,
}

impl OutgoingAttachment {
    /// An attachment named `name` (made safe for a header), its type guessed from the name.
    pub fn new(name: &str, bytes: Vec<u8>) -> Self {
        let name = outgoing_name(name);
        let content_type = content_type_for(&name).to_owned();
        OutgoingAttachment { name, content_type, bytes }
    }
}

impl fmt::Debug for OutgoingAttachment {
    /// Without the content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutgoingAttachment").field("name", &self.name).field("content_type", &self.content_type).field("bytes", &self.bytes.len()).finish()
    }
}

impl Outgoing {
    /// Every address the message goes to (To, Cc and Bcc), for the SMTP envelope.
    pub fn recipients(&self) -> Vec<String> {
        self.to.iter().chain(&self.cc).chain(&self.bcc).map(|p| p.address.clone()).collect()
    }

    /// The attachments' total size, in bytes.
    pub fn attachments_size(&self) -> usize {
        attachments_size(&self.attachments)
    }

    /// About how large the written message is ([`estimated_size`]), its HTML version and
    /// pictures included.
    pub fn estimated_size(&self) -> usize {
        let html = self.html.as_ref().map_or(0, |h| {
            let images = h.images.iter().fold(0usize, |n, i| n.saturating_add(i.bytes.len().div_ceil(57).saturating_mul(78)).saturating_add(400));
            h.html.len().saturating_mul(2).saturating_add(images).saturating_add(400)
        });
        estimated_size(&self.text, &self.attachments).saturating_add(html)
    }
}

/// The attachments' total size, in bytes.
pub fn attachments_size(attachments: &[OutgoingAttachment]) -> usize {
    attachments.iter().fold(0usize, |n, a| n.saturating_add(a.bytes.len()))
}

/// About how large a message with this text and these attachments is once written, a little
/// more rather than less: base64 makes an attachment a third larger (76 characters and a line
/// end for each 57 bytes), plus each part's header and the message's.
pub fn estimated_size(text: &str, attachments: &[OutgoingAttachment]) -> usize {
    let parts = attachments.iter().fold(0usize, |n, a| n.saturating_add(a.bytes.len().div_ceil(57).saturating_mul(78)).saturating_add(400));
    parts.saturating_add(text.len().saturating_mul(2)).saturating_add(2048)
}

/// An attachment's name as it is written in the message: no folder, no control or invisible
/// character, no quote or backslash, at most 200 characters; `attachment` when nothing is left.
pub fn outgoing_name(name: &str) -> String {
    let leaf = clean_file_name(name);
    let s: String = leaf.chars().filter(|c| !matches!(c, '"' | '\\')).take(200).collect();
    let s = s.trim().to_owned();
    if s.is_empty() { "attachment".to_owned() } else { s }
}

/// The type of a file to send, from its extension; `application/octet-stream` when unknown.
pub fn content_type_for(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" | "jpe" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        "tif" | "tiff" => "image/tiff",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "htm" | "html" => "text/html",
        "ics" => "text/calendar",
        "vcf" => "text/vcard",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "gz" | "tgz" => "application/gzip",
        "doc" | "dot" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" | "pps" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "rtf" => "application/rtf",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        // A message is sent as a file (`message/rfc822` may not be base64-encoded).
        _ => "application/octet-stream",
    }
}

/// Whether the text the user wrote mentions an attachment (English or French): "attach…",
/// "pièce jointe", "ci-joint", "joint(e)(s)". Quoted lines (`>`) and a forwarded message are not
/// the user's words and are skipped.
pub fn mentions_attachment(text: &str) -> bool {
    let mut own = String::new();
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("---------- Forwarded message") || t.starts_with("-----Original Message") {
            break;
        }
        if t.starts_with('>') {
            continue;
        }
        own.push_str(&line.to_lowercase());
        own.push('\n');
    }
    if own.contains("attach") || own.contains("ci-joint") || own.contains("ci joint") {
        return true;
    }
    own.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "joint" | "jointe" | "joints" | "jointes"))
}

/// Writes the message (RFC 5322, plain text; `multipart/mixed` with its attachments) for SMTP. The
/// Bcc header is not written: Bcc recipients are only in the envelope. Returns the message and its
/// Message-ID.
pub fn build(out: &Outgoing) -> Result<(Vec<u8>, String), String> {
    write(out, false, false)
}

/// Writes the message for a provider's API (Microsoft Graph `sendMail`, Gmail `messages.send`),
/// which has no envelope: it takes the recipients from the To, Cc and Bcc headers, and removes
/// the Bcc header from what it delivers. Without it, Bcc recipients would get nothing.
pub fn build_for_api(out: &Outgoing) -> Result<(Vec<u8>, String), String> {
    write(out, true, false)
}

/// Writes a draft, to keep on the account's server: as [`build_for_api`] (the Bcc header kept,
/// so the draft remembers it), and it may have no recipient yet.
pub fn build_draft(out: &Outgoing) -> Result<(Vec<u8>, String), String> {
    write(out, true, true)
}

fn write(out: &Outgoing, with_bcc: bool, draft: bool) -> Result<(Vec<u8>, String), String> {
    if !draft && out.to.is_empty() && out.cc.is_empty() && out.bcc.is_empty() {
        return Err("The message has no recipient.".to_owned());
    }
    for p in std::iter::once(&out.from).chain(&out.to).chain(&out.cc).chain(&out.bcc) {
        if !address_is_valid(&p.address) {
            return Err(format!("\"{}\" is not an e-mail address.", p.address));
        }
    }
    let id = message_id(&out.from.address);
    let mut b = mail_builder::MessageBuilder::new().from(addr(&out.from)).subject(out.subject.clone()).message_id(id.clone());
    if !out.to.is_empty() {
        b = b.to(out.to.iter().map(addr).collect::<Vec<_>>());
    }
    if !out.cc.is_empty() {
        b = b.cc(out.cc.iter().map(addr).collect::<Vec<_>>());
    }
    if with_bcc && !out.bcc.is_empty() {
        b = b.bcc(out.bcc.iter().map(addr).collect::<Vec<_>>());
    }
    if let Some(r) = &out.in_reply_to {
        b = b.in_reply_to(r.clone());
    }
    if !out.references.is_empty() {
        b = b.references(out.references.clone());
    }
    let text = normalize_newlines(&out.text);
    if out.html.is_none() && out.calendar.is_none() {
        b = b.text_body(text);
        for a in &out.attachments {
            let (content_type, name) = attachment_type_and_name(a);
            b = b.attachment(content_type, name, a.bytes.clone());
        }
    } else {
        b = b.body(composed_body(text, out.html.as_ref(), out.calendar.as_ref(), &out.attachments)?);
    }
    let raw = b.write_to_vec().map_err(|e| format!("The message could not be written: {e}"))?;
    Ok((raw, id))
}

/// An attachment's type and name as they are written. The name goes again through
/// `outgoing_name`: a message that came back from a failed send keeps what it had.
fn attachment_type_and_name(a: &OutgoingAttachment) -> (String, String) {
    let name = outgoing_name(&a.name);
    let content_type = if a.content_type.is_empty() || !a.content_type.bytes().all(|c| c.is_ascii_graphic()) {
        content_type_for(&name).to_owned()
    } else {
        a.content_type.clone()
    };
    (content_type, name)
}

/// The body of a message in rich text or of a meeting message: `multipart/alternative` (the text;
/// then the HTML, in a `multipart/related` with its pictures when it has some; then the calendar,
/// RFC 6047), inside a `multipart/mixed` with the attachments when there are any.
fn composed_body(
    text: String,
    html: Option<&HtmlBody>,
    calendar: Option<&CalendarPart>,
    attachments: &[OutgoingAttachment],
) -> Result<MimePart<'static>, String> {
    use mail_builder::headers::content_type::ContentType;
    let mut alternatives = vec![MimePart::new("text/plain", text)];
    if let Some(html) = html {
        let html_part = MimePart::new("text/html", normalize_newlines(&html.html));
        let html_side = if html.images.is_empty() {
            html_part
        } else {
            let mut parts = Vec::with_capacity(html.images.len() + 1);
            parts.push(html_part);
            for image in &html.images {
                if !image.is_valid() {
                    return Err("A picture in the message could not be written.".to_owned());
                }
                parts.push(MimePart::new(image.content_type.to_ascii_lowercase(), image.bytes.clone()).inline().cid(image.content_id.clone()));
            }
            MimePart::new("multipart/related", parts)
        };
        alternatives.push(html_side);
    }
    if let Some(cal) = calendar {
        let method = cal.method.trim().to_ascii_uppercase();
        if method.is_empty() || method.len() > 20 || !method.bytes().all(|c| c.is_ascii_uppercase()) {
            return Err("The meeting message has no valid method.".to_owned());
        }
        if cal.text.len() > MAX_CALENDAR_PART || !cal.text.trim_start().starts_with("BEGIN:VCALENDAR") {
            return Err("The meeting message's calendar could not be written.".to_owned());
        }
        let calendar_type = ContentType::new("text/calendar").attribute("method", method).attribute("charset", "utf-8");
        alternatives.push(MimePart::new(calendar_type, cal.text.clone()));
    }
    let alternative = MimePart::new("multipart/alternative", alternatives);
    if attachments.is_empty() {
        return Ok(alternative);
    }
    let mut parts = Vec::with_capacity(attachments.len() + 1);
    parts.push(alternative);
    for a in attachments {
        let (content_type, name) = attachment_type_and_name(a);
        parts.push(MimePart::new(content_type, a.bytes.clone()).attachment(name));
    }
    Ok(MimePart::new("multipart/mixed", parts))
}

fn addr(p: &Person) -> mail_builder::headers::address::Address<'static> {
    if p.name.trim().is_empty() {
        mail_builder::headers::address::Address::from(p.address.clone())
    } else {
        mail_builder::headers::address::Address::from((p.name.clone(), p.address.clone()))
    }
}

fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// A Message-ID unique to this message: time, a counter and a per-run random key, at the sender's
/// domain. Never the computer's name (mail-builder's default).
pub fn message_id(from: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let domain = from.rsplit_once('@').map(|(_, d)| d).filter(|d| !d.is_empty()).unwrap_or("mailalm.invalid");
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    // RandomState is seeded by the system's randomness: the key differs from run to run.
    let mut h = RandomState::new().build_hasher();
    h.write_u128(nanos);
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("{:x}.{:016x}@{}", nanos, h.finish(), domain)
}

/// A plain check of an address: one `@`, something on each side, a dot in the domain, no spaces
/// or brackets. The server has the last word.
pub fn address_is_valid(a: &str) -> bool {
    let Some((local, domain)) = a.split_once('@') else { return false };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains('@')
        && a.len() <= 254
        && !a.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '(' | ')' | ',' | ';' | '"' | '[' | ']' | '\\'))
}

/// Reads a list of recipients typed by the user: `Name <a@b.c>, d@e.f; …`.
pub fn parse_recipients(input: &str) -> Result<Vec<Person>, String> {
    let (people, bad) = parse_recipients_lenient(input);
    match bad.first() {
        Some(item) => Err(format!("\"{}\" is not an e-mail address.", item)),
        None => Ok(people),
    }
}

/// [`parse_recipients`] for a draft: the recipients that are addresses, and the items typed that
/// are not (a name half typed in the field), in order.
pub fn parse_recipients_lenient(input: &str) -> (Vec<Person>, Vec<String>) {
    let (mut out, mut bad) = (Vec::new(), Vec::new());
    for item in split_recipients(input) {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let person = match (item.rfind('<'), item.rfind('>')) {
            (Some(open), Some(close)) if open < close => Person {
                name: item[..open].trim().trim_matches('"').trim().to_owned(),
                address: item[open + 1..close].trim().to_owned(),
            },
            _ => Person { name: String::new(), address: item.to_owned() },
        };
        if address_is_valid(&person.address) {
            out.push(person);
        } else {
            bad.push(item.to_owned());
        }
    }
    (out, bad)
}

/// Splits on commas and semicolons outside quotes and angle brackets.
fn split_recipients(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut angle) = (false, false);
    for c in input.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            '<' if !quoted => {
                angle = true;
                cur.push(c);
            }
            '>' if !quoted => {
                angle = false;
                cur.push(c);
            }
            ',' | ';' if !quoted && !angle => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// A person as typed in a recipient field.
pub fn format_person(p: &Person) -> String {
    if p.name.trim().is_empty() {
        p.address.clone()
    } else if p.name.contains([',', ';', '<', '>', '"']) {
        format!("\"{}\" <{}>", p.name.replace('"', ""), p.address)
    } else {
        format!("{} <{}>", p.name, p.address)
    }
}

/// What a reply starts with: to the sender (Reply-To first), or to everyone but me, the subject
/// with "Re: ", the thread's references and the quoted text.
pub fn reply(p: &Parsed, me: &Person, all: bool, date_line: &str) -> Outgoing {
    let first: Vec<Person> = if p.reply_to.is_empty() { vec![p.from.clone()] } else { p.reply_to.clone() };
    let mine = |x: &Person| x.address.eq_ignore_ascii_case(&me.address);
    let mut to: Vec<Person> = first.into_iter().filter(|x| !mine(x)).collect();
    let mut cc = Vec::new();
    if all {
        for x in p.to.iter().chain(&p.cc) {
            if !mine(x) && !to.iter().chain(&cc).any(|y: &Person| y.address.eq_ignore_ascii_case(&x.address)) {
                cc.push(x.clone());
            }
        }
    }
    if to.is_empty() {
        // Replying to my own message: to its recipients.
        to = p.to.iter().filter(|x| !mine(x)).cloned().collect();
    }
    let mut references = p.references.clone();
    if !p.message_id.is_empty() {
        references.push(p.message_id.clone());
    }
    Outgoing {
        from: me.clone(),
        to,
        cc,
        subject: prefixed("Re: ", &p.subject),
        text: format!("\n\n{} {} wrote:\n{}", date_line, p.from.display(), quote(&p.text)),
        in_reply_to: (!p.message_id.is_empty()).then(|| p.message_id.clone()),
        references,
        ..Outgoing::default()
    }
}

/// What a forward starts with: no recipient, "Fwd: ", and the original message's header and text.
/// The original's attachments are not carried over: the user attaches what should go on.
pub fn forward(p: &Parsed, me: &Person, date_line: &str) -> Outgoing {
    let list = |v: &[Person]| v.iter().map(format_person).collect::<Vec<_>>().join(", ");
    let mut header = format!("\n\n---------- Forwarded message ----------\nFrom: {}\nDate: {}\nSubject: {}\nTo: {}\n", format_person(&p.from), date_line, p.subject, list(&p.to));
    if !p.cc.is_empty() {
        header.push_str(&format!("Cc: {}\n", list(&p.cc)));
    }
    Outgoing { from: me.clone(), subject: prefixed("Fwd: ", &p.subject), text: format!("{header}\n{}", p.text), ..Outgoing::default() }
}

fn prefixed(prefix: &str, subject: &str) -> String {
    let lower = subject.to_lowercase();
    let p = prefix.trim().to_lowercase();
    if lower.starts_with(&p) || (prefix == "Fwd: " && (lower.starts_with("fw:") || lower.starts_with("tr:"))) || (prefix == "Re: " && lower.starts_with("re :")) {
        subject.to_owned()
    } else {
        format!("{prefix}{subject}")
    }
}

fn quote(text: &str) -> String {
    text.lines().map(|l| if l.starts_with('>') { format!(">{l}") } else { format!("> {l}") }).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests;
