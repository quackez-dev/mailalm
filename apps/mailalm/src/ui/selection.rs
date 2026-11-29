//! The messages selected in the list: a click selects one, Ctrl+click adds or removes one,
//! Shift+click selects the range from the last message clicked (across the date groups: the list's
//! order is the messages', the groups' titles are not in it), Ctrl+A selects them all. A right-click
//! on a message of the selection keeps it; elsewhere it selects that message first (as Outlook).
//!
//! The app keeps `MailApp::selected`, the message opened (the reading pane's); this module keeps
//! the whole selection around it, and follows it when other code changes it, or when the list
//! changes.

use std::collections::HashSet;
use std::hash::Hash;

use mailalm_model::AccountId;

use crate::mailbox::MessageKey;

/// How a message was clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// A plain click: that message alone.
    Only,
    /// Ctrl+click: added to the selection, or taken out of it.
    Toggle,
    /// Shift+click: the messages from the anchor (the last one clicked) to this one.
    Range,
}

impl Click {
    /// The kind of click the modifiers held make.
    pub fn of(ctrl: bool, shift: bool) -> Click {
        if shift {
            Click::Range
        } else if ctrl {
            Click::Toggle
        } else {
            Click::Only
        }
    }
}

/// The messages selected, in the order they were selected, and where a Shift+click range starts.
#[derive(Clone, Debug)]
pub struct Selection<K> {
    keys: Vec<K>,
    anchor: Option<K>,
}

impl<K> Default for Selection<K> {
    fn default() -> Self {
        Self { keys: Vec::new(), anchor: None }
    }
}

impl<K: Clone + Eq + Hash> Selection<K> {
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// More than one message: the common actions apply to them all.
    pub fn is_multiple(&self) -> bool {
        self.keys.len() > 1
    }

    pub fn contains(&self, k: &K) -> bool {
        self.keys.contains(k)
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.anchor = None;
    }

    /// `k` alone.
    pub fn only(&mut self, k: K) {
        self.keys = vec![k.clone()];
        self.anchor = Some(k);
    }

    /// A click on `k` in a list whose messages are `order`. Gives the message to show as the
    /// current one (the one clicked, or after a Ctrl+click that took it out, the last one still
    /// selected), or `None` when nothing stays selected.
    pub fn click(&mut self, k: K, how: Click, order: &[K]) -> Option<K> {
        match how {
            Click::Only => {
                self.only(k.clone());
                Some(k)
            }
            Click::Toggle => {
                self.anchor = Some(k.clone());
                if let Some(at) = self.keys.iter().position(|x| *x == k) {
                    self.keys.remove(at);
                    self.keys.last().cloned()
                } else {
                    self.keys.push(k.clone());
                    Some(k)
                }
            }
            Click::Range => {
                let from = self.anchor.clone().or_else(|| self.keys.last().cloned()).unwrap_or_else(|| k.clone());
                let a = order.iter().position(|x| *x == from);
                let b = order.iter().position(|x| *x == k);
                match (a, b) {
                    (Some(a), Some(b)) => {
                        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                        self.keys = order[lo..=hi].to_vec();
                        // The anchor stays: the next Shift+click makes another range from it.
                        self.anchor = Some(from);
                        Some(k)
                    }
                    // The anchor is no longer in the list: a plain click.
                    _ => {
                        self.only(k.clone());
                        Some(k)
                    }
                }
            }
        }
    }

    /// A right-click on `k`: true when the selection became `k` alone (it wasn't in it), so that
    /// the app opens it; a message of the selection keeps the whole selection.
    pub fn context(&mut self, k: &K) -> bool {
        if self.contains(k) {
            return false;
        }
        self.only(k.clone());
        true
    }

    /// Every message of the list (Ctrl+A).
    pub fn all(&mut self, order: &[K]) {
        self.keys = order.to_vec();
        self.anchor = order.first().cloned();
    }

    /// Keeps the selection in step with the message the app has open: nothing open, nothing
    /// selected; another message opened (by the arrows, after a move, by other code), that message
    /// alone. Cheap: called every frame.
    pub fn follow(&mut self, current: Option<&K>) {
        match current {
            None => self.clear(),
            Some(k) if !self.contains(k) => self.only(k.clone()),
            Some(_) => {}
        }
    }

    /// The list changed: what left it leaves the selection, except the message open (it stays in
    /// the reading pane, as before).
    pub fn retain_listed(&mut self, order: &[K], current: Option<&K>) {
        if self.keys.len() <= 1 {
            return;
        }
        let listed: HashSet<&K> = order.iter().collect();
        self.keys.retain(|k| listed.contains(k) || Some(k) == current);
        if self.anchor.as_ref().is_some_and(|a| !listed.contains(a)) {
            self.anchor = current.cloned();
        }
    }

    /// The messages selected, in the list's order (those no longer in it at the end).
    pub fn in_order(&self, order: &[K]) -> Vec<K> {
        let chosen: HashSet<&K> = self.keys.iter().collect();
        let listed: HashSet<&K> = order.iter().collect();
        let mut out: Vec<K> = order.iter().filter(|k| chosen.contains(k)).cloned().collect();
        out.extend(self.keys.iter().filter(|k| !listed.contains(k)).cloned());
        out
    }
}

/// The message to open after `removed` left the list: the first one after the last removed that
/// stays, else the last one before the first removed that stays.
pub fn next_after<K: Clone + Eq + Hash>(order: &[K], removed: &[K]) -> Option<K> {
    let gone: HashSet<&K> = removed.iter().collect();
    let positions: Vec<usize> = order.iter().enumerate().filter(|(_, k)| gone.contains(k)).map(|(i, _)| i).collect();
    let (first, last) = (*positions.first()?, *positions.last()?);
    order[last + 1..].iter().find(|k| !gone.contains(k)).or_else(|| order[..first].iter().rev().find(|k| !gone.contains(k))).cloned()
}

/// The messages by account and folder, as the engine's changes take them (one change for each
/// folder, with its UIDs), in the order they come.
pub fn by_folder(keys: &[MessageKey]) -> Vec<(AccountId, String, Vec<u32>)> {
    let mut out: Vec<(AccountId, String, Vec<u32>)> = Vec::new();
    for k in keys {
        match out.iter_mut().find(|(a, f, _)| *a == k.account && *f == k.folder) {
            Some((_, _, uids)) => {
                if !uids.contains(&k.uid) {
                    uids.push(k.uid);
                }
            }
            None => out.push((k.account, k.folder.clone(), vec![k.uid])),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list of 8 messages, 0 to 7; say 0-2 are today's, 3-5 yesterday's, 6-7 older.
    fn order() -> Vec<u32> {
        (0..8).collect()
    }

    #[test]
    fn a_click_selects_one_message() {
        let mut s = Selection::default();
        assert_eq!(s.click(3, Click::Only, &order()), Some(3));
        assert_eq!(s.in_order(&order()), vec![3]);
        assert_eq!(s.click(5, Click::Only, &order()), Some(5));
        assert_eq!(s.in_order(&order()), vec![5]);
        assert!(!s.is_multiple());
    }

    #[test]
    fn ctrl_click_adds_and_takes_out() {
        let mut s = Selection::default();
        s.click(1, Click::Only, &order());
        assert_eq!(s.click(4, Click::Toggle, &order()), Some(4));
        assert_eq!(s.click(6, Click::Toggle, &order()), Some(6));
        assert_eq!(s.in_order(&order()), vec![1, 4, 6]);
        assert!(s.is_multiple());
        // Taking out the current one: the last one still selected becomes current.
        assert_eq!(s.click(6, Click::Toggle, &order()), Some(4));
        assert_eq!(s.in_order(&order()), vec![1, 4]);
        assert_eq!(s.click(4, Click::Toggle, &order()), Some(1));
        // Taking out the last one: nothing left.
        assert_eq!(s.click(1, Click::Toggle, &order()), None);
        assert_eq!(s.len(), 0);
    }

    #[test]
    fn shift_click_selects_a_range_across_the_groups() {
        let mut s = Selection::default();
        s.click(1, Click::Only, &order());
        // From today's 1 to the older 6: across yesterday's group.
        assert_eq!(s.click(6, Click::Range, &order()), Some(6));
        assert_eq!(s.in_order(&order()), vec![1, 2, 3, 4, 5, 6]);
        // Another Shift+click starts again from the anchor (1), upwards too.
        s.click(0, Click::Range, &order());
        assert_eq!(s.in_order(&order()), vec![0, 1]);
        // Shift+click with nothing selected: that message.
        let mut empty = Selection::default();
        assert_eq!(empty.click(2, Click::Range, &order()), Some(2));
        assert_eq!(empty.in_order(&order()), vec![2]);
    }

    #[test]
    fn a_range_starts_from_the_last_ctrl_click() {
        let mut s = Selection::default();
        s.click(0, Click::Only, &order());
        s.click(5, Click::Toggle, &order());
        s.click(7, Click::Range, &order());
        assert_eq!(s.in_order(&order()), vec![5, 6, 7]);
    }

    #[test]
    fn a_range_whose_anchor_left_the_list_is_a_plain_click() {
        let mut s = Selection::default();
        s.click(9, Click::Only, &[9, 1, 2]);
        assert_eq!(s.click(2, Click::Range, &order()), Some(2));
        assert_eq!(s.in_order(&order()), vec![2]);
    }

    #[test]
    fn right_click_keeps_the_selection_or_selects_that_message() {
        let mut s = Selection::default();
        s.click(1, Click::Only, &order());
        s.click(3, Click::Range, &order());
        assert!(!s.context(&2), "a message of the selection keeps it");
        assert_eq!(s.in_order(&order()), vec![1, 2, 3]);
        assert!(s.context(&6), "another message is selected alone");
        assert_eq!(s.in_order(&order()), vec![6]);
    }

    #[test]
    fn select_all() {
        let mut s = Selection::default();
        s.all(&order());
        assert_eq!(s.len(), 8);
        assert_eq!(s.in_order(&order()), order());
    }

    #[test]
    fn it_follows_the_message_opened_elsewhere() {
        let mut s = Selection::default();
        s.click(1, Click::Only, &order());
        s.click(4, Click::Range, &order());
        s.follow(Some(&4));
        assert_eq!(s.len(), 4, "the current message is part of it: kept");
        // The arrows (or a move) opened 7: that one alone.
        s.follow(Some(&7));
        assert_eq!(s.in_order(&order()), vec![7]);
        s.follow(None);
        assert_eq!(s.len(), 0);
    }

    #[test]
    fn when_the_list_changes_what_left_it_leaves_the_selection() {
        let mut s = Selection::default();
        s.click(1, Click::Only, &order());
        s.click(5, Click::Range, &order());
        // 2 and 3 were moved away; 5 is the message open.
        let now = vec![0, 1, 4, 5, 6, 7];
        s.retain_listed(&now, Some(&5));
        assert_eq!(s.in_order(&now), vec![1, 4, 5]);
        // The message open stays selected even when it left the list (it stays in the pane).
        s.retain_listed(&[0, 6, 7], Some(&5));
        assert_eq!(s.in_order(&[0, 6, 7]), vec![5]);
    }

    #[test]
    fn the_message_after_those_removed() {
        let o = order();
        assert_eq!(next_after(&o, &[2, 3]), Some(4));
        assert_eq!(next_after(&o, &[3, 1]), Some(4), "after the last one removed, in the list's order");
        assert_eq!(next_after(&o, &[6, 7]), Some(5), "at the end: the one before");
        assert_eq!(next_after(&o, &o), None);
        assert_eq!(next_after(&o, &[42]), None, "not in the list");
        assert_eq!(next_after(&o, &[1, 4]), Some(5), "the first one after the last removed");
    }

    #[test]
    fn messages_are_grouped_by_folder() {
        let k = |account: u32, folder: &str, uid: u32| MessageKey { account: AccountId(account), folder: folder.to_owned(), uid };
        let keys = vec![k(1, "INBOX", 5), k(2, "INBOX", 7), k(1, "INBOX", 6), k(1, "Archive", 1), k(1, "INBOX", 5)];
        assert_eq!(
            by_folder(&keys),
            vec![(AccountId(1), "INBOX".to_owned(), vec![5, 6]), (AccountId(2), "INBOX".to_owned(), vec![7]), (AccountId(1), "Archive".to_owned(), vec![1])]
        );
    }

    #[test]
    fn the_kind_of_click() {
        assert_eq!(Click::of(false, false), Click::Only);
        assert_eq!(Click::of(true, false), Click::Toggle);
        assert_eq!(Click::of(false, true), Click::Range);
        assert_eq!(Click::of(true, true), Click::Range);
    }
}
