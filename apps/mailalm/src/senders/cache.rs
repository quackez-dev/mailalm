//! What the sender pictures keep on disk, in the cache folder:
//!
//! - each picture found (or that there is none, or that the lookup failed), with its date:
//!   `senders/logos/d-<domain>.pic` for an organization's logo, `senders/gravatar/<hash>.pic` for
//!   an address's Gravatar picture, `senders/sites/d-<domain>.pic` for a website's icon (both by
//!   organizational domain), `<account>/photos/<hash>.pic` for a contact's photo (removed with
//!   the account's cache). A picture is looked for again after [`KEEP`]; a failure sooner,
//!   later each time it fails again ([`retry_after`]: 10 minutes, an hour, then [`RETRY`]), the
//!   failures in a row kept with the entry; an entry not looked up again for [`PURGE_AFTER`] is
//!   deleted ([`purge`]), and so is one of an older version (`MAGIC`);
//! - the organizational domains whose mail passed DMARC, with the last date
//!   (`senders/dmarc.json`): only they are ever looked up. Forgotten after [`KEEP_PASS`] without
//!   a message passing again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::SIDE;

/// A picture, or that there is none, is kept 7 days.
pub(crate) const KEEP: i64 = 7 * 86_400;
/// The longest a failed lookup waits before it is tried again: a day ([`retry_after`]).
pub(crate) const RETRY: i64 = 86_400;
/// A lookup that failed once is tried again after 10 minutes (a first sync sharing the network
/// with several lookups can make one fail), twice after an hour, more after [`RETRY`].
const RETRY_FIRST: i64 = 10 * 60;
/// A lookup that failed twice in a row is tried again after an hour.
const RETRY_SECOND: i64 = 3_600;
/// An entry not looked up again for 30 days is deleted: its sender is no longer shown.
pub(crate) const PURGE_AFTER: i64 = 30 * 86_400;
/// A domain that passed DMARC is remembered 180 days.
pub(crate) const KEEP_PASS: i64 = 180 * 86_400;
/// The most domains remembered (the oldest go first).
const MAX_PASSES: usize = 5_000;
/// A date this far ahead means the clock was changed: the entry is stale.
const SKEW: i64 = 3_600;
/// The longest tag kept (a contact's version).
const MAX_TAG: usize = 512;
/// The first bytes of an entry, its format's version with them. `MALMPIC1` held pictures drawn
/// over white (a logo's or an icon's transparency filled): its entries are not read (looked up
/// again once, then written over) and [`purge`] deletes those left. `MALMPIC3` added the
/// failures in a row (one byte after the kind).
const MAGIC: &[u8; 8] = b"MALMPIC3";
/// The version before, without the failures in a row: still read (its pictures are good), a
/// failure as one failure, anything else as none ([`decode`]); written over at its next lookup.
const MAGIC_V2: &[u8; 8] = b"MALMPIC2";

/// What a lookup found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Picture,
    /// There is no picture.
    None,
    /// The lookup failed (no network, a server's error): tried again sooner.
    Failed,
}

/// How long a lookup that has now failed `tries` times in a row waits before it is tried again:
/// 10 minutes after the first failure, an hour after the second, then [`RETRY`] (a day).
pub(crate) fn retry_after(tries: u8) -> i64 {
    match tries {
        0 | 1 => RETRY_FIRST,
        2 => RETRY_SECOND,
        _ => RETRY,
    }
}

/// How long what an entry says holds: a picture, or that there is none, [`KEEP`]; a failure,
/// by the failures in a row ([`retry_after`]).
pub(crate) fn lasts(kind: Kind, tries: u8) -> i64 {
    match kind {
        Kind::Failed => retry_after(tries),
        Kind::Picture | Kind::None => KEEP,
    }
}

/// Whether what an entry says still holds at `now`.
pub(crate) fn fresh(e: &Entry, now: i64) -> bool {
    e.at <= now + SKEW && now - e.at < lasts(e.kind, e.tries)
}

/// One picture's entry: what was found and when, the tag it was found for (a contact's version:
/// another means the contact changed), the pixels ([`SIDE`]², RGBA) of a picture, and how many
/// lookups in a row have failed (0 after one that found a picture or that there is none; a
/// picture found before and kept through failed refreshes counts them too).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) kind: Kind,
    pub(crate) at: i64,
    pub(crate) tag: String,
    pub(crate) pixels: Vec<u8>,
    pub(crate) tries: u8,
}

const PIXELS: usize = (SIDE * SIDE * 4) as usize;

pub(crate) fn encode(e: &Entry) -> Vec<u8> {
    let tag = e.tag.as_bytes().get(..e.tag.len().min(MAX_TAG)).unwrap_or(&[]);
    let mut out = Vec::with_capacity(MAGIC.len() + 8 + 1 + 1 + 2 + tag.len() + PIXELS);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&e.at.to_le_bytes());
    out.push(match e.kind {
        Kind::Picture => 1,
        Kind::None => 2,
        Kind::Failed => 3,
    });
    out.push(e.tries);
    out.extend_from_slice(&(tag.len() as u16).to_le_bytes());
    out.extend_from_slice(tag);
    if e.kind == Kind::Picture {
        out.extend_from_slice(&e.pixels);
    }
    out
}

/// An entry read back; `None` when it is not one (another version, damaged, cut short). One of
/// the version before (`MALMPIC2`, without the failures in a row) is read too: a failure as one
/// failure, a picture or a none as no failure.
pub(crate) fn decode(bytes: &[u8]) -> Option<Entry> {
    let (rest, current) = match bytes.strip_prefix(MAGIC.as_slice()) {
        Some(rest) => (rest, true),
        None => (bytes.strip_prefix(MAGIC_V2.as_slice())?, false),
    };
    let at = i64::from_le_bytes(rest.get(..8)?.try_into().ok()?);
    let kind = match rest.get(8)? {
        1 => Kind::Picture,
        2 => Kind::None,
        3 => Kind::Failed,
        _ => return None,
    };
    let (tries, rest) = if current {
        (*rest.get(9)?, rest.get(10..)?)
    } else {
        (u8::from(kind == Kind::Failed), rest.get(9..)?)
    };
    let len = usize::from(u16::from_le_bytes(rest.get(..2)?.try_into().ok()?));
    if len > MAX_TAG {
        return None;
    }
    let tag = String::from_utf8(rest.get(2..2 + len)?.to_vec()).ok()?;
    let pixels = rest.get(2 + len..)?;
    let pixels = match kind {
        Kind::Picture if pixels.len() == PIXELS => pixels.to_vec(),
        Kind::None | Kind::Failed if pixels.is_empty() => Vec::new(),
        _ => return None,
    };
    Some(Entry { kind, at, tag, pixels, tries })
}

/// The entry of a file, when there is a good one.
pub(crate) fn read(path: &Path) -> Option<Entry> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > (MAGIC.len() + 12 + MAX_TAG + PIXELS) as u64 {
        return None;
    }
    decode(&std::fs::read(path).ok()?)
}

/// Writes an entry, its folder made when missing (but never `within`'s own folder: an
/// account's cache removed stays removed).
pub(crate) fn write(path: &Path, within: &Path, e: &Entry) -> std::io::Result<()> {
    if !within.is_dir() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "the cache folder is gone"));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    mailalm_store::write_atomic(path, &encode(e))
}

/// The file of a domain's logo.
pub(crate) fn logo_path(cache: &Path, domain: &str) -> PathBuf {
    // `d-`: a domain named as a Windows device (`con.com`) is still a file name.
    cache.join("senders").join("logos").join(format!("d-{domain}.pic"))
}

/// The file of a contact's photo, by the contact's id (hashed: an id may hold any character).
pub(crate) fn photo_path(cache: &Path, account: u32, contact_id: &str) -> PathBuf {
    cache.join(account.to_string()).join("photos").join(format!("{:016x}.pic", fnv(contact_id)))
}

/// The file of an address's Gravatar picture (hashed: the address isn't written in a file name).
pub(crate) fn gravatar_path(cache: &Path, address: &str) -> PathBuf {
    cache.join("senders").join("gravatar").join(format!("{:016x}.pic", fnv(address)))
}

/// The file of a website's icon, by its domain.
pub(crate) fn site_path(cache: &Path, domain: &str) -> PathBuf {
    cache.join("senders").join("sites").join(format!("d-{domain}.pic"))
}

/// The folders that hold pictures: the domains' logos, the Gravatar pictures, the websites'
/// icons, and each account's contacts' photos (an account's cache is a folder named by its
/// number).
pub(crate) fn picture_dirs(cache: &Path) -> Vec<PathBuf> {
    let senders = cache.join("senders");
    let mut out = vec![senders.join("logos"), senders.join("gravatar"), senders.join("sites")];
    if let Ok(entries) = std::fs::read_dir(cache) {
        for e in entries.flatten() {
            let name = e.file_name();
            let numbered = name.to_str().is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            if numbered && e.file_type().is_ok_and(|t| t.is_dir()) {
                out.push(e.path().join("photos"));
            }
        }
    }
    out
}

/// When an entry was written (its date, read from its first bytes); `None` when it is not one
/// (of this version or the one before).
fn written_at(path: &Path) -> Option<i64> {
    use std::io::Read;
    let mut head = [0u8; 16];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    let at = head.as_slice().strip_prefix(MAGIC.as_slice()).or_else(|| head.as_slice().strip_prefix(MAGIC_V2.as_slice()))?;
    Some(i64::from_le_bytes(at.try_into().ok()?))
}

/// Deletes the entries of the picture folders not looked up again for [`PURGE_AFTER`] (dated
/// ahead of `now`, the clock was changed: as old), or that aren't entries: what isn't shown
/// any more doesn't pile up (a sender's every name, a contact gone). How many were deleted.
pub(crate) fn purge(cache: &Path, now: i64) -> usize {
    let mut deleted = 0;
    for dir in picture_dirs(cache) {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            // Only entries: a file being written (`.pic.tmp`) is left alone.
            if path.extension().is_none_or(|x| x != "pic") || !e.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let current = written_at(&path).is_some_and(|at| at <= now + SKEW && now - at <= PURGE_AFTER);
            if !current && std::fs::remove_file(&path).is_ok() {
                deleted += 1;
            }
        }
    }
    deleted
}

/// The pictures kept on disk: how many, and their size in bytes (the entries that say there is
/// none count in neither).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) pictures: u64,
    pub(crate) bytes: u64,
}

/// The pictures kept in the cache folder's picture folders.
pub(crate) fn kept(cache: &Path) -> Kept {
    let mut k = Kept::default();
    for dir in picture_dirs(cache) {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_file() && meta.len() >= PIXELS as u64 {
                k.pictures += 1;
                k.bytes += meta.len();
            }
        }
    }
    k
}

/// FNV-1a, 64 bits.
fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// The domains whose mail passed DMARC, with the last time (seconds since 1970).
#[derive(Debug, Default)]
pub(crate) struct Passes {
    map: BTreeMap<String, i64>,
}

impl Passes {
    /// The domains kept in a file, those forgotten by `now` left out.
    pub(crate) fn load(path: &Path, now: i64) -> Passes {
        let read = std::fs::metadata(path)
            .ok()
            .filter(|m| m.len() <= 1 << 20)
            .and_then(|_| std::fs::read(path).ok())
            .and_then(|b| serde_json::from_slice::<BTreeMap<String, i64>>(&b).ok())
            .unwrap_or_default();
        let mut p = Passes { map: read.into_iter().filter(|(d, at)| mailalm_net::dns::name_ok(d) && *at <= now + SKEW && now - at < KEEP_PASS).collect() };
        p.trim();
        p
    }

    pub(crate) fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let bytes = serde_json::to_vec(&self.map).map_err(std::io::Error::other)?;
        mailalm_store::write_atomic(path, &bytes)
    }

    /// Whether mail from `domain` passed DMARC, recently enough.
    pub(crate) fn passed(&self, domain: &str, now: i64) -> bool {
        self.map.get(domain).is_some_and(|at| *at <= now + SKEW && now - at < KEEP_PASS)
    }

    /// Mail from `domain` passed DMARC at `now`: whether that is news worth saving (a new
    /// domain, or one last seen more than a day ago).
    pub(crate) fn record(&mut self, domain: &str, now: i64) -> bool {
        let news = self.map.get(domain).is_none_or(|at| now - at > RETRY || *at > now + SKEW);
        if news {
            self.map.insert(domain.to_owned(), now);
            self.trim();
        }
        news
    }

    /// At most [`MAX_PASSES`]: the oldest go.
    fn trim(&mut self) {
        if self.map.len() <= MAX_PASSES {
            return;
        }
        let mut dates: Vec<i64> = self.map.values().copied().collect();
        dates.sort_unstable();
        let cut = dates[self.map.len() - MAX_PASSES];
        self.map.retain(|_, at| *at >= cut);
        // Ties at the cut: any of them.
        while self.map.len() > MAX_PASSES {
            let Some(oldest) = self.map.iter().min_by_key(|(_, at)| **at).map(|(d, _)| d.clone()) else { break };
            self.map.remove(&oldest);
        }
    }
}
