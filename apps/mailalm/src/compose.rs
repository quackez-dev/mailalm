//! Writing a message, in its own window (PLAN.md sections 8, 9 and 12): rich text (the editor of
//! `mailalm_compose`, with its toolbar) or plain text, the account's signature (put above a
//! reply's quoted text, switched when the sender changes), its templates and quick replies,
//! attachments (Attach… or dropped on the window), Antidote's tools, drafts kept on the server,
//! and the checks before sending (the sender and its colour, recipients outside its domain, an
//! attachment mentioned but missing, the size the provider takes, Anti-Oups! when it is on). A
//! message sent waits for its undo delay, or for the time it is scheduled at (`send_queue`).
//!
//! The window follows the validated mockup (`Compose.dc.html`): the command bar (Send and its
//! "Send later" menu, Attach, Template, Signature, Antidote's group), the header rows (From with
//! the account's chip, To, Cc, Bcc, Subject), the formatting bar, the bands (a forgotten
//! attachment, questions, errors), the text, and the templates and quick replies on the right
//! when the window is wide enough.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat, TextWrapping};
use egui::text_edit::TextEditState;
use egui::{
    Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Galley, Id, Layout, Margin, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2,
    ViewportBuilder, ViewportCommand, ViewportId, pos2, vec2,
};
use mailalm_antidote::Tool;
use mailalm_compose::{
    Document, Editor, InlineImage, MAX_IMAGE_BYTES, Paragraph, RichEditor, Run, ToolbarIcon, ToolbarLook, ToolbarRequest, ToolbarState, html_body, html_body_to_send, import_html, plain_text,
    toolbar_with,
};
use mailalm_engine::SizeLimit;
use mailalm_mime::{Outgoing, OutgoingAttachment, format_person, mentions_attachment, parse_recipients};
use mailalm_model::{AccountId, Person};

use crate::antidote_ui::{Bridge, Field};
use crate::attachments::size_text;
use crate::autocomplete;
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::signatures::{self, Writing};
use crate::theme as t;
use crate::time;

/// The largest file read to be attached (the provider's limit is checked before sending).
const MAX_FILE: u64 = 40 * 1024 * 1024;
/// The most files attached to one message.
const MAX_FILES: usize = 100;
/// The window's width from which the templates and quick replies are shown on the right.
const WIDE: f32 = 940.0;
/// The width of that panel.
const SIDE: f32 = 300.0;
/// The widest the text column grows (the mockup's 760 points).
const TEXT_WIDTH: f32 = 760.0;

/// The message's text: rich (the editor and its toolbar) or plain.
pub enum Body {
    Rich(Box<Rich>),
    Plain(String),
}

pub struct Rich {
    pub editor: Editor,
    pub toolbar: ToolbarState,
}

impl Body {
    fn rich(doc: Document) -> Body {
        Body::Rich(Box::new(Rich { editor: Editor::from_document(doc), toolbar: ToolbarState::default() }))
    }

    /// The text as sent (the plain-text alternative of a rich message).
    fn text(&self) -> String {
        match self {
            Body::Rich(r) => plain_text(r.editor.document()),
            Body::Plain(s) => s.clone(),
        }
    }
}

/// An account a message can go out from, as the window shows it.
pub struct AccountChoice {
    pub id: AccountId,
    pub name: String,
    pub address: String,
    pub color: Color32,
    pub limit: SizeLimit,
}

/// What every compose window is shown with.
pub struct ComposeCtx<'a> {
    pub accounts: &'a [AccountChoice],
    pub writing: &'a [Writing],
    /// The people search of the recipient fields (K1).
    pub people: &'a autocomplete::People<'a>,
    /// Antidote's connector is installed.
    pub antidote: bool,
    /// Anti-Oups! checks each message before it goes.
    pub anti_oups: bool,
    /// The undo delay of a message sent, in seconds (said in the "Send later" menu).
    pub undo_delay: u32,
    /// CraftTools: UI-4. Whether an address corresponds with an account, as its cached mail
    /// shows (`AccountState::knows`): changing the sender asks first when a recipient doesn't.
    pub known: &'a dyn Fn(AccountId, &str) -> bool,
}

impl ComposeCtx<'_> {
    fn writing(&self, id: AccountId) -> Option<&Writing> {
        self.writing.iter().find(|w| w.account == id)
    }

    fn account(&self, id: AccountId) -> Option<&AccountChoice> {
        self.accounts.iter().find(|a| a.id == id)
    }
}

/// What the window asks the main window to do.
pub enum ComposeAction {
    None,
    /// Send now (after the undo delay).
    Send(Box<Outgoing>),
    /// Send at this time (UTC seconds).
    Schedule(Box<Outgoing>, i64),
    /// Keep this as the window's draft on the server.
    SaveDraft(Box<Outgoing>),
    /// The window was closed with something written: its draft is saved, then it is forgotten.
    Close(Box<Outgoing>),
    Discard,
}

/// What the answer to a save of a window's draft comes to ([`Compose::draft_answered`]).
#[derive(Debug, PartialEq, Eq)]
pub enum DraftAnswer {
    /// The save under way: kept as the window's draft (`Ok`), or why it was not.
    Current(Result<(), String>),
    /// An older save, given up waiting for: nothing more to do, or this draft to delete on the
    /// server (it was made after all, and the window keeps another one).
    Old(Option<String>),
}

/// CraftTools: UI-4. A change of sender waiting for the user's confirmation: the account
/// chosen, and the recipients who never wrote to it.
struct SwitchAsk {
    to: AccountId,
    strangers: Vec<String>,
}

/// When a message is to go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum When {
    Now,
    At(i64),
}

/// The "Send later" form.
#[derive(Default)]
struct Later {
    date: String,
    time: String,
}

pub struct Compose {
    pub id: u64,
    pub account: AccountId,
    from: Person,
    to: String,
    cc: String,
    bcc: String,
    show_cc: bool,
    show_bcc: bool,
    /// A reply: the account it was started from (the one that received the message).
    reply_account: Option<AccountId>,
    subject: String,
    body: Body,
    in_reply_to: Option<String>,
    references: Vec<String>,
    attachments: Vec<OutgoingAttachment>,
    error: Option<String>,
    notice: Option<String>,
    /// The user asked to discard a window with something in it.
    confirm_discard: bool,
    /// The window was asked to close while the recipients hold something that isn't an address
    /// (what, as shown): the question band is up; a second close goes on.
    confirm_close: Option<String>,
    /// The text mentions an attachment and there is none: asked before sending.
    confirm_no_attachment: Option<When>,
    /// CraftTools: UI-4. Another sender chosen, asked about first.
    confirm_switch: Option<SwitchAsk>,
    /// The band about a forgotten attachment was answered "Ignore": not said or asked again.
    attachment_ignored: bool,
    /// Whether the text mentions an attachment, for the text that has this fingerprint.
    mention: Option<(u64, bool)>,
    /// The templates' previews, by their HTML.
    previews: Vec<(String, String)>,
    /// Waiting for Anti-Oups!'s answer before sending.
    checking: Option<When>,
    /// Anti-Oups! could not check: the user may send anyway.
    unchecked: Option<When>,
    later: Option<Later>,
    focus_set: bool,
    /// Something was written or changed since the window opened.
    touched: bool,
    revision: u64,
    /// The draft kept on the server: its account and what names it there.
    pub draft: Option<(AccountId, String)>,
    /// The save of its draft under way: its request, and when it was asked (the interface's
    /// clock). One at a time, so that one window never makes two drafts on the server.
    pub draft_saving: Option<(u64, f64)>,
    /// The text to keep next, asked while a save was under way: saved once that one is answered.
    pub draft_next: Option<Box<Outgoing>>,
    /// CraftTools: D-1. The [`mark`] of the message the save under way keeps, and of the one the
    /// last save kept: whether the window has changes its draft lacks ([`Compose::unsaved`]).
    pub saving_mark: Option<u64>,
    saved_mark: Option<u64>,
    /// Closed: waiting for its draft to be saved, not shown.
    pub closing: bool,
    antidote: Bridge,
    focus: Field,
    /// The plain-text signature put in, to switch it.
    plain_signature: Option<String>,
}

/// CraftTools: D-1. A fingerprint of a message as a draft keeps it: its sender, recipients,
/// subject, texts and pictures, and its files by name, type and size (a file attached can't be
/// changed, only added or taken out). Two drafts with the same mark are the same.
pub fn mark(o: &Outgoing) -> u64 {
    let parts = MarkParts {
        from: &o.from,
        to: &o.to,
        cc: &o.cc,
        bcc: &o.bcc,
        subject: &o.subject,
        text: &o.text,
        html: o.html.as_ref(),
        attachments: &o.attachments,
    };
    parts.mark()
}

/// What [`mark`] reads, from a message or from a window.
struct MarkParts<'a> {
    from: &'a Person,
    to: &'a [Person],
    cc: &'a [Person],
    bcc: &'a [Person],
    subject: &'a str,
    text: &'a str,
    html: Option<&'a mailalm_mime::HtmlBody>,
    attachments: &'a [OutgoingAttachment],
}

impl MarkParts<'_> {
    fn mark(&self) -> u64 {
        let mut h = DefaultHasher::new();
        let people = |h: &mut DefaultHasher, list: &[Person]| {
            list.len().hash(h);
            for p in list {
                p.name.hash(h);
                p.address.hash(h);
            }
        };
        people(&mut h, std::slice::from_ref(self.from));
        people(&mut h, self.to);
        people(&mut h, self.cc);
        people(&mut h, self.bcc);
        self.subject.hash(&mut h);
        self.text.hash(&mut h);
        match self.html {
            Some(b) => {
                b.html.hash(&mut h);
                for i in &b.images {
                    i.content_id.hash(&mut h);
                    i.bytes.len().hash(&mut h);
                }
            }
            None => 0u8.hash(&mut h),
        }
        for a in self.attachments {
            a.name.hash(&mut h);
            a.content_type.hash(&mut h);
            a.bytes.len().hash(&mut h);
        }
        h.finish()
    }
}

/// A new message's text: a line to write on, an empty line (the signature goes below).
pub fn new_document() -> Document {
    Document::from_text("\n")
}

/// A reply's text: two lines to write on, an empty line, the attribution ("On …, … wrote:"),
/// then the message replied to, quoted.
pub fn reply_document(attribution: &str, original: Document) -> Document {
    let mut paragraphs = vec![Paragraph::default(), Paragraph::default(), Paragraph::default(), Paragraph::new(vec![Run::plain(attribution)])];
    let quoted = original.quoted();
    paragraphs.extend(quoted.paragraphs);
    Document::from_parts(paragraphs, quoted.images)
}

/// A forward's text: lines to write on, then the original's header and text, quoted.
pub fn forward_document(header: &[String], original: Document) -> Document {
    let mut inner: Vec<Paragraph> = header.iter().map(|line| Paragraph::new(vec![Run::plain(line.as_str())])).collect();
    inner.push(Paragraph::default());
    inner.extend(original.paragraphs);
    let quoted = Document::from_parts(inner, original.images).quoted();
    let mut paragraphs = vec![Paragraph::default(), Paragraph::default(), Paragraph::default()];
    paragraphs.extend(quoted.paragraphs);
    Document::from_parts(paragraphs, quoted.images)
}

/// A received message's text as a document: its HTML (with the pictures it shows), else its
/// plain text.
pub fn document_of(text: &str, html: Option<&mailalm_mime::HtmlBody>) -> Document {
    match html {
        Some(h) => import_html(&h.html, &editor_images(&h.images)),
        None => Document::from_text(text),
    }
}

/// The MIME writer's pictures as the editor takes them (checked by their content).
pub fn editor_images(images: &[mailalm_mime::InlineImage]) -> Vec<InlineImage> {
    images.iter().filter_map(|i| InlineImage::with_content_id(i.bytes.clone(), &i.content_id).ok()).collect()
}

impl Compose {
    /// A window for a message: `doc` is its text when the caller built it (a reply, a forward,
    /// a template), else the text of `o` (its HTML version when it has one). `error` says why a
    /// message came back; `plain` writes in plain text.
    pub fn new(id: u64, account: AccountId, o: &Outgoing, error: Option<String>, doc: Option<Document>, plain: bool) -> Self {
        let list = |v: &[Person]| v.iter().map(format_person).collect::<Vec<_>>().join(", ");
        let doc = doc.or_else(|| o.html.as_ref().map(|h| import_html(&h.html, &editor_images(&h.images))));
        let body = match doc {
            Some(d) if plain => Body::Plain(plain_text(&d)),
            Some(d) => Body::rich(d),
            None if plain => Body::Plain(o.text.clone()),
            None => Body::rich(Document::from_text(&o.text)),
        };
        let touched = error.is_some();
        let mut c = Self {
            id,
            account,
            from: o.from.clone(),
            to: list(&o.to),
            cc: list(&o.cc),
            bcc: list(&o.bcc),
            show_cc: !o.cc.is_empty(),
            show_bcc: !o.bcc.is_empty(),
            reply_account: o.in_reply_to.as_ref().map(|_| account),
            subject: o.subject.clone(),
            body,
            in_reply_to: o.in_reply_to.clone(),
            references: o.references.clone(),
            attachments: o.attachments.clone(),
            error,
            notice: None,
            confirm_discard: false,
            confirm_close: None,
            confirm_no_attachment: None,
            confirm_switch: None,
            attachment_ignored: false,
            mention: None,
            previews: Vec::new(),
            checking: None,
            unchecked: None,
            later: None,
            focus_set: false,
            touched,
            revision: 0,
            draft: None,
            draft_saving: None,
            draft_next: None,
            saving_mark: None,
            saved_mark: None,
            closing: false,
            antidote: Bridge::default(),
            focus: Field::Body,
            plain_signature: None,
        };
        c.revision = c.editor_revision();
        c
    }

    fn editor_revision(&self) -> u64 {
        match &self.body {
            Body::Rich(r) => r.editor.revision(),
            Body::Plain(_) => 0,
        }
    }

    /// Puts the account's signature in (a new message, a reply, a forward). Not an edit: it is
    /// not undone with Ctrl+Z.
    pub fn put_signature(&mut self, writing: Option<&Writing>) {
        let html = writing.map(|w| w.signature.as_str()).unwrap_or("");
        match &mut self.body {
            Body::Rich(r) => {
                r.editor.set_signature(writing.and_then(Writing::signature_document).as_ref());
                let doc = r.editor.document().clone();
                r.editor.set_document(doc);
            }
            Body::Plain(s) => {
                let new = signatures::signature_text(html);
                *s = signatures::place_plain(s, self.plain_signature.as_deref(), new.as_deref());
                self.plain_signature = new;
            }
        }
        self.revision = self.editor_revision();
    }

    /// The answer to save `request` of its draft, from `account`: what names the draft there, or
    /// why it was not kept. The save under way is kept as its draft (in place of the one it
    /// replaced); an older one, given up waiting for, is kept only if the window has no other
    /// draft and none under way, else it is to delete.
    pub fn draft_answered(&mut self, account: AccountId, request: u64, result: Result<String, String>) -> DraftAnswer {
        if self.draft_saving.is_some_and(|(r, _)| r == request) {
            self.draft_saving = None;
            let mark = self.saving_mark.take();
            return DraftAnswer::Current(result.map(|id| {
                self.draft = Some((account, id));
                self.saved_mark = mark;
                self.notice = Some(trf!("Draft saved in Drafts at {clock}.", clock = time::clock(time::now())));
            }));
        }
        match result {
            Ok(id) if self.draft_saving.is_none() && self.draft.is_none() => {
                self.draft = Some((account, id));
                DraftAnswer::Old(None)
            }
            Ok(id) => DraftAnswer::Old(Some(id)),
            Err(_) => DraftAnswer::Old(None),
        }
    }

    /// Its draft could not be kept on the server: said in the window.
    pub fn draft_failed(&mut self, error: String) {
        self.notice = None;
        self.error = Some(error);
    }

    /// Back from the undo queue or the schedule: shown again as it was.
    pub fn reopen(&mut self, notice: &str) {
        self.closing = false;
        self.focus_set = false;
        self.notice = Some(notice.to_owned());
        self.touched = true;
    }

    /// Back after its draft could not be saved when it was closed.
    pub fn reopen_with_error(&mut self, error: String) {
        self.closing = false;
        self.focus_set = false;
        self.error = Some(error);
    }

    /// Ends the conversation with Antidote (the message went or the window closed).
    pub fn close_antidote(&mut self) {
        self.antidote.close();
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// CraftTools: D-1. Something was written that the window's draft lacks: nothing kept yet,
    /// or changed since the last draft kept.
    pub fn unsaved(&self) -> bool {
        self.has_content() && self.saved_mark != Some(self.current_mark())
    }

    /// CraftTools: D-1. The message as a draft keeps it (what isn't an address left out).
    pub fn draft_message(&self) -> Result<Outgoing, String> {
        self.outgoing(true)
    }

    /// CraftTools: D-1. The first recipient typed, for a message without a subject.
    pub fn first_recipient(&self) -> Option<Person> {
        [&self.to, &self.cc, &self.bcc].iter().find_map(|f| mailalm_mime::parse_recipients_lenient(f).0.into_iter().next())
    }

    /// The [`mark`] of the message as written now, without copying its attachments.
    fn current_mark(&self) -> u64 {
        let parse = |field: &str| mailalm_mime::parse_recipients_lenient(field).0;
        let (text, html) = match &self.body {
            Body::Rich(r) => (plain_text(r.editor.document()), Some(html_body(r.editor.document()))),
            Body::Plain(s) => (s.clone(), None),
        };
        let (to, cc, bcc) = (parse(&self.to), parse(&self.cc), parse(&self.bcc));
        let parts = MarkParts {
            from: &self.from,
            to: &to,
            cc: &cc,
            bcc: &bcc,
            subject: self.subject.trim(),
            text: &text,
            html: html.as_ref(),
            attachments: &self.attachments,
        };
        parts.mark()
    }

    fn has_content(&self) -> bool {
        self.touched || self.editor_revision() != self.revision
    }

    /// The message as written. `draft`: it may have no recipient yet, what is typed in the
    /// recipients that isn't an address ([`Compose::not_addresses`]) is left out of it, and its
    /// pictures are kept as they are (one made smaller can be made larger again); else the
    /// pictures made smaller are sent at the size chosen (`html_body_to_send`).
    fn outgoing(&self, draft: bool) -> Result<Outgoing, String> {
        let parse = |field: &str| if draft { Ok(mailalm_mime::parse_recipients_lenient(field).0) } else { parse_recipients(field) };
        let to = parse(&self.to)?;
        let cc = parse(&self.cc)?;
        let bcc = parse(&self.bcc)?;
        if !draft && to.is_empty() && cc.is_empty() && bcc.is_empty() {
            return Err(tr("Add at least one recipient.").to_owned());
        }
        let (text, html) = match &self.body {
            Body::Rich(r) => {
                let doc = r.editor.document();
                (plain_text(doc), Some(if draft { html_body(doc) } else { html_body_to_send(doc) }))
            }
            Body::Plain(s) => (s.clone(), None),
        };
        Ok(Outgoing {
            from: self.from.clone(),
            to,
            cc,
            bcc,
            subject: self.subject.trim().to_owned(),
            text,
            in_reply_to: self.in_reply_to.clone(),
            references: self.references.clone(),
            attachments: self.attachments.clone(),
            calendar: None,
            html,
        })
    }

    /// What is typed in the recipients that isn't an address (`joce`, a name half typed): a
    /// draft is kept without it.
    fn not_addresses(&self) -> Vec<String> {
        [&self.to, &self.cc, &self.bcc].iter().flat_map(|f| mailalm_mime::parse_recipients_lenient(f).1).collect()
    }

    /// What counts against the account's limit, and the limit.
    fn measure(limit: SizeLimit, o: &Outgoing) -> (usize, usize) {
        match limit {
            SizeLimit::Attachments(max) => (o.attachments_size(), max),
            SizeLimit::Message(max) => (o.estimated_size(), max),
        }
    }

    /// What is wrong with the message's weight for this account, if anything.
    fn over_limit(limit: SizeLimit, o: &Outgoing) -> Option<String> {
        let (used, max) = Self::measure(limit, o);
        if used <= max {
            return None;
        }
        Some(match limit {
            SizeLimit::Attachments(_) => trf!("The attachments weigh {used}: this account sends at most {max}. Remove one, or share the file by a link.", used = size_text(used), max = size_text(max)),
            SizeLimit::Message(_) => trf!("The message would weigh about {used}: MailALM sends at most {max} from an Outlook account for now. Remove or shrink an attachment or a picture, or share the file by a link.", used = size_text(used), max = size_text(max)),
        })
    }

    /// The recipients outside the sender's domain.
    fn external(&self) -> Vec<String> {
        let own = self.from.address.rsplit_once('@').map(|(_, d)| d.to_ascii_lowercase()).unwrap_or_default();
        [&self.to, &self.cc, &self.bcc]
            .iter()
            .flat_map(|f| parse_recipients(f).unwrap_or_default())
            .filter(|p| p.address.rsplit_once('@').is_some_and(|(_, d)| d.to_ascii_lowercase() != own))
            .map(|p| p.address)
            .collect()
    }

    /// The Send button's checks, then the message goes (now or at its time): the recipients and
    /// addresses, the size the account takes, a time to come, an attachment mentioned but
    /// missing (asked unless `attachment_ok`), Anti-Oups! when it is on (unless `checked`).
    /// Antidote's own `envoi` comes through here too.
    fn request_send(&mut self, ctx: &egui::Context, cx: &ComposeCtx<'_>, when: When, attachment_ok: bool, checked: bool) -> ComposeAction {
        self.error = None;
        let o = match self.outgoing(false) {
            Ok(o) => o,
            Err(e) => {
                self.error = Some(e);
                return ComposeAction::None;
            }
        };
        let Some(account) = cx.account(self.account) else {
            self.error = Some(tr("This account is no longer in MailALM.").to_owned());
            return ComposeAction::None;
        };
        if let Some(e) = Self::over_limit(account.limit, &o) {
            self.error = Some(e);
            return ComposeAction::None;
        }
        if let When::At(at) = when
            && at <= time::now()
        {
            self.error = Some(tr("That time has passed: choose one to come.").to_owned());
            return ComposeAction::None;
        }
        if !attachment_ok && !self.attachment_ignored && o.attachments.is_empty() && (mentions_attachment(&o.text) || mentions_attachment(&o.subject)) {
            self.confirm_no_attachment = Some(when);
            return ComposeAction::None;
        }
        if !checked && cx.anti_oups && cx.antidote && !self.antidote.missing {
            if self.antidote.anti_oups(ctx, &o.subject, &o.text, &o.recipients()) {
                self.checking = Some(when);
                self.notice = Some(tr("Antidote's Anti-Oups! is checking the message…").to_owned());
            } else {
                self.unchecked = Some(when);
            }
            return ComposeAction::None;
        }
        self.later = None;
        match when {
            When::Now => ComposeAction::Send(Box::new(o)),
            When::At(at) => ComposeAction::Schedule(Box::new(o), at),
        }
    }

    /// Adds files from the computer; a file that cannot be attached is said.
    fn attach(&mut self, paths: &[PathBuf]) {
        let mut problems: Vec<String> = Vec::new();
        for path in paths {
            if self.attachments.len() >= MAX_FILES {
                problems.push(trf!("At most {count} files can be attached.", count = MAX_FILES));
                break;
            }
            match read_file(path, MAX_FILE) {
                Ok((name, bytes)) => self.attachments.push(OutgoingAttachment::new(&name, bytes)),
                Err(e) => problems.push(e),
            }
        }
        self.confirm_no_attachment = None;
        self.touched = true;
        self.error = (!problems.is_empty()).then(|| problems.join(" "));
    }

    /// A picture from the computer, in the rich text at the caret.
    fn insert_picture(&mut self) {
        let Some(picked) = pick_picture() else { return };
        let Body::Rich(r) = &mut self.body else { return };
        if let Err(e) = picked.and_then(|image| r.editor.insert_image(image).map_err(|e| e.to_string())) {
            self.error = Some(e);
        }
    }

    /// Text put in at the caret (a template's or a quick reply's).
    fn insert(&mut self, ctx: &egui::Context, doc: &Document) {
        let id = self.body_id();
        match &mut self.body {
            Body::Rich(r) => r.editor.insert_document(doc),
            Body::Plain(s) => insert_at_caret(ctx, id, s, &plain_text(doc)),
        }
        self.touched = true;
    }

    fn body_id(&self) -> Id {
        Id::unique(("mailalm-compose-body", self.id))
    }

    fn subject_id(&self) -> Id {
        Id::unique(("mailalm-compose-subject", self.id))
    }

    /// CraftTools: UI-4. Another sender chosen in the From menu: at once when every recipient
    /// corresponds with that account, else asked first (PLAN 4.3).
    fn ask_switch(&mut self, cx: &ComposeCtx<'_>, id: AccountId) {
        let strangers = self.strangers(cx.known, id);
        if strangers.is_empty() {
            self.switch_account(cx, id);
        } else {
            self.confirm_switch = Some(SwitchAsk { to: id, strangers });
        }
    }

    /// CraftTools: UI-4. The recipients (To, Cc, Bcc) who never wrote to `account`, each once,
    /// as shown ("Ana Lima <ana@client.example>").
    fn strangers(&self, known: &dyn Fn(AccountId, &str) -> bool, account: AccountId) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        for p in [&self.to, &self.cc, &self.bcc].iter().flat_map(|f| mailalm_mime::parse_recipients_lenient(f).0) {
            let key = p.address.trim().to_lowercase();
            if seen.contains(&key) || known(account, p.address.as_str()) {
                continue;
            }
            seen.push(key);
            out.push(format_person(&p));
        }
        out
    }

    /// CraftTools: UI-4. The confirmation of another sender ("Send from another account?"): the
    /// account it was and the one chosen, with their colours; who never wrote to the one chosen,
    /// and the account that received the message answered. Keeping the sender is the default
    /// (Escape, a click beside the dialog).
    fn switch_dialog(&mut self, ctx: &egui::Context, cx: &ComposeCtx<'_>) {
        let Some(ask) = &self.confirm_switch else { return };
        let Some(new) = cx.account(ask.to) else {
            self.confirm_switch = None;
            return;
        };
        let old = cx.account(self.account);
        let old_name = old.map_or_else(|| self.from.address.clone(), |a| a.name.clone());
        let first = ask.strangers.first().cloned().unwrap_or_default();
        let mut warning = match ask.strangers.len() {
            0 | 1 => trf!("{person} has never written to your {account} account.", person = first, account = new.name),
            n => trf!("{person} and {count} others have never written to your {account} account.", person = first, count = n - 1, account = new.name),
        };
        if let Some(received) = self.reply_account.filter(|r| *r != ask.to).and_then(|r| cx.account(r)) {
            warning.push(' ');
            warning.push_str(&trf!("This message answers mail received by {account}.", account = received.name));
        }
        let row = |ui: &mut Ui, label: &str, color: Color32, name: &str, address: &str| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_sized(vec2(36.0, 18.0), egui::Label::new(RichText::new(label).size(13.0).color(t::muted())));
                let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                ui.painter().rect_filled(r, 3.0, color);
                ui.label(RichText::new(name).font(fonts::semibold(13.0)).color(t::text()));
                ui.label(RichText::new(address).size(13.0).color(t::muted()));
            });
        };
        let mut answer: Option<bool> = None;
        let modal = crate::ui::dialog::modal(Id::unique(("mailalm-switch-sender", self.id))).show(ctx, |ui| {
            ui.set_width(crate::ui::dialog::WIDTH);
            ui.spacing_mut().item_spacing.y = 0.0;
            crate::ui::dialog::heading(ui, Icon::Swap, t::warn(), tr("Send from another account?"));
            Frame::new().inner_margin(Margin { left: 22, right: 22, top: 16, bottom: 0 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                row(ui, tr("Was"), old.map_or(t::faint(), |a| a.color), &old_name, old.map_or(self.from.address.as_str(), |a| a.address.as_str()));
                row(ui, tr("Now"), new.color, &new.name, &new.address);
            });
            crate::ui::dialog::warning(ui, &warning);
            crate::ui::dialog::footer(ui, 18.0, |ui| {
                if crate::ui::dialog::quiet(ui, &trf!("Send from {account}", account = new.name)).clicked() {
                    answer = Some(true);
                }
                if crate::ui::dialog::safe(ui, &trf!("Keep {account}", account = old_name)).clicked() {
                    answer = Some(false);
                }
            });
        });
        if answer.is_none() && modal.should_close() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                let to = ask.to;
                self.confirm_switch = None;
                self.switch_account(cx, to);
            }
            Some(false) => self.confirm_switch = None,
            None => {}
        }
    }

    /// Another sender: its address, and its signature in place of the other's.
    fn switch_account(&mut self, cx: &ComposeCtx<'_>, id: AccountId) {
        let Some(a) = cx.account(id) else { return };
        self.account = id;
        self.from = Person { name: String::new(), address: a.address.clone() };
        self.switch_signature(cx.writing(id));
        self.touched = true;
        self.error = None;
    }

    /// `writing`'s signature, with its pictures, in place of the one there (an edit Ctrl+Z undoes
    /// in rich text); `None`, or an empty signature, takes it out.
    fn switch_signature(&mut self, writing: Option<&Writing>) {
        let html = writing.map(|w| w.signature.as_str()).unwrap_or("");
        match &mut self.body {
            Body::Rich(r) => r.editor.set_signature(writing.and_then(Writing::signature_document).as_ref()),
            Body::Plain(s) => {
                let new = signatures::signature_text(html);
                *s = signatures::place_plain(s, self.plain_signature.as_deref(), new.as_deref());
                self.plain_signature = new;
            }
        }
    }

    /// The message has its signature in.
    fn has_signature(&self) -> bool {
        match &self.body {
            Body::Rich(r) => r.editor.document().paragraphs.iter().any(|p| p.signature),
            Body::Plain(s) => self.plain_signature.as_deref().is_some_and(|sig| !sig.is_empty() && s.contains(sig)),
        }
    }

    /// The text (or the subject) mentions an attachment and none is attached. Read again only when
    /// the text changes.
    fn forgot_attachment(&mut self) -> bool {
        if !self.attachments.is_empty() {
            return false;
        }
        let mut h = DefaultHasher::new();
        self.subject.hash(&mut h);
        match &self.body {
            Body::Rich(r) => (0u8, r.editor.revision()).hash(&mut h),
            Body::Plain(s) => (1u8, s).hash(&mut h),
        }
        let key = h.finish();
        if let Some((k, mentioned)) = self.mention
            && k == key
        {
            return mentioned;
        }
        let mentioned = mentions_attachment(&self.body.text()) || mentions_attachment(&self.subject);
        self.mention = Some((key, mentioned));
        mentioned
    }

    /// Files from the computer, chosen in the system's dialog.
    fn pick_attachments(&mut self) {
        if let Some(paths) = rfd::FileDialog::new().set_title(tr("Attach files")).pick_files() {
            self.attach(&paths);
        }
    }

    /// A template's or a quick reply's text at the caret; a template's subject when there is none.
    fn use_template(&mut self, ctx: &egui::Context, subject: String, doc: &Document) {
        if self.subject.trim().is_empty() && !subject.trim().is_empty() {
            self.subject = subject;
        }
        self.insert(ctx, doc);
    }

    /// Rich text to plain text (formatting and pictures go) or back.
    fn switch_mode(&mut self, cx: &ComposeCtx<'_>) {
        let writing = cx.writing(self.account);
        let html = writing.map(|w| w.signature.as_str()).unwrap_or("");
        let body = std::mem::replace(&mut self.body, Body::Plain(String::new()));
        self.body = match body {
            Body::Rich(r) => {
                let text = plain_text(r.editor.document());
                self.plain_signature = signatures::signature_text(html).filter(|s| text.contains(s.as_str()));
                Body::Plain(text)
            }
            Body::Plain(s) => {
                // The signature comes back as the editor's own, where it belongs.
                let had = self.plain_signature.take();
                let text = signatures::place_plain(&s, had.as_deref(), None);
                let mut rich = Rich { editor: Editor::from_document(Document::from_text(&text)), toolbar: ToolbarState::default() };
                if had.is_some() {
                    rich.editor.set_signature(writing.and_then(Writing::signature_document).as_ref());
                }
                Body::Rich(Box::new(rich))
            }
        };
        self.touched = true;
    }

    /// Shows the window (while it is not closing).
    pub fn show(&mut self, ctx: &egui::Context, cx: &ComposeCtx<'_>) -> ComposeAction {
        let title = if self.subject.trim().is_empty() { tr("New message").to_owned() } else { self.subject.trim().to_owned() };
        let builder = ViewportBuilder::default()
            .with_title(format!("{title} · MailALM"))
            .with_app_id("mailalm")
            // Its own icon in the taskbar, as the main window's.
            .with_icon(crate::app_icon::icon())
            .with_inner_size([1120.0, 780.0])
            .with_min_inner_size([560.0, 420.0])
            .with_drag_and_drop(true);
        ctx.show_viewport_immediate(ViewportId::from_hash_of(("mailalm-compose", self.id)), builder, |ui, _class| {
            let ctx = ui.ctx().clone();
            let mut action = ComposeAction::None;

            // Antidote's requests, on this window's text.
            self.antidote.process(&mut self.subject, &mut self.body, self.focus, &title, !self.closing);
            self.after_antidote(&ctx, cx, &mut action);

            if ctx.input(|i| i.viewport().close_requested()) {
                if !self.has_content() {
                    return ComposeAction::Discard;
                }
                // Something typed in the recipients that isn't an address: asked once (a second
                // close goes on), the draft then kept without it.
                if self.confirm_close.is_none() && !self.not_addresses().is_empty() {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    self.confirm_close = Some(self.not_addresses().join(", "));
                } else {
                    match self.outgoing(true) {
                        Ok(o) => {
                            self.closing = true;
                            return ComposeAction::Close(Box::new(o));
                        }
                        Err(e) => {
                            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                            self.error = Some(trf!("The draft could not be kept: {error} Correct it, or Discard.", error = e));
                        }
                    }
                }
            }
            // Files dropped on this window: attached. Only their paths are taken here; each file
            // is read with a size cap (`read_file`).
            let (dropped, hovering): (Vec<PathBuf>, bool) =
                ctx.input(|i| (i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect(), !i.raw.hovered_files.is_empty()));
            if !dropped.is_empty() {
                self.attach(&dropped);
            }
            self.command_bar(ui, &ctx, cx, &mut action);
            if ctx.content_rect().width() >= WIDE {
                self.side_panel(ui, &ctx, cx);
            }
            egui::CentralPanel::default().frame(Frame::new().fill(t::panel())).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                self.header_rows(ui, cx);
                self.format_row(ui, cx);
                self.banners(ui, &ctx, cx, &mut action);
                self.attachment_list(ui, cx);
                self.body_area(ui);
            });
            // CraftTools: UI-4. Another sender, asked about.
            self.switch_dialog(&ctx, cx);
            if hovering {
                let screen = ctx.content_rect();
                let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique(("mailalm-compose-drop", self.id))));
                painter.rect_filled(screen, 0.0, Color32::from_black_alpha(150));
                painter.text(screen.center(), Align2::CENTER_CENTER, tr("Drop to attach"), fonts::semibold(22.0), t::text());
            }
            action
        })
    }

    /// What Antidote asked during this frame.
    fn after_antidote(&mut self, ctx: &egui::Context, cx: &ComposeCtx<'_>, action: &mut ComposeAction) {
        let r = &mut self.antidote.requests;
        let (to_front, select, ended, reply, send) = (std::mem::take(&mut r.to_front), r.select.take(), r.ended.take(), r.reply.take(), std::mem::take(&mut r.send));
        if to_front {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        if let Some((field, range)) = select {
            match (field, &self.body) {
                (Field::Subject, _) => select_chars(ctx, self.subject_id(), &self.subject, range),
                (Field::Body, Body::Plain(s)) => select_chars(ctx, self.body_id(), s, range),
                (Field::Body, Body::Rich(_)) => {}
            }
        }
        if let Some(ended) = ended {
            if let Some(e) = ended {
                self.notice = None;
                self.error = Some(trf!("Antidote: {error}", error = e));
            }
            if let Some(when) = self.checking.take() {
                self.unchecked = Some(when);
            }
        }
        if let Some(reply) = reply
            && let Some(when) = self.checking.take()
        {
            self.notice = None;
            if let Some(code) = &reply.error_code {
                self.error = Some(trf!("Anti-Oups! could not check the message ({code}).", code = code));
                self.unchecked = Some(when);
            } else if reply.should_open_corrector() {
                self.antidote.launch(ctx, Tool::Corrector);
                self.notice = Some(tr("Anti-Oups! found something to look at: Antidote's corrector is open. Send again when you are ready.").to_owned());
            } else {
                *action = self.request_send(ctx, cx, when, true, true);
            }
        }
        if send {
            // Antidote just checked it: the Send button's other checks, then it goes.
            *action = self.request_send(ctx, cx, When::Now, false, true);
        }
        if self.editor_revision() != self.revision {
            self.touched = true;
        }
    }

    /// The command bar: Send and its "Send later" menu; Attach, Template, Signature; Antidote's
    /// group when it is installed; Save draft and Discard at the right end.
    fn command_bar(&mut self, ui: &mut Ui, ctx: &egui::Context, cx: &ComposeCtx<'_>, action: &mut ComposeAction) {
        let frame = Frame::new().fill(t::panel()).inner_margin(Margin::symmetric(12, 8));
        egui::Panel::top(("mailalm-compose-commands", self.id)).frame(frame).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                self.send_button(ui, ctx, cx, action);
                bar_divider(ui);
                if draw_button(ui, Some(Icon::Clip), tr("Attach"), false, &ButtonLook::tool()).on_hover_text(tr("Attach files")).clicked() {
                    self.pick_attachments();
                }
                self.templates_menu(ui, ctx, cx);
                self.signature_menu(ui, cx);
                if cx.antidote && !self.antidote.missing {
                    bar_divider(ui);
                    self.antidote_group(ui, ctx);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if draw_button(ui, Some(Icon::Trash), "", false, &ButtonLook::tool()).on_hover_text(tr("Discard")).clicked() {
                        if self.has_content() {
                            self.confirm_discard = true;
                        } else {
                            *action = ComposeAction::Discard;
                        }
                    }
                    let save = draw_button(ui, None, tr("Save draft"), false, &ButtonLook::tool());
                    if save.on_hover_text(tr("Keep it in the account's Drafts folder on the server")).clicked() {
                        match self.outgoing(true) {
                            Ok(o) => {
                                let left = self.not_addresses();
                                self.notice = Some(if left.is_empty() {
                                    tr("Saving the draft…").to_owned()
                                } else {
                                    trf!("Saving the draft without {items}: not an e-mail address.", items = left.join(", "))
                                });
                                *action = ComposeAction::SaveDraft(Box::new(o));
                            }
                            Err(e) => self.error = Some(trf!("The draft could not be kept: {error}", error = e)),
                        }
                    }
                });
            });
        });
    }

    /// Send, and its menu: the usual times to send later, a date and time to pick, and the undo
    /// delay. Off while Anti-Oups! checks the message.
    fn send_button(&mut self, ui: &mut Ui, ctx: &egui::Context, cx: &ComposeCtx<'_>, action: &mut ComposeAction) {
        let busy = self.checking.is_some();
        let mut now = false;
        let mut at: Option<i64> = None;
        let mut pick = false;
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let send_look = ButtonLook {
                    font: fonts::semibold(13.0),
                    text: t::on_accent(),
                    fill: t::accent(),
                    hover: t::accent_hover(),
                    radius: CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 },
                    pad: vec2(14.0, 8.0),
                    line: 2.0,
                    ..ButtonLook::tool()
                };
                now = draw_button(ui, Some(Icon::Send), tr("Send"), false, &send_look).clicked();
                let more_look = ButtonLook { radius: CornerRadius { nw: 0, sw: 0, ne: 6, se: 6 }, pad: vec2(8.0, 9.0), icon: 14.0, line: 2.2, ..send_look };
                let more = draw_button(ui, Some(Icon::ChevronDown), "", false, &more_look);
                // The line between the two halves.
                ui.painter().vline(more.rect.left(), more.rect.y_range(), Stroke::new(1.0, Color32::from_black_alpha(64)));
                let more = more.on_hover_text(tr("Send later…"));
                let menu = Frame::new().fill(t::raised()).stroke(Stroke::new(1.0, t::line())).corner_radius(10).inner_margin(Margin::same(6)).shadow(ui.visuals().popup_shadow);
                let _ = egui::Popup::menu(&more).frame(menu).width(MENU_WIDTH).show(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.set_min_width(MENU_WIDTH - 12.0);
                    menu_heading(ui, tr("SEND LATER"));
                    let clock = time::now();
                    let today = time::local_day(clock);
                    let monday = today + (7 - time::weekday_index(today)).max(1);
                    let local = |day: i64, hour: i64| time::utc_of_local(day * 86_400 + hour * 3600);
                    for (label, when) in [
                        (tr("In one hour"), clock + 3600),
                        (tr("Tomorrow morning"), local(today + 1, 8)),
                        (tr("Tomorrow afternoon"), local(today + 1, 13)),
                        (tr("Next week"), local(monday, 8)),
                    ] {
                        let shown = format!("{} {}", time::day_short(time::local_day(when)), time::clock(when));
                        if menu_item(ui, label, &shown).clicked() {
                            at = Some(when);
                            ui.close();
                        }
                    }
                    if menu_item(ui, tr("Pick a date and time…"), "").clicked() {
                        pick = true;
                        ui.close();
                    }
                    Frame::new().fill(t::panel2()).corner_radius(6).inner_margin(Margin::same(8)).outer_margin(Margin { left: 4, right: 4, top: 6, bottom: 2 }).show(ui, |ui| {
                        ui.set_max_width(MENU_WIDTH - 36.0);
                        ui.label(
                            RichText::new(tr("MailALM sends it at that time if it is running; if it is closed then, it sends it as soon as it starts again, and says so."))
                                .font(fonts::regular(12.0))
                                .color(t::faint()),
                        );
                    });
                    let (line, _) = ui.allocate_exact_size(vec2(MENU_WIDTH - 12.0, 13.0), Sense::hover());
                    ui.painter().hline(line.x_range(), line.center().y, Stroke::new(1.0, t::line()));
                    Frame::new().inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                        let text = trf!("Undo window: {seconds} s · change it in Settings", seconds = cx.undo_delay);
                        ui.label(RichText::new(text).font(fonts::regular(12.0)).color(t::muted()));
                    });
                });
            });
        });
        if now {
            *action = self.request_send(ctx, cx, When::Now, false, false);
        }
        if let Some(at) = at {
            *action = self.request_send(ctx, cx, When::At(at), false, false);
        }
        if pick {
            self.later = Some(Later::default());
        }
    }

    /// Template: the templates and quick replies of the sending account, in a menu (also on the
    /// right of a wide window).
    fn templates_menu(&mut self, ui: &mut Ui, ctx: &egui::Context, cx: &ComposeCtx<'_>) {
        let writing = cx.writing(self.account);
        let mut chosen: Option<(String, Document)> = None;
        let button = draw_button(ui, Some(Icon::Template), tr("Template"), false, &ButtonLook::tool()).on_hover_text(tr("Templates and quick replies"));
        let _ = egui::Popup::menu(&button).show(|ui| {
            let templates = writing.map(|w| w.templates.as_slice()).unwrap_or_default();
            let replies = writing.map(|w| w.quick_replies.as_slice()).unwrap_or_default();
            if templates.is_empty() && replies.is_empty() {
                ui.label(RichText::new(tr("No template or quick reply for this account yet: add them in Settings, Writing.")).color(t::faint()));
                return;
            }
            if !templates.is_empty() {
                ui.label(RichText::new(tr("TEMPLATES")).font(fonts::semibold(11.0)).color(t::faint()));
                for tpl in templates {
                    if ui.button(&tpl.name).clicked() {
                        chosen = Some((tpl.subject.clone(), writing.map_or_else(Document::new, |w| w.template_document(tpl))));
                        ui.close();
                    }
                }
            }
            if !replies.is_empty() {
                ui.label(RichText::new(tr("QUICK REPLIES")).font(fonts::semibold(11.0)).color(t::faint()));
                for q in replies {
                    if ui.button(&q.name).on_hover_text(&q.text).clicked() {
                        chosen = Some((String::new(), Document::from_text(&q.text)));
                        ui.close();
                    }
                }
            }
        });
        if let Some((subject, doc)) = chosen {
            self.use_template(ctx, subject, &doc);
        }
    }

    /// Signature: put the account's signature in, back as written, or out.
    fn signature_menu(&mut self, ui: &mut Ui, cx: &ComposeCtx<'_>) {
        let writing = cx.writing(self.account);
        let has = self.has_signature();
        let mut put: Option<bool> = None;
        let button = draw_button(ui, Some(Icon::Signature), tr("Signature"), false, &ButtonLook::tool());
        let _ = egui::Popup::menu(&button).show(|ui| {
            if writing.and_then(Writing::signature_document).is_none() {
                ui.label(RichText::new(tr("No signature for this account yet: write it in Settings, Writing.")).color(t::faint()));
                return;
            }
            let label = if has { tr("Put the signature back") } else { tr("Put the signature in") };
            if ui.button(label).clicked() {
                put = Some(true);
                ui.close();
            }
            if has && ui.button(tr("Take the signature out")).clicked() {
                put = Some(false);
                ui.close();
            }
        });
        if let Some(on) = put {
            self.switch_signature(if on { writing } else { None });
            self.touched = true;
        }
    }

    /// Antidote's group: the corrector, the dictionaries and the guides.
    fn antidote_group(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let frame = Frame::new().fill(t::panel2()).stroke(Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(Margin { left: 10, right: 4, top: 2, bottom: 2 });
        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.5, t::ok());
                ui.add_space(4.0);
                ui.label(RichText::new(tr("Antidote")).font(fonts::semibold(11.0)).color(t::muted()));
                ui.add_space(4.0);
                let look = ButtonLook { pad: vec2(8.0, 6.0), ..ButtonLook::tool() };
                for (label, icon, tool, tip) in [
                    (tr("Corrector"), Icon::Spelling, Tool::Corrector, tr("Antidote's corrector on the subject and the text")),
                    (tr("Dictionaries"), Icon::Book, Tool::Dictionaries, tr("Antidote's dictionaries on the word selected")),
                    (tr("Guides"), Icon::Guide, Tool::Guides, tr("Antidote's guides on the text selected")),
                ] {
                    if draw_button(ui, Some(icon), label, false, &look).on_hover_text(tip).clicked() {
                        self.antidote.launch(ctx, tool);
                    }
                }
            });
        });
    }

    /// The templates and quick replies of the sending account, as cards on the right, and what
    /// Antidote does with the text.
    fn side_panel(&mut self, ui: &mut Ui, ctx: &egui::Context, cx: &ComposeCtx<'_>) {
        let writing = cx.writing(self.account);
        let account = cx.account(self.account);
        let antidote = cx.antidote && !self.antidote.missing;
        let previews = &mut self.previews;
        let mut chosen: Option<(String, Document)> = None;
        let frame = Frame::new().fill(t::panel2()).inner_margin(Margin::same(14));
        egui::Panel::right(("mailalm-compose-templates", self.id)).resizable(false).exact_size(SIDE).frame(frame).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.label(RichText::new(tr("Templates and quick replies")).font(fonts::bold(14.0)).color(t::text()));
                if let Some(a) = account {
                    ui.label(RichText::new(trf!("Showing templates for {account}", account = a.name)).font(fonts::regular(12.0)).color(t::faint()));
                }
                let templates = writing.map(|w| w.templates.as_slice()).unwrap_or_default();
                let replies = writing.map(|w| w.quick_replies.as_slice()).unwrap_or_default();
                if templates.is_empty() && replies.is_empty() {
                    ui.label(RichText::new(tr("No template or quick reply for this account yet: add them in Settings, Writing.")).font(fonts::regular(12.0)).color(t::faint()));
                }
                let dot = account.map_or(t::accent(), |a| a.color);
                for tpl in templates {
                    let preview = preview_of(previews, &tpl.html);
                    if card(ui, &tpl.name, &preview, dot).clicked() {
                        chosen = Some((tpl.subject.clone(), writing.map_or_else(Document::new, |w| w.template_document(tpl))));
                    }
                }
                for q in replies {
                    if card(ui, &q.name, &preview_text(&q.text), t::accent()).on_hover_text(&q.text).clicked() {
                        chosen = Some((String::new(), Document::from_text(&q.text)));
                    }
                }
                if antidote {
                    ui.add_space(6.0);
                    let note = Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(tr("Antidote runs on this PC through its local connection. Your text never leaves the computer."))
                                .font(fonts::regular(12.0))
                                .color(t::muted()),
                        );
                    });
                    let r = note.response.rect;
                    let outline = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
                    ui.painter().extend(egui::Shape::dashed_line(&outline, Stroke::new(1.0, t::line()), 4.0, 3.0));
                }
            });
        });
        if let Some((subject, doc)) = chosen {
            self.use_template(ctx, subject, &doc);
        }
    }

    /// From (the account's chip, with the other accounts in its menu), To, Cc, Bcc and Subject;
    /// recipients outside the sender's domain are said.
    fn header_rows(&mut self, ui: &mut Ui, cx: &ComposeCtx<'_>) {
        let mut switch: Option<AccountId> = None;
        header_row(ui, |ui| {
            field_label(ui, tr("From"));
            let chip = account_chip(ui, cx.account(self.account), &self.from);
            let _ = egui::Popup::menu(&chip).show(|ui| {
                for a in cx.accounts {
                    let label = RichText::new(format!("{} · {}", a.name, a.address)).color(a.color);
                    if ui.add(Button::selectable(a.id == self.account, label)).clicked() && a.id != self.account {
                        switch = Some(a.id);
                    }
                }
            });
            if self.reply_account == Some(self.account) {
                ui.label(RichText::new(tr("Replying from the account that received the message")).font(fonts::regular(12.0)).color(t::faint()));
            }
        });
        if let Some(id) = switch {
            self.ask_switch(cx, id);
        }
        header_row(ui, |ui| {
            field_label(ui, tr("To"));
            let link = ButtonLook { text: t::accent_text(), pad: vec2(4.0, 4.0), ..ButtonLook::tool() };
            // Room for the Cc and Bcc buttons still to show.
            let buttons = (if self.show_cc { 0.0 } else { 40.0 }) + (if self.show_bcc { 0.0 } else { 50.0 });
            let width = (ui.available_width() - buttons).max(120.0);
            let to = autocomplete::bare_field(ui, Id::unique(("mailalm-compose-to", self.id)), &mut self.to, width, tr("name@example.com, …"), cx.people);
            if to.changed() {
                self.touched = true;
            }
            if !self.focus_set && self.to.is_empty() {
                to.request_focus();
                self.focus_set = true;
            }
            if !self.show_cc && draw_button(ui, None, tr("Cc"), false, &link).clicked() {
                self.show_cc = true;
            }
            if !self.show_bcc && draw_button(ui, None, tr("Bcc"), false, &link).clicked() {
                self.show_bcc = true;
            }
        });
        if self.show_cc {
            header_row(ui, |ui| {
                field_label(ui, tr("Cc"));
                let width = ui.available_width();
                if autocomplete::bare_field(ui, Id::unique(("mailalm-compose-cc", self.id)), &mut self.cc, width, "", cx.people).changed() {
                    self.touched = true;
                }
            });
        }
        if self.show_bcc {
            header_row(ui, |ui| {
                field_label(ui, tr("Bcc"));
                let width = ui.available_width();
                if autocomplete::bare_field(ui, Id::unique(("mailalm-compose-bcc", self.id)), &mut self.bcc, width, "", cx.people).changed() {
                    self.touched = true;
                }
            });
        }
        let external = self.external();
        if !external.is_empty() {
            let domain = self.from.address.rsplit_once('@').map_or("", |(_, d)| d).to_owned();
            let shown: Vec<&str> = external.iter().take(4).map(String::as_str).collect();
            let more = external.len().saturating_sub(shown.len());
            let addresses = shown.join(", ");
            let text = if more > 0 {
                trf!("Outside {domain}: {addresses} and {count} more", domain = domain, addresses = addresses, count = more)
            } else {
                trf!("Outside {domain}: {addresses}", domain = domain, addresses = addresses)
            };
            header_row(ui, |ui| {
                field_label(ui, "");
                ui.label(RichText::new(text).font(fonts::regular(12.0)).color(t::warn()))
                    .on_hover_text(tr("These recipients are not at the sender's own domain: check that they should get this message."));
            });
        }
        header_row(ui, |ui| {
            field_label(ui, tr("Subject"));
            let subject_id = self.subject_id();
            let subject = ui.add(
                TextEdit::singleline(&mut self.subject)
                    .id(subject_id)
                    .frame(Frame::new().inner_margin(Margin::symmetric(0, 4)))
                    .font(fonts::semibold(13.0))
                    .desired_width(f32::INFINITY),
            );
            if subject.changed() {
                self.touched = true;
            }
            if subject.has_focus() {
                self.focus = Field::Subject;
            }
        });
    }

    /// The formatting bar (rich text), with what is sent and the switch to plain text at its end;
    /// in plain text, only the switch back.
    fn format_row(&mut self, ui: &mut Ui, cx: &ComposeCtx<'_>) {
        let mut picture = false;
        let mut switch = false;
        let frame = Frame::new().fill(t::panel2()).inner_margin(Margin::symmetric(16, 6));
        let shown = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            match &mut self.body {
                Body::Rich(r) => {
                    let Rich { editor, toolbar: state } = &mut **r;
                    if toolbar_with(ui, editor, state, |ui| mode_switch(ui, true, &mut switch)) == Some(ToolbarRequest::InsertImage) {
                        picture = true;
                    }
                }
                Body::Plain(_) => {
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.label(RichText::new(tr("Plain text: no formatting or pictures")).font(fonts::regular(12.0)).color(t::faint()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| mode_switch(ui, false, &mut switch));
                    });
                }
            }
        });
        let r = shown.response.rect;
        ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, t::line()));
        if switch {
            self.switch_mode(cx);
        }
        if picture {
            self.insert_picture();
        }
    }

    /// The bands above the text: a forgotten attachment, the questions (discard, send without an
    /// attachment or without Anti-Oups!), the "Send later" form, an error, what to know.
    fn banners(&mut self, ui: &mut Ui, ctx: &egui::Context, cx: &ComposeCtx<'_>, action: &mut ComposeAction) {
        let warn = t::warn();
        if self.confirm_discard {
            let text = if self.draft.is_some() {
                tr("Discard this message? What you wrote is lost, and its draft is deleted from Drafts.")
            } else {
                tr("Discard this message? What you wrote is lost.")
            };
            let mut answer: Option<bool> = None;
            band(ui, t::warn_bg(), Some((Icon::Alert, warn)), |ui| {
                band_text(ui, text, warn);
                if draw_button(ui, None, tr("Discard"), false, &ButtonLook::outlined(warn)).clicked() {
                    answer = Some(true);
                }
                if draw_button(ui, None, tr("Keep writing"), false, &ButtonLook::text(warn)).clicked() {
                    answer = Some(false);
                }
            });
            match answer {
                Some(true) => *action = ComposeAction::Discard,
                Some(false) => self.confirm_discard = false,
                None => {}
            }
        }
        if let Some(items) = self.confirm_close.clone() {
            let mut answer: Option<bool> = None;
            band(ui, t::warn_bg(), Some((Icon::Alert, warn)), |ui| {
                band_text(ui, &trf!("{items}: not an e-mail address. Close and keep the draft without it?", items = items), warn);
                if draw_button(ui, None, tr("Close"), false, &ButtonLook::outlined(warn)).clicked() {
                    answer = Some(true);
                }
                if draw_button(ui, None, tr("Keep writing"), false, &ButtonLook::text(warn)).clicked() {
                    answer = Some(false);
                }
            });
            match answer {
                Some(true) => {
                    if let Ok(o) = self.outgoing(true) {
                        self.closing = true;
                        *action = ComposeAction::Close(Box::new(o));
                    }
                }
                Some(false) => self.confirm_close = None,
                None => {}
            }
        }
        if let Some(when) = self.confirm_no_attachment {
            let mut answer: Option<u8> = None;
            band(ui, t::warn_bg(), Some((Icon::Clip, warn)), |ui| {
                band_text(ui, tr("Your message mentions an attachment, but nothing is attached."), warn);
                if draw_button(ui, None, tr("Attach a file…"), false, &ButtonLook::outlined(warn)).clicked() {
                    answer = Some(1);
                }
                if draw_button(ui, None, tr("Send anyway"), false, &ButtonLook::text(warn)).clicked() {
                    answer = Some(0);
                }
                if draw_button(ui, None, tr("Cancel"), false, &ButtonLook::text(warn)).clicked() {
                    answer = Some(2);
                }
            });
            match answer {
                Some(0) => {
                    self.confirm_no_attachment = None;
                    *action = self.request_send(ctx, cx, when, true, false);
                }
                Some(1) => {
                    self.confirm_no_attachment = None;
                    self.pick_attachments();
                }
                Some(_) => self.confirm_no_attachment = None,
                None => {}
            }
        } else if !self.attachment_ignored && self.forgot_attachment() {
            // Said while writing, as soon as the text mentions an attachment.
            let mut answer: Option<bool> = None;
            band(ui, t::warn_bg(), Some((Icon::Clip, warn)), |ui| {
                band_text(ui, tr("You mentioned an attachment, but nothing is attached."), warn);
                if draw_button(ui, None, tr("Attach a file…"), false, &ButtonLook::outlined(warn)).clicked() {
                    answer = Some(true);
                }
                if draw_button(ui, None, tr("Ignore"), false, &ButtonLook::text(warn)).on_hover_text(tr("Send it without asking about an attachment")).clicked() {
                    answer = Some(false);
                }
            });
            match answer {
                Some(true) => self.pick_attachments(),
                Some(false) => self.attachment_ignored = true,
                None => {}
            }
        }
        if let Some(when) = self.unchecked {
            let mut answer: Option<bool> = None;
            band(ui, t::warn_bg(), Some((Icon::Alert, warn)), |ui| {
                band_text(ui, tr("Antidote's Anti-Oups! could not check this message."), warn);
                if draw_button(ui, None, tr("Send without the check"), false, &ButtonLook::outlined(warn)).clicked() {
                    answer = Some(true);
                }
                if draw_button(ui, None, tr("Cancel"), false, &ButtonLook::text(warn)).clicked() {
                    answer = Some(false);
                }
            });
            if let Some(send) = answer {
                self.unchecked = None;
                if send {
                    *action = self.request_send(ctx, cx, when, true, true);
                }
            }
        }
        if self.later.is_some() {
            self.later_form(ui, ctx, cx, action);
        }
        if let Some(e) = self.error.clone() {
            band(ui, t::danger_bg(), Some((Icon::Alert, t::danger())), |ui| band_text(ui, &e, t::danger()));
        }
        if let Some(n) = &self.notice {
            Frame::new().inner_margin(Margin { left: 20, right: 20, top: 10, bottom: 0 }).show(ui, |ui| {
                ui.label(RichText::new(n).font(fonts::regular(12.5)).color(t::accent_text()));
            });
        }
    }

    /// The "Send later" form: a day and a time (the usual times are in Send's menu).
    fn later_form(&mut self, ui: &mut Ui, ctx: &egui::Context, cx: &ComposeCtx<'_>, action: &mut ComposeAction) {
        let today = time::local_day(time::now());
        let mut at: Option<i64> = None;
        let mut close = false;
        let mut problem: Option<String> = None;
        if let Some(later) = &mut self.later {
            let frame = Frame::new()
                .fill(t::panel2())
                .stroke(Stroke::new(1.0, t::line()))
                .corner_radius(8)
                .inner_margin(Margin::symmetric(12, 10))
                .outer_margin(Margin { left: 20, right: 20, top: 14, bottom: 0 });
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Clock, t::muted());
                    ui.label(RichText::new(tr("Send on")).font(fonts::regular(13.0)));
                    ui.add(TextEdit::singleline(&mut later.date).hint_text(time::date(today + 1)).desired_width(96.0));
                    ui.label(RichText::new(tr("at")).font(fonts::regular(13.0)));
                    ui.add(TextEdit::singleline(&mut later.time).hint_text("08:00").desired_width(52.0));
                    if draw_button(ui, None, tr("Schedule"), false, &ButtonLook::outlined(t::accent_text())).clicked() {
                        let day = mailalm_model::pim::parse_date(later.date.trim());
                        let clock = time::parse_clock(&later.time);
                        match (day, clock) {
                            (Some(d), Some(c)) => at = Some(time::utc_of_local(d * 86_400 + c)),
                            (None, _) => problem = Some(tr("Write the day as 2026-11-25.").to_owned()),
                            (_, None) => problem = Some(tr("Write the time as 14:30.").to_owned()),
                        }
                    }
                    if draw_button(ui, None, tr("Cancel"), false, &ButtonLook::text(t::muted())).clicked() {
                        close = true;
                    }
                });
                ui.label(
                    RichText::new(tr("MailALM sends it at that time if it is running; if it is closed then, it sends it as soon as it starts again, and says so."))
                        .font(fonts::regular(11.5))
                        .color(t::faint()),
                );
            });
        }
        if close {
            self.later = None;
        }
        if let Some(e) = problem {
            self.error = Some(e);
        }
        if let Some(at) = at {
            *action = self.request_send(ctx, cx, When::At(at), false, false);
        }
    }

    /// The attached files, each with its remove button, and their weight against the account's
    /// limit.
    fn attachment_list(&mut self, ui: &mut Ui, cx: &ComposeCtx<'_>) {
        if self.attachments.is_empty() {
            return;
        }
        let mut remove: Option<usize> = None;
        let limit = cx.account(self.account).map(|a| a.limit);
        let size = limit.map(|limit| {
            let probe = Outgoing { text: self.body.text(), attachments: self.attachments.clone(), ..Outgoing::default() };
            let (used, max) = Self::measure(limit, &probe);
            let text = match limit {
                SizeLimit::Attachments(_) => trf!("Attachments {used} of {max} at most for this account", used = size_text(used), max = size_text(max)),
                SizeLimit::Message(_) => trf!("Message, about {used} of {max} at most for this account", used = size_text(used), max = size_text(max)),
            };
            (text, if used > max { t::danger() } else { t::faint() })
        });
        Frame::new().inner_margin(Margin { left: 20, right: 20, top: 12, bottom: 0 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            ui.horizontal_wrapped(|ui| {
                for (n, a) in self.attachments.iter().enumerate() {
                    let chip = Frame::new().fill(t::raised()).stroke(Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(Margin { left: 8, right: 4, top: 3, bottom: 3 });
                    chip.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            icons::paint(ui.painter(), r, Icon::Clip, t::muted());
                            ui.label(RichText::new(&a.name).font(fonts::medium(13.0)).color(t::text()));
                            ui.label(RichText::new(size_text(a.bytes.len())).font(fonts::regular(12.0)).color(t::faint()));
                            if icons::button(ui, Icon::Close, Vec2::splat(20.0), t::muted(), t::folder_sel(), tr("Remove this attachment")).clicked() {
                                remove = Some(n);
                            }
                        });
                    });
                }
            });
            if let Some((text, color)) = size {
                ui.label(RichText::new(text).font(fonts::regular(12.0)).color(color));
            }
        });
        if let Some(n) = remove
            && n < self.attachments.len()
        {
            self.attachments.remove(n);
            self.touched = true;
            self.error = None;
        }
    }

    /// The text: the rich editor (Inter at 14 points, its bold in Inter Bold), or a plain text box,
    /// in a column at most [`TEXT_WIDTH`] wide.
    fn body_area(&mut self, ui: &mut Ui) {
        let body_id = self.body_id();
        egui::ScrollArea::vertical().id_salt(("mailalm-compose-text", self.id)).auto_shrink([false, false]).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(20, 16)).show(ui, |ui| {
                ui.set_max_width(TEXT_WIDTH);
                let min = (ui.available_height() - 32.0).max(240.0);
                let response = match &mut self.body {
                    Body::Rich(r) => RichEditor::new(&mut r.editor)
                        .id(body_id)
                        .min_height(min)
                        .font_size(14.0)
                        .bold_family(fonts::bold(14.0).family)
                        .hint_text(tr("Write your message"))
                        .show(ui),
                    Body::Plain(s) => ui.add_sized(
                        [ui.available_width(), min],
                        TextEdit::multiline(s).id(body_id).lock_focus(true).desired_width(f32::INFINITY).font(fonts::regular(14.0)).frame(Frame::new()),
                    ),
                };
                if response.changed() {
                    self.touched = true;
                }
                // A picture pasted that could not be put in (too large, too many).
                if let Body::Rich(r) = &mut self.body
                    && let Some(e) = r.editor.take_problem()
                {
                    self.error = Some(e.to_string());
                }
                if response.has_focus() {
                    self.focus = Field::Body;
                }
                if !self.focus_set {
                    response.request_focus();
                    self.focus_set = true;
                }
            });
        });
    }
}

/// The rich-text toolbar's look: the mockups' icons and Inter Bold (given to the editor in `main`).
pub fn toolbar_look() -> ToolbarLook {
    ToolbarLook { icons: paint_toolbar_icon, bold: Some(fonts::bold(14.0).family) }
}

/// A toolbar icon: the mockups' own (lists, link, picture) or a path in their style for those
/// they do not draw (quote, heading, colour, clear formatting, undo, redo).
fn paint_toolbar_icon(painter: &egui::Painter, rect: Rect, icon: ToolbarIcon, color: Color32) {
    // The mockups' formatting bar draws its icons with lines 1.8 wide.
    const LINE: f32 = 1.8;
    let path = match icon {
        ToolbarIcon::BulletList => return icons::paint_with(painter, rect, Icon::List, color, LINE),
        ToolbarIcon::NumberedList => return icons::paint_with(painter, rect, Icon::OrderedList, color, LINE),
        ToolbarIcon::Link => return icons::paint_with(painter, rect, Icon::Link, color, LINE),
        ToolbarIcon::Picture => return icons::paint_with(painter, rect, Icon::Image, color, LINE),
        ToolbarIcon::Quote => "M5 5v14M9 7h10M9 12h10M9 17h6",
        ToolbarIcon::Heading => "M6 4v16M18 4v16M6 12h12",
        ToolbarIcon::Colour => "M6 16l6-12 6 12M8.5 11h7M4 20h16",
        ToolbarIcon::ClearFormatting => "M4 7V4h16v3M5 20h6M13 4 8 20M15 15l5 5M20 15l-5 5",
        ToolbarIcon::Undo => "M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11",
        ToolbarIcon::Redo => "M15 14l5-5-5-5M20 9H9.5a5.5 5.5 0 0 0 0 11H13",
    };
    icons::paint_path(painter, rect, path, color, LINE);
}

/// The width of Send's menu (the mockup's 280 points).
const MENU_WIDTH: f32 = 280.0;

/// How a button drawn here looks: the mockups' buttons, whose paddings, weights and fills egui's
/// own buttons do not take one by one.
#[derive(Clone)]
pub(crate) struct ButtonLook {
    pub font: FontId,
    pub text: Color32,
    pub fill: Color32,
    /// The fill while the pointer is on it.
    pub hover: Color32,
    pub stroke: Stroke,
    pub radius: CornerRadius,
    /// Left and right, top and bottom.
    pub pad: Vec2,
    pub icon: f32,
    /// The icon's line width, in its 24 x 24 box.
    pub line: f32,
}

impl ButtonLook {
    /// A flat button of a bar: 13-point Inter, a 16-point icon, 7 by 9 points around.
    pub(crate) fn tool() -> ButtonLook {
        ButtonLook {
            font: fonts::regular(13.0),
            text: t::text(),
            fill: Color32::TRANSPARENT,
            // As the main window's command bar: raised under the pointer (the blue is the
            // selection's).
            hover: t::raised(),
            stroke: Stroke::NONE,
            radius: CornerRadius::same(6),
            pad: vec2(9.0, 7.0),
            icon: 16.0,
            line: 1.8,
        }
    }

    /// A text in `color`, outlined in it (a band's main answer).
    pub(crate) fn outlined(color: Color32) -> ButtonLook {
        ButtonLook {
            font: fonts::semibold(13.0),
            text: color,
            hover: color.gamma_multiply(0.15),
            stroke: Stroke::new(1.0, color),
            pad: vec2(10.0, 5.0),
            ..ButtonLook::tool()
        }
    }

    /// A text in `color`, without a frame (a band's other answers).
    pub(crate) fn text(color: Color32) -> ButtonLook {
        ButtonLook { font: fonts::regular(13.0), stroke: Stroke::NONE, ..ButtonLook::outlined(color) }
    }
}

/// A button: an icon, a text and a menu's chevron, each when given, as `look` says.
pub(crate) fn draw_button(ui: &mut Ui, icon: Option<Icon>, text: &str, chevron: bool, look: &ButtonLook) -> Response {
    const GAP: f32 = 6.0;
    const CHEVRON: f32 = 12.0;
    let galley = (!text.is_empty()).then(|| ui.painter().layout_no_wrap(text.to_owned(), look.font.clone(), Color32::PLACEHOLDER));
    let mut parts: Vec<f32> = Vec::new();
    if icon.is_some() {
        parts.push(look.icon);
    }
    if let Some(g) = &galley {
        parts.push(g.size().x);
    }
    if chevron {
        parts.push(CHEVRON);
    }
    let content: f32 = parts.iter().sum::<f32>() + GAP * parts.len().saturating_sub(1) as f32;
    let height = galley.as_ref().map_or(0.0, |g| g.size().y).max(if icon.is_some() { look.icon } else { 0.0 });
    let (rect, response) = ui.allocate_exact_size(vec2(content + 2.0 * look.pad.x, height + 2.0 * look.pad.y), Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let fill = if response.hovered() && enabled { look.hover } else { look.fill };
        let color = if enabled { look.text } else { look.text.gamma_multiply(0.45) };
        let painter = ui.painter();
        painter.rect(rect, look.radius, fill, look.stroke, StrokeKind::Inside);
        let mut x = rect.left() + look.pad.x;
        let y = rect.center().y;
        if let Some(icon) = icon {
            icons::paint_with(painter, Rect::from_min_size(pos2(x, y - look.icon / 2.0), Vec2::splat(look.icon)), icon, color, look.line);
            x += look.icon + GAP;
        }
        if let Some(g) = galley {
            let size = g.size();
            painter.galley(pos2(x, y - size.y / 2.0), g, color);
            x += size.x + GAP;
        }
        if chevron {
            icons::paint(painter, Rect::from_min_size(pos2(x, y - CHEVRON / 2.0), Vec2::splat(CHEVRON)), Icon::ChevronDown, color);
        }
    }
    response
}

/// The thin line between groups of the command bar.
fn bar_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(13.0, 30.0), Sense::hover());
    ui.painter().vline(rect.center().x, rect.center().y - 11.0..=rect.center().y + 11.0, Stroke::new(1.0, t::line()));
}

/// A menu's heading in capitals (Send's "SEND LATER").
fn menu_heading(ui: &mut Ui, text: &str) {
    Frame::new().inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
        ui.label(RichText::new(text).font(fonts::semibold(11.0)).color(t::faint()));
    });
}

/// A line of a menu: its text, and on the right `right`, faint (a time).
fn menu_item(ui: &mut Ui, text: &str, right: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(MENU_WIDTH - 12.0, 32.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        // The menu is raised: a step above it under the pointer.
        if response.hovered() {
            painter.rect_filled(rect, 6.0, t::folder_sel());
        }
        painter.text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, text, fonts::regular(13.0), t::text());
        if !right.is_empty() {
            painter.text(pos2(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, right, fonts::regular(13.0), t::faint());
        }
    }
    response
}

/// One header row: 8 by 20 points around, a line under it.
fn header_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let shown = Frame::new().inner_margin(Margin::symmetric(20, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.set_min_height(26.0);
            add(ui);
        });
    });
    let r = shown.response.rect;
    ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, t::line()));
}

/// A header row's name, in its 64-point column.
fn field_label(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(64.0, 24.0), Sense::hover());
    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, text, fonts::regular(13.0), t::muted());
}

/// The sending account as a chip: its colour with its initial, its name, its address, and the
/// chevron of its menu.
fn account_chip(ui: &mut Ui, account: Option<&AccountChoice>, from: &Person) -> Response {
    const GAP: f32 = 8.0;
    let (name, address, color) = match account {
        Some(a) => (a.name.as_str(), a.address.as_str(), a.color),
        None => ("", from.address.as_str(), t::faint()),
    };
    let name_g = (!name.is_empty()).then(|| ui.painter().layout_no_wrap(name.to_owned(), fonts::semibold(13.0), t::text()));
    let address_g = ui.painter().layout_no_wrap(address.to_owned(), fonts::regular(13.0), t::muted());
    let name_w = name_g.as_ref().map_or(0.0, |g| g.size().x + GAP);
    let width = 8.0 + 18.0 + GAP + name_w + address_g.size().x + GAP + 13.0 + 10.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if response.hovered() { t::folder_sel() } else { t::raised() };
        painter.rect(rect, 8.0, fill, Stroke::new(1.0, t::line()), StrokeKind::Inside);
        let y = rect.center().y;
        let mut x = rect.left() + 8.0;
        let square = Rect::from_min_size(pos2(x, y - 9.0), Vec2::splat(18.0));
        painter.rect_filled(square, 5.0, color);
        let initial: String = name.chars().chain(address.chars()).next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
        painter.text(square.center(), Align2::CENTER_CENTER, initial, fonts::bold(10.0), contrast(color));
        x += 18.0 + GAP;
        if let Some(g) = name_g {
            let size = g.size();
            painter.galley(pos2(x, y - size.y / 2.0), g, t::text());
            x += size.x + GAP;
        }
        let size = address_g.size();
        painter.galley(pos2(x, y - size.y / 2.0), address_g, t::muted());
        x += size.x + GAP;
        icons::paint(painter, Rect::from_min_size(pos2(x, y - 6.5), Vec2::splat(13.0)), Icon::ChevronDown, t::text());
    }
    response
}

/// Dark or white, whichever reads on `background` (an account's colour).
fn contrast(background: Color32) -> Color32 {
    let light = 0.299 * f32::from(background.r()) + 0.587 * f32::from(background.g()) + 0.114 * f32::from(background.b());
    if light > 140.0 { Color32::from_rgb(0x0b, 0x12, 0x20) } else { Color32::WHITE }
}

/// The end of the formatting bar: what is sent (rich text), and the switch to the other mode.
fn mode_switch(ui: &mut Ui, rich: bool, switch: &mut bool) {
    let (label, tip) =
        if rich { (tr("Plain text"), tr("Write in plain text: the formatting and the pictures are lost")) } else { (tr("Rich text"), tr("Write with formatting")) };
    let look = ButtonLook { font: fonts::medium(12.0), text: t::accent_text(), pad: vec2(6.0, 4.0), ..ButtonLook::tool() };
    if draw_button(ui, None, label, false, &look).on_hover_text(tip).clicked() {
        *switch = true;
    }
    if rich {
        ui.label(RichText::new(tr("HTML · plain-text part generated")).font(fonts::regular(12.0)).color(t::faint()));
    }
}

/// A band across the text column (the mockups' forgotten attachment): `fill` behind, an icon in
/// its colour, then what `add` puts, wrapped.
fn band(ui: &mut Ui, fill: Color32, icon: Option<(Icon, Color32)>, add: impl FnOnce(&mut Ui)) {
    let frame = Frame::new().fill(fill).corner_radius(8).inner_margin(Margin::symmetric(12, 10)).outer_margin(Margin { left: 20, right: 20, top: 14, bottom: 0 });
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
            if let Some((icon, color)) = icon {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                icons::paint(ui.painter(), r, icon, color);
            }
            add(ui);
        });
    });
}

/// A band's text.
fn band_text(ui: &mut Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).font(fonts::regular(13.0)).color(color));
}

/// A card of the templates panel: a dot of `dot`'s colour, the name, and a line of its text.
fn card(ui: &mut Ui, name: &str, preview: &str, dot: Color32) -> Response {
    let width = ui.available_width();
    let inner = (width - 24.0).max(40.0);
    let name_g = one_line(ui, name, fonts::semibold(13.0), t::text(), inner - 13.0);
    let preview_g = one_line(ui, preview, fonts::regular(12.0), t::faint(), inner);
    let (name_h, preview_h) = (name_g.size().y, preview_g.size().y);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 10.0 + name_h + 3.0 + preview_h + 10.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if response.hovered() { t::folder_sel() } else { t::raised() };
        painter.rect(rect, 8.0, fill, Stroke::new(1.0, t::line()), StrokeKind::Inside);
        let x = rect.left() + 12.0;
        let y = rect.top() + 10.0;
        painter.circle_filled(pos2(x + 3.5, y + name_h / 2.0), 3.5, dot);
        painter.galley(pos2(x + 13.0, y), name_g, t::text());
        painter.galley(pos2(x, y + name_h + 3.0), preview_g, t::faint());
    }
    response
}

/// `text` on one line at most `width` wide, cut with "…".
fn one_line(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font, color));
    job.wrap = TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// A template's preview (its text, on one line), read from its HTML once.
fn preview_of(cache: &mut Vec<(String, String)>, html: &str) -> String {
    if let Some((_, preview)) = cache.iter().find(|(h, _)| h == html) {
        return preview.clone();
    }
    let preview = preview_text(&plain_text(&import_html(html, &[])));
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.push((html.to_owned(), preview.clone()));
    preview
}

/// A text as a card shows it: its words on one line, at most 120 characters.
fn preview_text(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= 120 {
        return words;
    }
    let mut cut: String = words.chars().take(120).collect();
    cut.push('…');
    cut
}

/// `insert` put in `text` where the caret of the text box `id` is (at the start without one).
fn insert_at_caret(ctx: &egui::Context, id: Id, text: &mut String, insert: &str) {
    let caret = TextEditState::load(ctx, id).and_then(|s| s.cursor.char_range()).map(|r| r.primary.index.0);
    let at = caret.and_then(|c| text.char_indices().nth(c).map(|(b, _)| b).or_else(|| (c >= text.chars().count()).then_some(text.len()))).unwrap_or(0);
    text.insert_str(at, insert);
}

/// Selects the byte range `range` of `text` in the text box `id`, and gives it the keyboard.
fn select_chars(ctx: &egui::Context, id: Id, text: &str, range: Range<usize>) {
    let (Some(a), Some(b)) = (text.get(..range.start), text.get(..range.end)) else { return };
    let (a, b) = (a.chars().count(), b.chars().count());
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// A picture chosen in the system's dialog (Insert a picture), read and checked; `None` when none
/// was chosen.
pub(crate) fn pick_picture() -> Option<Result<InlineImage, String>> {
    let path = rfd::FileDialog::new().set_title(tr("Insert a picture")).add_filter(tr("Pictures"), &["png", "jpg", "jpeg", "gif"]).pick_file()?;
    Some(read_file(&path, MAX_IMAGE_BYTES as u64).and_then(|(_, bytes)| InlineImage::new(bytes).map_err(|e| e.to_string())))
}

/// A file from the computer: its name and its bytes, at most `max`.
fn read_file(path: &Path, max: u64) -> Result<(String, Vec<u8>), String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "attachment".to_owned());
    let meta = std::fs::metadata(path).map_err(|e| trf!("{name} could not be read: {error}.", name = name, error = e))?;
    if !meta.is_file() {
        return Err(trf!("{name} is a folder: attach the files in it instead.", name = name));
    }
    let too_large = || trf!("{name} is larger than {size} MB: share it by a link instead.", name = name, size = max >> 20);
    if meta.len() > max {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(max + 1).read_to_end(&mut bytes)).map_err(|e| trf!("{name} could not be read: {error}.", name = name, error = e))?;
    if bytes.len() as u64 > max {
        return Err(too_large());
    }
    Ok((name, bytes))
}

#[cfg(test)]
mod tests {
    use mailalm_compose::Kind;

    use super::*;

    fn texts(d: &Document) -> Vec<String> {
        d.paragraphs.iter().map(Paragraph::text).collect()
    }

    #[test]
    fn a_reply_quotes_the_message_below_its_signature() {
        let original = import_html("<p>Hi <b>Alex</b></p><p>See you</p>", &[]);
        let mut c = Compose::new(1, AccountId(1), &Outgoing::default(), None, Some(reply_document("On Mon, Zoe wrote:", original)), false);
        let w = Writing { signature: "<p>Alex</p>".into(), ..Writing::new(AccountId(1)) };
        c.put_signature(Some(&w));
        let Body::Rich(r) = &c.body else { panic!("rich") };
        let d = r.editor.document();
        assert_eq!(texts(d), ["", "", "Alex", "", "On Mon, Zoe wrote:", "Hi Alex", "See you"]);
        assert!(d.paragraphs[5].quote == 1 && d.paragraphs[5].runs.iter().any(|r| r.format.bold));
        assert!(!r.editor.can_undo(), "the signature is no edit to undo");
        assert!(!c.has_content(), "nothing written yet");
    }

    #[test]
    fn a_forward_quotes_its_header_and_text() {
        let d = forward_document(&["---------- Forwarded message ----------".into(), "From: Zoe".into()], Document::from_text("Body"));
        assert_eq!(texts(&d), ["", "", "", "---------- Forwarded message ----------", "From: Zoe", "", "Body"]);
        assert!(d.paragraphs.iter().skip(3).all(|p| p.quote == 1 && p.kind != Kind::Bullet));
        assert_eq!(mailalm_compose::signature_slot(&d), 2);
    }

    #[test]
    fn a_plain_message_gets_its_signature_switched() {
        let mut c = Compose::new(2, AccountId(1), &Outgoing { text: "Hi".into(), ..Outgoing::default() }, None, None, true);
        c.put_signature(Some(&Writing { signature: "<p>Alex</p>".into(), ..Writing::new(AccountId(1)) }));
        assert!(matches!(&c.body, Body::Plain(s) if s == "Hi\n\n-- \nAlex"));
        let accounts = [
            AccountChoice { id: AccountId(1), name: "Home".into(), address: "alex@videotron.ca".into(), color: Color32::RED, limit: SizeLimit::Attachments(10) },
            AccountChoice { id: AccountId(2), name: "Work".into(), address: "alex@work.example".into(), color: Color32::BLUE, limit: SizeLimit::Attachments(10) },
        ];
        let writing = [Writing { signature: "<p>Alex at work</p>".into(), ..Writing::new(AccountId(2)) }];
        let suggest = |_: &str| -> Vec<mailalm_engine::agenda::Suggestion> { Vec::new() };
        let picture = |_: &str| -> Option<egui::TextureId> { None };
        let people = autocomplete::People::new(&suggest, &picture);
        let known = |_: AccountId, _: &str| true;
        let cx = ComposeCtx { accounts: &accounts, writing: &writing, people: &people, antidote: false, anti_oups: false, undo_delay: 10, known: &known };
        c.switch_account(&cx, AccountId(2));
        assert_eq!(c.from.address, "alex@work.example");
        assert!(matches!(&c.body, Body::Plain(s) if s == "Hi\n\n-- \nAlex at work"), "{:?}", c.body.text());
        // To rich text and back: the signature stays the editor's own.
        c.switch_mode(&cx);
        let Body::Rich(r) = &c.body else { panic!("rich") };
        assert!(r.editor.document().paragraphs.iter().any(|p| p.signature && p.text() == "Alex at work"));
        assert_eq!(r.editor.document().paragraphs.iter().filter(|p| p.text() == "-- ").count(), 0);
    }

    #[test]
    fn recipients_outside_the_domain_are_found() {
        let o = Outgoing {
            from: Person { name: String::new(), address: "alex@videotron.ca".into() },
            to: vec![Person { name: String::new(), address: "sam@VIDEOTRON.ca".into() }, Person { name: String::new(), address: "zoe@studio.example".into() }],
            bcc: vec![Person { name: String::new(), address: "boss@gmail.com".into() }],
            ..Outgoing::default()
        };
        let c = Compose::new(3, AccountId(1), &o, None, None, false);
        assert_eq!(c.external(), ["zoe@studio.example", "boss@gmail.com"]);
        assert!(c.outgoing(true).is_ok());
        let empty = Compose::new(4, AccountId(1), &Outgoing::default(), None, None, false);
        assert!(empty.outgoing(false).is_err() && empty.outgoing(true).is_ok(), "a draft needs no recipient");
        // A name half typed: no message to send, a draft kept without it.
        let mut half = Compose::new(5, AccountId(1), &Outgoing::default(), None, None, false);
        half.to = "zoe@studio.example, joce".into();
        assert!(half.outgoing(false).is_err());
        assert_eq!(half.outgoing(true).map(|o| o.to.len()), Ok(1));
        assert_eq!(half.not_addresses(), ["joce"]);
    }

    /// One save of a draft at a time: the answer to the one under way gives the window its
    /// draft; an older one, given up waiting for, is kept only when the window has none, else
    /// deleted.
    #[test]
    fn a_draft_answer_is_matched_to_its_save() {
        let mut c = Compose::new(7, AccountId(1), &Outgoing::default(), None, None, true);
        c.draft_saving = Some((10, 0.0));
        assert_eq!(c.draft_answered(AccountId(1), 10, Ok("d-1".into())), DraftAnswer::Current(Ok(())));
        assert_eq!((c.draft.clone(), c.draft_saving), (Some((AccountId(1), "d-1".into())), None));
        c.draft_saving = Some((11, 1.0));
        assert_eq!(c.draft_answered(AccountId(1), 11, Err("offline".into())), DraftAnswer::Current(Err("offline".into())));
        assert_eq!(c.draft, Some((AccountId(1), "d-1".into())), "the draft it was to replace stays");
        // 12 was given up waiting for; 13 is under way: 12's draft is one too many.
        c.draft_saving = Some((13, 2.0));
        assert_eq!(c.draft_answered(AccountId(1), 12, Ok("d-2".into())), DraftAnswer::Old(Some("d-2".into())));
        assert_eq!(c.draft_saving, Some((13, 2.0)), "still waiting for 13");
        // A window without a draft keeps an old answer.
        let mut fresh = Compose::new(8, AccountId(2), &Outgoing::default(), None, None, true);
        assert_eq!(fresh.draft_answered(AccountId(2), 14, Ok("d-3".into())), DraftAnswer::Old(None));
        assert_eq!(fresh.draft, Some((AccountId(2), "d-3".into())));
    }

    #[test]
    fn cc_and_bcc_rows_show_when_they_have_recipients() {
        let someone = || vec![Person { name: String::new(), address: "sam@example.com".into() }];
        let c = Compose::new(5, AccountId(1), &Outgoing { bcc: someone(), ..Outgoing::default() }, None, None, false);
        assert!(!c.show_cc && c.show_bcc);
        assert_eq!(c.reply_account, None, "not a reply");
        let reply = Outgoing { cc: someone(), in_reply_to: Some("<a@b>".into()), ..Outgoing::default() };
        let c = Compose::new(6, AccountId(2), &reply, None, None, false);
        assert!(c.show_cc && !c.show_bcc);
        assert_eq!(c.reply_account, Some(AccountId(2)));
    }

    /// CraftTools: UI-4. Another sender is asked about for the recipients who never wrote to it,
    /// each once.
    #[test]
    fn another_sender_is_asked_about_for_strangers_only() {
        let person = |name: &str, address: &str| Person { name: name.into(), address: address.into() };
        let o = Outgoing {
            to: vec![person("Ana Lima", "ana@client.example")],
            cc: vec![person("", "sam@example.com")],
            bcc: vec![person("", "ANA@client.example")],
            in_reply_to: Some("a@b".into()),
            ..Outgoing::default()
        };
        let c = Compose::new(9, AccountId(1), &o, None, None, true);
        let known = |account: AccountId, address: &str| account == AccountId(2) && address == "sam@example.com";
        assert_eq!(c.strangers(&known, AccountId(2)), ["Ana Lima <ana@client.example>"]);
        assert_eq!(c.strangers(&known, AccountId(3)), ["Ana Lima <ana@client.example>", "sam@example.com"]);
        let everyone = |_: AccountId, _: &str| true;
        assert!(c.strangers(&everyone, AccountId(3)).is_empty());
    }

    #[test]
    fn the_signature_goes_out_and_back_in() {
        let w = Writing { signature: "<p>Alex</p>".into(), ..Writing::new(AccountId(1)) };
        for plain in [false, true] {
            let mut c = Compose::new(7, AccountId(1), &Outgoing { text: "Hi".into(), ..Outgoing::default() }, None, None, plain);
            assert!(!c.has_signature());
            c.put_signature(Some(&w));
            assert!(c.has_signature(), "plain: {plain}");
            c.switch_signature(None);
            assert!(!c.has_signature(), "plain: {plain}");
            assert!(c.body.text().contains("Hi") && !c.body.text().contains("Alex"), "plain: {plain}: {:?}", c.body.text());
            c.switch_signature(Some(&w));
            assert!(c.has_signature() && c.body.text().contains("Alex"), "plain: {plain}");
        }
    }

    /// A signature's pictures go in the message with it, at their chosen width, and are sent as
    /// its parts. One under the content id of another picture of the message (a picture quoted)
    /// comes under a new one; the same picture is shared.
    #[test]
    fn a_signatures_pictures_go_in_the_message() {
        let id = "img00000000000000c1.1@mailalm";
        let png = |w: u32| {
            let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
            v.extend(w.to_be_bytes());
            v.extend(10u32.to_be_bytes());
            v.extend([8, 6, 0, 0, 0]);
            v
        };
        let logo = InlineImage::with_content_id(png(100), id).expect("a picture");
        let quoted = InlineImage::with_content_id(png(50), id).expect("a picture");
        let signature = |width: u32| format!("<p>Alex</p><p><img src=\"cid:{id}\" alt=\"\" style=\"width:{width}px\"></p>");
        let home = Writing { signature: signature(40), pictures: vec![logo.clone()], ..Writing::new(AccountId(1)) };
        let work = Writing { signature: signature(30), pictures: vec![quoted.clone()], ..Writing::new(AccountId(2)) };

        // A reply quoting a picture under the same content id.
        let original = Document::from_parts(vec![Paragraph::image(id)], vec![quoted.clone()]);
        let mut c = Compose::new(9, AccountId(1), &Outgoing::default(), None, Some(reply_document("On Mon, Zoe wrote:", original)), false);
        c.put_signature(Some(&home));
        let Body::Rich(r) = &mut c.body else { panic!("rich") };
        assert!(r.editor.take_problem().is_none());
        let d = r.editor.document();
        let sig = d.paragraphs.iter().find(|p| p.signature && p.kind.is_image()).expect("the signature's picture");
        assert_eq!(sig.width, Some(40));
        let Kind::Image(sig_id) = &sig.kind else { panic!("a picture") };
        assert_ne!(sig_id, id, "the quoted picture keeps its id");
        assert_eq!(d.image(sig_id).map(|i| i.bytes.clone()), Some(logo.bytes.clone()));
        assert_eq!(d.image(id), Some(&quoted));
        assert_eq!(html_body(d).images.len(), 2);

        // Another account's signature, whose picture is the one quoted: shared, sent once.
        c.switch_signature(Some(&work));
        let Body::Rich(r) = &c.body else { panic!("rich") };
        let d = r.editor.document();
        assert!(d.paragraphs.iter().any(|p| p.signature && p.kind == Kind::Image(id.to_owned()) && p.width == Some(30)));
        assert_eq!(d.images, [quoted]);
        assert_eq!(html_body(d).images.len(), 1);
    }

    #[test]
    fn a_forgotten_attachment_is_noticed_while_writing() {
        let mut c = Compose::new(8, AccountId(1), &Outgoing { text: "Hello".into(), ..Outgoing::default() }, None, None, true);
        assert!(!c.forgot_attachment());
        c.body = Body::Plain("The notes are attached.".into());
        assert!(c.forgot_attachment());
        c.attachments.push(OutgoingAttachment::new("notes.pdf", b"%PDF".to_vec()));
        assert!(!c.forgot_attachment(), "something is attached");
        c.attachments.clear();
        c.body = Body::Plain("Hello again".into());
        assert!(!c.forgot_attachment(), "read again when the text changes");
        c.subject = "Ci-joint le plan".into();
        assert!(c.forgot_attachment(), "the subject counts too");
    }

    #[test]
    fn previews_are_one_short_line() {
        assert_eq!(preview_text("Hello,\n\n  the time   works.\n"), "Hello, the time works.");
        let long = "word ".repeat(40);
        let preview = preview_text(&long);
        assert_eq!(preview.chars().count(), 121);
        assert!(preview.ends_with('…'));
        let mut cache = Vec::new();
        assert_eq!(preview_of(&mut cache, "<p>Thanks, <b>the time</b> works.</p>"), "Thanks, the time works.");
        assert_eq!(cache.len(), 1);
        assert_eq!(preview_of(&mut cache, "<p>Thanks, <b>the time</b> works.</p>"), "Thanks, the time works.");
        assert_eq!(cache.len(), 1, "read once");
    }

    #[test]
    fn the_initial_reads_on_the_account_colour() {
        assert_eq!(contrast(Color32::from_rgb(0x5b, 0x9b, 0xff)), Color32::from_rgb(0x0b, 0x12, 0x20));
        assert_eq!(contrast(Color32::from_rgb(0x3f, 0x2d, 0x7d)), Color32::WHITE);
    }
}
