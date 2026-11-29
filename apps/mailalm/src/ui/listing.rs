//! The message list's quick filters (All, Unread, Flagged, Has files) and its order (By date ▾),
//! as the mockup draws them above the list. Both work on the summaries the list shows, in this
//! window only: nothing is asked of the server.

use std::cmp::Ordering;

use mailalm_model::Summary;

use crate::i18n::{tr, tr_key};

/// Which messages the list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Filter {
    #[default]
    All,
    Unread,
    Flagged,
    HasFiles,
}

impl Filter {
    pub const ALL: [Filter; 4] = [Filter::All, Filter::Unread, Filter::Flagged, Filter::HasFiles];

    /// Its chip's text, in English (shown with `tr`).
    pub fn label(self) -> &'static str {
        match self {
            Filter::All => tr_key("All"),
            Filter::Unread => tr_key("Unread"),
            Filter::Flagged => tr_key("Flagged"),
            Filter::HasFiles => tr_key("Has files"),
        }
    }

    pub fn keeps(self, s: &Summary) -> bool {
        match self {
            Filter::All => true,
            Filter::Unread => !s.flags.seen,
            Filter::Flagged => s.flags.flagged,
            Filter::HasFiles => s.has_attachments,
        }
    }
}

/// The list's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Sort {
    /// Newest first, in date groups (Today, Yesterday…).
    #[default]
    Newest,
    /// Oldest first, in date groups.
    Oldest,
    /// By sender, A to Z (no groups).
    Sender,
    /// By subject, A to Z, without "Re:" and "Fwd:" (no groups).
    Subject,
}

impl Sort {
    pub const ALL: [Sort; 4] = [Sort::Newest, Sort::Oldest, Sort::Sender, Sort::Subject];

    /// Its name on the menu's button and in the menu.
    pub fn label(self) -> &'static str {
        match self {
            Sort::Newest => tr("By date"),
            Sort::Oldest => tr("By date, oldest first"),
            Sort::Sender => tr("By sender"),
            Sort::Subject => tr("By subject"),
        }
    }

    /// The list is cut in date groups (Today, Yesterday…).
    pub fn grouped(self) -> bool {
        matches!(self, Sort::Newest | Sort::Oldest)
    }

    /// How two messages are ordered; the newest first when they are equal otherwise.
    pub fn compare(self, a: &Summary, b: &Summary) -> Ordering {
        let newest = b.date.cmp(&a.date);
        match self {
            Sort::Newest => newest,
            Sort::Oldest => a.date.cmp(&b.date),
            Sort::Sender => folded(a.from.display()).cmp(&folded(b.from.display())).then(newest),
            Sort::Subject => folded(bare_subject(&a.subject)).cmp(&folded(bare_subject(&b.subject))).then(newest),
        }
    }
}

/// Lowercase, for an order that ignores case.
fn folded(s: &str) -> String {
    s.trim().to_lowercase()
}

/// A subject without its "Re:", "Fwd:", "Fw:", "TR:" prefixes (as many as there are).
pub fn bare_subject(subject: &str) -> &str {
    let mut s = subject.trim_start();
    loop {
        // The prefixes are ASCII: cutting their length in bytes stays on a character's edge.
        let lower = s.chars().take(4).collect::<String>().to_ascii_lowercase();
        let cut = if lower.starts_with("re:") || lower.starts_with("fw:") || lower.starts_with("tr:") {
            3
        } else if lower.starts_with("fwd:") {
            4
        } else {
            return s;
        };
        s = s[cut..].trim_start();
    }
}

#[cfg(test)]
mod tests {
    use mailalm_model::{Flags, Person};

    use super::*;

    fn summary(uid: u32, date: i64, from: &str, subject: &str) -> Summary {
        Summary { uid, date, from: Person { name: from.to_owned(), address: format!("{}@example.com", from.to_lowercase()) }, subject: subject.to_owned(), ..Summary::default() }
    }

    #[test]
    fn the_filters_keep_what_they_say() {
        let mut read = summary(1, 10, "Ana", "Hello");
        read.flags = Flags { seen: true, ..Flags::default() };
        let mut flagged = summary(2, 20, "Bo", "Flag");
        flagged.flags = Flags { seen: true, flagged: true, ..Flags::default() };
        let unread = summary(3, 30, "Cy", "New");
        let mut files = summary(4, 40, "Di", "Files");
        files.flags.seen = true;
        files.has_attachments = true;
        let all = [&read, &flagged, &unread, &files];
        let kept = |f: Filter| all.iter().filter(|s| f.keeps(s)).map(|s| s.uid).collect::<Vec<_>>();
        assert_eq!(kept(Filter::All), vec![1, 2, 3, 4]);
        assert_eq!(kept(Filter::Unread), vec![3]);
        assert_eq!(kept(Filter::Flagged), vec![2]);
        assert_eq!(kept(Filter::HasFiles), vec![4]);
    }

    #[test]
    fn the_orders() {
        let list = vec![summary(1, 300, "bea", "Re: Budget"), summary(2, 100, "Alex", "agenda"), summary(3, 200, "Bea", "Fwd: RE: apples")];
        let sorted = |s: Sort| {
            let mut v = list.clone();
            v.sort_by(|a, b| s.compare(a, b));
            v.iter().map(|m| m.uid).collect::<Vec<_>>()
        };
        assert_eq!(sorted(Sort::Newest), vec![1, 3, 2]);
        assert_eq!(sorted(Sort::Oldest), vec![2, 3, 1]);
        // Case is ignored; the same sender: the newest first.
        assert_eq!(sorted(Sort::Sender), vec![2, 1, 3]);
        // "Re:" and "Fwd:" are not part of the order.
        assert_eq!(sorted(Sort::Subject), vec![2, 3, 1]);
        assert!(Sort::Newest.grouped() && Sort::Oldest.grouped());
        assert!(!Sort::Sender.grouped() && !Sort::Subject.grouped());
    }

    #[test]
    fn subjects_lose_their_prefixes() {
        assert_eq!(bare_subject("Re: Fwd: RE:hello"), "hello");
        assert_eq!(bare_subject("TR : x"), "TR : x", "only the prefixes followed by their colon");
        assert_eq!(bare_subject("Fw: Réunion"), "Réunion");
        assert_eq!(bare_subject("Regards"), "Regards");
        assert_eq!(bare_subject(""), "");
        assert_eq!(bare_subject("é"), "é");
    }
}
