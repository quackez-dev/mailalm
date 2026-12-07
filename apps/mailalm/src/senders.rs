//! Sender pictures (PLAN.md, section 10.2): where the list, the reading pane and the new-mail
//! popup draw a sender's initials, the sender's picture instead, when there is one:
//!
//! 1. the photo of the contact with that address in the user's own contacts (Outlook: Graph's
//!    photo of the contact; Gmail: the contact's own photo the People API names, never Google's
//!    generated letter), asked of the account's worker ([`mailalm_engine::PimCommand::ContactPhoto`]);
//! 2. else the logo the sender's domain publishes with BIMI (`senders/bimi.rs`): only for a
//!    domain whose mail passed DMARC in a message MailALM read (the receiving provider's
//!    `Authentication-Results`), never for a message whose own DMARC did not pass, nor in the
//!    Junk folder; and only when the domain's DMARC policy is enforced (`quarantine` or
//!    `reject`), as BIMI requires. The logo is an SVG read and drawn by MailALM's own capped
//!    reader (`crate::svg`), over white.
//!
//! A message whose DMARC failed (the reading pane's red alert) shows no picture at all, not even
//! a contact's photo: a forged sender doesn't get the real one's face. Off in Settings, Security:
//! nothing is looked up, nothing is shown, nothing is written.
//!
//! Every picture is cut to a disc of [`SIDE`] pixels, kept on disk with its date
//! (`senders/cache.rs`): looked for again after 7 days, after a day when the lookup failed. The
//! lookups run on threads of their own, [`MAX_RUNNING`] at a time; the window is woken when one
//! ends.

mod bimi;
mod cache;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{ColorImage, TextureHandle, TextureId, TextureOptions};
use mailalm_model::{Account, AccountId, Provider};
use mailalm_net::NetError;
use mailalm_safety::{Authentication, Verdict};

use crate::agenda::Pim;
use crate::mailbox::MessageKey;
use cache::{Entry, Kind};

/// A picture's side, in pixels (the largest avatar is 44 points).
pub(crate) const SIDE: u32 = 96;
/// The lookups running at once.
const MAX_RUNNING: usize = 3;
/// The largest contact photo taken.
const MAX_PHOTO_BYTES: usize = 4 << 20;
/// The largest contact photo decoded, in pixels on a side.
const MAX_PHOTO_SIDE: u32 = 4_096;
/// The most messages whose DMARC result is remembered in a session.
const MAX_SEEN: usize = 20_000;

/// What a picture is of.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    /// A contact: its account and id.
    Contact(AccountId, String),
    /// A domain's BIMI logo.
    Domain(String),
}

/// A contact with an address: where its photo is asked for, and its tag (Outlook: the
/// contact's version; Gmail: its photo's address), which changes when the photo may have.
#[derive(Clone, Debug)]
struct Known {
    account: AccountId,
    id: String,
    tag: String,
}

/// A picture's state in this session.
#[derive(Default)]
struct Slot {
    texture: Option<TextureHandle>,
    /// A lookup is under way.
    busy: bool,
    /// Looked up: `texture` is what was found.
    done: bool,
    /// When to look again (seconds since 1970).
    again_at: i64,
}

/// What a message's DMARC result says of its sender.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dmarc {
    /// Passed, for the From address's domain.
    Passed,
    /// Failed, for that domain (the reading pane's red alert).
    Failed,
    /// Anything else: no result, another domain's, a neutral one.
    Unknown,
}

/// The From address's domain, and what the message's DMARC result says of it.
pub(crate) fn dmarc_of(auth: &Authentication, from: &str) -> (Option<String>, Dmarc) {
    let domain = bimi::domain_of(from);
    if mailalm_safety::dmarc_alert(auth, from).is_some() {
        return (domain, Dmarc::Failed);
    }
    let passed = auth.dmarc.verdict == Verdict::Pass && domain.as_deref().is_some_and(|d| auth.dmarc_domain.as_deref().is_none_or(|x| x == d));
    (domain, if passed { Dmarc::Passed } else { Dmarc::Unknown })
}

/// What may be shown for a message: (a contact's photo, a domain's logo). Unknown: a message
/// not read in this session (the list, the popup).
pub(crate) fn allowed(dmarc: Option<Dmarc>, junk: bool) -> (bool, bool) {
    match dmarc {
        Some(Dmarc::Failed) => (false, false),
        Some(Dmarc::Unknown) => (true, false),
        Some(Dmarc::Passed) | None => (true, !junk),
    }
}

/// A lookup, run on a thread of its own.
enum Job {
    /// A contact's photo, from the disk when it is there and fresh; else the worker is asked.
    Cached { key: Key, path: PathBuf, tag: String },
    /// A contact's photo as the worker sent it (`None`: it has none; `Err`: it failed).
    Photo { key: Key, path: PathBuf, within: PathBuf, tag: String, result: Result<Option<Vec<u8>>, String> },
    /// A domain's logo, from the disk when it is there and fresh; else looked up.
    Logo { key: Key, domain: String, path: PathBuf, within: PathBuf },
}

/// What a lookup found.
enum Got {
    /// A picture's pixels ([`SIDE`]², RGBA, cut to a disc), and when to look again.
    Picture(Vec<u8>, i64),
    /// None, and when to look again.
    Nothing(i64),
    /// The worker must be asked for the contact's photo.
    Ask,
}

/// The sender pictures of the session.
pub(crate) struct Senders {
    on: bool,
    /// The cache folder.
    dir: PathBuf,
    /// The domains whose mail passed DMARC.
    passes: cache::Passes,
    /// The DMARC result of each message read in this session.
    seen: HashMap<MessageKey, Dmarc>,
    /// The contacts by address (lower case), and the Pim generation they were read at.
    contacts: HashMap<String, Known>,
    generation: Option<u64>,
    slots: HashMap<Key, Slot>,
    jobs: VecDeque<Job>,
    running: usize,
    /// The contacts' photos asked of the workers: where to keep them, and their tag.
    asked: HashMap<Key, (PathBuf, String)>,
    /// What to ask of the workers at the next tick.
    asks: Vec<(AccountId, String)>,
    tx: Sender<(Key, Got)>,
    rx: Receiver<(Key, Got)>,
    next_texture: u64,
}

impl Senders {
    pub(crate) fn new(dir: PathBuf, on: bool) -> Senders {
        let passes = cache::Passes::load(&passes_path(&dir), crate::time::now());
        let (tx, rx) = mpsc::channel();
        Senders {
            on,
            dir,
            passes,
            seen: HashMap::new(),
            contacts: HashMap::new(),
            generation: None,
            slots: HashMap::new(),
            jobs: VecDeque::new(),
            running: 0,
            asked: HashMap::new(),
            asks: Vec::new(),
            tx,
            rx,
            next_texture: 0,
        }
    }

    /// Turned on or off (Settings, Security). Off: nothing is shown or looked up.
    pub(crate) fn set_on(&mut self, on: bool) {
        self.on = on;
        if !on {
            self.jobs.clear();
            for s in self.slots.values_mut() {
                s.busy = false;
            }
            self.asked.clear();
            self.asks.clear();
        }
    }

    /// A message was read: its DMARC result is kept for its pictures, and a domain that passed
    /// is remembered (on disk) as one whose logo may be looked up.
    pub(crate) fn message_read(&mut self, key: &MessageKey, authentication_results: Option<&str>, from: &str) {
        if !self.on {
            return;
        }
        let auth = mailalm_safety::authentication(authentication_results);
        let (domain, dmarc) = dmarc_of(&auth, from);
        if self.seen.len() >= MAX_SEEN {
            self.seen.clear();
        }
        self.seen.insert(key.clone(), dmarc);
        if dmarc == Dmarc::Passed
            && let Some(domain) = domain
            && self.passes.record(&domain, crate::time::now())
            && let Err(e) = self.passes.save(&passes_path(&self.dir))
        {
            log::warn!("the domains that passed DMARC could not be saved: {e}");
        }
    }

    /// The picture to draw for a sender, when there is one ready: `key` is the message's (its
    /// DMARC result, when it was read), `junk` whether it is in a Junk folder.
    pub(crate) fn picture(&self, address: &str, key: Option<&MessageKey>, junk: bool) -> Option<TextureId> {
        let (contact_ok, logo_ok) = self.allowed_for(key, junk)?;
        if !contact_ok {
            return None;
        }
        let address = address.trim().to_ascii_lowercase();
        if let Some(k) = self.contacts.get(&address) {
            match self.slots.get(&Key::Contact(k.account, k.id.clone())) {
                Some(s) if s.texture.is_some() => return s.texture.as_ref().map(TextureHandle::id),
                // Found to have none: the logo, if any.
                Some(s) if s.done => {}
                // Not looked up yet: the initials meanwhile, rather than a logo for a moment.
                _ => return None,
            }
        }
        if !logo_ok {
            return None;
        }
        let domain = bimi::domain_of(&address)?;
        if !self.passes.passed(&domain, crate::time::now()) {
            return None;
        }
        self.slots.get(&Key::Domain(domain)).and_then(|s| s.texture.as_ref()).map(TextureHandle::id)
    }

    /// The picture of a sender shown is wanted: looked up when it hasn't been (or is due again).
    pub(crate) fn want(&mut self, address: &str, key: Option<&MessageKey>, junk: bool) {
        let Some((contact_ok, logo_ok)) = self.allowed_for(key, junk) else { return };
        if !contact_ok {
            return;
        }
        let now = crate::time::now();
        let address = address.trim().to_ascii_lowercase();
        if let Some(k) = self.contacts.get(&address).cloned() {
            let key = Key::Contact(k.account, k.id.clone());
            let has_none = self.slots.get(&key).is_some_and(|s| s.done && s.texture.is_none());
            if self.due(&key, now) {
                let path = cache::photo_path(&self.dir, k.account.0, &k.id);
                self.start(key.clone(), Job::Cached { key, path, tag: k.tag });
            }
            if !has_none {
                return;
            }
        }
        if !logo_ok {
            return;
        }
        let Some(domain) = bimi::domain_of(&address) else { return };
        if !self.passes.passed(&domain, now) {
            return;
        }
        let key = Key::Domain(domain.clone());
        if self.due(&key, now) {
            let path = cache::logo_path(&self.dir, &domain);
            let within = self.dir.clone();
            self.start(key.clone(), Job::Logo { key, domain, path, within });
        }
    }

    /// What may be shown for a message; `None` when sender pictures are off.
    fn allowed_for(&self, key: Option<&MessageKey>, junk: bool) -> Option<(bool, bool)> {
        self.on.then(|| allowed(key.and_then(|k| self.seen.get(k)).copied(), junk))
    }

    /// Whether a picture is to be looked up: never yet, or due again, and not under way.
    fn due(&self, key: &Key, now: i64) -> bool {
        self.slots.get(key).is_none_or(|s| !s.busy && (!s.done || s.again_at <= now))
    }

    /// A lookup queued; its slot marked as under way.
    fn start(&mut self, key: Key, job: Job) {
        self.slots.entry(key).or_default().busy = true;
        self.jobs.push_back(job);
    }

    /// Each frame: the contacts read again when they changed, the lookups ended taken in (and
    /// their pictures made textures), the next lookups started. Returns the contacts whose photo
    /// is to be asked of their account's worker.
    pub(crate) fn tick(&mut self, ctx: &egui::Context, pim: &Pim, accounts: &[Account]) -> Vec<(AccountId, String)> {
        if self.generation != Some(pim.generation) {
            self.generation = Some(pim.generation);
            self.contacts = contacts_by_address(pim, accounts);
        }
        while let Ok((key, got)) = self.rx.try_recv() {
            self.running = self.running.saturating_sub(1);
            if !self.on {
                continue;
            }
            match got {
                Got::Picture(pixels, again_at) => {
                    self.next_texture += 1;
                    let image = ColorImage::from_rgba_unmultiplied([SIDE as usize, SIDE as usize], &pixels);
                    let texture = ctx.load_texture(format!("mailalm-sender-{}", self.next_texture), image, TextureOptions::LINEAR);
                    let slot = self.slots.entry(key).or_default();
                    *slot = Slot { texture: Some(texture), busy: false, done: true, again_at };
                }
                Got::Nothing(again_at) => {
                    let slot = self.slots.entry(key).or_default();
                    *slot = Slot { texture: None, busy: false, done: true, again_at };
                }
                Got::Ask => {
                    if let Key::Contact(account, id) = &key
                        && let Some(k) = self.contacts.values().find(|k| k.account == *account && k.id == *id)
                    {
                        let path = cache::photo_path(&self.dir, account.0, id);
                        self.asked.insert(key.clone(), (path, k.tag.clone()));
                        self.asks.push((*account, id.clone()));
                    } else if let Some(slot) = self.slots.get_mut(&key) {
                        slot.busy = false;
                    }
                }
            }
        }
        while self.on && self.running < MAX_RUNNING {
            let Some(job) = self.jobs.pop_front() else { break };
            let key = match &job {
                Job::Cached { key, .. } | Job::Photo { key, .. } | Job::Logo { key, .. } => key.clone(),
            };
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            let mine = key.clone();
            let spawned = std::thread::Builder::new().name("mailalm-sender-picture".to_owned()).spawn(move || {
                let now = crate::time::now();
                // A lookup that panics ends as one that found nothing: its slot is freed.
                let done = std::panic::catch_unwind(move || run(job, now)).unwrap_or((mine, Got::Nothing(now + cache::KEEP)));
                let _ = tx.send(done);
                ctx.request_repaint();
            });
            match spawned {
                Ok(_) => self.running += 1,
                Err(e) => {
                    log::warn!("a sender picture could not be looked up: {e}");
                    let slot = self.slots.entry(key).or_default();
                    slot.busy = false;
                    slot.done = true;
                    slot.again_at = crate::time::now() + cache::RETRY;
                }
            }
        }
        if !self.on {
            return Vec::new();
        }
        std::mem::take(&mut self.asks)
    }

    /// The worker could not be asked for a contact's photo (its account is stopped): not looked
    /// for again before a day.
    pub(crate) fn not_asked(&mut self, account: AccountId, id: &str) {
        let key = Key::Contact(account, id.to_owned());
        self.asked.remove(&key);
        if let Some(slot) = self.slots.get_mut(&key) {
            slot.busy = false;
            slot.done = true;
            slot.again_at = crate::time::now() + cache::RETRY;
        }
    }

    /// A contact's photo, as its account's worker answered.
    pub(crate) fn photo_arrived(&mut self, account: AccountId, id: String, result: Result<Option<Vec<u8>>, String>) {
        let key = Key::Contact(account, id);
        let Some((path, tag)) = self.asked.remove(&key) else { return };
        if !self.on {
            return;
        }
        let within = self.dir.join(account.0.to_string());
        self.jobs.push_back(Job::Photo { key, path, within, tag, result });
    }

    /// An account removed: its contacts' pictures and its messages' results forgotten (its
    /// photos on disk go with its cache).
    pub(crate) fn forget_account(&mut self, id: AccountId) {
        self.slots.retain(|k, _| !matches!(k, Key::Contact(a, _) if *a == id));
        self.asked.retain(|k, _| !matches!(k, Key::Contact(a, _) if *a == id));
        self.asks.retain(|(a, _)| *a != id);
        self.jobs.retain(|j| !matches!(j, Job::Cached { key: Key::Contact(a, _), .. } | Job::Photo { key: Key::Contact(a, _), .. } if *a == id));
        self.contacts.retain(|_, k| k.account != id);
        self.generation = None;
        self.seen.retain(|k, _| k.account != id);
    }
}

/// The file of the domains that passed DMARC.
fn passes_path(dir: &std::path::Path) -> PathBuf {
    dir.join("senders").join("dmarc.json")
}

/// The contacts with a photo to ask for, by address: Outlook's (each may have one), Gmail's with
/// the address of their own photo. The first contact of an address wins.
fn contacts_by_address(pim: &Pim, accounts: &[Account]) -> HashMap<String, Known> {
    let mut out: HashMap<String, Known> = HashMap::new();
    for (account, data) in &pim.data {
        let provider = accounts.iter().find(|a| a.id == *account).map(|a| &a.provider);
        for c in &data.contacts {
            if c.remote.is_local() {
                continue;
            }
            let tag = match provider {
                Some(Provider::Outlook) => c.remote.version.clone(),
                Some(Provider::Gmail) if !c.photo_url.is_empty() => c.photo_url.clone(),
                _ => continue,
            };
            for e in c.emails.iter().take(16) {
                let address = e.trim().to_ascii_lowercase();
                if address.contains('@') {
                    out.entry(address).or_insert_with(|| Known { account: *account, id: c.remote.id.clone(), tag: tag.clone() });
                }
            }
        }
    }
    out
}

/// A lookup, on its thread.
fn run(job: Job, now: i64) -> (Key, Got) {
    match job {
        Job::Cached { key, path, tag } => {
            let got = match cache::read(&path) {
                Some(e) if e.tag == tag && cache::fresh(e.kind, e.at, now) => from_entry(e),
                _ => Got::Ask,
            };
            (key, got)
        }
        Job::Photo { key, path, within, tag, result } => {
            let (kind, pixels) = match result {
                Ok(Some(bytes)) => match photo_pixels(&bytes) {
                    Some(p) => (Kind::Picture, p),
                    None => (Kind::None, Vec::new()),
                },
                Ok(None) => (Kind::None, Vec::new()),
                Err(_) => (Kind::Failed, Vec::new()),
            };
            let old = cache::read(&path);
            (key, keep(&path, &within, settled(old, Entry { kind, at: now, tag, pixels }, now)))
        }
        Job::Logo { key, domain, path, within } => {
            let old = cache::read(&path);
            if let Some(e) = old.clone().filter(|e| cache::fresh(e.kind, e.at, now)) {
                return (key, from_entry(e));
            }
            let (kind, pixels) = look_up_logo(&domain);
            (key, keep(&path, &within, settled(old, Entry { kind, at: now, tag: String::new(), pixels }, now)))
        }
    }
}

/// What is kept after a lookup: what it found; but when it failed, the picture found before (for
/// the same tag) rather than nothing, looked for again in a day.
pub(crate) fn settled(old: Option<Entry>, new: Entry, now: i64) -> Entry {
    match old {
        Some(o) if new.kind == Kind::Failed && o.kind == Kind::Picture && o.tag == new.tag => Entry { at: now - cache::KEEP + cache::RETRY, ..o },
        _ => new,
    }
}

/// What an entry gives: its picture or none, and when to look again.
fn from_entry(e: Entry) -> Got {
    let again_at = e.at + if e.kind == Kind::Failed { cache::RETRY } else { cache::KEEP };
    match e.kind {
        Kind::Picture => Got::Picture(e.pixels, again_at),
        Kind::None | Kind::Failed => Got::Nothing(again_at),
    }
}

/// An entry kept on disk (a failure to write is only logged), and what it gives.
fn keep(path: &std::path::Path, within: &std::path::Path, e: Entry) -> Got {
    if let Err(err) = cache::write(path, within, &e) {
        log::warn!("a sender picture could not be kept: {err}");
    }
    from_entry(e)
}

/// A domain's logo: its records read, its SVG fetched, read and drawn. A DNS or network failure
/// is tried again sooner; a logo MailALM won't take counts as none.
fn look_up_logo(domain: &str) -> (Kind, Vec<u8>) {
    let mut txt = |name: &str| mailalm_net::dns::txt_records(name).map_err(|e| e.to_string());
    match bimi::find_logo(domain, &mut txt) {
        Err(_) => (Kind::Failed, Vec::new()),
        Ok(None) => (Kind::None, Vec::new()),
        Ok(Some(url)) => match mailalm_net::fetch_bimi_logo(&url) {
            Ok(svg) => match logo_pixels(&svg) {
                Some(p) => (Kind::Picture, p),
                None => (Kind::None, Vec::new()),
            },
            Err(NetError::Invalid(_) | NetError::TooLarge(_)) => (Kind::None, Vec::new()),
            Err(_) => (Kind::Failed, Vec::new()),
        },
    }
}

/// A BIMI logo's pixels: the SVG read and drawn on [`SIDE`] pixels, over white, cut to a disc.
pub(crate) fn logo_pixels(svg: &[u8]) -> Option<Vec<u8>> {
    let logo = crate::svg::parse(svg).ok()?;
    let drawn = crate::svg::render(&logo, SIDE);
    let mut out = Vec::with_capacity(drawn.len());
    for px in drawn.chunks_exact(4) {
        let a = f32::from(px[3]) / 255.0;
        for c in &px[..3] {
            out.push((f32::from(*c) * a + 255.0 * (1.0 - a)).round().clamp(0.0, 255.0) as u8);
        }
        out.push(255);
    }
    Some(disc(out))
}

/// A contact's photo's pixels: a PNG, JPEG or GIF by its content, decoded with limits, its
/// middle square scaled to [`SIDE`] pixels, cut to a disc.
pub(crate) fn photo_pixels(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() > MAX_PHOTO_BYTES {
        return None;
    }
    let format = match image::guess_format(bytes).ok()? {
        f @ (image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Gif) => f,
        _ => return None,
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PHOTO_SIDE);
    limits.max_image_height = Some(MAX_PHOTO_SIDE);
    limits.max_alloc = Some(u64::from(MAX_PHOTO_SIDE) * u64::from(MAX_PHOTO_SIDE) * 4 + (16 << 20));
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let (w, h) = (decoded.width(), decoded.height());
    if w == 0 || h == 0 {
        return None;
    }
    let s = w.min(h);
    let square = decoded.crop_imm((w - s) / 2, (h - s) / 2, s, s);
    let pixels = square.resize_exact(SIDE, SIDE, image::imageops::FilterType::Triangle).to_rgba8().into_raw();
    (pixels.len() == (SIDE * SIDE * 4) as usize).then(|| disc(pixels))
}

/// Pixels ([`SIDE`]², RGBA) cut to the disc that fills them, its edge smoothed.
pub(crate) fn disc(mut pixels: Vec<u8>) -> Vec<u8> {
    let side = SIDE as usize;
    let r = SIDE as f32 / 2.0;
    for (i, px) in pixels.chunks_exact_mut(4).enumerate().take(side * side) {
        let (x, y) = ((i % side) as f32 + 0.5 - r, (i / side) as f32 + 0.5 - r);
        let cover = (r - (x * x + y * y).sqrt() + 0.5).clamp(0.0, 1.0);
        px[3] = (f32::from(px[3]) * cover).round() as u8;
    }
    pixels
}
