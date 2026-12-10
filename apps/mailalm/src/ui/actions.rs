//! The actions on the messages selected: one, or several (Ctrl+click, Shift+click, Ctrl+A). The
//! command bar, the right-click menu of the list, the reading pane and the panel of several
//! messages call the same functions here. The engine's changes take a folder and its UIDs: the
//! messages are grouped by folder (`selection::by_folder`); snooze and follow-ups take one message
//! at a time, so they are sent for each.

use egui::{Button, Frame, Margin, RichText, ScrollArea, Sense, Ui, Vec2, vec2};
use mailalm_engine::{Command, RuleCommand, SenderCommand};
use mailalm_model::{AccountId, Change, FolderRole, Provider};

use super::selection::by_folder;
use super::{MailApp, MenuPlace, display_name, folder_icon, menu_item, menu_of, pane_button};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::local::LOCAL;
use crate::mailbox::MessageKey;
use crate::rule_form::{block_rule, blocked_by};
use crate::theme as t;

/// One whole sentence per folder that an account lacks, for the translation.
fn no_such_folder(role: FolderRole) -> &'static str {
    match role {
        FolderRole::Archive => tr("This account has no Archive folder."),
        FolderRole::Junk => tr("This account has no Junk folder."),
        FolderRole::Trash => tr("This account has no Trash folder."),
        FolderRole::Inbox => tr("This account has no Inbox."),
        _ => tr("This account has no such folder."),
    }
}

impl MailApp {
    /// The messages the actions apply to: every one selected, in the list's order; else the
    /// message open.
    pub(super) fn targets(&self) -> Vec<MessageKey> {
        if self.selection.is_multiple() { self.selection.in_order(&self.list.order) } else { self.selected.clone().into_iter().collect() }
    }

    /// [`Self::targets`], or says that a message must be selected first.
    fn targets_or_say(&mut self) -> Option<Vec<MessageKey>> {
        let keys = self.targets();
        if keys.is_empty() {
            self.say(tr("Select a message first."));
            return None;
        }
        Some(keys)
    }

    /// Moves the messages to their account's folder of `role` (Archive, Junk, Inbox…).
    pub(super) fn move_selected(&mut self, role: FolderRole) {
        let Some(keys) = self.targets_or_say() else { return };
        let mut moves: Vec<(MessageKey, String)> = Vec::new();
        let (mut missing, mut there) = (false, false);
        for k in keys {
            match self.boxes.account(k.account).and_then(|s| s.folder_with_role(role)).map(|f| f.path.clone()) {
                Some(to) if to == k.folder => there = true,
                Some(to) => moves.push((k, to)),
                None => missing = true,
            }
        }
        if !moves.is_empty() {
            self.move_many(moves);
        }
        if missing {
            self.say(no_such_folder(role));
        } else if there && self.selection.len() <= 1 {
            self.say(tr("The message is already there."));
        }
    }

    /// Moves each message to its folder: the next one in the list is opened, a change sent for
    /// each folder and destination.
    pub(super) fn move_many(&mut self, moves: Vec<(MessageKey, String)>) {
        let keys: Vec<MessageKey> = moves.iter().map(|(k, _)| k.clone()).collect();
        self.select_after_removal_of(&keys);
        let mut destinations: Vec<(AccountId, String)> = Vec::new();
        for (k, to) in &moves {
            if !destinations.iter().any(|(a, d)| *a == k.account && d == to) {
                destinations.push((k.account, to.clone()));
            }
        }
        for (account, to) in destinations {
            let going: Vec<MessageKey> = moves.iter().filter(|(k, d)| k.account == account && *d == to).map(|(k, _)| k.clone()).collect();
            for (account, folder, uids) in by_folder(&going) {
                self.send(account, Command::Apply(Change::Move { folder, uids, to: to.clone() }));
            }
        }
        for k in &keys {
            self.drop_hit(k);
        }
    }

    /// Delete: to the account's Trash; from the Trash (or an account without one), for good after
    /// a confirmation. Gmail's Trash empties itself.
    pub(super) fn delete_selected(&mut self) {
        let Some(keys) = self.targets_or_say() else { return };
        self.delete_keys(keys);
    }

    /// [`Self::delete_selected`] for these messages (the list's Trash button on a message's line).
    pub(super) fn delete_keys(&mut self, keys: Vec<MessageKey>) {
        let mut to_trash: Vec<(MessageKey, String)> = Vec::new();
        let mut for_good: Vec<MessageKey> = Vec::new();
        let mut gmail_trash = false;
        for k in keys {
            let state = self.boxes.account(k.account);
            let in_trash = state.and_then(|s| s.folder(&k.folder)).is_some_and(|f| f.role == FolderRole::Trash);
            if in_trash && self.account(k.account).is_some_and(|a| a.provider == Provider::Gmail) {
                // MailALM asks Google only for gmail.modify, which cannot delete for good.
                gmail_trash = true;
                continue;
            }
            match state.and_then(|s| s.folder_with_role(FolderRole::Trash)).map(|f| f.path.clone()) {
                Some(trash) if !in_trash => to_trash.push((k, trash)),
                // In the Trash, or no Trash at all: deleted for good, after a confirmation.
                _ => for_good.push(k),
            }
        }
        if gmail_trash {
            self.say(tr("Gmail empties its Trash by itself after 30 days: MailALM does not delete Gmail messages for good."));
        }
        if !to_trash.is_empty() {
            self.move_many(to_trash);
        }
        if !for_good.is_empty() {
            self.confirm_delete = Some(for_good);
        }
    }

    /// Right-click on an account's Trash, Empty Trash…: every message MailALM has listed in it,
    /// deleted for good after the confirmation.
    pub(super) fn empty_trash(&mut self, account: AccountId, path: &str) {
        let listed = self.boxes.account(account).and_then(|s| s.summaries.get(path)).map(|list| list.iter().map(|s| s.uid).collect::<Vec<u32>>());
        match listed {
            None => {
                // Not read from the cache yet: it is asked for.
                self.send(account, Command::View(path.to_owned()));
                self.say(tr("MailALM is still reading this Trash: try again in a moment."));
            }
            Some(uids) if uids.is_empty() => self.say(tr("The Trash is already empty.")),
            Some(uids) => self.confirm_delete = Some(uids.into_iter().map(|uid| MessageKey { account, folder: path.to_owned(), uid }).collect()),
        }
    }

    /// Deletes the messages for good (confirmed).
    pub(super) fn delete_for_good(&mut self, keys: &[MessageKey]) {
        self.select_after_removal_of(keys);
        for (account, folder, uids) in by_folder(keys) {
            self.send(account, Command::Apply(Change::Delete { folder, uids }));
        }
        for k in keys {
            self.drop_hit(k);
        }
    }

    pub(super) fn set_flag(&mut self, flagged: bool) {
        let Some(keys) = self.targets_or_say() else { return };
        self.flag_keys(&keys, flagged);
    }

    /// Flags these messages, or clears their flag (the flag on a message's line in the list).
    pub(super) fn flag_keys(&mut self, keys: &[MessageKey], flagged: bool) {
        for (account, folder, uids) in by_folder(keys) {
            self.send(account, Command::Apply(Change::SetFlagged { folder, uids, flagged }));
        }
        for k in keys {
            self.mark_hit(k, |s| s.flags.flagged = flagged);
        }
    }

    pub(super) fn set_seen(&mut self, seen: bool) {
        let Some(keys) = self.targets_or_say() else { return };
        for (account, folder, uids) in by_folder(&keys) {
            self.send(account, Command::Apply(Change::SetSeen { folder, uids, seen }));
        }
        for k in &keys {
            self.mark_hit(k, |s| s.flags.seen = seen);
        }
    }

    // ---- junk ----

    /// The Junk menu: 0 report junk, 1 not junk, 2 block sender, 3 never block sender. Outlook
    /// reports the messages to Outlook.com (Graph `reportMessage`, which also moves them); Gmail
    /// reports them as spam (its SPAM label) and blocks or allows senders with Gmail filters; IMAP
    /// moves the messages.
    pub(super) fn junk_action(&mut self, n: usize) {
        let Some(keys) = self.targets_or_say() else { return };
        match n {
            0 | 1 => self.mark_junk(&keys, n == 0),
            _ => self.set_senders(&keys, n == 2),
        }
    }

    /// Reports the messages as junk (or not): to their server for Outlook and Gmail, moved to the
    /// Junk folder (or back to the Inbox) elsewhere.
    fn mark_junk(&mut self, keys: &[MessageKey], junk: bool) {
        let mut report: Vec<MessageKey> = Vec::new();
        let mut moves: Vec<(MessageKey, String)> = Vec::new();
        let mut note: Option<&'static str> = None;
        let mut gmail = false;
        for k in keys {
            let provider = self.account(k.account).map(|a| a.provider);
            let state = self.boxes.account(k.account);
            let role = state.and_then(|s| s.folder(&k.folder)).map(|f| f.role);
            if matches!(provider, Some(Provider::Outlook | Provider::Gmail)) {
                if !junk && role != Some(FolderRole::Junk) {
                    note = Some(tr("Only a message in Junk can be marked as not junk."));
                } else if junk && role == Some(FolderRole::Junk) {
                    note = Some(tr("The message is already in Junk."));
                } else {
                    gmail |= provider == Some(Provider::Gmail) && report.is_empty();
                    report.push(k.clone());
                }
                continue;
            }
            let wanted = if junk { FolderRole::Junk } else { FolderRole::Inbox };
            match state.and_then(|s| s.folder_with_role(wanted)).map(|f| f.path.clone()) {
                Some(to) if to == k.folder => note = Some(tr("The message is already there.")),
                Some(to) => moves.push((k.clone(), to)),
                None => note = Some(no_such_folder(wanted)),
            }
        }
        let mut gone: Vec<MessageKey> = report.clone();
        gone.extend(moves.iter().map(|(k, _)| k.clone()));
        if gone.is_empty() {
            if let Some(text) = note {
                self.say(text);
            }
            return;
        }
        self.select_after_removal_of(&gone);
        for (account, folder, uids) in by_folder(&report) {
            self.send(account, Command::Apply(Change::MarkJunk { folder, uids, junk }));
        }
        for k in &report {
            self.drop_hit(k);
        }
        if !moves.is_empty() {
            self.move_many(moves);
        }
        if !report.is_empty() {
            self.say(match (gmail, junk) {
                (true, true) => tr("Reported to Gmail as spam, and moved to Spam."),
                (true, false) => tr("Reported to Gmail as not spam, and moved back to the Inbox."),
                (false, true) => tr("Reported to Outlook.com as junk, and moved to Junk."),
                (false, false) => tr("Reported to Outlook.com as not junk, and moved back to the Inbox."),
            });
        }
    }

    /// Gmail: blocks the senders of the messages (a filter to Spam, and the messages reported as
    /// spam), or makes sure their messages never go to Spam (a filter too). The other accounts
    /// keep no blocked senders: what to do instead is said.
    fn set_senders(&mut self, keys: &[MessageKey], block: bool) {
        let mut senders: Vec<(AccountId, String)> = Vec::new();
        // Outlook senders to block with a rule.
        let mut outlook: Vec<(AccountId, String)> = Vec::new();
        let mut report: Vec<MessageKey> = Vec::new();
        let mut note: Option<&'static str> = None;
        let mut imap_rule = false;
        for k in keys {
            match (self.account(k.account).map(|a| a.provider), block) {
                (Some(Provider::Gmail), _) => {
                    let from = self.summary_of(k).map(|s| s.from.address.trim().to_owned()).filter(|a| mailalm_mime::address_is_valid(a));
                    let Some(from) = from else {
                        note = Some(tr("This message has no sender address."));
                        continue;
                    };
                    if !senders.contains(&(k.account, from.clone())) {
                        senders.push((k.account, from));
                    }
                    let in_junk = self.boxes.account(k.account).and_then(|s| s.folder(&k.folder)).is_some_and(|f| f.role == FolderRole::Junk);
                    if in_junk != block {
                        report.push(k.clone());
                    }
                }
                // Microsoft's API cannot change Outlook.com's list of blocked senders: the sender
                // is blocked by an inbox rule on the server ("From … → Junk Email", as Settings
                // makes them), and the message is reported as junk, which moves it there.
                (Some(Provider::Outlook), true) => {
                    let from = self.summary_of(k).map(|s| s.from.address.trim().to_lowercase()).filter(|a| mailalm_mime::address_is_valid(a));
                    let Some(from) = from else {
                        note = Some(tr("This message has no sender address."));
                        continue;
                    };
                    if !outlook.contains(&(k.account, from.clone())) {
                        outlook.push((k.account, from));
                    }
                    let in_junk = self.boxes.account(k.account).and_then(|s| s.folder(&k.folder)).is_some_and(|f| f.role == FolderRole::Junk);
                    if !in_junk {
                        report.push(k.clone());
                    }
                }
                (Some(Provider::Imap(_)), true) => {
                    note = Some(tr("An IMAP server keeps no blocked senders: make a MailALM rule that moves this sender's messages to Junk."));
                    imap_rule = true;
                }
                (None, _) => note = Some(tr("Mail kept on this PC has no junk folder.")),
                (_, false) => note = Some(tr("Only a blocked sender can be unblocked: Settings, Junk and rules lists the rules about senders.")),
            }
        }
        for (account, address) in &senders {
            let command = if block { SenderCommand::Block(address.clone()) } else { SenderCommand::Allow(address.clone()) };
            self.engine.send(*account, Command::Senders(command));
        }
        // The Outlook senders: a rule each, unless one already blocks it.
        let mut blocked: Vec<String> = Vec::new();
        for (account, address) in &outlook {
            let (junk, known) = {
                let state = self.boxes.account(*account);
                let junk = state.and_then(|s| s.folder_with_role(FolderRole::Junk)).map(|f| f.path.clone());
                let known = match (&junk, state.and_then(|s| s.rules.as_ref())) {
                    (Some(junk), Some(rules)) => rules.iter().any(|r| blocked_by(r, junk) == Some(address.as_str())),
                    _ => false,
                };
                (junk, known)
            };
            let Some(junk) = junk else {
                note = Some(tr("This account has no Junk folder: MailALM can't move a sender's mail there."));
                continue;
            };
            if known || self.engine.send(*account, Command::Rules(RuleCommand::Save(Box::new(block_rule(address, &junk, Provider::Outlook))))) {
                blocked.push(address.clone());
            } else {
                note = Some(tr("The account is not running: nothing was done."));
            }
        }
        if !report.is_empty() {
            self.select_after_removal_of(&report);
            for (account, folder, uids) in by_folder(&report) {
                self.send(account, Command::Apply(Change::MarkJunk { folder, uids, junk: block }));
            }
            for k in &report {
                self.drop_hit(k);
            }
        }
        if senders.is_empty() && !blocked.is_empty() {
            match blocked.as_slice() {
                [address] => self.say(trf!("{address} is blocked: an Outlook.com rule sends its messages to Junk Email, also when MailALM is closed. Settings lists the blocked senders.", address = address)),
                many => self.say(trf!("{count} senders are blocked: Outlook.com rules send their messages to Junk Email, also when MailALM is closed. Settings lists the blocked senders.", count = many.len())),
            }
            return;
        }
        match (senders.as_slice(), block) {
            ([(_, address)], true) => self.say(trf!("{address} is blocked: a Gmail filter sends its messages to Spam. Settings lists the blocked senders.", address = address)),
            ([(_, address)], false) => self.say(trf!("Gmail will never send {address}'s messages to Spam (a Gmail filter). Settings lists the allowed senders.", address = address)),
            ([], _) => {
                if let Some(text) = note {
                    self.say(text);
                }
            }
            (many, true) => self.say(trf!("{count} senders are blocked: Gmail filters send their messages to Spam. Settings lists the blocked senders.", count = many.len())),
            (many, false) => self.say(trf!("Gmail will never send these {count} senders' messages to Spam (Gmail filters). Settings lists the allowed senders.", count = many.len())),
        }
        // IMAP: the rule editor opens, filled from the message open.
        if imap_rule && senders.is_empty() {
            self.rule_from_message();
        }
    }

    // ---- menus ----

    /// Junk ▾: report, block, unsubscribe, not junk, never block; what each provider does.
    pub(super) fn junk_menu(&mut self, ui: &mut Ui, place: MenuPlace) {
        let mut junk: Option<usize> = None;
        let mut leave = false;
        let can_leave = !self.selection.is_multiple() && self.reading.as_ref().and_then(|r| r.parsed.as_ref()).is_some_and(|p| p.unsubscribe.is_some());
        menu_of(ui, place, Icon::Shield, tr("Junk"), |ui| {
            ui.set_min_width(270.0);
            if ui.add(Button::new((icons::atom_sized(Icon::Alert, 16.0), tr("Report junk"))).shortcut_text("Ctrl+J").gap(10.0)).clicked() {
                junk = Some(0);
                ui.close();
            }
            if menu_item(ui, Icon::Ban, tr("Block sender"), true) {
                junk = Some(2);
            }
            if menu_item(ui, Icon::Unsubscribe, tr("Unsubscribe…"), can_leave) {
                leave = true;
            }
            if menu_item(ui, Icon::Check, tr("Not junk"), true) {
                junk = Some(1);
            }
            if menu_item(ui, Icon::ShieldCheck, tr("Never block sender"), true) {
                junk = Some(3);
            }
            ui.separator();
            Frame::new().fill(t::ok_bg()).corner_radius(6).inner_margin(Margin::same(8)).show(ui, |ui| {
                ui.label(RichText::new(tr("Outlook: reported to Outlook.com, which moves the message; senders are blocked by Outlook.com rules.")).size(12.0).color(t::ok()));
                ui.label(RichText::new(tr("Gmail: reported to Gmail as spam; senders are blocked or allowed by Gmail filters.")).size(12.0).color(t::ok()));
            });
            ui.label(RichText::new(tr("IMAP: moved to the server's Junk folder.")).size(11.0).color(t::muted()));
        });
        if let Some(n) = junk {
            self.junk_action(n);
        }
        if leave {
            self.ask_unsubscribe();
        }
    }

    /// Move ▾: the folders of the messages' account, and a rule from the message.
    pub(super) fn move_menu(&mut self, ui: &mut Ui, place: MenuPlace) {
        let keys = self.targets();
        let account = keys.first().map(|k| k.account).filter(|a| keys.iter().all(|k| k.account == *a));
        let current = if keys.len() == 1 { keys.first().map(|k| k.folder.clone()) } else { None };
        let folders: Vec<(String, String, usize, Icon)> = account
            .and_then(|a| self.boxes.account(a))
            .map(|s| s.folders.iter().map(|f| (f.path.clone(), display_name(f.role, f.name()), f.depth(), folder_icon(f))).collect())
            .unwrap_or_default();
        let several_accounts = !keys.is_empty() && account.is_none();
        let can_rule = keys.len() == 1 && account.is_some_and(|a| a != LOCAL);
        let mut chosen: Option<String> = None;
        let mut make_rule = false;
        menu_of(ui, place, Icon::Folder, tr("Move"), |ui| {
            if several_accounts {
                ui.label(RichText::new(tr("Select messages of one account to move them to one of its folders.")).color(t::faint()));
                return;
            }
            if folders.is_empty() {
                ui.label(RichText::new(tr("Select a message first.")).color(t::faint()));
                return;
            }
            ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for (path, name, depth, icon) in &folders {
                    let label = format!("{}{}", "    ".repeat(*depth), name);
                    if ui.add_enabled(current.as_deref() != Some(path.as_str()), Button::new((icons::atom_sized(*icon, 16.0), label)).gap(10.0)).clicked() {
                        chosen = Some(path.clone());
                        ui.close();
                    }
                }
            });
            if can_rule {
                ui.separator();
                if ui.button(tr("Create a rule from this message…")).on_hover_text(tr("A rule for this sender's messages, in Settings, Junk and rules")).clicked() {
                    make_rule = true;
                    ui.close();
                }
            }
        });
        if let Some(to) = chosen {
            let moves: Vec<(MessageKey, String)> = keys.into_iter().filter(|k| k.folder != to).map(|k| (k, to.clone())).collect();
            if !moves.is_empty() {
                self.move_many(moves);
            }
        }
        if make_rule {
            self.rule_from_message();
        }
    }

    /// Flag ▾: flag, clear the flag, remind me if no reply; the categories to come.
    pub(super) fn flag_menu(&mut self, ui: &mut Ui, place: MenuPlace) {
        let mut flag: Option<bool> = None;
        menu_of(ui, place, Icon::Flag, tr("Flag"), |ui| {
            if menu_item(ui, Icon::Flag, tr("Flag the message"), true) {
                flag = Some(true);
            }
            if menu_item(ui, Icon::Close, tr("Clear the flag"), true) {
                flag = Some(false);
            }
            ui.separator();
            self.follow_up_menu(ui);
            ui.separator();
            ui.label(RichText::new(tr("Categories")).color(t::faint()))
                .on_hover_text(tr("Setting Outlook categories and Gmail labels on a message isn't possible in MailALM yet: the search finds them (category:name)."));
        });
        if let Some(f) = flag {
            self.set_flag(f);
        }
    }

    /// ··· in the command bar: mark as read or unread, sync the folder, export.
    pub(super) fn more_menu(&mut self, ui: &mut Ui) {
        let mut more: Option<usize> = None;
        let button = Button::new(icons::atom_sized(Icon::More, 16.0)).frame_when_inactive(false).min_size(Vec2::splat(super::BAR_BUTTON)).corner_radius(super::BAR_RADIUS);
        let (response, _) = egui::menu::MenuButton::from_button(button).ui(ui, |ui| {
            for (n, icon, item) in [(0, Icon::Check, tr("Mark as read")), (1, Icon::Mail, tr("Mark as unread")), (2, Icon::Refresh, tr("Sync this folder now"))] {
                if menu_item(ui, icon, item, true) {
                    more = Some(n);
                }
            }
            ui.separator();
            self.export_menu(ui);
        });
        let _ = response.on_hover_text(tr("More"));
        match more {
            Some(0) => self.set_seen(true),
            Some(1) => self.set_seen(false),
            Some(_) => {
                if let super::View::Folder(id, folder) = self.view.clone()
                    && let Some(p) = self.folder_path(id, &folder)
                {
                    self.send(id, Command::View(p));
                }
            }
            None => {}
        }
    }

    /// The right-click menu of a message of the list: the actions on the selection (the message
    /// right-clicked, or every one selected when it is one of them).
    pub(super) fn message_menu(&mut self, ui: &mut Ui) {
        let keys = self.targets();
        if keys.is_empty() {
            ui.close();
            return;
        }
        let single = keys.len() == 1;
        let any_unread = keys.iter().any(|k| self.summary_of(k).is_some_and(|s| !s.flags.seen));
        let all_flagged = keys.iter().all(|k| self.summary_of(k).is_some_and(|s| s.flags.flagged));
        // In a Trash (not Gmail's), Delete is for good: said so.
        let for_good = keys.iter().all(|k| {
            let in_trash = self.boxes.account(k.account).and_then(|s| s.folder(&k.folder)).is_some_and(|f| f.role == FolderRole::Trash);
            in_trash && self.account(k.account).is_some_and(|a| a.provider != Provider::Gmail)
        });
        ui.set_min_width(220.0);
        if !single {
            ui.label(RichText::new(trf!("{count} messages selected", count = keys.len())).size(11.0).color(t::faint()));
            ui.separator();
        }
        if menu_item(ui, Icon::Reply, tr("Reply"), single) {
            self.reply(false, false);
        }
        if menu_item(ui, Icon::ReplyAll, tr("Reply all"), single) {
            self.reply(true, false);
        }
        if menu_item(ui, Icon::Forward, tr("Forward"), single) {
            self.reply(false, true);
        }
        ui.separator();
        if menu_item(ui, Icon::Archive, tr("Archive"), true) {
            self.move_selected(FolderRole::Archive);
        }
        if menu_item(ui, Icon::Trash, if for_good { tr("Delete for good…") } else { tr("Delete") }, true) {
            self.delete_selected();
        }
        if any_unread {
            if menu_item(ui, Icon::Check, tr("Mark as read"), true) {
                self.set_seen(true);
            }
        } else if menu_item(ui, Icon::Mail, tr("Mark as unread"), true) {
            self.set_seen(false);
        }
        if all_flagged {
            if menu_item(ui, Icon::Flag, tr("Clear the flag"), true) {
                self.set_flag(false);
            }
        } else if menu_item(ui, Icon::Flag, tr("Flag the message"), true) {
            self.set_flag(true);
        }
        ui.separator();
        self.move_menu(ui, MenuPlace::Sub);
        self.junk_menu(ui, MenuPlace::Sub);
        self.snooze_menu(ui, MenuPlace::Sub);
        self.follow_up_menu(ui);
    }

    /// The reading pane while several messages are selected: how many, and the actions on all.
    pub(super) fn selection_pane(&mut self, ui: &mut Ui) {
        let count = self.selection.len();
        let mut clear = false;
        egui::CentralPanel::default().frame(Frame::new().fill(t::panel()).inner_margin(Margin::symmetric(24, 18))).show(ui, |ui| {
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                icons::paint_with(ui.painter(), r, Icon::Mail, t::faint(), 1.4);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(trf!("{count} messages selected", count = count)).font(fonts::bold(20.0)));
                    ui.label(RichText::new(tr("Ctrl+click adds or takes out a message, Shift+click selects a range. These actions apply to all of them.")).size(12.0).color(t::muted()));
                });
            });
            ui.add_space(16.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                ui.spacing_mut().button_padding = vec2(10.0, 6.0);
                if ui.add(pane_button(Icon::Archive, tr("Archive"))).clicked() {
                    self.move_selected(FolderRole::Archive);
                }
                if ui.add(pane_button(Icon::Trash, tr("Delete"))).clicked() {
                    self.delete_selected();
                }
                if ui.add(pane_button(Icon::Check, tr("Mark as read"))).clicked() {
                    self.set_seen(true);
                }
                if ui.add(pane_button(Icon::Mail, tr("Mark as unread"))).clicked() {
                    self.set_seen(false);
                }
                if ui.add(pane_button(Icon::Flag, tr("Flag the message"))).clicked() {
                    self.set_flag(true);
                }
                if ui.add(pane_button(Icon::Close, tr("Clear the flag"))).clicked() {
                    self.set_flag(false);
                }
                self.move_menu(ui, MenuPlace::Pane);
                self.junk_menu(ui, MenuPlace::Pane);
                self.snooze_menu(ui, MenuPlace::Pane);
            });
            ui.add_space(12.0);
            if ui.add(Button::new(RichText::new(tr("Clear the selection")).color(t::accent_text())).frame_when_inactive(false)).clicked() {
                clear = true;
            }
        });
        if clear && let Some(k) = self.selected.clone() {
            self.reading = None;
            self.select(k);
        }
    }
}
