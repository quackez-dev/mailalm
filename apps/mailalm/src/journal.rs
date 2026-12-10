//! MailALM's journal on this PC: `%LOCALAPPDATA%\MailALM\logs\mailalm.log`.
//!
//! Until 2026-12-10 MailALM wrote no journal at all: the `log` lines of the app and its crates went
//! nowhere, and a panic in the interface's thread ended MailALM without a trace (the window simply
//! closed). The user saw MailALM close by itself and Windows had only the crashes in the graphics
//! driver to show. So this journal keeps, for the next time:
//! - each start and each end, with how it ended (`run_native`'s result), and the graphics adapter;
//! - the warnings and errors of every crate, and MailALM's own information lines;
//! - every panic, of any thread, with where it happened.
//!
//! What it holds stays on this PC (the user's own profile), and is never sent anywhere. No message
//! content is written by MailALM's code: its lines name accounts, servers and counts at most.
//! The file is started anew past [`MAX_BYTES`], the previous one kept as `mailalm.old.log`.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Datelike, Timelike};

use crate::settings::Settings;

/// Past this size, at a start, the journal is started anew (the previous one kept).
const MAX_BYTES: u64 = 2 << 20;

/// At most this much is written in one run, then only panics and the end: a warning repeated
/// at every frame must not fill the disk while MailALM runs for days.
const MAX_RUN_BYTES: u64 = 8 << 20;

/// What this run has written so far.
static WRITTEN: AtomicU64 = AtomicU64::new(0);

/// The journal's file, open for appending; none if it could not be opened (nothing is written).
static FILE: OnceLock<Mutex<File>> = OnceLock::new();

/// Opens the journal, sends the `log` lines and the panics there, and writes the start.
pub fn start(in_tray: bool) {
    let dir = Settings::local_dir().join("logs");
    if let Some(file) = open(&dir) {
        let _ = FILE.set(Mutex::new(file));
    }
    // Errors and warnings of everything (wgpu, eframe, the network…), and MailALM's own
    // information lines, which say what it does (`mailalm…` crates and the app).
    if log::set_logger(&JOURNAL).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        let place = info.location().map_or_else(|| "an unknown place".to_owned(), |l| format!("{}:{}", l.file(), l.line()));
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".to_owned());
        write_line("PANIC", &format!("thread '{name}' at {place}: {message}"));
        before(info);
    }));
    let mode = if in_tray { " in the notification area" } else { "" };
    write_line("START", &format!("MailALM {}{mode}", env!("CARGO_PKG_VERSION")));
}

/// Writes how MailALM ended.
pub fn end(result: &eframe::Result) {
    match result {
        Ok(()) => write_line("END", "MailALM closed"),
        Err(e) => write_line("END", &format!("MailALM stopped on an error: {e}")),
    }
}

/// The journal's file, started anew when too large.
fn open(dir: &Path) -> Option<File> {
    fs::create_dir_all(dir).ok()?;
    let path = dir.join("mailalm.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let old: PathBuf = dir.join("mailalm.old.log");
        let _ = fs::remove_file(&old);
        let _ = fs::rename(&path, &old);
    }
    OpenOptions::new().create(true).append(true).open(path).ok()
}

/// One line: the local time, the kind, the text (on one line).
fn write_line(kind: &str, text: &str) {
    let Some(file) = FILE.get() else { return };
    let utc = crate::time::now();
    let stamp = DateTime::from_timestamp(utc + crate::time::offset(utc), 0).map_or_else(String::new, |t| {
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.year(), t.month(), t.day(), t.hour(), t.minute(), t.second())
    });
    let text = text.replace(['\r', '\n'], " ");
    let line = format!("{stamp} {kind} {text}\n");
    let len = u64::try_from(line.len()).unwrap_or(u64::MAX);
    let before = WRITTEN.fetch_add(len, Ordering::Relaxed);
    let last = matches!(kind, "PANIC" | "END");
    if before > MAX_RUN_BYTES && !last {
        return;
    }
    // A panic while the lock is held (writing) must not stop the next lines.
    let mut file = file.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = file.write_all(line.as_bytes());
    if before <= MAX_RUN_BYTES && before.saturating_add(len) > MAX_RUN_BYTES {
        let _ = file.write_all(format!("{stamp} NOTE the journal is full for this run: only panics and the end are written now\n").as_bytes());
    }
    let _ = file.flush();
}

struct Journal;

static JOURNAL: Journal = Journal;

impl log::Log for Journal {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn || (metadata.level() <= log::Level::Info && metadata.target().starts_with("mailalm"))
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            write_line(record.level().as_str(), &format!("[{}] {}", record.target(), record.args()));
        }
    }

    fn flush(&self) {}
}

#[cfg(test)]
mod tests {
    use log::Log as _;

    use super::*;

    #[test]
    fn mailalm_s_information_is_kept_and_other_crates_only_warn() {
        let at = |level, target| JOURNAL.enabled(&log::Metadata::builder().level(level).target(target).build());
        assert!(at(log::Level::Info, "mailalm::senders"));
        assert!(at(log::Level::Info, "mailalm_net::imap"));
        assert!(!at(log::Level::Info, "wgpu_core::device"));
        assert!(at(log::Level::Warn, "wgpu_hal::dx12"));
        assert!(at(log::Level::Error, "eframe"));
        assert!(!at(log::Level::Debug, "mailalm"));
    }

    #[test]
    fn a_journal_too_large_is_started_anew_and_the_old_one_kept() {
        let dir = std::env::temp_dir().join(format!("mailalm-journal-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("test folder");
        let big = vec![b'x'; usize::try_from(MAX_BYTES).expect("size") + 1];
        fs::write(dir.join("mailalm.log"), &big).expect("big journal");
        let file = open(&dir).expect("journal opened");
        assert_eq!(file.metadata().expect("metadata").len(), 0);
        assert_eq!(fs::metadata(dir.join("mailalm.old.log")).expect("old journal").len(), MAX_BYTES + 1);
        drop(file);
        let _ = fs::remove_dir_all(&dir);
    }
}
