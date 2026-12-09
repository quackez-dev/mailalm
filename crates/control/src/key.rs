// Adapted from WordCraft (https://github.com/storytold/wordcraft), commit ca7f262a597c75da4a157b730c68aa2db8d12734, crates/control-key/src/lib.rs (where the key file lives) and apps/wordcraft/src/control_server.rs (random_key, write_key_file, keys_match). MIT OR Apache-2.0.
// Changed: one file in %LOCALAPPDATA%\MailALM holding the port and the key together (no Flatpak instance, no port in the name, no environment override); the key is 32 bytes from ring's SystemRandom (not getrandom), kept as bytes, and must be exactly 64 lowercase hexadecimal characters; the key never travels: each side proves it holds it with an HMAC-SHA256 over both sides' nonces, checked in constant time; the file is written through a temporary file and a rename, read with a size cap, and removed only while it still holds this server's key; files of older versions are removed at start.

//! The control file, one rule for MailALM (which writes it) and `mailalm-mcp` (which reads it):
//! `%LOCALAPPDATA%\MailALM\control-channel`, the port on 127.0.0.1 and the key, together.
//!
//! * MailALM writes a new key at every start of its control server, with the port, in one file
//!   written to a temporary file and renamed: a reader never sees a new key beside an old port,
//!   nor half a file. Stopping removes it.
//! * The key never travels. A connection starts with a challenge-response: the client sends a
//!   random nonce, MailALM answers with its own and proves it holds the key
//!   ([`Key::proof`] for [`Side::Server`]); only then does the client send its request, with its
//!   own proof ([`Side::Client`]). A program listening on the port of a file left by a MailALM
//!   that stopped learns nothing it can use.
//! * The folder is in the user's profile, which Windows gives to that user (and to SYSTEM and the
//!   administrators) only; the file inherits that. On Unix it is created with mode 0600.

use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};

/// The control file's name in [`profile_dir`].
pub const CHANNEL_FILE: &str = "control-channel";
/// The files of MailALM versions that kept the key and the port apart: removed at start.
const LEGACY_FILES: [&str; 2] = ["control-key", "control-port"];
/// Bytes in a key.
pub const KEY_BYTES: usize = 32;
/// Characters of a key in the file: [`KEY_BYTES`] as lowercase hexadecimal.
pub const KEY_HEX_LEN: usize = KEY_BYTES * 2;
/// Bytes in a nonce of the handshake.
pub const NONCE_BYTES: usize = 32;
/// Bytes in a proof (an HMAC-SHA256).
const PROOF_BYTES: usize = 32;
/// Longest control file read: a port (5 digits), a line end, a key.
const CHANNEL_FILE_MAX: usize = 5 + 1 + KEY_HEX_LEN;
/// What a proof is computed over, before the side and the nonces: the protocol's name.
const PROOF_LABEL: &[u8] = b"mailalm-control/1 proof";

/// `%LOCALAPPDATA%\MailALM` (on other systems, the platform's local data folder).
pub fn profile_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("MailALM"))
}

/// What can go wrong with the control file or the server.
#[derive(Debug)]
pub enum ControlError {
    /// No local data folder (`%LOCALAPPDATA%`).
    NoProfileDir,
    /// The system gave no random bytes.
    NoRandom,
    /// A file or folder could not be used.
    Io { path: PathBuf, source: io::Error },
    /// The control file is not a port, a line end and exactly 64 lowercase hexadecimal
    /// characters.
    BadFile(PathBuf),
    /// No port on 127.0.0.1.
    Bind(io::Error),
    /// The server's thread did not start.
    Thread(io::Error),
}

impl ControlError {
    /// The file does not exist: MailALM is not running, or its MCP access is off.
    pub fn is_missing_file(&self) -> bool {
        matches!(self, ControlError::Io { source, .. } if source.kind() == io::ErrorKind::NotFound)
    }
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ControlError::NoProfileDir => write!(f, "no local data folder (%LOCALAPPDATA%) for MailALM's control file"),
            ControlError::NoRandom => write!(f, "the system gave no random bytes"),
            ControlError::Io { path, source } => write!(f, "{}: {source}", path.display()),
            ControlError::BadFile(path) => {
                write!(f, "{}: not MailALM's control file (a port, then a key of {KEY_HEX_LEN} lowercase hexadecimal characters)", path.display())
            }
            ControlError::Bind(e) => write!(f, "cannot listen on 127.0.0.1: {e}"),
            ControlError::Thread(e) => write!(f, "cannot start the control thread: {e}"),
        }
    }
}

impl std::error::Error for ControlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ControlError::Io { source, .. } => Some(source),
            ControlError::Bind(e) | ControlError::Thread(e) => Some(e),
            _ => None,
        }
    }
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> ControlError + '_ {
    move |source| ControlError::Io { path: path.to_path_buf(), source }
}

/// `N` bytes from their text: exactly `2 * N` lowercase hexadecimal characters, nothing else
/// (no spaces, no line end).
fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digits = text.as_bytes();
    if digits.len() != N * 2 {
        return None;
    }
    let mut bytes = [0u8; N];
    for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
        let (Some(high), Some(low)) = (pair.first().copied().and_then(hex_value), pair.get(1).copied().and_then(hex_value)) else {
            return None;
        };
        *byte = (high << 4) | low;
    }
    Some(bytes)
}

/// Bytes as lowercase hexadecimal.
fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(char::from(DIGITS[usize::from(b >> 4)]));
        s.push(char::from(DIGITS[usize::from(b & 0x0f)]));
    }
    s
}

fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

fn random<const N: usize>() -> Result<[u8; N], ControlError> {
    let mut bytes = [0u8; N];
    SystemRandom::new().fill(&mut bytes).map_err(|_| ControlError::NoRandom)?;
    Ok(bytes)
}

/// Which side of a connection proves that it holds the key. The two proofs differ, so one side's
/// cannot be given back as the other's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// MailALM, in its answer to the client's hello.
    Server,
    /// `mailalm-mcp`, in its request.
    Client,
}

/// A nonce of the handshake: 32 random bytes, sent as 64 lowercase hexadecimal characters.
#[derive(Clone, PartialEq, Eq)]
pub struct Nonce([u8; NONCE_BYTES]);

impl Nonce {
    /// A new nonce from the system's secure random numbers.
    pub fn generate() -> Result<Nonce, ControlError> {
        random().map(Nonce)
    }

    /// A nonce from its text: exactly 64 lowercase hexadecimal characters.
    pub fn parse(text: &str) -> Option<Nonce> {
        from_hex(text).map(Nonce)
    }

    pub fn to_hex(&self) -> String {
        to_hex(&self.0)
    }
}

impl fmt::Debug for Nonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Nonce({})", self.to_hex())
    }
}

/// A control key: 32 random bytes. Its `Debug` never shows them.
#[derive(Clone, PartialEq, Eq)]
pub struct Key([u8; KEY_BYTES]);

impl Key {
    /// A new key from the system's secure random numbers.
    pub fn generate() -> Result<Key, ControlError> {
        random().map(Key)
    }

    /// A key from its text: exactly 64 lowercase hexadecimal characters, nothing else (no
    /// spaces, no line end).
    pub fn parse(text: &str) -> Option<Key> {
        from_hex(text).map(Key)
    }

    /// The key as the file carries it: 64 lowercase hexadecimal characters.
    pub fn to_hex(&self) -> String {
        to_hex(&self.0)
    }

    fn hmac_key(&self) -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA256, &self.0)
    }

    /// The proof that `side` holds this key, for the connection whose nonces are `client` and
    /// `server`: HMAC-SHA256 of the protocol's label, the side and both nonces, as 64 lowercase
    /// hexadecimal characters. It tells nothing of the key, and is worth nothing on another
    /// connection (MailALM draws a new nonce for each).
    pub fn proof(&self, side: Side, client: &Nonce, server: &Nonce) -> String {
        to_hex(hmac::sign(&self.hmac_key(), &proof_input(side, client, server)).as_ref())
    }

    /// Whether `given` is [`Key::proof`] for `side` on this connection. The comparison takes the
    /// same time wherever the proofs differ (ring's `hmac::verify`); a text that is not a proof
    /// never matches.
    pub fn verify(&self, side: Side, client: &Nonce, server: &Nonce, given: &str) -> bool {
        match from_hex::<PROOF_BYTES>(given) {
            Some(tag) => hmac::verify(&self.hmac_key(), &proof_input(side, client, server), &tag).is_ok(),
            None => false,
        }
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(…)")
    }
}

/// What a proof is computed over: the label, the side, then the client's nonce and the server's.
fn proof_input(side: Side, client: &Nonce, server: &Nonce) -> Vec<u8> {
    let side: &[u8] = match side {
        Side::Server => b" server\0",
        Side::Client => b" client\0",
    };
    let mut input = Vec::with_capacity(PROOF_LABEL.len() + side.len() + 2 * NONCE_BYTES);
    input.extend_from_slice(PROOF_LABEL);
    input.extend_from_slice(side);
    input.extend_from_slice(&client.0);
    input.extend_from_slice(&server.0);
    input
}

/// Write a new key and `port` to `dir`'s control file, replacing any old one, and return the
/// key.
pub fn write_channel(dir: &Path, port: u16) -> Result<Key, ControlError> {
    let key = Key::generate()?;
    write_private(&dir.join(CHANNEL_FILE), format!("{port}\n{}", key.to_hex()).as_bytes())?;
    Ok(key)
}

/// The port and the key in `dir`'s control file; a file that is not exactly that is refused.
pub fn read_channel(dir: &Path) -> Result<(u16, Key), ControlError> {
    let path = dir.join(CHANNEL_FILE);
    let text = read_small(&path, CHANNEL_FILE_MAX)?;
    let bad = || ControlError::BadFile(path.clone());
    let (port, key) = text.split_once('\n').ok_or_else(bad)?;
    let port = if !port.is_empty() && port.len() <= 5 && port.bytes().all(|c| c.is_ascii_digit()) { port.parse::<u16>().ok() } else { None };
    match (port, Key::parse(key)) {
        (Some(p), Some(k)) if p != 0 => Ok((p, k)),
        _ => Err(bad()),
    }
}

/// Remove the control file, only while it still holds `key` (another MailALM may have written its
/// own since).
pub fn remove_channel(dir: &Path, key: &Key) {
    if read_channel(dir).is_ok_and(|(_, k)| k == *key) {
        remove(&dir.join(CHANNEL_FILE));
    }
}

/// Remove what older versions of MailALM left: a key file and a port file of their own.
pub fn purge_legacy(dir: &Path) {
    for name in LEGACY_FILES {
        remove(&dir.join(name));
    }
}

fn remove(path: &Path) {
    if let Err(e) = fs::remove_file(path)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("MCP control: cannot remove {}: {e}", path.display());
    }
}

/// Read a file of at most `max` bytes as UTF-8; a longer one is refused.
fn read_small(path: &Path, max: usize) -> Result<String, ControlError> {
    let file = fs::File::open(path).map_err(io_error(path))?;
    let mut bytes = Vec::with_capacity(max + 1);
    file.take(u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1)).read_to_end(&mut bytes).map_err(io_error(path))?;
    if bytes.len() > max {
        return Err(ControlError::BadFile(path.to_path_buf()));
    }
    String::from_utf8(bytes).map_err(|_| ControlError::BadFile(path.to_path_buf()))
}

/// Write `bytes` to `path` for the current user only: a new temporary file next to it (mode 0600
/// on Unix), synced, then renamed over the old one. The folder is created if needed.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), ControlError> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(io_error(dir))?;
    let mut temp_name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    temp_name.push(".new");
    let temp = dir.join(temp_name);
    // A leftover from a run that stopped half-way.
    let _ = fs::remove_file(&temp);
    let mut open = fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let written = open.open(&temp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    let renamed = written.and_then(|()| fs::rename(&temp, path));
    if let Err(e) = renamed {
        let _ = fs::remove_file(&temp);
        return Err(ControlError::Io { path: path.to_path_buf(), source: e });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mailalm-control-key-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn keys_are_256_random_bits_in_lowercase_hex() {
        let (a, b) = (Key::generate().unwrap(), Key::generate().unwrap());
        assert_ne!(a, b);
        let hex = a.to_hex();
        assert_eq!(hex.len(), 64);
        assert!(hex.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)), "{hex}");
        assert_eq!(Key::parse(&hex), Some(a.clone()));
        assert_eq!(format!("{a:?}"), "Key(…)", "Debug never shows the key");
        let n = Nonce::generate().unwrap();
        assert_eq!(Nonce::parse(&n.to_hex()), Some(n.clone()));
        assert_ne!(n, Nonce::generate().unwrap());
    }

    #[test]
    fn only_exactly_64_lowercase_hex_characters_are_a_key() {
        let good = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert!(Key::parse(good).is_some());
        for bad in [
            "",
            &good[..63],
            &format!("{good}0"),
            &format!("{good}\n"),
            &format!(" {}", &good[1..]),
            &good.to_uppercase(),
            &good.replace('f', "g"),
            &good.replace('0', "é"),
        ] {
            assert!(Key::parse(bad).is_none(), "{bad:?}");
            assert!(Nonce::parse(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn proofs_belong_to_one_side_one_connection_and_one_key() {
        let key = Key::generate().unwrap();
        let (client, server) = (Nonce::generate().unwrap(), Nonce::generate().unwrap());
        let proof = key.proof(Side::Client, &client, &server);
        assert_eq!(proof.len(), 64);
        assert!(!proof.contains(&key.to_hex()), "the key never travels");
        assert!(key.verify(Side::Client, &client, &server, &proof));
        // Not the server's, not another connection's, not another key's.
        assert!(!key.verify(Side::Server, &client, &server, &proof));
        assert!(!key.verify(Side::Client, &client, &Nonce::generate().unwrap(), &proof));
        assert!(!key.verify(Side::Client, &server, &client, &proof), "the nonces in their places");
        assert!(!Key::generate().unwrap().verify(Side::Client, &client, &server, &proof));
        // Not a proof at all.
        for bad in ["", &proof[..63], &proof.to_uppercase(), &key.to_hex()] {
            assert!(!key.verify(Side::Client, &client, &server, bad), "{bad:?}");
        }
        let mut other = proof.into_bytes();
        let last = other.len() - 1;
        other[last] = if other[last] == b'0' { b'1' } else { b'0' };
        assert!(!key.verify(Side::Client, &client, &server, &String::from_utf8(other).unwrap()));
    }

    #[test]
    fn the_control_file_round_trips_and_is_removed_only_by_its_key() {
        let dir = temp_dir("files");
        assert!(read_channel(&dir).unwrap_err().is_missing_file());
        let key = write_channel(&dir, 49_152).unwrap();
        assert_eq!(read_channel(&dir).unwrap(), (49_152, key.clone()));
        assert_eq!(fs::read_to_string(dir.join(CHANNEL_FILE)).unwrap(), format!("49152\n{}", key.to_hex()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dir.join(CHANNEL_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let new = write_channel(&dir, 50_000).unwrap();
        assert_ne!(new, key);
        assert_eq!(read_channel(&dir).unwrap(), (50_000, new.clone()));
        assert!(!dir.join("control-channel.new").exists(), "no temporary file left");

        // The old key does not remove the new file; the current one does.
        remove_channel(&dir, &key);
        assert!(dir.join(CHANNEL_FILE).exists());
        remove_channel(&dir, &new);
        assert!(!dir.join(CHANNEL_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_control_files_are_refused() {
        let dir = temp_dir("bad");
        fs::create_dir_all(&dir).unwrap();
        let good = Key::generate().unwrap().to_hex();
        for bad in [
            String::new(),
            good.clone(),
            format!("80{good}"),
            format!("80\n{good}\n"),
            format!("80\r\n{good}"),
            format!("80\n{}", good.to_uppercase()),
            format!("0\n{good}"),
            format!("65536\n{good}"),
            format!("-1\n{good}"),
            format!("8o\n{good}"),
            format!(" 80\n{good}"),
            format!("80\n{}", &good[..10]),
            "x".repeat(10_000),
        ] {
            fs::write(dir.join(CHANNEL_FILE), &bad).unwrap();
            assert!(matches!(read_channel(&dir), Err(ControlError::BadFile(_))), "{bad:?}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_files_of_older_versions_are_purged() {
        let dir = temp_dir("legacy");
        fs::create_dir_all(&dir).unwrap();
        for name in LEGACY_FILES {
            fs::write(dir.join(name), "old").unwrap();
        }
        purge_legacy(&dir);
        assert!(LEGACY_FILES.iter().all(|n| !dir.join(n).exists()));
        purge_legacy(&dir);
        let _ = fs::remove_dir_all(&dir);
    }
}
