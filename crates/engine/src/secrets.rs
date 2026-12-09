//! Account secrets, in the system's keychain only (PLAN.md, section 10.3): the Credential Manager on
//! Windows. Never in a file, never in a log line, never in an error message.
//!
//! - an IMAP account's password;
//! - an Outlook or Gmail account's refresh token (Microsoft or Google sign-in). Access tokens are
//!   never kept: they are fetched from the refresh token when needed and live in memory only.

use mailalm_model::AccountId;

const SERVICE: &str = "MailALM";

/// The Credential Manager holds at most 2,560 bytes per entry; a refresh token can be longer, so
/// it is kept in parts of this size.
const PART: usize = 2_000;
/// The most parts a token may take (16 KB: far more than Microsoft's tokens).
const MAX_PARTS: usize = 8;

fn entry_named(user: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, user).map_err(|e| format!("The system keychain cannot be used: {e}"))
}

fn entry(account: AccountId) -> Result<keyring::Entry, String> {
    entry_named(&format!("account-{}|imap", account.0))
}

/// The account's password. `Ok(None)` when none is kept.
pub fn password(account: AccountId) -> Result<Option<String>, String> {
    match entry(account)?.get_password() {
        Ok(p) => Ok(Some(p)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("The password could not be read from the system keychain: {e}")),
    }
}

pub fn set_password(account: AccountId, password: &str) -> Result<(), String> {
    entry(account)?.set_password(password).map_err(|e| format!("The password could not be kept in the system keychain: {e}"))
}

pub fn delete_password(account: AccountId) -> Result<(), String> {
    delete(&entry(account)?)
}

fn delete(e: &keyring::Entry) -> Result<(), String> {
    match e.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("A secret could not be removed from the system keychain: {e}")),
    }
}

/// Where the parts of a refresh token are kept: the entries `oauth-0`, `oauth-1`… written before
/// 2026-12-09, then by turns the slots `oauth-a-0`… and `oauth-b-0`…
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Legacy,
    A,
    B,
}

impl Slot {
    fn name(self) -> &'static str {
        match self {
            Slot::Legacy => "",
            Slot::A => "a",
            Slot::B => "b",
        }
    }

    /// The slot written next: never the one in use.
    fn other(self) -> Slot {
        if self == Slot::A { Slot::B } else { Slot::A }
    }
}

/// What the pointer entry (`oauth-parts`) says: the slot in use, its parts, and the token's length
/// and SHA-256 (hex). Written last, once the parts are: a token half written is never read, and
/// parts of two tokens are never read as one (the hash would not match).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pointer {
    slot: Slot,
    parts: usize,
    /// `None` for an entry written before (a count of parts only).
    check: Option<(usize, String)>,
}

impl Pointer {
    fn of(token: &[u8], slot: Slot, parts: usize) -> Pointer {
        Pointer { slot, parts, check: Some((token.len(), sha256_hex(token))) }
    }

    fn text(&self) -> String {
        match &self.check {
            Some((len, hash)) => format!("v2 {} {} {len} {hash}", self.slot.name(), self.parts),
            None => self.parts.to_string(),
        }
    }

    /// The pointer as written; `None` when it isn't one.
    fn parse(text: &str) -> Option<Pointer> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let parts_ok = |p: &str| p.parse::<usize>().ok().filter(|p| (1..=MAX_PARTS).contains(p));
        match words.as_slice() {
            [count] => Some(Pointer { slot: Slot::Legacy, parts: parts_ok(*count)?, check: None }),
            ["v2", slot, count, len, hash] => {
                let slot = match *slot {
                    "a" => Slot::A,
                    "b" => Slot::B,
                    _ => return None,
                };
                if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                Some(Pointer { slot, parts: parts_ok(*count)?, check: Some((len.parse().ok()?, hash.to_ascii_lowercase())) })
            }
            _ => None,
        }
    }

    /// Whether `token` is the one the pointer was written for.
    fn matches(&self, token: &[u8]) -> bool {
        self.check.as_ref().is_none_or(|(len, hash)| *len == token.len() && *hash == sha256_hex(token))
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn token_pointer_entry(account: AccountId) -> Result<keyring::Entry, String> {
    entry_named(&format!("account-{}|oauth-parts", account.0))
}

fn token_part_entry(account: AccountId, slot: Slot, n: usize) -> Result<keyring::Entry, String> {
    match slot {
        Slot::Legacy => entry_named(&format!("account-{}|oauth-{n}", account.0)),
        _ => entry_named(&format!("account-{}|oauth-{}-{n}", account.0, slot.name())),
    }
}

/// The pointer kept; `Ok(None)` when there is none, or it can't be read as one.
fn pointer(account: AccountId) -> Result<Option<Pointer>, String> {
    match token_pointer_entry(account)?.get_password() {
        Ok(text) => Ok(Pointer::parse(&text)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("The sign-in could not be read from the system keychain: {e}")),
    }
}

/// The token the pointer names, if its parts are all there and make it.
fn read_token(account: AccountId, p: &Pointer) -> Result<Option<String>, String> {
    let mut token = Vec::new();
    for n in 0..p.parts {
        match token_part_entry(account, p.slot, n)?.get_secret() {
            Ok(part) => token.extend_from_slice(&part),
            Err(keyring::Error::NoEntry) => return Ok(None),
            Err(e) => return Err(format!("The sign-in could not be read from the system keychain: {e}")),
        }
    }
    if !p.matches(&token) {
        return Ok(None);
    }
    Ok(String::from_utf8(token).ok().filter(|t| !t.is_empty()))
}

/// The account's refresh token (an Outlook or Gmail account). `Ok(None)` when none is kept, or
/// what is kept is not one whole token. Read twice at most: a token being replaced meanwhile (by
/// another MailALM) is read again from the new pointer.
pub fn refresh_token(account: AccountId) -> Result<Option<String>, String> {
    let mut last = None;
    for _ in 0..2 {
        let Some(p) = pointer(account)? else { return Ok(None) };
        if let Some(token) = read_token(account, &p)? {
            return Ok(Some(token));
        }
        if last.as_ref() == Some(&p) {
            break;
        }
        last = Some(p);
    }
    Ok(None)
}

/// Keeps the account's refresh token (replacing the one before): its parts in the slot not in
/// use, then the pointer to them, then the old slot's parts removed. A failure before the pointer
/// leaves the token before as it was.
pub fn set_refresh_token(account: AccountId, token: &str) -> Result<(), String> {
    let parts: Vec<&[u8]> = token.as_bytes().chunks(PART).collect();
    if parts.is_empty() || parts.len() > MAX_PARTS {
        return Err("The sign-in Microsoft returned is not one MailALM can keep.".to_owned());
    }
    let failed = |e: keyring::Error| format!("The sign-in could not be kept in the system keychain: {e}");
    // An unreadable pointer is taken as the old way: the new slot is A.
    let current = pointer(account).ok().flatten().map_or(Slot::Legacy, |p| p.slot);
    let slot = current.other();
    for (n, part) in parts.iter().enumerate() {
        token_part_entry(account, slot, n)?.set_secret(part).map_err(failed)?;
    }
    for n in parts.len()..MAX_PARTS {
        delete(&token_part_entry(account, slot, n)?)?;
    }
    token_pointer_entry(account)?.set_password(&Pointer::of(token.as_bytes(), slot, parts.len()).text()).map_err(failed)?;
    // The token before, now unused: removed (a failure leaves it unused, and is not one).
    let mut unused = vec![current];
    if current != Slot::Legacy {
        unused.push(Slot::Legacy);
    }
    for old in unused {
        for n in 0..MAX_PARTS {
            if let Err(e) = token_part_entry(account, old, n).and_then(|e| delete(&e)) {
                log::warn!("an old sign-in's part could not be removed from the system keychain: {e}");
            }
        }
    }
    Ok(())
}

pub fn delete_refresh_token(account: AccountId) -> Result<(), String> {
    delete(&token_pointer_entry(account)?)?;
    for slot in [Slot::Legacy, Slot::A, Slot::B] {
        for n in 0..MAX_PARTS {
            delete(&token_part_entry(account, slot, n)?)?;
        }
    }
    Ok(())
}

/// Everything kept for an account (when it is removed).
pub fn forget(account: AccountId) -> Result<(), String> {
    delete_password(account)?;
    delete_refresh_token(account)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pointer says where the parts are and what they make; parts of two tokens, or a token
    /// half written, never read as one.
    #[test]
    fn the_pointer_checks_what_it_points_to() {
        let token = b"0.AXkA-example-refresh-token";
        let p = Pointer::of(token, Slot::B, 1);
        assert_eq!(Pointer::parse(&p.text()), Some(p.clone()));
        assert!(p.text().starts_with("v2 b 1 28 "));
        assert!(p.matches(token));
        assert!(!p.matches(b"0.AXkA-example-refresh-tokeX"), "another token of the same length");
        assert!(!p.matches(b"0.AXkA-example"), "half of it");
        // Written before: a count of parts, nothing to check.
        let old = Pointer::parse(" 3 ").expect("a count");
        assert_eq!((old.slot, old.parts, old.check.is_none()), (Slot::Legacy, 3, true));
        assert!(old.matches(b"anything"));
        for bad in ["", "0", "9", "x", "v2 c 1 3 aa", "v2 a 1 3 xyz", "v2 a 0 3 0000000000000000000000000000000000000000000000000000000000000000", "v2 a 1 x 0000000000000000000000000000000000000000000000000000000000000000"] {
            assert_eq!(Pointer::parse(bad), None, "{bad}");
        }
        // The slot written next is never the one in use.
        assert_eq!((Slot::Legacy.other(), Slot::A.other(), Slot::B.other()), (Slot::A, Slot::B, Slot::A));
    }
}
