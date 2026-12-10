//! Settings, as the validated mockups draw them (JunkRules, McpSettings): a column of sections on
//! the left ("Back to Mail", then one entry per section with its icon), and on the right the
//! section chosen alone, with its title, a line saying what it is for, and cards. The section
//! shown is remembered while MailALM runs.
//!
//! The accounts, the calendar and reminders, the notifications, security and help are drawn here;
//! junk and blocked senders in `junk.rs`; the rules in `rules.rs`; signatures, templates, sending
//! and the pictures from the internet in `writing.rs`; the MCP server in `mcp.rs`; import and
//! export in `porting.rs`; the appearance and the language in `appearance.rs`. The pieces they are
//! all drawn with (cards, switches, chips, tabs, buttons) are in `controls.rs`. The account dialog
//! itself (AddAccount mockup) is `accounts.rs`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Frame, Margin, Rect, Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use mailalm_engine::Link;
use mailalm_model::{AccountId, Provider, account_color};

use super::controls::{self, Look, card, card_title, muted, note};
use super::{MailApp, Page};
use crate::accounts::{AccountForm, FormResult};
use crate::agenda::PimPage;
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::settings::Settings;
use crate::theme as t;

/// The width of the column of sections.
const NAV_WIDTH: f32 = 240.0;

/// A section of the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::ui) enum Section {
    #[default]
    Accounts,
    Junk,
    Writing,
    Calendar,
    Notifications,
    Appearance,
    Security,
    Mcp,
    Porting,
    Language,
    Help,
}

impl Section {
    /// In the order of the column.
    const ALL: [Section; 11] = [
        Section::Accounts,
        Section::Junk,
        Section::Writing,
        Section::Calendar,
        Section::Notifications,
        Section::Appearance,
        Section::Security,
        Section::Mcp,
        Section::Porting,
        Section::Language,
        Section::Help,
    ];

    /// Its name in the column.
    fn label(self) -> &'static str {
        match self {
            Section::Accounts => tr("Accounts"),
            Section::Junk => tr("Junk and rules"),
            Section::Writing => tr("Signatures and templates"),
            Section::Calendar => tr("Calendar and reminders"),
            Section::Notifications => tr("Notifications"),
            Section::Appearance => tr("Appearance"),
            Section::Security => tr("Security"),
            Section::Mcp => tr("MCP server"),
            Section::Porting => tr("Import and export"),
            Section::Language => tr("Language"),
            Section::Help => tr("Help and about"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Section::Accounts => Icon::User,
            Section::Junk => Icon::Alert,
            Section::Writing => Icon::Signature,
            Section::Calendar => Icon::Calendar,
            Section::Notifications => Icon::Bell,
            Section::Appearance => Icon::Eye,
            Section::Security => Icon::Shield,
            Section::Mcp => Icon::Plug,
            Section::Porting => Icon::Swap,
            Section::Language => Icon::Globe,
            Section::Help => Icon::Help,
        }
    }

    /// Its title on the page.
    fn title(self) -> &'static str {
        match self {
            Section::Junk => tr("Junk, blocked senders and rules"),
            Section::Writing => tr("Signatures, templates and sending"),
            other => other.label(),
        }
    }

    /// What it is for, in a line.
    fn lead(self) -> &'static str {
        match self {
            Section::Accounts => tr("The mail accounts MailALM signs in to, and how each one is doing."),
            Section::Junk => tr("What you do here is done on the account's server whenever the provider allows it."),
            Section::Writing => tr("Each account's signature, templates and quick replies, and how messages are sent."),
            Section::Calendar => tr("Where each account's calendar and tasks are kept, and the reminders."),
            Section::Notifications => tr("How MailALM tells you about new mail and reminders."),
            Section::Appearance => tr("The look of MailALM's windows."),
            Section::Security => tr("Pictures from the internet, sign-ins, and what stays on this PC."),
            Section::Mcp => tr("Lets an AI agent you run on this PC read and organize your mail through MailALM. It listens on this PC only (127.0.0.1)."),
            Section::Porting => tr("Bring in mail from files and other programs, or save it as files."),
            Section::Language => tr("The language of MailALM's interface."),
            Section::Help => tr("MailALM's version, its shortcuts and where it keeps your data."),
        }
    }
}

/// What the settings page remembers while MailALM runs.
#[derive(Default)]
pub(in crate::ui) struct SettingsUi {
    /// The section shown.
    pub(in crate::ui) section: Section,
    /// The account whose blocked senders are shown (Junk and rules).
    pub(in crate::ui) junk_account: Option<AccountId>,
    /// The Gmail accounts whose filters were asked for since MailALM started.
    pub(in crate::ui) senders_listed: Vec<AccountId>,
    /// The address or domain being typed to block, and why it can't be.
    pub(in crate::ui) block_text: String,
    pub(in crate::ui) block_error: Option<String>,
    /// What each Gmail account's sign-in grants of the sender pictures' permissions (Other
    /// contacts, the directory), as its worker last said (`Event::GoogleGrants`).
    pub(in crate::ui) google_grants: HashMap<AccountId, (bool, bool)>,
    /// "Later" on the banner asking for those permissions: hidden until MailALM starts again.
    pub(in crate::ui) grants_later: bool,
    /// Whether Windows starts MailALM at sign-in, as last read from Windows, and when.
    startup: Option<(crate::tray::Startup, Instant)>,
}

/// How long what Windows says of MailALM's start is trusted before it is read again (it can change
/// in Windows' startup apps while the setting is shown).
const STARTUP_READ_EVERY: Duration = Duration::from_secs(2);

/// "Back to Mail", at the top of the column: outlined, with its arrow.
fn back_button(ui: &mut Ui) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 35.0), Sense::click());
    let p = ui.painter();
    if response.hovered() {
        p.rect_filled(rect, 6.0, t::panel2());
    }
    p.rect_stroke(rect, 6.0, Stroke::new(1.0, t::line()), StrokeKind::Inside);
    icons::paint(p, Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(16.0)), Icon::Back, t::text());
    p.text(pos2(rect.left() + 34.0, rect.center().y), Align2::LEFT_CENTER, tr("Back to Mail"), fonts::semibold(13.0), t::text());
    response
}

/// One entry of the column: its icon and name; the one shown in the accent, on the selected
/// folder's grey (as the folder pane).
fn nav_row(ui: &mut Ui, icon: Icon, label: &str, current: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 35.0), Sense::click());
    let p = ui.painter();
    if current {
        p.rect_filled(rect, 6.0, t::folder_sel());
    } else if response.hovered() {
        p.rect_filled(rect, 6.0, t::panel2());
    }
    let color = if current { t::accent_text() } else { t::text() };
    icons::paint_with(p, Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(16.0)), icon, color, 1.8);
    let font = if current { fonts::semibold(13.0) } else { fonts::regular(13.0) };
    p.with_clip_rect(rect).text(pos2(rect.left() + 36.0, rect.center().y), Align2::LEFT_CENTER, label, font, color);
    response
}

/// A chip that says how an account's connection is, and the colour of its detail.
fn link_chip(link: Option<Link>, folders: usize) -> (String, Color32, Color32) {
    match link {
        Some(Link::Online) => (trf!("Connected · {count} folders", count = folders), t::ok(), t::ok_bg()),
        Some(Link::Offline) => (tr("Offline").to_owned(), t::warn(), t::warn_bg()),
        Some(Link::SignInRefused) => (tr("Sign-in refused").to_owned(), t::danger(), t::danger_bg()),
        Some(Link::Connecting | Link::Idle) | None => (tr("Connecting…").to_owned(), t::muted(), t::raised()),
    }
}

impl MailApp {
    /// The settings page: the column of sections, and the section chosen.
    pub(super) fn settings_page(&mut self, ui: &mut Ui) {
        let current = self.settings_ui.section;
        let mut chosen: Option<Section> = None;
        let mut back = false;
        egui::Panel::left("settings-nav")
            .resizable(false)
            .exact_size(NAV_WIDTH)
            .frame(Frame::new().fill(t::panel()).inner_margin(Margin::symmetric(10, 14)))
            .show(ui, |ui| {
                if back_button(ui).clicked() {
                    back = true;
                }
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                for s in Section::ALL {
                    if nav_row(ui, s.icon(), s.label(), s == current).clicked() {
                        chosen = Some(s);
                    }
                }
            });
        if back {
            self.page = Page::Mail;
        }
        if let Some(s) = chosen {
            self.settings_ui.section = s;
        }
        let section = self.settings_ui.section;
        egui::CentralPanel::default().frame(Frame::new().fill(t::bg())).show(ui, |ui| {
            ScrollArea::vertical().id_salt(("mailalm-settings", section)).auto_shrink([false, false]).show(ui, |ui| {
                Frame::new().inner_margin(Margin::symmetric(28, 22)).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    if section != Section::Mcp {
                        controls::page_header(ui, section.title(), section.lead());
                        ui.add_space(18.0);
                    }
                    match section {
                        Section::Accounts => self.accounts_section(ui),
                        Section::Junk => self.junk_section(ui),
                        Section::Writing => self.writing_section(ui),
                        Section::Calendar => self.calendar_section(ui),
                        Section::Notifications => self.notifications_section(ui),
                        Section::Appearance => self.appearance_section(ui),
                        Section::Security => self.security_section(ui),
                        Section::Mcp => self.mcp_section(ui, section.title(), section.lead()),
                        Section::Porting => self.porting_section(ui),
                        Section::Language => self.language_section(ui),
                        Section::Help => help_section(ui),
                    }
                });
            });
        });
    }

    /// Opens the settings on a section.
    pub(super) fn open_settings(&mut self, section: Section) {
        self.page = Page::Settings;
        self.settings_ui.section = section;
    }

    // ---- accounts ----

    fn accounts_section(&mut self, ui: &mut Ui) {
        let mut add = false;
        let mut edit: Option<AccountId> = None;
        let mut remove: Option<AccountId> = None;
        if controls::button(ui, tr("Add an account"), &Look::primary().icon(Icon::Plus, 14.0)).clicked() {
            add = true;
        }
        ui.add_space(14.0);
        if self.ws.accounts().is_empty() {
            card(ui, |ui| muted(ui, tr("Add your Vidéotron, Bell, Hotmail, Outlook.com, Gmail or other IMAP account to start.")));
        }
        for a in self.ws.accounts() {
            let state = self.boxes.account(a.id);
            let link = state.map(|s| s.link);
            let (status, fg, bg) = link_chip(link, state.map_or(0, |s| s.folders.len()));
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.0, t::account(a.color));
                    ui.label(RichText::new(&a.name).font(fonts::semibold(14.0)).color(t::text()));
                    controls::chip(ui, None, a.provider.label(), t::muted(), t::raised());
                    controls::chip(ui, None, &status, fg, bg);
                });
                let servers = match (&a.imap, &a.smtp) {
                    (Some(i), Some(s)) => format!("{} · IMAP {}:{} · SMTP {}:{}", a.address, i.host, i.port, s.host, s.port),
                    _ if a.provider == Provider::Outlook => format!("{} · Outlook.com (Microsoft Graph)", a.address),
                    _ if a.provider == Provider::Gmail => format!("{} · Gmail (Gmail API)", a.address),
                    _ => a.address.clone(),
                };
                note(ui, &servers);
                if let Some(s) = state
                    && matches!(s.link, Link::Offline | Link::SignInRefused)
                    && !s.link_detail.is_empty()
                {
                    ui.label(RichText::new(&s.link_detail).size(12.0).color(fg));
                }
                ui.horizontal(|ui| {
                    if link == Some(Link::SignInRefused) {
                        let browser = matches!(a.provider, Provider::Outlook | Provider::Gmail);
                        let fix = if browser { tr("Sign-in refused: sign in again…") } else { tr("Sign-in refused: check the password…") };
                        if controls::primary(ui, fix).clicked() {
                            edit = Some(a.id);
                        }
                    }
                    if controls::secondary(ui, tr("Edit…")).clicked() {
                        edit = Some(a.id);
                    }
                    if controls::button(ui, tr("Remove…"), &Look::plain(t::danger())).clicked() {
                        remove = Some(a.id);
                    }
                });
            });
            ui.add_space(12.0);
        }
        note(ui, tr("Passwords and Microsoft and Google sign-ins are kept in the Windows Credential Manager. The mail cache is in your local application data folder."));
        if add {
            self.form = Some(AccountForm::new());
        }
        if let Some(id) = edit
            && let Some(a) = self.account(id)
        {
            self.form = Some(AccountForm::edit(a));
        }
        if remove.is_some() {
            self.confirm_remove = remove;
        }
    }

    /// The account dialog (adding or changing one), and what it ends with.
    pub(super) fn account_form_dialog(&mut self, ctx: &egui::Context) {
        let Some(form) = &mut self.form else { return };
        let id = AccountId(self.settings.next_id.max(1));
        let color = account_color(self.settings.accounts.len());
        match form.show(ctx, id, color) {
            FormResult::Open => {}
            FormResult::Cancelled => self.form = None,
            FormResult::Done(account, secret) => {
                let mcp = form.mcp_visible();
                self.form = None;
                let mut account = account;
                if self.account(account.id).is_none() {
                    account.id = self.settings.take_id();
                    // A new account is hidden from MCP agents unless its switch was turned on
                    // (kept by the save `finish_form` makes).
                    self.settings.set_mcp_visible(account.id, mcp);
                }
                self.finish_form(account, secret);
            }
        }
    }

    // ---- calendar and reminders ----

    fn calendar_section(&mut self, ui: &mut Ui) {
        let mut show = false;
        let mut open = false;
        let due = self.pim.reminders.due.len();
        card(ui, |ui| {
            card_title(ui, tr("Reminders"));
            muted(ui, tr("Events and tasks with a reminder ring in a window of their own, with Snooze and Dismiss, while MailALM runs (offline too). What you dismiss or snooze is kept on this PC."));
            let now = match due {
                0 => tr("No reminder is due now.").to_owned(),
                1 => tr("1 reminder is due now.").to_owned(),
                n => trf!("{count} reminders are due now.", count = n),
            };
            note(ui, &now);
            if controls::secondary(ui, tr("Show the reminders")).clicked() {
                show = true;
            }
        });
        ui.add_space(16.0);
        card(ui, |ui| {
            card_title(ui, tr("Calendars and tasks"));
            if self.ws.accounts().is_empty() {
                note(ui, tr("Add an account first."));
            }
            for a in self.ws.accounts() {
                controls::row_line(ui);
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, t::account(a.color));
                    ui.label(RichText::new(&a.name).font(fonts::semibold(13.0)).color(t::text()));
                    let (icon, text, fg, bg) = match a.provider {
                        Provider::Outlook => (Icon::Cloud, tr("Outlook.com calendars and Microsoft To Do, synced with the server"), t::ok(), t::ok_bg()),
                        Provider::Gmail => (Icon::Cloud, tr("Google Calendar and Google Tasks, synced with the server"), t::ok(), t::ok_bg()),
                        Provider::Imap(_) => (Icon::Computer, tr("A calendar and a task list kept on this PC; invitations go by mail"), t::muted(), t::raised()),
                    };
                    controls::chip(ui, Some(icon), text, fg, bg);
                });
            }
            ui.add_space(4.0);
            if controls::secondary(ui, tr("Open the calendar")).clicked() {
                open = true;
            }
        });
        if show {
            self.pim.show_reminders();
        }
        if open {
            self.page = Page::Pim(PimPage::Calendar);
        }
    }

    // ---- security ----

    /// Settings, Security: a Gmail account's missing permissions, the pictures from the internet,
    /// the sender pictures, the sign-ins and the attachments.
    fn security_section(&mut self, ui: &mut Ui) {
        self.grants_banner(ui);
        self.pictures_card(ui);
        ui.add_space(16.0);
        self.sender_pictures_card(ui);
        ui.add_space(16.0);
        card(ui, |ui| {
            card_title(ui, tr("Passwords and sign-ins"));
            muted(ui, tr("Passwords and Microsoft and Google sign-ins are kept in the Windows Credential Manager. The mail cache is in your local application data folder."));
            note(ui, tr("Every connection is encrypted: TLS, or STARTTLS which MailALM requires. There is no unencrypted option."));
        });
        ui.add_space(16.0);
        card(ui, |ui| {
            card_title(ui, tr("Attachments and links"));
            muted(ui, tr("An attachment stays locked until you review it; a link from a message opens in your browser only after you confirm its address."));
        });
    }
}

impl MailApp {
    /// A banner (SenderPictures mockup) while a Gmail account's sign-in lacks a permission the
    /// sender pictures read with (Other contacts, the organization's directory), as its worker
    /// last said: "Reconnect Gmail" signs in again, as the accounts' "sign in again" does;
    /// "Later" hides it until MailALM starts again. The first such account, then the next.
    fn grants_banner(&mut self, ui: &mut Ui) {
        if self.settings_ui.grants_later {
            return;
        }
        let grants = &self.settings_ui.google_grants;
        let lacking = self
            .settings
            .accounts
            .iter()
            .find(|a| a.provider == Provider::Gmail && grants.get(&a.id).is_some_and(|(other, directory)| !other || !directory))
            .map(|a| (a.id, a.address.clone(), t::account(a.color)));
        let Some((id, address, color)) = lacking else { return };
        let mut reconnect = false;
        let mut later = false;
        controls::accent_card(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 5.0, color);
                let width = (ui.available_width() - 220.0).max(160.0);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(tr("Gmail needs two more permissions")).font(fonts::bold(14.0)).color(t::text()));
                    muted(ui, tr("To show the photos of your Other contacts and of your organization's directory. Read only: MailALM changes nothing there. Google asks you once."));
                    note(ui, &address);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    later = controls::button(ui, tr("Later"), &Look::plain(t::muted())).clicked();
                    reconnect = controls::primary(ui, tr("Reconnect Gmail")).clicked();
                });
            });
        });
        ui.add_space(16.0);
        if later {
            self.settings_ui.grants_later = true;
        }
        if reconnect && let Some(a) = self.account(id) {
            self.form = Some(AccountForm::edit(a));
        }
    }

    /// The sender pictures (`senders.rs`), as the SenderPictures mockup draws them: the switch
    /// for them all; each source in the order it is tried, with its own switch, whether it asks
    /// the internet and what that tells whom; what always holds; and "Forget all pictures", with
    /// how many are kept and their size.
    fn sender_pictures_card(&mut self, ui: &mut Ui) {
        let kept = self.senders.kept();
        let mut p = self.settings.sender_pictures;
        let mut forget = false;
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 60.0).max(40.0);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    card_title(ui, tr("Sender pictures"));
                    muted(ui, tr("Show senders' pictures instead of their initials, in the list, the reading pane and the new-mail popup."));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let _ = controls::switch_sized(ui, &mut p.on,tr("Show sender pictures"), vec2(44.0, 24.0));
                });
            });
            ui.add_enabled_ui(p.on, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                note(ui, tr("Looked for in this order: the first picture found is shown"));
                let stays = (tr("Stays in your accounts"), t::ok(), t::ok_bg());
                let asks = (tr("Asks the internet"), t::warn(), t::warn_bg());
                source_row(
                    ui,
                    "1",
                    &mut p.contacts,
                    tr("Your contacts"),
                    tr("Photos from your contacts. Gmail: Contacts and Other contacts (people you wrote to). Outlook: your contacts."),
                    stays,
                    None,
                );
                controls::row_line(ui);
                source_row(
                    ui,
                    "2",
                    &mut p.directory,
                    tr("Your organization's directory"),
                    tr("Profile photos of your colleagues in your Google Workspace directory. Work accounts only."),
                    stays,
                    None,
                );
                controls::row_line(ui);
                source_row(
                    ui,
                    "3",
                    &mut p.bimi,
                    tr("Company logo (BIMI)"),
                    tr("The logo the sender's domain publishes, only when its mail passed DMARC. Read from the message list: no need to open a message first."),
                    asks,
                    None,
                );
                controls::row_line(ui);
                source_row(
                    ui,
                    "4",
                    &mut p.gravatar,
                    tr("Gravatar"),
                    tr("The photo a person put on Gravatar."),
                    asks,
                    Some(tr("Gravatar receives a fingerprint (SHA-256) of each sender's address: it learns who writes to you.")),
                );
                controls::row_line(ui);
                source_row(
                    ui,
                    "5",
                    &mut p.website,
                    tr("Website icon"),
                    tr("The icon of the sender's own website, asked of that site only. Never for public mail services (gmail.com, outlook.com, hotmail.com, yahoo.com, icloud.com, videotron.ca, bell.net…): those keep initials."),
                    asks,
                    Some(tr("The sender's website sees your IP address ask for its icon.")),
                );
                // The icon the website declares on another domain (a CDN): a part of source 5,
                // indented under it, that only means something while it is on (the user's choice
                // of 2026-12-10, off at a new install).
                controls::row_line(ui);
                let website = p.website;
                ui.horizontal_top(|ui| {
                    ui.add_space(SUB_SOURCE_INDENT);
                    ui.vertical(|ui| {
                        ui.add_enabled_ui(website, |ui| {
                            source_row(
                                ui,
                                "5b",
                                &mut p.website_elsewhere,
                                tr("Icon hosted elsewhere (CDN)"),
                                tr("When the sender's website declares its icon on another site (a content delivery network), that icon is asked of it. Only an icon the website itself names, never an address from a message."),
                                asks,
                                Some(tr("That other site sees your IP address and which website's icon is asked.")),
                            );
                        });
                    });
                });
            });
            controls::inset(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Shield, t::text());
                    ui.label(RichText::new(tr("Always, whatever is on")).font(fonts::semibold(13.0)).color(t::text()));
                });
                for line in [
                    tr("Nothing is looked up for a message in Junk, or one whose sender failed DMARC (the red alert): it shows initials, never a borrowed face."),
                    tr("HTTPS only, no cookies, no redirect to another site; at most 1 MB a picture."),
                    tr("PNG, JPEG, GIF and ICO decoded with size limits; SVG logos drawn by MailALM's own reader; nothing else is taken."),
                    tr("Each picture is kept 7 days on this PC (a failed lookup: tried again after 10 minutes, then an hour, then a day)."),
                ] {
                    ui.label(RichText::new(format!("• {line}")).size(12.0).color(t::muted()));
                }
            });
            ui.horizontal(|ui| {
                forget = controls::secondary(ui, tr("Forget all pictures")).clicked();
                let size = crate::attachments::size_text(usize::try_from(kept.bytes).unwrap_or(usize::MAX));
                note(ui, &trf!("{count} pictures kept · {size}", count = kept.pictures, size = size));
            });
        });
        if p != self.settings.sender_pictures {
            self.settings.sender_pictures = p;
            self.senders.set_choice(p);
            if let Err(e) = self.settings.save() {
                self.warn(e);
            }
        }
        if forget {
            match self.senders.forget_all() {
                Ok(()) => self.say(tr("Every sender picture was forgotten: each is looked for again when it is next shown.")),
                Err(e) => self.warn(trf!("Some sender pictures could not be deleted: {error}", error = e)),
            }
        }
    }
}

/// How far a part of a sender pictures' source (the website's icon hosted elsewhere, "5b") is
/// set in under it: its number's circle and the space after it.
const SUB_SOURCE_INDENT: f32 = 30.0;

/// One source of the sender pictures: its number in the order they are tried ("5b" for a part
/// of the fifth), its name and whether it asks the internet (a chip in `tag`'s colours), what
/// it gives, what it tells whom (in the warning's colour), its switch on the right.
fn source_row(ui: &mut Ui, n: &str, on: &mut bool, name: &str, what: &str, tag: (&str, Color32, Color32), warning: Option<&str>) {
    ui.horizontal_top(|ui| {
        let (circle, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
        ui.painter().circle_filled(circle.center(), 11.0, t::raised());
        ui.painter().text(circle.center(), Align2::CENTER_CENTER, n.to_string(), fonts::semibold(12.0), t::muted());
        let width = (ui.available_width() - 52.0).max(40.0);
        ui.vertical(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(name).font(fonts::semibold(13.0)).color(t::text()));
                controls::chip(ui, None, tag.0, tag.1, tag.2);
            });
            ui.label(RichText::new(what).size(12.0).color(t::faint()));
            if let Some(w) = warning {
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Alert, t::warn());
                    ui.vertical(|ui| {
                        ui.label(RichText::new(w).size(12.0).color(t::warn()));
                    });
                });
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let _ = controls::switch(ui, on, name);
        });
    });
}

// ---- notifications ----

impl MailApp {
    /// The new-mail popup (as eM Client's) and the reminders.
    fn notifications_section(&mut self, ui: &mut Ui) {
        let mut changed = false;
        let mut example = false;
        let accounts: Vec<(AccountId, String, String)> = self.ws.accounts().iter().map(|a| (a.id, a.name.clone(), a.address.clone())).collect();
        let p = &mut self.settings.popup;
        card(ui, |ui| {
            card_title(ui, tr("New mail"));
            changed |= controls::switch_row(
                ui,
                &mut p.on,
                tr("Show a popup for new mail"),
                tr("In the bottom-right corner of the screen, over the other windows: the sender, the subject and the first words, with Reply, Flag and Delete. A click opens the message. Only for the Inbox, while MailALM runs."),
            );
            if p.on {
                controls::row_line(ui);
                changed |= controls::switch_row(
                    ui,
                    &mut p.when_in_front,
                    tr("Also while MailALM is in front"),
                    tr("Off: no popup while you are working in MailALM's window."),
                );
                controls::row_line(ui);
                ui.label(RichText::new(tr("The popup hides itself after")).size(13.0).color(t::text()));
                ui.add_space(4.0);
                let labels: Vec<(u32, String)> = [5, 8, 15, 30].into_iter().map(|n| (n, trf!("{seconds} s", seconds = n))).chain([(0, tr("Until it is closed").to_owned())]).collect();
                let options: Vec<(u32, &str)> = labels.iter().map(|(n, l)| (*n, l.as_str())).collect();
                if let Some(n) = controls::segmented(ui, p.seconds, &options) {
                    p.seconds = n;
                    changed = true;
                }
                note(ui, tr("It stays while the mouse is over it."));
                ui.add_space(8.0);
                if controls::secondary(ui, tr("Show an example")).clicked() {
                    example = true;
                }
            }
        });
        if self.settings.popup.on && !accounts.is_empty() {
            ui.add_space(16.0);
            let p = &mut self.settings.popup;
            card(ui, |ui| {
                card_title(ui, tr("Accounts with a popup"));
                for (n, (id, name, address)) in accounts.iter().enumerate() {
                    if n > 0 {
                        controls::row_line(ui);
                    }
                    let mut on = !p.quiet.contains(id);
                    if controls::switch_row(ui, &mut on, name, address) {
                        p.quiet.retain(|q| q != id);
                        if !on {
                            p.quiet.push(*id);
                        }
                        changed = true;
                    }
                }
            });
        }
        ui.add_space(16.0);
        card(ui, |ui| {
            card_title(ui, tr("Reminders"));
            muted(ui, tr("When a reminder rings, its window opens in the bottom-right corner of the screen, over the other windows, and Windows flashes MailALM in the taskbar. Reminders ring only while MailALM runs."));
        });
        if cfg!(windows) {
            ui.add_space(16.0);
            self.notification_area_card(ui);
        }
        if example {
            self.popup.example();
        }
        if changed && let Err(e) = self.settings.save() {
            self.warn(e);
        }
    }
}

impl MailApp {
    /// The user's choice (2026-12-10): MailALM's icon in the notification area (`tray.rs`), and
    /// MailALM started with Windows there, off by default. The switch shows what Windows has (the
    /// user's Run key), read again every few seconds, not a copy kept in MailALM's settings.
    fn notification_area_card(&mut self, ui: &mut Ui) {
        use crate::tray::Startup;
        let fresh = self.settings_ui.startup.as_ref().is_some_and(|(_, at)| at.elapsed() < STARTUP_READ_EVERY);
        if !fresh {
            self.settings_ui.startup = Some((crate::tray::startup(), Instant::now()));
        }
        let startup = self.settings_ui.startup.as_ref().map_or(Startup::Off, |(s, _)| s.clone());
        let mut on = startup == Startup::On;
        let mut asked: Option<bool> = None;
        card(ui, |ui| {
            card_title(ui, tr("Notification area"));
            muted(ui, tr("MailALM's icon stays there while MailALM runs. Closing the window keeps MailALM running, out of the taskbar: a click on the icon shows the window again, and its right-click menu has Quit MailALM."));
            ui.add_space(8.0);
            if controls::switch_row(
                ui,
                &mut on,
                tr("Start MailALM with Windows, in the notification area"),
                tr("When you sign in to Windows, MailALM starts without its window: its icon only. For your Windows account alone."),
            ) {
                asked = Some(on);
            }
            match &startup {
                Startup::TurnedOff => note(ui, tr("Turned off in Windows' startup apps: turning it on here turns it on there too.")),
                Startup::Elsewhere(command) => note(ui, &trf!("Windows starts MailALM from another place: {command}", command = command)),
                Startup::Off | Startup::On => {}
            }
        });
        if let Some(on) = asked {
            if let Err(e) = crate::tray::set_startup(on) {
                self.warn(trf!("Windows refused this change: {error}", error = e));
            }
            // Read again at once: the switch shows what Windows has now.
            self.settings_ui.startup = None;
        }
    }
}

// ---- help and about ----

fn help_section(ui: &mut Ui) {
    card(ui, |ui| {
        card_title(ui, "MailALM");
        ui.label(RichText::new(format!("MailALM {} · MIT OR Apache-2.0", env!("CARGO_PKG_VERSION"))).color(t::muted()));
    });
    ui.add_space(16.0);
    card(ui, |ui| {
        card_title(ui, tr("Keyboard shortcuts"));
        let keys = [
            ("Ctrl+Shift+E", tr("New event")),
            ("Ctrl+Shift+K", tr("New task")),
            ("↑ ↓", tr("The message before or after, in the list")),
            (tr("Delete"), tr("Delete the message selected")),
        ];
        for (key, what) in keys {
            controls::row_line(ui);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(140.0, 18.0), Sense::hover());
                ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, key, fonts::medium(12.5), t::accent_text());
                ui.label(RichText::new(what).size(13.0).color(t::text()));
            });
        }
    });
    ui.add_space(16.0);
    card(ui, |ui| {
        card_title(ui, tr("Where MailALM keeps your data"));
        muted(ui, tr("Passwords and Microsoft and Google sign-ins are kept in the Windows Credential Manager. The mail cache is in your local application data folder."));
        ui.add(egui::Label::new(RichText::new(Settings::cache_dir().display().to_string()).monospace().size(12.0).color(t::faint())).selectable(true).wrap());
    });
}
