//! MailALM's settings: the accounts (without their passwords, which are in the system's keychain)
//! in `%APPDATA%\MailALM\settings.json`, the pictures of the signatures and templates beside it
//! (`writing-pictures`, `signatures::pictures`); the cache in `%LOCALAPPDATA%\MailALM\cache`.

use std::path::{Path, PathBuf};

use mailalm_model::{Account, AccountId};
use serde::{Deserialize, Serialize};

use crate::i18n::{Language, tr, trf};
use crate::signatures::Writing;
use crate::theme::ThemeChoice;

/// The settings file's format. 1: every account is hidden from the MCP until the user shows it
/// (a file without a version was written before, and its accounts are hidden once as it is read:
/// [`Settings::upgrade`]).
const VERSION: u32 = 1;

/// A settings file's format ([`VERSION`]); new settings are of the current one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Version(u32);

impl Default for Version {
    fn default() -> Self {
        Version(VERSION)
    }
}

/// The format of a file written before the versions.
fn unversioned() -> Version {
    Version(0)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    /// The file's format.
    #[serde(default = "unversioned")]
    pub version: Version,
    #[serde(default)]
    pub accounts: Vec<Account>,
    /// The next account's id (ids are never reused: a cache left behind is never mistaken for a
    /// new account's).
    #[serde(default)]
    pub next_id: u32,
    /// Searches kept as search folders (PLAN.md, section 6).
    #[serde(default)]
    pub saved_searches: Vec<mailalm_model::SavedSearch>,
    /// Each account's signature, templates and quick replies (C4).
    #[serde(default)]
    pub writing: Vec<Writing>,
    /// How long a message sent waits, with its Undo button (C1): 5 to 30 seconds; 0 is the
    /// default (10).
    #[serde(default)]
    pub undo_send_seconds: u32,
    /// New messages are written in plain text rather than rich text.
    #[serde(default)]
    pub plain_text: bool,
    /// Antidote's Anti-Oups! checks each message before it is sent (when Antidote is installed).
    #[serde(default)]
    pub anti_oups: bool,
    /// Senders whose pictures from the internet are loaded without asking (addresses, lower
    /// case).
    #[serde(default)]
    pub picture_senders: Vec<String>,
    /// Addresses seen in mail that the people search no longer offers (the × of its rows; lower
    /// case). A contact's address is offered all the same.
    #[serde(default)]
    pub forgotten_addresses: Vec<String>,
    /// Dark, light, or as Windows is set.
    #[serde(default)]
    pub theme: ThemeChoice,
    /// The interface's language (English by default).
    #[serde(default)]
    pub language: Language,
    /// MCP access is on: MailALM listens on 127.0.0.1 for `mailalm-mcp` (PLAN.md, section 11). Off
    /// by default.
    #[serde(default)]
    pub mcp_enabled: bool,
    /// The accounts the MCP may not see.
    #[serde(default)]
    pub mcp_hidden: Vec<AccountId>,
    /// The new-mail popup (Settings, Notifications).
    #[serde(default)]
    pub popup: Popup,
    /// The calendars unticked in the calendar's folder pane (account, calendar id): they stay
    /// hidden the next time MailALM opens.
    #[serde(default)]
    pub hidden_calendars: Vec<(AccountId, String)>,
    /// The senders' pictures instead of their initials (Settings, Security).
    #[serde(default)]
    pub sender_pictures: SenderPictures,
    /// Why nothing is written in the settings file in this session: it could not be read as
    /// MailALM started, and writing would replace every account it holds.
    #[serde(skip)]
    read_only: Option<String>,
}

/// The senders' pictures (`senders.rs`): where they may be looked for, each source with its own
/// switch, in the order they are tried. At a new install, pictures are on with the sources that
/// stay in the user's accounts (contacts, directory), and every source that asks the internet is
/// off (BIMI, Gravatar, the website's icon and its icon hosted elsewhere): the user's choice of
/// 2026-12-10. A settings file that has the switches keeps them; a switch it lacks reads as at a
/// new install (`website_elsewhere`, newer than the others: off).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SenderPictures {
    /// Pictures instead of initials at all: off, nothing is looked up or shown.
    pub on: bool,
    /// The photos of the user's contacts (Gmail: its Contacts and Other contacts).
    pub contacts: bool,
    /// The photos of the organization's directory (Google Workspace).
    pub directory: bool,
    /// The logo a domain publishes with BIMI.
    pub bimi: bool,
    /// The picture a person put on Gravatar (Gravatar is told a fingerprint of the address).
    pub gravatar: bool,
    /// The icon of the sender's own website (that site sees the user's IP address).
    pub website: bool,
    /// With `website`: the icon the sender's site declares on its home page on another domain (a
    /// CDN); that host sees the user's IP address and which site's icon is asked. Only an address
    /// the sender's home page names, never one from a message (the user's choice of 2026-12-10).
    pub website_elsewhere: bool,
}

impl Default for SenderPictures {
    fn default() -> Self {
        Self { on: true, contacts: true, directory: true, bimi: false, gravatar: false, website: false, website_elsewhere: false }
    }
}

impl SenderPictures {
    /// Every switch on: what the tests of the sources that ask the internet look up with.
    #[cfg(test)]
    pub(crate) fn all_on() -> Self {
        Self { on: true, contacts: true, directory: true, bimi: true, gravatar: true, website: true, website_elsewhere: true }
    }
}

/// The new-mail popup, as eM Client's: on by default.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Popup {
    /// New mail in an Inbox shows in the bottom-right corner of the screen.
    pub on: bool,
    /// Seconds before it hides itself; 0: it stays until it is closed.
    pub seconds: u32,
    /// It shows also while MailALM's window is in front.
    pub when_in_front: bool,
    /// The accounts whose new mail shows no popup.
    pub quiet: Vec<AccountId>,
}

impl Default for Popup {
    fn default() -> Self {
        Self { on: true, seconds: 8, when_in_front: false, quiet: Vec::new() }
    }
}

impl Settings {
    fn dir() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("MailALM"))
    }

    fn file() -> Option<PathBuf> {
        Self::dir().map(|d| d.join("settings.json"))
    }

    /// The folder of the signatures' and templates' pictures, beside the settings file (each
    /// account's in a folder of its own, `signatures::pictures`).
    pub fn writing_pictures_dir() -> Option<PathBuf> {
        Self::dir().map(|d| d.join("writing-pictures"))
    }

    /// Reads the pictures of each account's signature and templates; a warning when some could
    /// not be (they are left out).
    fn load_writing_pictures(&mut self) -> Option<String> {
        let base = Self::writing_pictures_dir()?;
        let mut unread = 0usize;
        for w in &mut self.writing {
            let (pictures, missing) = crate::signatures::pictures::load(&base, w);
            w.pictures = pictures;
            unread += missing;
        }
        (unread > 0).then(|| trf!("{count} pictures of the signatures and templates could not be read: they are left out.", count = unread))
    }

    /// MailALM's folder on this PC (`%LOCALAPPDATA%\MailALM`): the cache, and what only this PC
    /// needs.
    pub fn local_dir() -> PathBuf {
        dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("MailALM")
    }

    /// The cache's folder.
    pub fn cache_dir() -> PathBuf {
        Self::local_dir().join("cache")
    }

    /// The settings saved, or none. A damaged file is kept aside (`settings.json.damaged`) so
    /// nothing is lost, and MailALM starts without accounts. A file that could not be read (held
    /// by another program, say) is never written over in this session. Either way the next
    /// account id stays above every id the cache still knows ([`highest_id_used`]).
    pub fn load() -> (Self, Option<String>) {
        let Some(path) = Self::file() else { return (Self::default(), None) };
        let used = highest_id_used(&Self::cache_dir());
        let fresh = || Self { next_id: used.saturating_add(1), ..Self::default() };
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (fresh(), None),
            Err(e) => {
                let s = Self { read_only: Some(tr("The settings were not saved: their file could not be read when MailALM started. Close MailALM and start it again.").to_owned()), ..fresh() };
                return (s, Some(trf!("The settings could not be read: {error}. MailALM starts without them and doesn't write their file until it is started again.", error = e)));
            }
        };
        match serde_json::from_slice::<Settings>(&bytes) {
            Ok(mut s) => {
                let pictures = s.load_writing_pictures();
                let max = s.accounts.iter().map(|a| a.id.0.saturating_add(1)).max().unwrap_or(0);
                s.next_id = s.next_id.max(max).max(used.saturating_add(1)).max(1);
                if s.upgrade() {
                    if let Err(e) = s.save() {
                        return (s, Some(e));
                    }
                    if s.mcp_enabled && !s.accounts.is_empty() {
                        return (s, Some(tr("MCP access: every account is now hidden from MCP agents until you show it again (Settings, MCP server).").to_owned()));
                    }
                }
                (s, pictures)
            }
            Err(e) => {
                let mut aside = path.clone().into_os_string();
                aside.push(".damaged");
                let _ = std::fs::rename(&path, PathBuf::from(aside));
                (fresh(), Some(trf!("The settings file was damaged and was set aside: {error}", error = e)))
            }
        }
    }

    /// Brings settings read from an older file to the current format; whether anything changed.
    /// A file without a version was written before accounts were hidden from the MCP by
    /// default: every account it has is hidden, once; the user shows those wanted, and that
    /// choice is kept.
    fn upgrade(&mut self) -> bool {
        if self.version.0 >= VERSION {
            return false;
        }
        let ids: Vec<AccountId> = self.accounts.iter().map(|a| a.id).collect();
        for id in ids {
            self.set_mcp_visible(id, false);
        }
        self.version = Version(VERSION);
        true
    }

    pub fn save(&self) -> Result<(), String> {
        if let Some(why) = &self.read_only {
            return Err(why.clone());
        }
        let dir = Self::dir().ok_or(tr("The settings folder is unknown."))?;
        std::fs::create_dir_all(&dir).map_err(|e| trf!("The settings could not be saved: {error}", error = e))?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| trf!("The settings could not be saved: {error}", error = e))?;
        mailalm_store::write_atomic(&dir.join("settings.json"), &bytes).map_err(|e| trf!("The settings could not be saved: {error}", error = e))
    }

    /// A new account id.
    pub fn take_id(&mut self) -> AccountId {
        let id = AccountId(self.next_id.max(1));
        self.next_id = id.0 + 1;
        id
    }

    pub fn upsert(&mut self, account: Account) {
        match self.accounts.iter_mut().find(|a| a.id == account.id) {
            Some(a) => *a = account,
            None => self.accounts.push(account),
        }
    }

    pub fn remove(&mut self, id: AccountId) {
        self.accounts.retain(|a| a.id != id);
        self.writing.retain(|w| w.account != id);
        self.mcp_hidden.retain(|a| *a != id);
        self.hidden_calendars.retain(|(a, _)| *a != id);
        // A search kept for this account alone has nothing left to search.
        self.saved_searches.retain(|s| s.accounts != mailalm_model::SearchScope::Accounts(vec![id]));
        for s in &mut self.saved_searches {
            if let mailalm_model::SearchScope::Accounts(ids) = &mut s.accounts {
                ids.retain(|a| *a != id);
            }
        }
    }

    /// Whether the MCP may see this account (it exists and isn't hidden).
    pub fn mcp_visible(&self, id: AccountId) -> bool {
        self.accounts.iter().any(|a| a.id == id) && !self.mcp_hidden.contains(&id)
    }

    /// Shows or hides an account from the MCP.
    pub fn set_mcp_visible(&mut self, id: AccountId, visible: bool) {
        self.mcp_hidden.retain(|a| *a != id);
        if !visible {
            self.mcp_hidden.push(id);
            self.mcp_hidden.sort();
        }
    }

    /// The undo delay, in seconds.
    pub fn undo_delay(&self) -> u32 {
        crate::send_queue::undo_delay(self.undo_send_seconds)
    }

    /// An account's signature, templates and quick replies, if it has any.
    pub fn writing(&self, id: AccountId) -> Option<&Writing> {
        self.writing.iter().find(|w| w.account == id)
    }

    /// An account's signature, templates and quick replies, made empty the first time.
    pub fn writing_mut(&mut self, id: AccountId) -> &mut Writing {
        let at = match self.writing.iter().position(|w| w.account == id) {
            Some(at) => at,
            None => {
                self.writing.push(Writing::new(id));
                self.writing.len() - 1
            }
        };
        &mut self.writing[at]
    }

    /// Whether this sender's pictures from the internet load without asking.
    pub fn pictures_approved(&self, address: &str) -> bool {
        let a = address.trim().to_lowercase();
        !a.is_empty() && self.picture_senders.iter().any(|s| *s == a)
    }

    /// Approves (or no longer approves) a sender's pictures.
    pub fn set_pictures_approved(&mut self, address: &str, approved: bool) {
        let a = address.trim().to_lowercase();
        self.picture_senders.retain(|s| *s != a);
        if approved && !a.is_empty() {
            self.picture_senders.push(a);
            self.picture_senders.sort();
        }
    }

    /// The people search no longer offers `address` (seen in mail); whether it is new.
    pub fn forget_address(&mut self, address: &str) -> bool {
        let a = address.trim().to_lowercase();
        if a.is_empty() || self.forgotten_addresses.contains(&a) {
            return false;
        }
        self.forgotten_addresses.push(a);
        self.forgotten_addresses.sort();
        true
    }
}

/// The highest account id the cache folder still knows: its accounts' folders (`cache/<id>`)
/// and the messages scheduled (`scheduled.json`); 0 when none. A new account's id is above it,
/// so that it never takes an old account's cache, changes waiting or scheduled messages.
fn highest_id_used(cache: &Path) -> u32 {
    let mut high = 0;
    for entry in std::fs::read_dir(cache).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir())
            && let Some(id) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok())
        {
            high = high.max(id);
        }
    }
    if let Ok(bytes) = std::fs::read(cache.join("scheduled.json"))
        && let Ok(file) = serde_json::from_slice::<serde_json::Value>(&bytes)
    {
        let items = file.get("items").and_then(serde_json::Value::as_array).map(Vec::as_slice).unwrap_or_default();
        for item in items {
            if let Some(id) = item.get("account").and_then(serde_json::Value::as_u64).and_then(|n| u32::try_from(n).ok()) {
                high = high.max(id);
            }
        }
    }
    high
}

#[cfg(test)]
mod tests {
    use mailalm_model::{FolderScope, Provider, SavedSearch, SearchScope};

    use super::*;

    fn account(id: u32) -> Account {
        Account {
            id: AccountId(id),
            name: format!("Account {id}"),
            address: format!("me{id}@example.com"),
            provider: Provider::Outlook,
            color: mailalm_model::account_color(0),
            username: String::new(),
            imap: None,
            smtp: None,
        }
    }

    /// A file written before the versions has its accounts hidden from the MCP, once; the
    /// user's choice after that is kept. New settings are of the current format.
    #[test]
    fn old_accounts_are_hidden_from_the_mcp_once() {
        assert_eq!(Settings::default().version, Version(VERSION));
        let mut before = Settings { accounts: vec![account(1), account(2)], next_id: 3, ..Settings::default() };
        before.set_mcp_visible(AccountId(1), true);
        let mut json = serde_json::to_value(&before).expect("written");
        if let Some(map) = json.as_object_mut() {
            map.remove("version");
        }
        let mut old: Settings = serde_json::from_value(json).expect("old file");
        assert_eq!(old.version, Version(0));
        assert!(old.mcp_visible(AccountId(1)) && old.mcp_visible(AccountId(2)), "visible, as before the rule");
        assert!(old.upgrade());
        assert!(!old.mcp_visible(AccountId(1)) && !old.mcp_visible(AccountId(2)));
        // The user shows one again: it stays shown.
        old.set_mcp_visible(AccountId(2), true);
        let mut again: Settings = serde_json::from_slice(&serde_json::to_vec(&old).expect("written")).expect("read");
        assert!(!again.upgrade());
        assert!(again.mcp_visible(AccountId(2)) && !again.mcp_visible(AccountId(1)));
    }

    /// Settings whose file could not be read are never written: that would replace every
    /// account of the file.
    #[test]
    fn settings_not_read_are_not_written() {
        let s = Settings { read_only: Some("not read".into()), ..Settings::default() };
        assert_eq!(s.save(), Err("not read".to_owned()));
        let json = serde_json::to_string(&s).expect("written");
        assert!(!json.contains("not read") && !json.contains("read_only"), "never in the file");
    }

    /// A new account's id is above every account the cache folder knows, and every account of
    /// the messages scheduled.
    #[test]
    fn ids_left_in_the_cache_are_not_given_again() {
        let dir = std::env::temp_dir().join(format!("mailalm-settings-ids-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(highest_id_used(&dir), 0, "no cache yet");
        for sub in ["0", "3", "7", "open", "senders"] {
            std::fs::create_dir_all(dir.join(sub)).expect("made");
        }
        std::fs::write(dir.join("12"), b"a file, not an account").expect("written");
        assert_eq!(highest_id_used(&dir), 7);
        std::fs::write(dir.join("scheduled.json"), br#"{"items":[{"id":1,"account":9,"at":0},{"id":2,"account":4,"at":0}]}"#).expect("written");
        assert_eq!(highest_id_used(&dir), 9);
        std::fs::write(dir.join("scheduled.json"), b"{damaged").expect("written");
        assert_eq!(highest_id_used(&dir), 7, "a damaged file says nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Saved searches, the theme, the language and the MCP choices are kept in the settings file;
    /// a file written before them reads with their defaults.
    #[test]
    fn saved_searches_and_new_choices_are_kept() {
        let mut s = Settings { next_id: 3, ..Settings::default() };
        let saved = SavedSearch::new("Invoices", "from:billing has:attachment", SearchScope::Accounts(vec![AccountId(2)]), FolderScope::WithSubfolders("INBOX".into()), true);
        s.saved_searches.extend(saved);
        s.theme = ThemeChoice::Light;
        s.language = Language::French;
        s.mcp_enabled = true;
        s.set_mcp_visible(AccountId(2), false);
        let json = serde_json::to_vec(&s).expect("written");
        let back: Settings = serde_json::from_slice(&json).expect("read");
        assert_eq!(back.saved_searches, s.saved_searches);
        assert_eq!((back.theme, back.language, back.mcp_enabled), (ThemeChoice::Light, Language::French, true));
        assert_eq!(back.mcp_hidden, vec![AccountId(2)]);

        let old: Settings = serde_json::from_str(r#"{"accounts":[],"next_id":1}"#).expect("old file");
        assert!(old.saved_searches.is_empty() && !old.mcp_enabled && old.mcp_hidden.is_empty());
        assert_eq!((old.theme, old.language), (ThemeChoice::Dark, Language::English));
    }

    /// At a new install, the sender pictures are on with the sources that stay in the user's
    /// accounts, and those that ask the internet are off; a file that has the switches keeps
    /// them, the icon hosted elsewhere, newer, reading as off; one that lacks a switch reads it as
    /// at a new install.
    #[test]
    fn the_sender_picture_sources_that_ask_the_internet_are_off_at_a_new_install() {
        let new = SenderPictures::default();
        assert!(new.on && new.contacts && new.directory);
        assert!(!new.bimi && !new.gravatar && !new.website && !new.website_elsewhere);
        let all = SenderPictures::all_on();
        assert!(all.on && all.contacts && all.directory && all.bimi && all.gravatar && all.website && all.website_elsewhere);
        // A file written before the icon hosted elsewhere, every source on: kept, that one off.
        let before = r#"{"accounts":[],"next_id":1,"sender_pictures":{"on":true,"contacts":true,"directory":true,"bimi":true,"gravatar":true,"website":true}}"#;
        let old: Settings = serde_json::from_str(before).expect("old file");
        assert_eq!(old.sender_pictures, SenderPictures { website_elsewhere: false, ..SenderPictures::all_on() });
        let off: Settings = serde_json::from_str(r#"{"accounts":[],"next_id":1,"sender_pictures":{"on":false}}"#).expect("old file");
        assert_eq!(off.sender_pictures, SenderPictures { on: false, ..SenderPictures::default() });
        let none: Settings = serde_json::from_str(r#"{"accounts":[],"next_id":1}"#).expect("old file");
        assert_eq!(none.sender_pictures, SenderPictures::default());
        let some = SenderPictures { gravatar: false, website_elsewhere: true, ..SenderPictures::all_on() };
        let back: SenderPictures = serde_json::from_slice(&serde_json::to_vec(&some).expect("written")).expect("read");
        assert_eq!(back, some);
    }

    #[test]
    fn removing_an_account_forgets_its_searches_and_mcp_choice() {
        let mut s = Settings::default();
        s.saved_searches.extend(SavedSearch::new("Mine", "x", SearchScope::Accounts(vec![AccountId(4)]), FolderScope::Account, false));
        s.saved_searches.extend(SavedSearch::new("Both", "y", SearchScope::Accounts(vec![AccountId(4), AccountId(5)]), FolderScope::Account, false));
        s.set_mcp_visible(AccountId(4), false);
        s.remove(AccountId(4));
        assert_eq!(s.saved_searches.len(), 1);
        assert_eq!(s.saved_searches.first().map(|x| x.accounts.clone()), Some(SearchScope::Accounts(vec![AccountId(5)])));
        assert!(s.mcp_hidden.is_empty());
        assert!(!s.mcp_visible(AccountId(4)), "no such account");
    }

    /// An address forgotten by the people search is kept once, in lower case, in the file; a
    /// file written before reads with none.
    #[test]
    fn forgotten_addresses_are_kept_once() {
        let mut s = Settings::default();
        assert!(s.forget_address(" Zack@Example.com "));
        assert!(!s.forget_address("zack@example.com"));
        assert!(!s.forget_address("  "));
        assert!(s.forget_address("anna@example.com"));
        assert_eq!(s.forgotten_addresses, ["anna@example.com", "zack@example.com"]);
        let back: Settings = serde_json::from_slice(&serde_json::to_vec(&s).expect("written")).expect("read");
        assert_eq!(back.forgotten_addresses, s.forgotten_addresses);
        let old: Settings = serde_json::from_str(r#"{"accounts":[],"next_id":1}"#).expect("old file");
        assert!(old.forgotten_addresses.is_empty());
    }
}
