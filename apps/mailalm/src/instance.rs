//! One MailALM at a time. Two would write the same cache files, send a scheduled message twice,
//! renew the same Microsoft token in turn and overwrite the MCP's key. The first one started
//! holds an exclusive lock on `instance.lock` in MailALM's folder on this PC for as long as it
//! runs; one started after it (the installer's "Launch MailALM", then the shortcut) leaves a
//! `show` file there, which the first looks for every half second to come to the front, and
//! quits. One started in the notification area (`--tray`, as Windows starts it at sign-in) leaves
//! nothing: the one running stays as it is.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use egui::{Context, ViewportCommand, ViewportId};

use crate::settings::Settings;

/// How often the MailALM running looks for a request to come to the front.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// The MailALM running: its lock is held until it is dropped (as MailALM ends).
pub struct Instance {
    /// `None` when the lock could not be taken at all (a folder without locks): MailALM runs
    /// all the same.
    _lock: Option<File>,
    /// The file another MailALM leaves to bring this one to the front.
    request: PathBuf,
}

/// What a MailALM finds as it starts.
pub enum Start {
    /// No other MailALM runs: this one does.
    First(Instance),
    /// Another MailALM runs: it was asked to come to the front, and this one quits.
    Other,
}

/// Takes the lock, or asks the MailALM that holds it to come to the front (when `show`).
pub fn start(show: bool) -> Start {
    start_in(&Settings::local_dir(), show)
}

fn start_in(dir: &Path, show: bool) -> Start {
    let request = dir.join("show");
    let _ = std::fs::create_dir_all(dir);
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("instance.lock"));
    let lock = match file {
        Ok(file) => match file.try_lock() {
            Ok(()) => Some(file),
            Err(TryLockError::WouldBlock) => {
                if show {
                    let _ = std::fs::write(&request, b"show");
                }
                return Start::Other;
            }
            Err(TryLockError::Error(_)) => None,
        },
        Err(_) => None,
    };
    // A request left before this start is not for this one.
    let _ = std::fs::remove_file(&request);
    Start::First(Instance { _lock: lock, request })
}

impl Instance {
    /// Brings the main window to the front each time another MailALM asks, from a thread of its
    /// own (the window may be minimized, when MailALM runs nothing else).
    pub fn watch(&self, ctx: &Context) {
        let request = self.request.clone();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("mailalm-instance".to_owned()).spawn(move || look(&request, &ctx));
    }
}

/// Looks for `request` until MailALM ends; each one brings the main window to the front.
fn look(request: &Path, ctx: &Context) {
    loop {
        std::thread::sleep(LOOK_EVERY);
        if std::fs::remove_file(request).is_ok() {
            for command in [ViewportCommand::Visible(true), ViewportCommand::Minimized(false), ViewportCommand::Focus] {
                ctx.send_viewport_cmd_to(ViewportId::ROOT, command);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_mailalm_asks_the_first_to_come_forward() {
        let dir = std::env::temp_dir().join(format!("mailalm-instance-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("made");
        std::fs::write(dir.join("show"), b"show").expect("written");
        let Start::First(first) = start_in(&dir, true) else { panic!("the first one runs") };
        assert!(first._lock.is_some());
        assert!(!dir.join("show").exists(), "an old request is not for this one");
        assert!(matches!(start_in(&dir, false), Start::Other));
        assert!(!dir.join("show").exists(), "one started in the notification area asks nothing");
        assert!(matches!(start_in(&dir, true), Start::Other));
        assert!(dir.join("show").exists(), "the second asked the first to come forward");
        drop(first);
        assert!(matches!(start_in(&dir, true), Start::First(_)), "once the first has ended");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
