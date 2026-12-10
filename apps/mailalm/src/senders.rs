//! Sender pictures (PLAN.md, section 10.2): where the list, the reading pane and the new-mail
//! popup draw a sender's initials, the sender's picture instead, when there is one. Looked for in
//! this order, each source with its own switch (Settings, Security); the first picture found is
//! shown:
//!
//! 1. the photo of a contact with that address in the user's own contacts (Outlook: Graph's
//!    photo of the contact; Gmail: the contact's own photo the People API names, never Google's
//!    generated letter), or of a colleague in the organization's directory (Google Workspace),
//!    asked of the account's worker ([`mailalm_engine::PimCommand::ContactPhoto`]). These stay in
//!    the user's accounts: nothing goes to the sender or anyone else;
//! 2. the sender's Gravatar picture: Gravatar is told the SHA-256 of the address (it learns who
//!    writes to the user), 404 when there is none;
//! 3. the logo the sender's organization publishes with BIMI (`senders/bimi.rs`), only when its
//!    DMARC policy is enforced (`quarantine` or `reject`, for its subdomains too), as BIMI
//!    requires; an SVG read and drawn by MailALM's own capped reader (`crate::svg`), on a
//!    transparent background;
//! 4. an icon of the sender's own website (its organizational domain, then its `www.` name):
//!    `/apple-touch-icon.png`, `/favicon.ico`, then the icons its home page declares
//!    (`<link rel="icon">`, read from the page's first 512 KB, never shown nor run), on the same
//!    site; then, behind a switch of its own (off at a new install: the user's choice of
//!    2026-12-10), at most two icons that page declares on another domain (a CDN: a site
//!    builder's or a store's static server), only an address the sender's own home page names,
//!    never one from a message, on a plain DNS name, with no redirect at all (that host sees the
//!    user's IP address and which site's icon is asked); PNG, JPEG, GIF or ICO, or an SVG read
//!    and drawn by the same capped reader as a BIMI logo (the user's choice of 2026-12-08), on a
//!    transparent background; an icon whose disc shows a single colour (a white square, whole or
//!    with its corners rounded: [`plain`]) counts as none, and the next is tried (the user's
//!    choice of 2026-12-09), while a square of one colour with its mark cut out (transparent) is
//!    a picture;
//!    never for a public mail service (gmail.com, outlook.com, videotron.ca…), whose senders keep
//!    their initials;
//! 5. the photo of the sender in Gmail's "Other contacts" (people the user wrote to), asked as 1.
//!
//! This is eM Client's order (the user's choice of 2026-12-08), which doesn't read "Other
//! contacts": a company's logo goes before them.
//!
//! The logo and the icon are asked of the sender's organizational domain only (from the Public
//! Suffix List), never of the From address's own name: a name made for each recipient would
//! tell its sender when the message was shown, and from where. A From domain that is a public
//! suffix itself gets nothing from the internet.
//!
//! Sources 2 to 4 ask the internet: only for a message whose own DMARC check passed for the
//! From address's domain or its organizational domain, or that, without a DMARC result, has an
//! SPF or DKIM pass for that same domain ([`mailalm_safety::sender_dmarc`]; never on an ARC
//! claim), as the reading pane reads its `Authentication-Results` (or as the
//! message list worked it out when the summary was made: `Summary::dmarc`), never in a Junk
//! folder. Every fetch is HTTPS on port 443, to an address on the internet (never this computer
//! or its network, whatever the name resolves to), done within 15 s, with no cookie and no
//! `Referer`, at most 1 MB (a BIMI logo: 32 KB), a redirect followed only within the same site
//! (none for a BIMI logo, nor for an icon a website declares on another domain); decoded with
//! size limits.
//!
//! Each source has its switch; those that ask the internet (sources 2 to 4, and the icons a
//! website declares elsewhere) are off at a new install, the contacts' and the directory's
//! photos on (the user's choice of 2026-12-10).
//!
//! Every source, a contact's photo included, is shown only for such a message (the user's
//! choice of 2026-12-09): one in Junk, whose DMARC failed (the reading pane's red alert) or whose
//! sender couldn't be checked shows the initials, so a forged sender doesn't get the real one's
//! face. Off in Settings, Security: nothing is looked up, nothing is shown, nothing is written (a
//! lookup under way when it was turned off, or when every picture was forgotten, writes nothing:
//! the [`Gate`]). A source turned off has its lookups waiting dropped; so do the websites'
//! lookups made the other way when the switch of the icons elsewhere moves, each site then looked
//! up again ([`SITE_LOOKUP_ELSEWHERE`]).
//!
//! Every picture is cut to a disc of [`SIDE`] pixels (what it leaves transparent stays so: the
//! line behind shows through, as in eM Client, the user's choice of 2026-12-09), kept on disk
//! with its date (`senders/cache.rs`): looked for again after 7 days; when the lookup failed,
//! after 10 minutes, then an hour, then a day (the failures in a row kept with the entry, the
//! user's choice of 2026-12-09); deleted once a session when not looked up again for 30 days.
//! "Forget all pictures" deletes them. The lookups run on threads of their own, in two lanes:
//! the internet's, [`MAX_RUNNING`] at a time, each request within its own 15 s and each name a
//! lookup asks (a website's, its `www.` name's; a logo's domain) within [`NAME_TIME`], so a
//! lookup ends within minutes whatever the sites do; the user's accounts' and the disk's,
//! [`MAX_RUNNING_LOCAL`] at a time, which slow websites can't hold up. The window is woken when
//! one ends.

mod bimi;
mod cache;
mod site;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use egui::{ColorImage, TextureHandle, TextureId, TextureOptions};
use mailalm_model::pim::ContactOrigin;
use mailalm_model::{Account, AccountId, Provider};
use mailalm_net::NetError;
use mailalm_safety::Authentication;

use crate::agenda::Pim;
use crate::mailbox::MessageKey;
use crate::settings::SenderPictures;
use cache::{Entry, Kind};

pub(crate) use cache::Kept;
/// What a message's DMARC result says of its sender (the model's, as the message list keeps it).
pub(crate) use mailalm_model::SenderDmarc as Dmarc;

/// A picture's side, in pixels (the largest avatar is 44 points).
pub(crate) const SIDE: u32 = 96;
/// The lookups from the internet running at once (Gravatar, a logo, a website's icon).
const MAX_RUNNING: usize = 3;
/// The lookups of the user's accounts and of the disk running at once (a contact's photo, a
/// picture kept): a lane of their own, which slow websites can't hold up.
const MAX_RUNNING_LOCAL: usize = 2;
/// How long the requests to one name may go on in a lookup from the internet, from its first:
/// a website's name (its two icons, its home page, the icons the page declares: at most six
/// requests of 15 s each; eight with the icons it declares on another domain, which come last
/// and are cut first), or a logo's domain (its DNS questions, then its logo). No request to
/// that name starts after it (one under way ends within its own 15 s). Each name has its own:
/// a slow first sync sharing the network no longer makes a website's lookup fail because its
/// whole chain took longer than one budget, yet a lookup can't go on for good nor hold the
/// internet's lane ([`MAX_RUNNING`]): a website's ends within about 2 × (90 + 15) s.
const NAME_TIME: Duration = Duration::from_secs(90);
/// The largest contact photo taken.
const MAX_PHOTO_BYTES: usize = 4 << 20;
/// The largest picture decoded, in pixels on a side.
const MAX_PHOTO_SIDE: u32 = 4_096;
/// The most messages whose DMARC result is remembered in a session.
const MAX_SEEN: usize = 20_000;
/// The most contacts kept for one address (the first with a photo is shown).
const MAX_CANDIDATES: usize = 4;
/// A website icon smaller than [`SIDE`] is drawn at most twice its size, within a square of
/// this side: the one the disc holds whole.
const INNER: u32 = 68;
/// The smallest website icon taken, in pixels on a side.
const MIN_ICON: u32 = 8;
/// What is asked of a sender's website, in this order (then the icons its home page declares).
const SITE_ICONS: [&str; 2] = ["/apple-touch-icon.png", "/favicon.ico"];
/// The tag of a website's icon in the cache: a lookup made before `www.`, the home page's
/// icons and SVG icons were tried, before an icon of one colour was passed over ([`plain`]), or
/// before an icon whose mark is cut out of a square of one colour (transparent) counted as a
/// picture rather than a plain square (no tag, or an older one) is made again: a "none" kept
/// from then may hide an icon now taken. This tag is a lookup made without the icons the home
/// page declares on another domain (a CDN); [`SITE_LOOKUP_ELSEWHERE`], one made with them: a
/// lookup kept for one is made again for the other, so turning that switch on looks again (a
/// "none" found without them no longer hides an icon now allowed), and so does turning it off
/// (an icon from a CDN is no longer shown).
const SITE_LOOKUP: &str = "5";
/// The tag of a website's icon looked up with the icons its home page declares on another
/// domain ([`SITE_LOOKUP`]).
const SITE_LOOKUP_ELSEWHERE: &str = "5+elsewhere";
/// An icon is of one colour ([`plain`]) when at least this share, in percent, of the pixels its
/// disc shows (the disc inscribed in its own rectangle) are solid and within [`PLAIN_NEAR`] of
/// its main colour: a mark of a few pixels doesn't make it an icon; a mark of another colour, or
/// one cut out of it (transparent: the line behind shows through), on more than the rest does…
const PLAIN_SHARE: usize = 98;
/// …each of red, green and blue at most this far from it (a JPEG's noise, a gradient too faint
/// to see).
const PLAIN_NEAR: u8 = 24;
/// How often the pictures kept on disk are counted again while Settings shows them.
const KEPT_EVERY: Duration = Duration::from_secs(5);
/// A sender's picture not drawn for this long, in seconds, is let go: its texture (96 × 96, on
/// the GPU) and its slot. Without it every sender ever shown kept a texture for the whole
/// session (a large mailbox scrolled for hours: thousands). Drawn again, it is read back from the
/// disk (the lookup is kept there), never asked of the internet before it is due.
const FORGET_AFTER: i64 = 15 * 60;
/// How often, in seconds, the pictures not drawn for [`FORGET_AFTER`] are looked for.
const FORGET_EVERY: i64 = 60;

/// Public mail services, by organizational domain: their senders are people, not the website's
/// owner, so no website icon is asked for them.
const PUBLIC_MAIL: &[&str] = &[
    "gmail.com", "googlemail.com", "outlook.com", "msn.com", "passport.com", "icloud.com", "me.com", "mac.com", "aol.com", "aim.com", "proton.me",
    "protonmail.com", "protonmail.ch", "pm.me", "videotron.ca", "bell.net", "sympatico.ca", "bellnet.ca", "rogers.com", "shaw.ca", "telus.net",
    "cogeco.ca", "eastlink.ca", "mail.com", "email.com", "zoho.com", "zohomail.com", "fastmail.com", "fastmail.fm", "hey.com", "tutanota.com",
    "tutanota.de", "tuta.io", "tuta.com", "mail.ru", "inbox.ru", "list.ru", "bk.ru", "web.de", "t-online.de", "freenet.de", "laposte.net",
    "orange.fr", "wanadoo.fr", "free.fr", "sfr.fr", "neuf.fr", "bbox.fr", "libero.it", "virgilio.it", "tiscali.it", "comcast.net", "verizon.net",
    "att.net", "sbcglobal.net", "bellsouth.net", "cox.net", "charter.net", "earthlink.net", "qq.com", "163.com", "126.com", "sina.com", "naver.com",
    "daum.net", "rocketmail.com", "ymail.com", "rediffmail.com", "seznam.cz", "wp.pl", "o2.pl", "interia.pl", "skynet.be", "telenet.be",
    "bluewin.ch", "btinternet.com", "sky.com", "talktalk.net", "ntlworld.com", "optusnet.com.au", "bigpond.com", "xtra.co.nz",
];

/// Public mail services under many country domains (`hotmail.fr`, `yahoo.co.uk`,
/// `gmx.de`): the first label of the organizational domain.
const PUBLIC_MAIL_NAMES: &[&str] = &["hotmail", "live", "outlook", "windowslive", "yahoo", "gmx", "yandex", "googlemail"];

/// Whether an organizational domain is a public mail service's: its senders keep their initials
/// rather than the service's website icon.
pub(crate) fn public_mail(org: &str) -> bool {
    let org = org.trim().trim_end_matches('.').to_ascii_lowercase();
    PUBLIC_MAIL.contains(&org.as_str()) || org.split('.').next().is_some_and(|first| PUBLIC_MAIL_NAMES.contains(&first))
}

/// What a picture is of.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    /// A contact (the user's own, an other contact, a person of the directory): its account and
    /// id.
    Contact(AccountId, String),
    /// An organization's BIMI logo (its organizational domain).
    Domain(String),
    /// An address's Gravatar picture (the address, lower case).
    Gravatar(String),
    /// A website's icon (its organizational domain), and whether the icons its home page declares
    /// on another domain (a CDN) are asked too: a lookup of its own ([`SITE_LOOKUP_ELSEWHERE`]),
    /// so that turning that switch on or off looks again rather than keeping what was found the
    /// other way in this session.
    Site(String, bool),
}

/// A contact with an address: where its photo is asked for, its tag (Outlook: the contact's
/// version; Gmail: its photo's address), which changes when the photo may have, and where it
/// comes from.
#[derive(Clone, Debug)]
struct Known {
    account: AccountId,
    id: String,
    tag: String,
    origin: ContactOrigin,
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
    /// When it was last read to draw a sender (seconds since 1970): one not drawn for
    /// [`FORGET_AFTER`] is let go. Atomic: it is set while drawing, through a shared reference.
    shown: AtomicI64,
}

impl Slot {
    /// A lookup's end: what it found (`texture`), shown from now.
    fn found(texture: Option<TextureHandle>, again_at: i64, now: i64) -> Slot {
        Slot { texture, busy: false, done: true, again_at, shown: AtomicI64::new(now) }
    }

    /// Read to draw a sender.
    fn mark_shown(&self, now: i64) {
        self.shown.store(now, Ordering::Relaxed);
    }
}

/// The From address's domain, and what the message's DMARC result says of it: the reading
/// pane's own reading ([`mailalm_safety::sender_dmarc`]); a pass for an address whose domain
/// can't be asked about counts as unknown, and so do results not believed (not the account's
/// provider's: R-1).
pub(crate) fn dmarc_of(auth: &Authentication, from: &str) -> (Option<String>, Dmarc) {
    let domain = bimi::domain_of(from);
    let dmarc = match mailalm_safety::sender_dmarc(auth, from) {
        mailalm_safety::SenderCheck::Failed => Dmarc::Failed,
        mailalm_safety::SenderCheck::Passed if domain.is_some() => Dmarc::Passed,
        mailalm_safety::SenderCheck::Passed | mailalm_safety::SenderCheck::Unknown | mailalm_safety::SenderCheck::NotVerified => Dmarc::Unknown,
    };
    (domain, dmarc)
}

/// Whether a sender's picture may be shown for a message, a contact's photo as one from the
/// internet: only when its sender check passed (DMARC, or without a DMARC result an aligned SPF
/// or DKIM pass), never in Junk. Failed, unknown or not checked yet: the initials.
pub(crate) fn allowed(dmarc: Dmarc, junk: bool) -> bool {
    !junk && matches!(dmarc, Dmarc::Passed)
}

/// A lookup, run on a thread of its own.
enum Job {
    /// A contact's photo, from the disk when it is there and fresh; else the worker is asked.
    Cached { key: Key, path: PathBuf, tag: String },
    /// A contact's photo as the worker sent it (`None`: it has none; `Err`: it failed).
    Photo { key: Key, path: PathBuf, within: PathBuf, tag: String, result: Result<Option<Vec<u8>>, String> },
    /// A picture from the internet (a domain's logo, a Gravatar picture, a website's icon), from
    /// the disk when it is there, fresh and for the same tag; else looked up.
    Web { key: Key, path: PathBuf, within: PathBuf, tag: String },
    /// A picture from the internet read from the disk only (for the people search: nothing is
    /// asked of the internet while the user types): none when it isn't there, fresh, and to be
    /// looked for again at once, so that a sender's lookup isn't held back by it.
    Kept { key: Key, path: PathBuf, tag: String },
}

impl Job {
    fn key(&self) -> &Key {
        match self {
            Job::Cached { key, .. } | Job::Photo { key, .. } | Job::Web { key, .. } | Job::Kept { key, .. } => key,
        }
    }

    /// The lane it runs in: the internet's, or the accounts' and the disk's.
    fn lane(&self) -> Lane {
        match self {
            Job::Web { .. } => Lane::Web,
            Job::Cached { .. } | Job::Photo { .. } | Job::Kept { .. } => Lane::Local,
        }
    }
}

/// Where a lookup runs: each lane has its own room ([`MAX_RUNNING_LOCAL`], [`MAX_RUNNING`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane {
    /// The user's accounts (a contact's photo) and the disk.
    Local,
    /// The internet.
    Web,
}

impl Lane {
    fn index(self) -> usize {
        match self {
            Lane::Local => 0,
            Lane::Web => 1,
        }
    }

    /// The lookups of this lane running at once.
    fn most(self) -> usize {
        match self {
            Lane::Local => MAX_RUNNING_LOCAL,
            Lane::Web => MAX_RUNNING,
        }
    }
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

/// A lookup's end: the session's count of "Forget all pictures" when it started, its lane, what
/// it was of, what it found.
type Done = (u64, Lane, Key, Got);

/// The session's count of times every picture was forgotten or pictures turned off, shared with
/// the lookups under way: one started under an older count writes nothing to the cache. A lookup
/// writes holding it, and the count moves on holding it, so nothing is written once it has.
#[derive(Clone, Default)]
struct Gate(Arc<Mutex<u64>>);

impl Gate {
    fn lock(&self) -> MutexGuard<'_, u64> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The count moves on: the lookups under way write nothing more. The new count.
    fn close(&self) -> u64 {
        let mut count = self.lock();
        *count += 1;
        *count
    }

    /// `write` run, holding the count, when it is still `epoch`: whether it was.
    fn write_if(&self, epoch: u64, write: impl FnOnce()) -> bool {
        let count = self.lock();
        if *count != epoch {
            return false;
        }
        write();
        true
    }
}

/// The sender pictures of the session.
pub(crate) struct Senders {
    /// The switches of Settings, Security.
    choice: SenderPictures,
    /// The cache folder.
    dir: PathBuf,
    /// The organizational domains whose mail passed DMARC.
    passes: cache::Passes,
    /// The DMARC result of each message read in this session.
    seen: HashMap<MessageKey, Dmarc>,
    /// The contacts by address (lower case), the user's own first, then the other contacts and
    /// the directory's people; and the Pim generation they were read at.
    contacts: HashMap<String, Vec<Known>>,
    generation: Option<u64>,
    slots: HashMap<Key, Slot>,
    jobs: VecDeque<Job>,
    /// The lookups running, by lane ([`Lane::index`]).
    running: [usize; 2],
    /// The contacts' photos asked of the workers: where to keep them, and their tag.
    asked: HashMap<Key, (PathBuf, String)>,
    /// What to ask of the workers at the next tick.
    asks: Vec<(AccountId, String)>,
    /// How many times every picture was forgotten or pictures turned off: a lookup started
    /// before brings nothing, and writes nothing ([`Gate`], which holds the same count).
    epoch: u64,
    gate: Gate,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    next_texture: u64,
    /// The pictures kept on disk, and when they were counted.
    kept: Option<(Kept, Instant)>,
    /// The entries no longer looked up were deleted in this session ([`cache::purge`]).
    purged: bool,
    /// When the pictures not drawn for a while are next let go ([`FORGET_EVERY`]).
    next_forget: i64,
}

impl Senders {
    pub(crate) fn new(dir: PathBuf, choice: SenderPictures) -> Senders {
        let passes = cache::Passes::load(&passes_path(&dir), crate::time::now());
        let (tx, rx) = mpsc::channel();
        Senders {
            choice,
            dir,
            passes,
            seen: HashMap::new(),
            contacts: HashMap::new(),
            generation: None,
            slots: HashMap::new(),
            jobs: VecDeque::new(),
            running: [0; 2],
            asked: HashMap::new(),
            asks: Vec::new(),
            epoch: 0,
            gate: Gate::default(),
            tx,
            rx,
            next_texture: 0,
            kept: None,
            purged: false,
            next_forget: 0,
        }
    }

    /// The switches changed (Settings, Security). All off: nothing is shown or looked up, and
    /// the lookups under way write nothing more. A source turned off is no longer shown, and its
    /// lookups waiting are dropped (one under way ends; [`Senders::tick`] checks the switch again
    /// before it starts one).
    pub(crate) fn set_choice(&mut self, choice: SenderPictures) {
        self.choice = choice;
        if !choice.on {
            self.epoch = self.gate.close();
            self.jobs.clear();
            for s in self.slots.values_mut() {
                s.busy = false;
            }
            self.asked.clear();
            self.asks.clear();
            return;
        }
        let (kept, dropped): (VecDeque<Job>, VecDeque<Job>) = std::mem::take(&mut self.jobs).into_iter().partition(|j| self.source_on(j.key()));
        self.jobs = kept;
        for job in dropped {
            self.free(job.key());
        }
        let asks = std::mem::take(&mut self.asks);
        self.asks = asks.into_iter().filter(|(account, id)| self.source_on(&Key::Contact(*account, id.clone()))).collect();
    }

    /// Whether a source is on: pictures at all, and its own switch (a contact's: its origin's).
    fn source_on(&self, key: &Key) -> bool {
        self.choice.on
            && match key {
                Key::Domain(_) => self.choice.bimi,
                Key::Gravatar(_) => self.choice.gravatar,
                // A lookup made the other way than the icons elsewhere switch now says is off: it
                // is dropped when waiting, as one of a source turned off.
                Key::Site(_, elsewhere) => self.choice.website && *elsewhere == self.choice.website_elsewhere,
                Key::Contact(account, id) => self.contacts.values().flatten().find(|k| k.account == *account && k.id == *id).is_some_and(|k| match k.origin {
                    ContactOrigin::Own | ContactOrigin::Other => self.choice.contacts,
                    ContactOrigin::Directory => self.choice.directory,
                }),
            }
    }

    /// A lookup dropped before it ran: its slot no longer under way, to be looked up when it is
    /// wanted again.
    fn free(&mut self, key: &Key) {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.busy = false;
        }
    }

    /// A message was read: its DMARC result (`auth`, its sender checks as the account's provider
    /// made them; a failure when it names several senders) is kept for its pictures, and a domain
    /// that passed is remembered (on disk) as one whose logo may be looked up.
    pub(crate) fn message_read(&mut self, key: &MessageKey, auth: &Authentication, from: &str, several_senders: bool) {
        if !self.choice.on {
            return;
        }
        let (domain, dmarc) = dmarc_of(auth, from);
        let dmarc = if several_senders { Dmarc::Failed } else { dmarc };
        if self.seen.len() >= MAX_SEEN {
            self.seen.clear();
        }
        self.seen.insert(key.clone(), dmarc);
        if matches!(dmarc, Dmarc::Passed)
            && let Some(org) = domain.and_then(|d| bimi::org_domain(&d))
        {
            self.record_pass(&org, crate::time::now());
        }
    }

    /// Mail from `org` (an organizational domain) passed DMARC: remembered, on disk when that is
    /// news.
    fn record_pass(&mut self, org: &str, now: i64) {
        if self.passes.record(org, now)
            && let Err(e) = self.passes.save(&passes_path(&self.dir))
        {
            log::warn!("the domains that passed DMARC could not be saved: {e}");
        }
    }

    /// The picture to draw for a sender, when there is one ready: `key` is the message's (its
    /// DMARC result, when it was read in this session), `listed` what its summary says of DMARC
    /// (used when it wasn't read), `junk` whether it is in a Junk folder.
    pub(crate) fn picture(&self, address: &str, key: Option<&MessageKey>, listed: Dmarc, junk: bool) -> Option<TextureId> {
        if !self.allowed_for(key, listed, junk) {
            return None;
        }
        let address = address.trim().to_ascii_lowercase();
        let now = crate::time::now();
        for (source, _) in self.sources(&address, true, now) {
            let slot = self.slots.get(&source);
            if let Some(s) = slot {
                s.mark_shown(now);
            }
            match slot {
                Some(s) if s.texture.is_some() => return s.texture.as_ref().map(TextureHandle::id),
                // Found to have none: the next source.
                Some(s) if s.done => {}
                // Not looked up yet: the initials meanwhile, rather than the next source's
                // picture for a moment.
                _ => return None,
            }
        }
        None
    }

    /// The picture of a sender shown is wanted: its sources looked up in order, each when it
    /// hasn't been (or is due again), until one has a picture or is under way.
    pub(crate) fn want(&mut self, address: &str, key: Option<&MessageKey>, listed: Dmarc, junk: bool) {
        if !self.allowed_for(key, listed, junk) {
            return;
        }
        let now = crate::time::now();
        let address = address.trim().to_ascii_lowercase();
        // A pass the message list saw counts as one the reading pane saw.
        let read = key.is_some_and(|k| self.seen.contains_key(k));
        if !read && let Some(org) = bimi::org_of(&address) {
            self.record_pass(&org, now);
        }
        for (source, tag) in self.sources(&address, true, now) {
            let has_none = self.slots.get(&source).is_some_and(|s| s.done && s.texture.is_none());
            if self.due(&source, now) {
                let job = self.job_for(source.clone(), tag);
                self.start(source, job);
            }
            if !has_none {
                return;
            }
        }
    }

    /// The picture of a person the people search shows (a recipient typed, a guest), when there is
    /// one ready: as for a sender, the internet's pictures only for an organization whose mail
    /// passed DMARC (no message to read it from here), and only those already found (a sender's,
    /// in this session or kept on disk): nothing is asked of the internet while the user types. A
    /// picture of the internet not found yet is passed over rather than waited for.
    pub(crate) fn person_picture(&self, address: &str) -> Option<TextureId> {
        if !self.choice.on {
            return None;
        }
        let address = address.trim().to_ascii_lowercase();
        let now = crate::time::now();
        for (source, _) in self.sources(&address, self.person_internet(&address, now), now) {
            let slot = self.slots.get(&source);
            if let Some(s) = slot {
                s.mark_shown(now);
            }
            match slot {
                Some(s) if s.texture.is_some() => return s.texture.as_ref().map(TextureHandle::id),
                Some(s) if s.done => {}
                // From the internet and not found yet: none, for a person typed.
                _ if from_internet(&source) => {}
                _ => return None,
            }
        }
        None
    }

    /// The picture of a person the people search shows is wanted: the photos of the user's
    /// contacts looked up as for a sender ([`Senders::person_picture`]), but the internet's
    /// pictures (Gravatar, a logo, a website's icon) only read from the disk, kept from a sender's
    /// lookup: no DNS question, no request goes out while the user types a recipient or a guest.
    pub(crate) fn want_person(&mut self, address: &str) {
        if !self.choice.on {
            return;
        }
        let now = crate::time::now();
        let address = address.trim().to_ascii_lowercase();
        let internet = self.person_internet(&address, now);
        for (source, tag) in self.sources(&address, internet, now) {
            if from_internet(&source) {
                if !self.slots.contains_key(&source) {
                    let path = self.path_of(&source);
                    self.start(source.clone(), Job::Kept { key: source.clone(), path, tag });
                }
                if self.slots.get(&source).is_none_or(|s| s.texture.is_none()) {
                    continue;
                }
                return;
            }
            let has_none = self.slots.get(&source).is_some_and(|s| s.done && s.texture.is_none());
            if self.due(&source, now) {
                let job = self.job_for(source.clone(), tag);
                self.start(source, job);
            }
            if !has_none {
                return;
            }
        }
    }

    /// Whether the internet's pictures may be shown for a person of the people search: mail from
    /// that address's organization passed DMARC (as the message list and the reading pane saw it).
    fn person_internet(&self, address: &str, now: i64) -> bool {
        bimi::org_of(address).is_some_and(|org| self.passes.passed(&org, now))
    }

    /// Where a sender's picture may come from, in order, each with its tag, as eM Client looks
    /// (the user's choice of 2026-12-08): the photos of the user's own contacts and of the
    /// organization's directory; then, when `internet`, the Gravatar picture, the domain's BIMI
    /// logo (a domain that passed DMARC) and the website's icon (not a public mail service's),
    /// those that are on; last, the photos of Gmail's "Other contacts" (people the user wrote to,
    /// which eM Client doesn't read): a company's logo goes before them. The logo and the icon are
    /// the organizational domain's (from the Public Suffix List), never the From address's own
    /// name; a From domain that is a public suffix gets nothing from the internet.
    fn sources(&self, address: &str, internet: bool, now: i64) -> Vec<(Key, String)> {
        let contacts = self.contacts.get(address).map(Vec::as_slice).unwrap_or_default();
        let contact = |k: &&Known| match k.origin {
            ContactOrigin::Own | ContactOrigin::Other => self.choice.contacts,
            ContactOrigin::Directory => self.choice.directory,
        };
        let mut out: Vec<(Key, String)> = contacts
            .iter()
            .filter(|k| k.origin != ContactOrigin::Other)
            .filter(&contact)
            .map(|k| (Key::Contact(k.account, k.id.clone()), k.tag.clone()))
            .collect();
        if internet && let Some(org) = bimi::org_of(address) {
            if self.choice.gravatar {
                out.push((Key::Gravatar(address.to_owned()), address.to_owned()));
            }
            if self.choice.bimi && self.passes.passed(&org, now) {
                out.push((Key::Domain(org.clone()), String::new()));
            }
            if self.choice.website && !public_mail(&org) {
                let elsewhere = self.choice.website_elsewhere;
                let tag = if elsewhere { SITE_LOOKUP_ELSEWHERE } else { SITE_LOOKUP };
                out.push((Key::Site(org, elsewhere), tag.to_owned()));
            }
        }
        out.extend(contacts.iter().filter(|k| k.origin == ContactOrigin::Other).filter(&contact).map(|k| (Key::Contact(k.account, k.id.clone()), k.tag.clone())));
        out
    }

    /// Where a source's picture is kept on disk.
    fn path_of(&self, key: &Key) -> PathBuf {
        match key {
            Key::Contact(account, id) => cache::photo_path(&self.dir, account.0, id),
            Key::Domain(domain) => cache::logo_path(&self.dir, domain),
            Key::Gravatar(address) => cache::gravatar_path(&self.dir, address),
            Key::Site(domain, _) => cache::site_path(&self.dir, domain),
        }
    }

    /// The lookup of a source, with its tag.
    fn job_for(&self, key: Key, tag: String) -> Job {
        let path = self.path_of(&key);
        if matches!(key, Key::Contact(..)) {
            Job::Cached { key, path, tag }
        } else {
            Job::Web { key, path, within: self.dir.clone(), tag }
        }
    }

    /// Whether a picture may be shown for a message ([`allowed`], with its DMARC result read in
    /// this session, else the one its summary has); never when sender pictures are off.
    fn allowed_for(&self, key: Option<&MessageKey>, listed: Dmarc, junk: bool) -> bool {
        let dmarc = key.and_then(|k| self.seen.get(k)).copied().unwrap_or(listed);
        self.choice.on && allowed(dmarc, junk)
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
        if !self.purged {
            self.purged = true;
            let dir = self.dir.clone();
            let purging = std::thread::Builder::new().name("mailalm-sender-purge".to_owned()).spawn(move || {
                let deleted = cache::purge(&dir, crate::time::now());
                if deleted > 0 {
                    log::info!("{deleted} sender pictures no longer shown were deleted");
                }
            });
            if let Err(e) = purging {
                log::warn!("the sender pictures no longer shown could not be deleted: {e}");
            }
        }
        while let Ok((epoch, lane, key, got)) = self.rx.try_recv() {
            self.running[lane.index()] = self.running[lane.index()].saturating_sub(1);
            // Off, or started before every picture was forgotten: dropped.
            if !self.choice.on || epoch != self.epoch {
                continue;
            }
            match got {
                Got::Picture(pixels, again_at) => {
                    self.next_texture += 1;
                    let image = ColorImage::from_rgba_unmultiplied([SIDE as usize, SIDE as usize], &pixels);
                    let texture = ctx.load_texture(format!("mailalm-sender-{}", self.next_texture), image, TextureOptions::LINEAR);
                    self.slots.insert(key, Slot::found(Some(texture), again_at, crate::time::now()));
                }
                Got::Nothing(again_at) => {
                    self.slots.insert(key, Slot::found(None, again_at, crate::time::now()));
                }
                Got::Ask => {
                    if let Key::Contact(account, id) = &key
                        && let Some(k) = self.contacts.values().flatten().find(|k| k.account == *account && k.id == *id)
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
        // The first job of each lane with room: a contact's photo isn't held up behind websites.
        while self.choice.on {
            let running = self.running;
            let Some(i) = self.jobs.iter().position(|j| running[j.lane().index()] < j.lane().most()) else { break };
            let Some(job) = self.jobs.remove(i) else { break };
            let lane = job.lane();
            let key = job.key().clone();
            // Its source turned off since it was queued: dropped.
            if !self.source_on(&key) {
                self.free(&key);
                continue;
            }
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            let mine = key.clone();
            let epoch = self.epoch;
            let gate = self.gate.clone();
            let spawned = std::thread::Builder::new().name("mailalm-sender-picture".to_owned()).spawn(move || {
                let now = crate::time::now();
                // A lookup that panics ends as one that found nothing: its slot is freed.
                let (key, got) = std::panic::catch_unwind(move || run(job, now, &gate, epoch)).unwrap_or((mine, Got::Nothing(now + cache::KEEP)));
                let _ = tx.send((epoch, lane, key, got));
                ctx.request_repaint();
            });
            match spawned {
                Ok(_) => self.running[lane.index()] += 1,
                Err(e) => {
                    log::warn!("a sender picture could not be looked up: {e}");
                    let slot = self.slots.entry(key).or_default();
                    slot.busy = false;
                    slot.done = true;
                    slot.again_at = crate::time::now() + cache::RETRY;
                    slot.mark_shown(crate::time::now());
                }
            }
        }
        let now = crate::time::now();
        if now >= self.next_forget {
            self.next_forget = now + FORGET_EVERY;
            self.forget_unseen(now);
        }
        if !self.choice.on {
            return Vec::new();
        }
        std::mem::take(&mut self.asks)
    }

    /// The slots of the session and, among them, the pictures found (textures): for the log.
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.slots.len(), self.slots.values().filter(|s| s.texture.is_some()).count())
    }

    /// The pictures not drawn for [`FORGET_AFTER`] let go, their textures freed (a lookup under
    /// way keeps its slot). Drawn again, each is looked up again, from the disk first.
    fn forget_unseen(&mut self, now: i64) {
        self.slots.retain(|_, s| s.busy || now.saturating_sub(s.shown.load(Ordering::Relaxed)) < FORGET_AFTER);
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
        if !self.choice.on {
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
        self.jobs.retain(|j| !matches!(j.key(), Key::Contact(a, _) if *a == id));
        for list in self.contacts.values_mut() {
            list.retain(|k| k.account != id);
        }
        self.contacts.retain(|_, list| !list.is_empty());
        self.generation = None;
        self.seen.retain(|k, _| k.account != id);
    }

    /// "Forget all pictures": every picture kept on disk deleted (the domains' logos, the
    /// Gravatar pictures, the websites' icons, each account's contacts' photos) and the session's
    /// forgotten; what a lookup under way brings is dropped. Each is looked for again when it is
    /// next shown. The domains that passed DMARC stay (they are not pictures).
    pub(crate) fn forget_all(&mut self) -> std::io::Result<()> {
        // First: a lookup under way writes nothing after this (one writing now has finished).
        self.epoch = self.gate.close();
        self.slots.clear();
        self.jobs.clear();
        self.asked.clear();
        self.asks.clear();
        self.kept = None;
        let mut first: Option<std::io::Error> = None;
        for dir in cache::picture_dirs(&self.dir) {
            if let Err(e) = std::fs::remove_dir_all(&dir)
                && e.kind() != std::io::ErrorKind::NotFound
                && first.is_none()
            {
                first = Some(e);
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// The pictures kept on disk and their size, counted again at most every [`KEPT_EVERY`].
    pub(crate) fn kept(&mut self) -> Kept {
        match self.kept {
            Some((k, at)) if at.elapsed() < KEPT_EVERY => k,
            _ => {
                let k = cache::kept(&self.dir);
                self.kept = Some((k, Instant::now()));
                k
            }
        }
    }
}

/// Whether a source's picture comes from the internet (Gravatar, a logo, a website's icon) rather
/// than the user's accounts.
fn from_internet(key: &Key) -> bool {
    !matches!(key, Key::Contact(..))
}

/// The file of the domains that passed DMARC.
fn passes_path(dir: &std::path::Path) -> PathBuf {
    dir.join("senders").join("dmarc.json")
}

/// The contacts with a photo to ask for, by address: Outlook's (each may have one), Gmail's with
/// the address of their own photo. For each address, the user's own contacts first, then the
/// other contacts, then the directory's people, at most [`MAX_CANDIDATES`].
fn contacts_by_address(pim: &Pim, accounts: &[Account]) -> HashMap<String, Vec<Known>> {
    let mut out: HashMap<String, Vec<Known>> = HashMap::new();
    for origin in [ContactOrigin::Own, ContactOrigin::Other, ContactOrigin::Directory] {
        for (account, data) in &pim.data {
            let provider = accounts.iter().find(|a| a.id == *account).map(|a| &a.provider);
            for c in data.contacts.iter().filter(|c| c.origin == origin) {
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
                    if !address.contains('@') {
                        continue;
                    }
                    let list = out.entry(address).or_default();
                    if list.len() < MAX_CANDIDATES && !list.iter().any(|k| k.account == *account && k.id == c.remote.id) {
                        list.push(Known { account: *account, id: c.remote.id.clone(), tag: tag.clone(), origin });
                    }
                }
            }
        }
    }
    out
}

/// A lookup, on its thread: what it finds is written to the cache only while the session's
/// count is still `epoch` ([`Gate`]).
fn run(job: Job, now: i64, gate: &Gate, epoch: u64) -> (Key, Got) {
    match job {
        Job::Cached { key, path, tag } => {
            let got = match cache::read(&path) {
                Some(e) if e.tag == tag && cache::fresh(&e, now) => from_entry(e),
                _ => Got::Ask,
            };
            (key, got)
        }
        Job::Photo { key, path, within, tag, result } => {
            let (kind, pixels) = match result {
                Ok(Some(bytes)) => picture_or_none(photo_pixels(&bytes)),
                Ok(None) => (Kind::None, Vec::new()),
                Err(_) => (Kind::Failed, Vec::new()),
            };
            let old = cache::read(&path);
            (key, keep(&path, &within, settled(old, Entry { kind, at: now, tag, pixels, tries: 0 }, now), gate, epoch))
        }
        Job::Kept { key, path, tag } => {
            let got = match cache::read(&path) {
                Some(e) if e.tag == tag && cache::fresh(&e, now) => from_entry(e),
                _ => Got::Nothing(now),
            };
            (key, got)
        }
        Job::Web { key, path, within, tag } => {
            let old = cache::read(&path).filter(|e| e.tag == tag);
            if let Some(e) = old.clone().filter(|e| cache::fresh(e, now)) {
                return (key, from_entry(e));
            }
            let (kind, pixels) = match &key {
                Key::Domain(domain) => look_up_logo(domain, Instant::now().checked_add(NAME_TIME).unwrap_or_else(Instant::now)),
                Key::Gravatar(address) => look_up_gravatar(address),
                Key::Site(domain, elsewhere) => look_up_site(domain, *elsewhere),
                Key::Contact(..) => (Kind::None, Vec::new()),
            };
            (key, keep(&path, &within, settled(old, Entry { kind, at: now, tag, pixels, tries: 0 }, now), gate, epoch))
        }
    }
}

/// What is kept after a lookup: what it found, the failures in a row back to none when it found
/// a picture or that there is none. When it failed, one failure more ([`cache::retry_after`]:
/// tried again after 10 minutes, then an hour, then a day); and the picture found before (for
/// the same tag) rather than nothing, kept until then.
pub(crate) fn settled(old: Option<Entry>, new: Entry, now: i64) -> Entry {
    if new.kind != Kind::Failed {
        return Entry { tries: 0, ..new };
    }
    let old = old.filter(|o| o.tag == new.tag);
    let tries = old.as_ref().map_or(0, |o| o.tries).saturating_add(1);
    match old {
        Some(o) if o.kind == Kind::Picture => Entry { at: now - cache::KEEP + cache::retry_after(tries), tries, ..o },
        _ => Entry { tries, ..new },
    }
}

/// What an entry gives: its picture or none, and when to look again.
fn from_entry(e: Entry) -> Got {
    let again_at = e.at + cache::lasts(e.kind, e.tries);
    match e.kind {
        Kind::Picture => Got::Picture(e.pixels, again_at),
        Kind::None | Kind::Failed => Got::Nothing(again_at),
    }
}

/// An entry kept on disk, while the session's count is still `epoch` (a failure to write is
/// only logged), and what it gives.
fn keep(path: &std::path::Path, within: &std::path::Path, e: Entry, gate: &Gate, epoch: u64) -> Got {
    let mut written = Ok(());
    gate.write_if(epoch, || written = cache::write(path, within, &e));
    if let Err(err) = written {
        log::warn!("a sender picture could not be kept: {err}");
    }
    from_entry(e)
}

/// A picture's pixels as an entry's kind: a picture, or none (what came is not one MailALM takes).
fn picture_or_none(pixels: Option<Vec<u8>>) -> (Kind, Vec<u8>) {
    match pixels {
        Some(p) => (Kind::Picture, p),
        None => (Kind::None, Vec::new()),
    }
}

/// An organization's logo (`org`: its organizational domain): its records read, its SVG
/// fetched, read and drawn. A DNS or network failure is tried again sooner; a logo MailALM won't
/// take counts as none; past `until` (the DNS slow to answer), the logo isn't fetched: failed.
fn look_up_logo(org: &str, until: Instant) -> (Kind, Vec<u8>) {
    let mut txt = |name: &str| mailalm_net::dns::txt_records(name).map_err(|e| e.to_string());
    match bimi::find_logo(org, &mut txt) {
        Err(_) => (Kind::Failed, Vec::new()),
        Ok(None) => (Kind::None, Vec::new()),
        Ok(Some(_)) if Instant::now() >= until => (Kind::Failed, Vec::new()),
        Ok(Some(url)) => match mailalm_net::fetch_bimi_logo(&url) {
            Ok(svg) => picture_or_none(logo_pixels(&svg)),
            Err(NetError::Invalid(_) | NetError::TooLarge(_)) => (Kind::None, Vec::new()),
            Err(_) => (Kind::Failed, Vec::new()),
        },
    }
}

/// An address's Gravatar picture (Gravatar is told its SHA-256): none when it has none, or sends
/// what MailALM won't take; a network or server failure is tried again sooner.
fn look_up_gravatar(address: &str) -> (Kind, Vec<u8>) {
    match mailalm_net::fetch_gravatar(address) {
        Ok(Some(bytes)) => picture_or_none(photo_pixels(&bytes)),
        Ok(None) | Err(NetError::Invalid(_) | NetError::TooLarge(_)) => (Kind::None, Vec::new()),
        Err(_) => (Kind::Failed, Vec::new()),
    }
}

/// A website's icon, on the site itself, then on its `www.` name: [`SITE_ICONS`] asked in turn,
/// then the icons its home page declares on the same site ([`site::declared_icons`]), then, with
/// `elsewhere` (the user's switch, off at a new install: the user's choice of 2026-12-10), those
/// it declares on another domain (a CDN), asked of that host with no redirect at all
/// ([`mailalm_net::fetch_icon_elsewhere`]); the first that is a picture MailALM takes
/// ([`icon_pixels`]: one of a single colour is passed over) is kept. Each name within its own
/// [`NAME_TIME`], the icons its page declares elsewhere included.
fn look_up_site(domain: &str, elsewhere: bool) -> (Kind, Vec<u8>) {
    site_icon(
        domain,
        NAME_TIME,
        elsewhere,
        |host: &str, path: &str, off_site: bool| {
            if off_site { mailalm_net::fetch_icon_elsewhere(host, path) } else { mailalm_net::fetch_site_icon_on(domain, host, path) }
        },
        |host: &str| mailalm_net::fetch_site_page(domain, host),
    )
}

/// [`look_up_site`], asking `icon(host, path, elsewhere)` for an icon (`elsewhere`: one the home
/// page declares on another domain) and `page(host)` for a home page. The icons a page declares
/// on another domain are asked only with `elsewhere`, after every icon on the site that page
/// declares, each once in a lookup (both the site's and its `www.` name's pages may name it).
/// Each name (the site, then its `www.` name) has `time` from its first request, the icons its
/// page declares elsewhere included: no request starts after that (one under way ends within
/// its own time), and the next name is asked. None when every candidate answered without a
/// picture MailALM takes; failed (tried again sooner) when neither name answered, or when a name
/// ran out of its time before a picture came (not everything was asked: nothing found isn't a
/// none).
fn site_icon(
    domain: &str,
    time: Duration,
    elsewhere: bool,
    mut icon: impl FnMut(&str, &str, bool) -> Result<Option<Vec<u8>>, NetError>,
    mut page: impl FnMut(&str) -> Result<Option<Vec<u8>>, NetError>,
) -> (Kind, Vec<u8>) {
    let mut answered = false;
    // A name ran out of its time: some candidate wasn't asked.
    let mut cut = false;
    // The icons elsewhere asked already (host, path): the site's and its `www.` name's home
    // pages often name the same one.
    let mut asked_elsewhere: Vec<(String, String)> = Vec::new();
    // What one answer says: a picture, or whether the site answered at all.
    let mut take = |got: Result<Option<Vec<u8>>, NetError>| -> Option<Vec<u8>> {
        match got {
            Ok(Some(bytes)) => {
                answered = true;
                icon_pixels(&bytes)
            }
            Ok(None) | Err(NetError::Invalid(_) | NetError::TooLarge(_)) => {
                answered = true;
                None
            }
            Err(_) => None,
        }
    };
    'names: for host in [domain.to_owned(), format!("www.{domain}")] {
        let until = Instant::now().checked_add(time).unwrap_or_else(Instant::now);
        let late = || Instant::now() >= until;
        for path in SITE_ICONS {
            if late() {
                cut = true;
                continue 'names;
            }
            if let Some(p) = take(icon(host.as_str(), path, false)) {
                return (Kind::Picture, p);
            }
        }
        if late() {
            cut = true;
            continue;
        }
        let home = match page(host.as_str()) {
            Ok(Some(home)) => {
                let _ = take(Ok(None));
                home
            }
            other => {
                let _ = take(other.map(|_| None));
                continue;
            }
        };
        // Those on the site first, then those elsewhere (`declared_icons` gives them so), these
        // only when the user allows them.
        for declared in site::declared_icons(&home, domain, &host).into_iter().filter(|d| elsewhere || !d.elsewhere) {
            if late() {
                cut = true;
                continue 'names;
            }
            if declared.elsewhere {
                let place = (declared.host.clone(), declared.path.clone());
                if asked_elsewhere.contains(&place) {
                    continue;
                }
                asked_elsewhere.push(place);
            }
            if let Some(p) = take(icon(declared.host.as_str(), declared.path.as_str(), declared.elsewhere)) {
                return (Kind::Picture, p);
            }
        }
    }
    if answered && !cut { (Kind::None, Vec::new()) } else { (Kind::Failed, Vec::new()) }
}

/// An SVG read and drawn on [`SIDE`] pixels, transparent where it draws nothing (not cut yet).
fn drawn_svg(svg: &[u8]) -> Option<Vec<u8>> {
    let logo = crate::svg::parse(svg).ok()?;
    let drawn = crate::svg::render(&logo, SIDE)?;
    (drawn.len() == (SIDE * SIDE * 4) as usize).then_some(drawn)
}

/// A BIMI logo's pixels: the SVG read and drawn on [`SIDE`] pixels, transparent where it draws
/// nothing, cut to a disc. A logo of one colour is kept (BIMI's own checks stand behind it).
pub(crate) fn logo_pixels(svg: &[u8]) -> Option<Vec<u8>> {
    drawn_svg(svg).map(disc)
}

/// `picture` scaled to `w` × `h` pixels, RGBA with straight alpha. A picture with transparency
/// is scaled in premultiplied alpha (what the `image` crate's resizing assumes): the colour its
/// transparent pixels happen to hold (often black) doesn't bleed into the edges it shows.
fn scaled(picture: &image::DynamicImage, w: u32, h: u32) -> image::RgbaImage {
    use image::imageops::{FilterType, resize};
    if !picture.color().has_alpha() {
        return picture.resize_exact(w, h, FilterType::Triangle).to_rgba8();
    }
    let mut rgba = picture.to_rgba8();
    for px in rgba.pixels_mut() {
        let a = u16::from(px.0[3]);
        for c in &mut px.0[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    let mut out = resize(&rgba, w, h, FilterType::Triangle);
    for px in out.pixels_mut() {
        let a = u16::from(px.0[3]);
        for c in &mut px.0[..3] {
            *c = if a == 0 { 0 } else { ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8 };
        }
    }
    out
}

/// A picture of one of `formats`, by its content, decoded with limits: at most
/// [`MAX_PHOTO_BYTES`], [`MAX_PHOTO_SIDE`] pixels a side. `None` for anything else.
fn decoded(bytes: &[u8], formats: &[image::ImageFormat]) -> Option<image::DynamicImage> {
    if bytes.len() > MAX_PHOTO_BYTES {
        return None;
    }
    let format = image::guess_format(bytes).ok().filter(|f| formats.contains(f))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PHOTO_SIDE);
    limits.max_image_height = Some(MAX_PHOTO_SIDE);
    limits.max_alloc = Some(u64::from(MAX_PHOTO_SIDE) * u64::from(MAX_PHOTO_SIDE) * 4 + (16 << 20));
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let picture = reader.decode().ok()?;
    (picture.width() > 0 && picture.height() > 0).then_some(picture)
}

/// A contact's photo's (or a Gravatar picture's) pixels: a PNG, JPEG or GIF by its content,
/// decoded with limits, its middle square scaled to [`SIDE`] pixels (its transparency kept), cut
/// to a disc.
pub(crate) fn photo_pixels(bytes: &[u8]) -> Option<Vec<u8>> {
    let decoded = decoded(bytes, &[image::ImageFormat::Png, image::ImageFormat::Jpeg, image::ImageFormat::Gif])?;
    let (w, h) = (decoded.width(), decoded.height());
    let s = w.min(h);
    let square = decoded.crop_imm((w - s) / 2, (h - s) / 2, s, s);
    let pixels = scaled(&square, SIDE, SIDE).into_raw();
    (pixels.len() == (SIDE * SIDE * 4) as usize).then(|| disc(pixels))
}

/// A website icon's pixels: a PNG, JPEG, GIF or ICO (its largest picture) by its content,
/// decoded with limits, on a transparent background, cut to a disc; else an SVG (some sites serve
/// one under any name or type: a maker's `/favicon` says `image/x-icon`), read and drawn as a BIMI logo
/// ([`logo_pixels`]: MailALM's own capped reader, no script, nothing external), filling the disc.
/// A raster one of [`SIDE`] pixels or more (an `apple-touch-icon`, made to fill a rounded square) fills the disc, its middle square scaled
/// down; a smaller one (a `favicon.ico`, often 16 or 32 pixels) is drawn at most twice its size,
/// in the middle, within [`INNER`] pixels (the square the disc holds whole), rather than blown up
/// into a blur. Smaller than [`MIN_ICON`] pixels: none. Of a single colour in its disc
/// ([`plain`], judged on what is shown of it: a white square, a 32-pixel favicon of one colour,
/// a square of one colour with its corners rounded): none, so that the next candidate is tried
/// (the user's choice of 2026-12-09; a Gravatar picture, a contact's photo and a BIMI logo are
/// never judged so). A square of one colour with its mark cut out (transparent) is a picture.
pub(crate) fn icon_pixels(bytes: &[u8]) -> Option<Vec<u8>> {
    let formats = [image::ImageFormat::Png, image::ImageFormat::Jpeg, image::ImageFormat::Gif, image::ImageFormat::Ico];
    let Some(icon) = decoded(bytes, &formats) else {
        return drawn_svg(bytes).filter(|drawn| !plain(drawn, SIDE, SIDE)).map(disc);
    };
    let (w, h) = (icon.width(), icon.height());
    if w.min(h) < MIN_ICON {
        return None;
    }
    // What is shown of it, and where.
    let (shown, x, y) = if w.min(h) >= SIDE {
        let s = w.min(h);
        (scaled(&icon.crop_imm((w - s) / 2, (h - s) / 2, s, s), SIDE, SIDE), 0, 0)
    } else {
        let long = w.max(h);
        let target = (long * 2).min(INNER);
        let (nw, nh) = ((w * target / long).max(1), (h * target / long).max(1));
        (scaled(&icon, nw, nh), i64::from((SIDE - nw) / 2), i64::from((SIDE - nh) / 2))
    };
    if plain(shown.as_raw(), shown.width(), shown.height()) {
        return None;
    }
    // Transparent around it, and where it is transparent itself: the line behind shows.
    let mut canvas = image::RgbaImage::new(SIDE, SIDE);
    image::imageops::replace(&mut canvas, &shown, x, y);
    let pixels = canvas.into_raw();
    (pixels.len() == (SIDE * SIDE * 4) as usize).then(|| disc(pixels))
}

/// Whether an icon (`rgba`: its pixels as shown, `width` × `height`, before the disc, RGBA with
/// straight alpha) is a plain square rather than a picture, judged on what its disc shows: the
/// pixels inside the disc inscribed in its own rectangle (the ellipse, for one that isn't
/// square), a pixel's width within its edge, so that the smoothed edge of a round icon isn't
/// taken for a mark. Plain when nothing solid is in it (no pixel at least half opaque), or when at
/// least [`PLAIN_SHARE`] % of those pixels are solid and within [`PLAIN_NEAR`] of its main colour
/// (the most common one among its solid pixels, by 16 levels a channel, then those pixels'
/// mean). A transparent pixel inside the disc counts as a mark: a square of one colour with its
/// mark cut out (a swoosh, a letter: the line behind shows through) is a picture, as is a shape
/// of one colour on transparency (a monochrome logo, a letter) or a square with a mark of another
/// colour on it. The corners left transparent by a rounded square lie outside the disc: a
/// rounded square of one colour is plain, as a whole one is.
pub(crate) fn plain(rgba: &[u8], width: u32, height: u32) -> bool {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 {
        return true;
    }
    let solid = |p: &[u8]| p[3] >= 128;
    let bin = |p: &[u8]| (usize::from(p[0] >> 4) << 8) | (usize::from(p[1] >> 4) << 4) | usize::from(p[2] >> 4);
    // The ellipse inscribed in the rectangle, a pixel within its edge; a pixel is in it when its
    // centre is.
    let (cx, cy) = (width as f32 / 2.0, height as f32 / 2.0);
    let (rx, ry) = ((cx - 1.0).max(0.5), (cy - 1.0).max(0.5));
    let inside = |i: usize| {
        let (x, y) = (((i % w) as f32 + 0.5 - cx) / rx, ((i / w) as f32 + 0.5 - cy) / ry);
        x * x + y * y <= 1.0
    };
    let shown: Vec<&[u8]> = rgba.chunks_exact(4).take(w * h).enumerate().filter(|(i, _)| inside(*i)).map(|(_, p)| p).collect();
    let mut bins = vec![0usize; 1 << 12];
    let mut solids = 0usize;
    for p in shown.iter().copied().filter(|p| solid(p)) {
        bins[bin(p)] += 1;
        solids += 1;
    }
    if solids == 0 {
        return true;
    }
    let main = bins.iter().enumerate().max_by_key(|(_, n)| **n).map_or(0, |(i, _)| i);
    let (mut sum, mut n) = ([0usize; 3], 0usize);
    for p in shown.iter().copied().filter(|p| solid(p) && bin(p) == main) {
        for (s, c) in sum.iter_mut().zip(p) {
            *s += usize::from(*c);
        }
        n += 1;
    }
    let mean = sum.map(|s| (s / n.max(1)) as u8);
    let near = shown.iter().copied().filter(|p| solid(p) && p.iter().zip(mean).all(|(c, m)| c.abs_diff(m) <= PLAIN_NEAR)).count();
    near * 100 >= shown.len() * PLAIN_SHARE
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
