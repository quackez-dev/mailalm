//! Files MailALM writes from an attachment, at the user's request: a copy saved where they chose,
//! and the copies opened with Windows, in a folder of their own that is emptied at start and at
//! exit.
//!
//! Both carry Windows' Mark-of-the-Web: the `Zone.Identifier` stream that browsers and mail
//! programs add to what they download (zone 3, the internet). With it, SmartScreen checks a
//! program before it runs, and Office opens the document in Protected View.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The Mark-of-the-Web: the content of the `Zone.Identifier` stream.
pub const ZONE_IDENTIFIER: &str = "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=about:internet\r\n";

/// The longest name kept for a copy opened with Windows.
const MAX_STEM: usize = 60;
/// The longest name kept for a file written in a folder, in UTF-16 units (what NTFS counts: 255
/// at most), with room left for " (999)" and for the folder's path.
const MAX_NAME: usize = 150;
/// The shortest name a cut leaves, however long the folder's path is.
const MIN_NAME: usize = 32;
/// The longest path most Windows programs take (Explorer's drop among them): MAX_PATH, 260 units
/// with the ending NUL.
const MAX_PATH: usize = 259;
/// What a name grows by when it is taken in the folder: " (999)".
const SUFFIX: usize = 6;
/// The longest extension kept whole when a name is cut, in UTF-16 units (as long as
/// [`crate::extension`] reads one).
const MAX_EXTENSION: usize = 24;
/// The names tried in a folder: the name itself, then "name (2)" to "name (999)".
const MAX_TRIES: u32 = 999;

/// The path of a file's `Zone.Identifier` stream (`<path>:Zone.Identifier`).
pub fn zone_stream(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(":Zone.Identifier");
    PathBuf::from(s)
}

/// Whether the mark is on the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Written,
    /// The drive keeps no streams (FAT, some network drives), or this is not Windows.
    NotWritten,
}

/// Puts the Mark-of-the-Web on a file (Windows only).
pub fn mark(path: &Path) -> Mark {
    if !cfg!(windows) {
        return Mark::NotWritten;
    }
    match fs::write(zone_stream(path), ZONE_IDENTIFIER) {
        Ok(()) => Mark::Written,
        Err(_) => Mark::NotWritten,
    }
}

/// Writes `bytes` to `path` (replacing what is there), then the Mark-of-the-Web.
pub fn save_marked(path: &Path, bytes: &[u8]) -> io::Result<Mark> {
    {
        let mut f = fs::File::create(path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    Ok(mark(path))
}

/// A name for a file written in a folder the user chose (Save to folder, a drag to Explorer): the
/// last part of `name`, without what Windows refuses in a name (`<>:"/\|?*`, control characters)
/// or what hides where it really ends (direction and zero-width characters), without dots and
/// spaces at its ends, at most [`MAX_NAME`] UTF-16 units with its extension kept. A device name
/// (`CON`, `NUL`, `COM1`...) gets `_` in front. `attachment` when nothing is left. The extension
/// is the message's: the caller has warned about it, and the user chose to save the file.
///
/// This is the name [`crate::assess`] judges: what Windows will read, not what the message
/// announced.
pub fn folder_name(name: &str) -> String {
    folder_name_within(name, MAX_NAME)
}

/// [`folder_name`] at most `max` UTF-16 units long ([`MIN_NAME`] to [`MAX_NAME`]). Whatever
/// `max` is, the name gets the same extension as [`folder_name`]'s, or none: a cut never turns a
/// dot inside the name into its last one.
pub fn folder_name_within(name: &str, max: usize) -> String {
    let max = max.clamp(MIN_NAME, MAX_NAME);
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = leaf
        .chars()
        .filter(|c| !c.is_control() && !crate::names::is_hidden(*c))
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let s = cut_keeping_extension(trimmed, max);
    if s.is_empty() {
        return "attachment".to_owned();
    }
    let first = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (first.len() == 4 && (first.starts_with("COM") || first.starts_with("LPT")) && first.as_bytes()[3].is_ascii_digit());
    // The `_` in front counts too: cut again, the extension kept as before.
    if device { cut_keeping_extension(&format!("_{s}"), max) } else { s }
}

/// The longest name a file written in `dir` may have: [`MAX_NAME`], or less so that its path,
/// with " (999)" added, stays within MAX_PATH (Explorer takes no longer path from a drag); at
/// least [`MIN_NAME`].
pub fn name_budget(dir: &Path) -> usize {
    let used = units(&dir.to_string_lossy()) + 1;
    MAX_PATH.saturating_sub(used + SUFFIX).clamp(MIN_NAME, MAX_NAME)
}

/// How long a text is in UTF-16 units: what Windows counts in a name or a path.
fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

/// The longest start of `s` at most `max` UTF-16 units long (never half a character).
fn head(s: &str, max: usize) -> &str {
    let mut used = 0;
    for (i, c) in s.char_indices() {
        used += c.len_utf16();
        if used > max {
            return s.get(..i).unwrap_or("");
        }
    }
    s
}

/// `name` at most `max` UTF-16 units: its stem is cut, its extension kept when it is short. When
/// the extension cannot be kept, the dots of what is kept become `_`: a cut never makes a dot
/// inside the name the last one, so the name written never ends with an extension the announced
/// name did not end with (`aaa….bat.xxxxxxxxxxxxxxxxxxxxxxxxx` never becomes `aaa….bat`).
fn cut_keeping_extension(name: &str, max: usize) -> String {
    if units(name) <= max {
        return name.to_owned();
    }
    if let Some((stem, ext)) = name.rsplit_once('.')
        && !ext.is_empty()
        && units(ext) <= MAX_EXTENSION
        && units(ext) + 1 < max
    {
        let stem = head(stem, max - units(ext) - 1).trim_end_matches(['.', ' ']);
        if !stem.is_empty() {
            return format!("{stem}.{ext}");
        }
    }
    head(name, max).replace('.', "_").trim_end_matches(' ').to_owned()
}

/// Writes `bytes` in `dir` under [`folder_name_within`]`(name, `[`name_budget`]`(dir))`, never
/// over a file already there: when the name is taken, "name (2).ext", "name (3).ext"... are
/// tried. Then the Mark-of-the-Web. The path written, and whether it is marked.
pub fn save_marked_into(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<(PathBuf, Mark)> {
    let name = folder_name_within(name, name_budget(dir));
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_owned(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    for n in 1..=MAX_TRIES {
        let path = dir.join(if n == 1 { name.clone() } else { format!("{stem} ({n}){ext}") });
        // `create_new`: a file that appeared since is never replaced.
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                let written = f.write_all(bytes).and_then(|()| f.sync_all());
                drop(f);
                if let Err(e) = written {
                    let _ = fs::remove_file(&path);
                    return Err(e);
                }
                let marked = mark(&path);
                return Ok((path, marked));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "every name tried is already taken in that folder"))
}

/// A name for a copy: the name without its extension, letters and digits kept, the rest made
/// `_` or left out, at most [`MAX_STEM`] characters; `attachment` when nothing is left.
pub fn safe_stem(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let s: String = stem
        .chars()
        .filter_map(|c| {
            if c.is_alphanumeric() && !c.is_control() {
                Some(c)
            } else if matches!(c, '-' | '_' | ' ' | '.' | '(' | ')') {
                Some('_')
            } else {
                None
            }
        })
        .take(MAX_STEM)
        .collect();
    let s = s.trim_matches('_').to_owned();
    if s.is_empty() { "attachment".to_owned() } else { s }
}

/// The folder of the copies opened with Windows. Emptied when it is opened and when it is
/// dropped (MailALM's exit). A copy still open in another program when MailALM exits stays until
/// the next start.
#[derive(Debug)]
pub struct TempFolder {
    dir: PathBuf,
    next: u64,
}

impl TempFolder {
    /// The folder at `dir`, emptied of what an earlier run left.
    pub fn new(dir: PathBuf) -> Self {
        let t = TempFolder { dir, next: 1 };
        t.clear();
        t
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Removes the folder and what is in it (best effort: a file still open elsewhere stays).
    pub fn clear(&self) {
        // `remove_dir_all` does not follow links out of the folder.
        let _ = fs::remove_dir_all(&self.dir);
    }

    /// A new, empty folder in this one, for files that keep their own names (those dragged to
    /// Explorer, which copies them from there). Emptied with the rest.
    pub fn subfolder(&mut self) -> io::Result<PathBuf> {
        let dir = self.dir.join(format!("drag-{}", self.next));
        self.next += 1;
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Writes a copy named after `name`, with `extension` (which the caller took from the
    /// allowlist, never from the message), and marks it. Each copy gets a number of its own.
    pub fn copy(&mut self, name: &str, extension: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        fs::create_dir_all(&self.dir)?;
        let ext: String = extension.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
        let path = self.dir.join(format!("{}-{}.{}", self.next, safe_stem(name), ext));
        self.next += 1;
        save_marked(&path, bytes)?;
        Ok(path)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        self.clear();
    }
}
