//! Adding and changing an account (PLAN.md, section 4; AddAccount mockup): the dialog that signs
//! in once before the account is kept. On the left, the kind of account (Outlook.com, Gmail,
//! Vidéotron, Bell, other IMAP); on the right, its sign-in, what syncs with it, its name and
//! colour, whether MCP agents may see it, and the servers it contacts. IMAP accounts (Vidéotron,
//! Bell, other) sign in with a password; Hotmail and Outlook.com accounts in the browser, on
//! Microsoft's page (phase 3); Gmail accounts on Google's page (phase 4).

use std::sync::mpsc::{self, Receiver};

use egui::{Align, Align2, Color32, ComboBox, CornerRadius, Frame, Grid, Id, Layout, Margin, Modal, Rect, Response, RichText, Sense, Shadow, Shape, Stroke, StrokeKind, TextEdit, Ui, Vec2, pos2, vec2};
use mailalm_engine::OAuthAccount;
use mailalm_model::{Account, AccountId, ImapPreset, Provider, Rgb, Security, Server, account_color};

use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme as t;
use crate::ui::controls;

/// Domains served by Microsoft and Google, whose accounts use their own APIs (phases 3 and 4).
const OUTLOOK_DOMAINS: [&str; 6] = ["hotmail.com", "outlook.com", "live.ca", "live.com", "msn.com", "hotmail.ca"];
const GMAIL_DOMAINS: [&str; 2] = ["gmail.com", "googlemail.com"];

/// The servers an account that signs in in the browser contacts.
const MICROSOFT_HOSTS: &str = "login.microsoftonline.com, graph.microsoft.com";
const GOOGLE_HOSTS: &str = "accounts.google.com, oauth2.googleapis.com, gmail.googleapis.com, www.googleapis.com, people.googleapis.com, tasks.googleapis.com";
/// The colours offered for an account (MailALM's account palette).
const COLOURS: usize = 8;

fn domain(address: &str) -> String {
    address.rsplit_once('@').map(|(_, d)| d.trim().to_ascii_lowercase()).unwrap_or_default()
}

/// The kinds of account the dialog's left column offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Outlook,
    Gmail,
    Videotron,
    Bell,
    /// Any IMAP and SMTP provider, its servers typed.
    Other,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Outlook, Kind::Gmail, Kind::Videotron, Kind::Bell, Kind::Other];

    /// The kind of an account's provider.
    pub fn of(provider: Provider) -> Kind {
        match provider {
            Provider::Outlook => Kind::Outlook,
            Provider::Gmail => Kind::Gmail,
            Provider::Imap(ImapPreset::Videotron) => Kind::Videotron,
            Provider::Imap(ImapPreset::Bell) => Kind::Bell,
            Provider::Imap(ImapPreset::Custom) => Kind::Other,
        }
    }

    /// The kind an address's domain calls for, if it is one MailALM knows.
    pub fn for_address(address: &str) -> Option<Kind> {
        let d = domain(address);
        if OUTLOOK_DOMAINS.contains(&d.as_str()) {
            return Some(Kind::Outlook);
        }
        if GMAIL_DOMAINS.contains(&d.as_str()) {
            return Some(Kind::Gmail);
        }
        match ImapPreset::for_address(address) {
            ImapPreset::Videotron => Some(Kind::Videotron),
            ImapPreset::Bell => Some(Kind::Bell),
            ImapPreset::Custom => None,
        }
    }

    /// The provider whose page in the browser signs this kind in (Microsoft, Google), if any.
    pub fn browser(self) -> Option<Provider> {
        match self {
            Kind::Outlook => Some(Provider::Outlook),
            Kind::Gmail => Some(Provider::Gmail),
            _ => None,
        }
    }

    /// The built-in servers of an IMAP kind (`Custom`: typed by the user); `None` for the others.
    pub fn preset(self) -> Option<ImapPreset> {
        match self {
            Kind::Videotron => Some(ImapPreset::Videotron),
            Kind::Bell => Some(ImapPreset::Bell),
            Kind::Other => Some(ImapPreset::Custom),
            Kind::Outlook | Kind::Gmail => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Outlook => "Outlook.com / Hotmail",
            Kind::Gmail => "Gmail",
            Kind::Videotron => "Vidéotron",
            Kind::Bell => "Bell",
            Kind::Other => tr("Other email (IMAP)"),
        }
    }

    fn letter(self) -> &'static str {
        match self {
            Kind::Outlook => "O",
            Kind::Gmail => "G",
            Kind::Videotron => "V",
            Kind::Bell => "B",
            Kind::Other => "@",
        }
    }

    /// How it signs in, under its name.
    fn how(self) -> &'static str {
        match self {
            Kind::Outlook => tr("Microsoft sign-in"),
            Kind::Gmail => tr("Google sign-in"),
            Kind::Videotron | Kind::Bell => tr("IMAP and SMTP, built-in settings"),
            Kind::Other => tr("Enter server settings yourself"),
        }
    }

    /// Which addresses it is for.
    fn lead(self) -> &'static str {
        match self {
            Kind::Outlook => tr("@hotmail.com, @outlook.com, @live.ca and other Microsoft addresses."),
            Kind::Gmail => tr("@gmail.com addresses."),
            Kind::Videotron => tr("@videotron.ca addresses."),
            Kind::Bell => tr("@bell.net and @sympatico.ca addresses."),
            Kind::Other => tr("Any provider with IMAP and SMTP."),
        }
    }

    fn example(self) -> &'static str {
        match self {
            Kind::Videotron => "name@videotron.ca",
            Kind::Bell => "name@bell.net",
            _ => "name@example.com",
        }
    }

    /// The colour of its tile and of a new account of this kind: MailALM's first account colours
    /// (the mockups' Outlook, Gmail, Vidéotron and Bell colours).
    fn colour(self) -> Option<Rgb> {
        match self {
            Kind::Outlook => Some(account_color(0)),
            Kind::Gmail => Some(account_color(1)),
            Kind::Videotron => Some(account_color(2)),
            Kind::Bell => Some(account_color(3)),
            Kind::Other => None,
        }
    }

    /// What syncs with an account of this kind: (kept on its server, what).
    fn features(self) -> Vec<(bool, &'static str)> {
        match self {
            Kind::Outlook => vec![
                (true, tr("Mail and folders")),
                (true, tr("Junk reported to Outlook.com")),
                (true, tr("Rules on the server")),
                (true, tr("Calendar and Teams links")),
                (true, "Microsoft To Do"),
                (true, tr("Contacts")),
            ],
            Kind::Gmail => vec![
                (true, tr("Mail and labels")),
                (true, tr("Blocked and allowed senders (Gmail filters)")),
                (true, tr("Filters on the server")),
                (true, tr("Google Calendar and Meet")),
                (true, "Google Tasks"),
                (true, tr("Contacts")),
            ],
            Kind::Videotron | Kind::Bell | Kind::Other => vec![
                (true, tr("Mail and folders")),
                (false, tr("Blocked senders and rules (in MailALM)")),
                (false, tr("Calendar and tasks (on this PC)")),
            ],
        }
    }
}

/// A kind of account in the left column: its tile, its name, how it signs in.
fn kind_choice(ui: &mut Ui, kind: Kind, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, kind.name()));
    let p = ui.painter();
    // Chosen: outlined in the accent on the selected folder's grey (the blue is the selected
    // message's).
    let fill = if selected {
        t::folder_sel()
    } else if response.hovered() {
        t::raised()
    } else {
        t::panel()
    };
    p.rect_filled(rect, 10.0, fill);
    p.rect_stroke(rect, 10.0, Stroke::new(1.0, if selected { t::accent() } else { t::line() }), StrokeKind::Inside);
    let tile = Rect::from_min_size(pos2(rect.left() + 12.0, rect.center().y - 16.0), Vec2::splat(32.0));
    p.rect_filled(tile, 8.0, kind.colour().map_or(t::muted(), t::account));
    // The mockup's dark ink on the account colours, the same in both themes.
    p.text(tile.center(), Align2::CENTER_CENTER, kind.letter(), fonts::bold(14.0), Color32::from_rgb(0x0b, 0x12, 0x20));
    let x = tile.right() + 12.0;
    let clip = p.with_clip_rect(Rect::from_min_max(pos2(x, rect.top()), pos2(rect.right() - 8.0, rect.bottom())));
    clip.text(pos2(x, rect.top() + 18.0), Align2::LEFT_CENTER, kind.name(), fonts::semibold(13.0), t::text());
    clip.text(pos2(x, rect.top() + 36.0), Align2::LEFT_CENTER, kind.how(), fonts::regular(12.0), t::faint());
    response
}

/// One of the account colours, round; ringed when it is the one chosen.
fn swatch(ui: &mut Ui, color: Rgb, chosen: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, tr("Colour")));
    let p = ui.painter();
    p.circle_filled(rect.center(), 11.0, t::account(color));
    if chosen {
        p.circle_stroke(rect.center(), 12.0, Stroke::new(2.0, t::text()));
    } else if response.hovered() {
        p.circle_stroke(rect.center(), 12.0, Stroke::new(1.0, t::muted()));
    }
    response
}

/// A label above a field.
fn field_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(t::muted()));
}

/// The look of the dialog's text fields.
fn field<'t>(text: &'t mut String, width: f32) -> TextEdit<'t> {
    TextEdit::singleline(text).desired_width(width).margin(Margin::symmetric(10, 7))
}

/// A horizontal line across the dialog.
fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, t::line()));
}

/// The dialog's state.
pub struct AccountForm {
    /// The account being changed, or `None` for a new one.
    editing: Option<Account>,
    /// The kind chosen in the left column (a new account).
    kind: Kind,
    /// The colour chosen; `None`: the kind's.
    color: Option<Rgb>,
    /// MCP agents may see the new account (off by default).
    mcp: bool,
    name: String,
    address: String,
    username: String,
    password: String,
    imap_host: String,
    imap_port: String,
    imap_security: Security,
    smtp_host: String,
    smtp_port: String,
    smtp_security: Security,
    /// The servers were typed by the user: the address no longer changes them.
    servers_typed: bool,
    show_servers: bool,
    checking: Option<Receiver<Result<Checked, String>>>,
    error: Option<String>,
    /// The account checked, waiting for the sign-in's answer.
    candidate: Option<Account>,
}

/// What the dialog ended with.
pub enum FormResult {
    Open,
    Cancelled,
    /// The account to keep, and its new secret if any (to put in the keychain).
    Done(Account, Option<Secret>),
}

/// What goes into the keychain for an account.
pub enum Secret {
    /// An IMAP account's password.
    Password(String),
    /// An Outlook or Gmail account's sign-in in the browser (refresh token).
    RefreshToken(String),
}

/// What a successful sign-in check gave.
enum Checked {
    Imap,
    OAuth(OAuthAccount),
}

impl AccountForm {
    pub fn new() -> Self {
        Self {
            editing: None,
            kind: Kind::Outlook,
            color: None,
            mcp: false,
            name: String::new(),
            address: String::new(),
            username: String::new(),
            password: String::new(),
            imap_host: String::new(),
            imap_port: "993".to_owned(),
            imap_security: Security::Tls,
            smtp_host: String::new(),
            smtp_port: "465".to_owned(),
            smtp_security: Security::Tls,
            servers_typed: false,
            show_servers: false,
            checking: None,
            error: None,
            candidate: None,
        }
    }

    pub fn edit(account: &Account) -> Self {
        let mut f = Self::new();
        f.name = account.name.clone();
        f.address = account.address.clone();
        f.username = account.username.clone();
        if let Some(s) = &account.imap {
            f.imap_host = s.host.clone();
            f.imap_port = s.port.to_string();
            f.imap_security = s.security;
        }
        if let Some(s) = &account.smtp {
            f.smtp_host = s.host.clone();
            f.smtp_port = s.port.to_string();
            f.smtp_security = s.security;
        }
        f.servers_typed = true;
        f.show_servers = true;
        f.kind = Kind::of(account.provider);
        f.color = Some(account.color);
        f.editing = Some(account.clone());
        f
    }

    /// Whether MCP agents may see the account (asked for a new one; off by default).
    pub fn mcp_visible(&self) -> bool {
        self.mcp
    }

    /// The kind chosen in the left column: its built-in servers, unless the user typed theirs.
    fn choose(&mut self, kind: Kind) {
        self.kind = kind;
        self.error = None;
        if self.servers_typed {
            return;
        }
        match kind.preset().and_then(ImapPreset::servers) {
            Some((imap, smtp)) => {
                self.imap_host = imap.host;
                self.imap_port = imap.port.to_string();
                self.imap_security = imap.security;
                self.smtp_host = smtp.host;
                self.smtp_port = smtp.port.to_string();
                self.smtp_security = smtp.security;
            }
            None => {
                self.imap_host.clear();
                self.smtp_host.clear();
                self.imap_port = "993".to_owned();
                self.smtp_port = "465".to_owned();
                self.imap_security = Security::Tls;
                self.smtp_security = Security::Tls;
            }
        }
        self.show_servers = kind == Kind::Other;
    }

    /// Fills the servers from the preset the address calls for, until the user types their own.
    fn follow_address(&mut self) {
        if self.servers_typed || self.editing.is_some() {
            return;
        }
        if let Some((imap, smtp)) = ImapPreset::for_address(&self.address).servers() {
            self.imap_host = imap.host;
            self.imap_port = imap.port.to_string();
            self.imap_security = imap.security;
            self.smtp_host = smtp.host;
            self.smtp_port = smtp.port.to_string();
            self.smtp_security = smtp.security;
        }
    }

    /// An account that signs in on its provider's page, not with a password: Hotmail and
    /// Outlook.com (Microsoft), Gmail (Google).
    fn browser_provider(&self) -> Option<Provider> {
        match &self.editing {
            Some(a) => matches!(a.provider, Provider::Outlook | Provider::Gmail).then_some(a.provider),
            None => self.kind.browser(),
        }
    }

    /// What this build cannot do for the address.
    fn unsupported(&self) -> Option<&'static str> {
        match self.browser_provider() {
            Some(Provider::Outlook) if !mailalm_engine::microsoft_available() => {
                Some(tr("This copy of MailALM was built without Microsoft sign-in: Hotmail and Outlook.com accounts cannot be added."))
            }
            Some(Provider::Gmail) if !mailalm_engine::google_available() => {
                Some(tr("This copy of MailALM was built without Google sign-in: Gmail accounts cannot be added."))
            }
            _ => None,
        }
    }

    /// The account the form describes, or what is wrong with it.
    fn account(&self, id: AccountId, color: Rgb) -> Result<Account, String> {
        let address = self.address.trim().to_owned();
        if !mailalm_mime::address_is_valid(&address) {
            return Err(tr("Enter the account's e-mail address.").to_owned());
        }
        if let Some(why) = self.unsupported() {
            return Err(why.to_owned());
        }
        let port = |s: &str, what: &str| {
            s.trim().parse::<u16>().ok().filter(|p| *p != 0).ok_or(trf!("The {protocol} port is not a number between 1 and 65535.", protocol = what))
        };
        let imap = Server::new(self.imap_host.trim(), port(&self.imap_port, "IMAP")?, self.imap_security);
        let smtp = Server::new(self.smtp_host.trim(), port(&self.smtp_port, "SMTP")?, self.smtp_security);
        if !imap.host_is_valid() {
            return Err(tr("The IMAP server's name is not valid (a name like imap.example.com).").to_owned());
        }
        if !smtp.host_is_valid() {
            return Err(tr("The SMTP server's name is not valid (a name like smtp.example.com).").to_owned());
        }
        let preset = ImapPreset::for_address(&address);
        let preset = match preset.servers() {
            Some((pi, ps)) if pi == imap && ps == smtp => preset,
            _ => ImapPreset::Custom,
        };
        let name = if self.name.trim().is_empty() { Provider::Imap(preset).label().to_owned() } else { self.name.trim().to_owned() };
        Ok(Account {
            id,
            name,
            address,
            provider: Provider::Imap(preset),
            color,
            username: self.username.trim().to_owned(),
            imap: Some(imap),
            smtp: Some(smtp),
        })
    }

    /// Shows the dialog. `new_id` and `color` are used for a new account.
    pub fn show(&mut self, ctx: &egui::Context, new_id: AccountId, color: Rgb) -> FormResult {
        let color = self.chosen_color(color);
        // The sign-in's answer.
        if let Some(rx) = &self.checking
            && let Ok(result) = rx.try_recv()
        {
            self.checking = None;
            match result {
                Ok(Checked::Imap) => {
                    if let Some(account) = self.candidate.take() {
                        let password = (!self.password.is_empty()).then(|| Secret::Password(std::mem::take(&mut self.password)));
                        return FormResult::Done(account, password);
                    }
                }
                Ok(Checked::OAuth(m)) => match self.browser_account(&m, new_id, color) {
                    Ok(account) => return FormResult::Done(account, Some(Secret::RefreshToken(m.refresh_token))),
                    Err(e) => self.error = Some(e),
                },
                Err(e) => self.error = Some(e),
            }
        }

        let mut result = FormResult::Open;
        let busy = self.checking.is_some();
        let browser = self.browser_provider();
        let new = self.editing.is_none();
        let title = if new { tr("Add an account") } else { tr("Account settings") };
        let width = (ctx.content_rect().width() - 32.0).clamp(600.0, 940.0);
        let left = if new { 280.0 } else { 0.0 };
        let frame = Frame::new()
            .fill(t::panel())
            .stroke(Stroke::new(1.0, t::line()))
            .corner_radius(14)
            .shadow(Shadow { offset: [0, 16], blur: 48, spread: 0, color: Color32::from_black_alpha(140) });
        let mut picked: Option<Kind> = None;
        let mut close = false;
        let modal = Modal::new(Id::unique("mailalm-account-form")).frame(frame).backdrop_color(Color32::from_black_alpha(158)).show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            // The title, and the close button.
            Frame::new().inner_margin(Margin::symmetric(22, 14)).show(ui, |ui| {
                ui.set_width(width - 44.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).font(fonts::bold(17.0)).color(t::text()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icons::button(ui, Icon::Close, vec2(30.0, 30.0), t::muted(), t::panel2(), tr("Close")).clicked() {
                            close = true;
                        }
                    });
                });
            });
            rule(ui);
            // The kinds of account on the left (a new account), the rest on the right.
            let background = ui.painter().add(Shape::Noop);
            let body = ui
                .horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    if new {
                        ui.vertical(|ui| {
                            ui.set_width(left);
                            Frame::new().inner_margin(Margin::same(16)).show(ui, |ui| {
                                ui.set_width(left - 32.0);
                                ui.spacing_mut().item_spacing.y = 8.0;
                                ui.add_enabled_ui(!busy, |ui| {
                                    for k in Kind::ALL {
                                        if kind_choice(ui, k, k == self.kind).clicked() && k != self.kind {
                                            picked = Some(k);
                                        }
                                    }
                                });
                            });
                        });
                    }
                    ui.vertical(|ui| {
                        ui.set_width(width - left);
                        Frame::new().inner_margin(Margin::symmetric(22, 18)).show(ui, |ui| {
                            ui.set_width(width - left - 44.0);
                            ui.spacing_mut().item_spacing = vec2(8.0, 14.0);
                            self.body(ui, ctx, busy, color);
                        });
                    });
                })
                .response
                .rect;
            if new {
                ui.painter().set(background, Shape::rect_filled(Rect::from_min_max(body.min, pos2(body.left() + left, body.bottom())), 0.0, t::panel2()));
                ui.painter().vline(body.left() + left, body.y_range(), Stroke::new(1.0, t::line()));
            }
            rule(ui);
            // The buttons.
            Frame::new().fill(t::panel2()).corner_radius(CornerRadius { nw: 0, ne: 0, sw: 14, se: 14 }).inner_margin(Margin::symmetric(22, 14)).show(ui, |ui| {
                ui.set_width(width - 44.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    match browser {
                        // A sign-in in the browser adds the account by itself: its button is above.
                        Some(_) if new => {}
                        Some(_) => {
                            if ui.add_enabled_ui(!busy, |ui| controls::primary(ui, tr("Save"))).inner.clicked() {
                                self.save_browser(color, &mut result);
                            }
                        }
                        None => {
                            let label = if new { tr("Connect") } else { tr("Save") };
                            if ui.add_enabled_ui(!busy, |ui| controls::primary(ui, label)).inner.clicked() {
                                self.submit(ctx, new_id, color, &mut result);
                            }
                        }
                    }
                    // A sign-in in the browser can be left: its answer is then ignored.
                    if ui.add_enabled_ui(!busy || browser.is_some(), |ui| controls::secondary(ui, tr("Cancel"))).inner.clicked() {
                        result = FormResult::Cancelled;
                    }
                });
            });
        });
        if let Some(k) = picked {
            self.choose(k);
        }
        if (close || modal.should_close()) && (!busy || browser.is_some()) && matches!(result, FormResult::Open) {
            result = FormResult::Cancelled;
        }
        result
    }

    /// The colour of the account: the one chosen, else the kind's, else `fallback`.
    fn chosen_color(&self, fallback: Rgb) -> Rgb {
        self.color.or(self.kind.colour()).unwrap_or(fallback)
    }

    /// The right column: the kind, its sign-in, what syncs with it, its name and colour, MCP, and
    /// the servers it contacts.
    fn body(&mut self, ui: &mut Ui, ctx: &egui::Context, busy: bool, color: Rgb) {
        let kind = self.kind;
        let browser = self.browser_provider();
        let new = self.editing.is_none();
        let full = ui.available_width();
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(kind.name()).font(fonts::bold(16.0)).color(t::text()));
            let lead = if new { kind.lead() } else { self.address.as_str() };
            ui.label(RichText::new(lead).size(13.0).color(t::muted()));
        });
        match browser {
            Some(provider) => {
                Frame::new().fill(t::panel2()).stroke(Stroke::new(1.0, t::line())).corner_radius(10).inner_margin(Margin::same(14)).show(ui, |ui| {
                    ui.set_width(full - 30.0);
                    ui.spacing_mut().item_spacing.y = 10.0;
                    if busy {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(tr("Waiting for the sign-in in your browser…")).color(t::muted()));
                        });
                    } else {
                        let label = match (new, provider) {
                            (false, _) => tr("Sign in again"),
                            (true, Provider::Gmail) => tr("Sign in with Google"),
                            (true, _) => tr("Sign in with Microsoft"),
                        };
                        if controls::button(ui, label, &controls::Look::primary().icon(Icon::External, 16.0)).clicked() {
                            self.submit_browser(ctx, provider);
                        }
                    }
                    let intro = match provider {
                        Provider::Gmail => tr("Gmail. MailALM opens Google's sign-in page in your browser: the password is typed there, never in MailALM. Google warns that it has not verified MailALM: choose Advanced, then Go to MailALM, and tick every permission."),
                        _ => tr("Hotmail or Outlook.com. MailALM opens Microsoft's sign-in page in your browser: the password is typed there, never in MailALM."),
                    };
                    ui.label(RichText::new(intro).size(12.0).color(t::muted()));
                    ui.label(RichText::new(tr("MailALM keeps only the sign-in's token, in the Windows Credential Manager.")).size(12.0).color(t::faint()));
                });
            }
            None => {
                ui.add_enabled_ui(!busy, |ui| self.fields(ui, full));
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(tr("Signing in…")).color(t::muted()));
                    });
                }
            }
        }
        // What syncs with the account.
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            field_label(ui, tr("What syncs with the account"));
            let column = ((full - 8.0) / 2.0).max(120.0);
            for pair in kind.features().chunks(2) {
                ui.horizontal(|ui| {
                    for (server, text) in pair {
                        let (icon, colour) = if *server { (Icon::Check, t::text()) } else { (Icon::Local, t::muted()) };
                        let (rect, _) = ui.allocate_exact_size(vec2(column, 20.0), Sense::hover());
                        icons::paint_with(ui.painter(), Rect::from_center_size(pos2(rect.left() + 7.0, rect.center().y), Vec2::splat(14.0)), icon, colour, 2.2);
                        ui.painter().with_clip_rect(rect).text(pos2(rect.left() + 22.0, rect.center().y), Align2::LEFT_CENTER, *text, fonts::regular(13.0), colour);
                    }
                });
            }
        });
        rule(ui);
        // Its name and colour.
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                field_label(ui, tr("Name in MailALM"));
                ui.add_enabled(!busy, field(&mut self.name, 180.0).hint_text(tr("Vidéotron, Bell, Outlook, Gmail, Work…")));
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                field_label(ui, tr("Colour"));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for n in 0..COLOURS {
                        let c = account_color(n);
                        if swatch(ui, c, c == color).clicked() {
                            self.color = Some(c);
                        }
                    }
                });
            });
        });
        if new {
            controls::switch_row(ui, &mut self.mcp, tr("Visible to MCP agents (off by default)"), tr("You can change it later in Settings, MCP server."));
        }
        let servers = match browser {
            Some(Provider::Gmail) => GOOGLE_HOSTS.to_owned(),
            Some(_) => MICROSOFT_HOSTS.to_owned(),
            None => {
                let hosts: Vec<&str> = [self.imap_host.trim(), self.smtp_host.trim()].into_iter().filter(|h| !h.is_empty()).collect();
                if hosts.is_empty() { tr("only the servers you enter").to_owned() } else { hosts.join(", ") }
            }
        };
        ui.label(RichText::new(trf!("Servers contacted for this account: {servers}. No autoconfiguration service is asked.", servers = servers)).size(12.0).color(t::faint()));
        if let Some(why) = self.unsupported() {
            ui.label(RichText::new(why).color(t::warn()));
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(t::danger()));
        }
    }

    /// An IMAP account's address and password, and its servers.
    fn fields(&mut self, ui: &mut Ui, full: f32) {
        let half = ((full - 10.0) / 2.0).max(140.0);
        let mut address_changed = false;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.vertical(|ui| {
                ui.set_width(half);
                ui.spacing_mut().item_spacing.y = 4.0;
                field_label(ui, tr("E-mail address"));
                let addr = ui.add_enabled(self.editing.is_none(), field(&mut self.address, half).hint_text(self.kind.example()));
                address_changed = addr.changed();
            });
            ui.vertical(|ui| {
                ui.set_width(half);
                ui.spacing_mut().item_spacing.y = 4.0;
                field_label(ui, tr("Password"));
                let hint = if self.editing.is_some() { tr("Unchanged") } else { "" };
                ui.add(field(&mut self.password, half).password(true).hint_text(hint));
            });
        });
        if address_changed {
            // An address MailALM knows chooses its kind (a Gmail address: Google's sign-in).
            if self.editing.is_none()
                && let Some(k) = Kind::for_address(&self.address)
                && k != self.kind
            {
                self.choose(k);
            }
            self.follow_address();
        }
        Frame::new().fill(t::panel2()).stroke(Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(full - 26.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            let preset = matches!(self.kind, Kind::Videotron | Kind::Bell) && !self.servers_typed;
            let text = if preset {
                trf!(
                    "Built-in {provider} settings: IMAP {imap} and SMTP {smtp}, encrypted.",
                    provider = self.kind.name(),
                    imap = format!("{}:{}", self.imap_host, self.imap_port),
                    smtp = format!("{}:{}", self.smtp_host, self.smtp_port)
                )
            } else {
                tr("Every connection is encrypted: TLS, or STARTTLS which MailALM requires. There is no unencrypted option.").to_owned()
            };
            ui.label(RichText::new(text).size(12.0).color(t::muted()));
            if self.kind != Kind::Other || self.editing.is_some() {
                let label = if self.show_servers { tr("Hide the servers") } else { tr("Servers…") };
                if controls::small(ui, label).clicked() {
                    self.show_servers = !self.show_servers;
                }
            }
            if self.show_servers || self.kind == Kind::Other {
                self.servers(ui);
            }
        });
    }

    /// The IMAP and SMTP servers, as typed.
    fn servers(&mut self, ui: &mut Ui) {
        let mut typed = false;
        Grid::new("mailalm-account-servers").num_columns(4).spacing([8.0, 8.0]).show(ui, |ui| {
            ui.label(RichText::new(tr("User name")).size(12.0).color(t::muted()));
            typed |= ui.add(TextEdit::singleline(&mut self.username).hint_text(tr("The address")).desired_width(220.0)).changed();
            ui.end_row();
            ui.label(RichText::new(tr("Incoming (IMAP)")).size(12.0).color(t::muted()));
            typed |= ui.add(TextEdit::singleline(&mut self.imap_host).hint_text("imap.example.com").desired_width(220.0)).changed();
            typed |= ui.add(TextEdit::singleline(&mut self.imap_port).desired_width(48.0)).changed();
            typed |= security_combo(ui, "imap-security", &mut self.imap_security);
            ui.end_row();
            ui.label(RichText::new(tr("Outgoing (SMTP)")).size(12.0).color(t::muted()));
            typed |= ui.add(TextEdit::singleline(&mut self.smtp_host).hint_text("smtp.example.com").desired_width(220.0)).changed();
            typed |= ui.add(TextEdit::singleline(&mut self.smtp_port).desired_width(48.0)).changed();
            typed |= security_combo(ui, "smtp-security", &mut self.smtp_security);
            ui.end_row();
        });
        if typed {
            self.servers_typed = true;
        }
    }

    /// The account a sign-in in the browser gives. Changing an account, the same account must
    /// have signed in (another one picked on the provider's page is refused).
    fn browser_account(&self, m: &OAuthAccount, new_id: AccountId, color: Rgb) -> Result<Account, String> {
        let name = self.name.trim();
        let who = if m.provider == Provider::Gmail { "Google" } else { "Microsoft" };
        match &self.editing {
            Some(a) => {
                if a.provider != m.provider || !a.address.eq_ignore_ascii_case(&m.address) {
                    return Err(trf!("You signed in to {provider} as {signed_in}, not as {address}. Sign in again with {address}.", provider = who, signed_in = m.address, address = a.address));
                }
                let mut a = a.clone();
                if !name.is_empty() {
                    a.name = name.to_owned();
                }
                a.color = color;
                Ok(a)
            }
            None => Ok(Account {
                id: new_id,
                name: if name.is_empty() { m.provider.label().to_owned() } else { name.to_owned() },
                address: m.address.clone(),
                provider: m.provider,
                color,
                username: String::new(),
                imap: None,
                smtp: None,
            }),
        }
    }

    /// Opens the provider's sign-in page in the browser and waits for it on a thread.
    fn submit_browser(&mut self, ctx: &egui::Context, provider: Provider) {
        self.error = None;
        if let Some(why) = self.unsupported() {
            self.error = Some(why.to_owned());
            return;
        }
        let hint = self.address.trim().to_owned();
        if !hint.is_empty() && !mailalm_mime::address_is_valid(&hint) {
            self.error = Some(tr("Enter the account's e-mail address.").to_owned());
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("mailalm-browser-sign-in".to_owned()).spawn(move || {
            let mut open = |url: &str| open_in_browser(url);
            let signed_in = if provider == Provider::Gmail {
                mailalm_engine::google_sign_in(&hint, &mut open)
            } else {
                mailalm_engine::microsoft_sign_in(&hint, &mut open)
            };
            let _ = tx.send(signed_in.map(Checked::OAuth));
            ctx.request_repaint();
        });
        if spawned.is_err() {
            self.error = Some(tr("The sign-in could not be started.").to_owned());
            return;
        }
        self.checking = Some(rx);
    }

    /// Keeps an Outlook or Gmail account's new name and colour, without signing in again.
    fn save_browser(&mut self, color: Rgb, result: &mut FormResult) {
        if let Some(a) = &self.editing {
            let mut a = a.clone();
            let name = self.name.trim();
            if !name.is_empty() {
                a.name = name.to_owned();
            }
            a.color = color;
            *result = FormResult::Done(a, None);
        }
    }

    fn submit(&mut self, ctx: &egui::Context, new_id: AccountId, color: Rgb, result: &mut FormResult) {
        self.error = None;
        let id = match &self.editing {
            Some(a) => a.id,
            None => new_id,
        };
        let account = match self.account(id, color) {
            Ok(a) => a,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        if self.password.is_empty() {
            if self.editing.is_some() {
                // Same password: the servers are checked at the next sync.
                *result = FormResult::Done(account, None);
            } else {
                self.error = Some(tr("Enter the account's password.").to_owned());
            }
            return;
        }
        let (tx, rx) = mpsc::channel();
        let check = account.clone();
        let password = self.password.clone();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("mailalm-sign-in-check".to_owned()).spawn(move || {
            let _ = tx.send(mailalm_engine::test_sign_in(&check, &password).map(|()| Checked::Imap));
            ctx.request_repaint();
        });
        if spawned.is_err() {
            self.error = Some(tr("The sign-in could not be started.").to_owned());
            return;
        }
        self.candidate = Some(account);
        self.checking = Some(rx);
    }
}

fn security_combo(ui: &mut Ui, id: &str, value: &mut Security) -> bool {
    let before = *value;
    ComboBox::from_id_salt(id)
        .selected_text(match value {
            Security::Tls => "TLS",
            Security::StartTls => "STARTTLS",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(value, Security::Tls, "TLS");
            ui.selectable_value(value, Security::StartTls, "STARTTLS");
        });
    before != *value
}

/// Shows a web page in the default browser (Windows' URL handler): the sign-in pages MailALM
/// builds itself, and an event's link the user clicked (checked by the model first). `https://`
/// addresses alone.
pub(crate) fn open_in_browser(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err(tr("not a secure web address").to_owned());
    }
    launch_browser(url)
}

/// Shows a link of a received message in the default browser, after the user confirmed it
/// (`reading.rs`): `https://` or `http://` addresses alone (the scheme in lower case, as the
/// editor's model writes it), without spaces, controls, invisible characters or quotes, at most
/// 4096 bytes. Anything else, which Windows' URL handler could give to another program, is
/// refused.
pub(crate) fn open_web_link(url: &str) -> Result<(), String> {
    let web = url.starts_with("https://") || url.starts_with("http://");
    let clean = !url.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '\\' | '^' | '`' | '{' | '}' | '|') || ('\u{200b}'..='\u{206f}').contains(&c) || c == '\u{feff}');
    if !web || !clean || url.len() > 4096 {
        return Err(tr("not a web address MailALM opens").to_owned());
    }
    launch_browser(url)
}

/// Windows' URL handler, with an address already checked.
fn launch_browser(url: &str) -> Result<(), String> {
    std::process::Command::new("rundll32.exe")
        .arg("url.dll,FileProtocolHandler")
        .arg(url)
        .spawn()
        .map(drop)
        .map_err(|e| trf!("the browser could not be opened: {error}", error = e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_provider_has_its_kind_and_back() {
        for kind in Kind::ALL {
            let provider = kind.browser().or(kind.preset().map(Provider::Imap)).unwrap_or(Provider::Gmail);
            assert_eq!(Kind::of(provider), kind, "{kind:?}");
        }
        assert_eq!(Kind::Outlook.browser(), Some(Provider::Outlook));
        assert_eq!(Kind::Gmail.preset(), None);
        assert_eq!(Kind::Bell.browser(), None);
    }

    #[test]
    fn an_address_chooses_the_kind_it_calls_for() {
        assert_eq!(Kind::for_address("someone@Hotmail.com"), Some(Kind::Outlook));
        assert_eq!(Kind::for_address("someone@live.ca"), Some(Kind::Outlook));
        assert_eq!(Kind::for_address("someone@gmail.com"), Some(Kind::Gmail));
        assert_eq!(Kind::for_address("someone@videotron.ca"), Some(Kind::Videotron));
        assert_eq!(Kind::for_address("someone@sympatico.ca"), Some(Kind::Bell));
        assert_eq!(Kind::for_address("someone@example.com"), None);
        assert_eq!(Kind::for_address("someone@gmail.co"), None, "not yet typed whole");
    }

    #[test]
    fn choosing_a_kind_fills_its_servers_until_the_user_types_theirs() {
        let mut f = AccountForm::new();
        assert_eq!(f.kind, Kind::Outlook);
        assert!(!f.mcp_visible(), "hidden from MCP agents by default");
        f.choose(Kind::Bell);
        assert_eq!(f.browser_provider(), None);
        assert_eq!(f.imap_host, "imap.bell.net");
        f.choose(Kind::Other);
        assert!(f.imap_host.is_empty() && f.show_servers);
        f.imap_host = "imap.example.com".into();
        f.servers_typed = true;
        f.choose(Kind::Videotron);
        assert_eq!(f.imap_host, "imap.example.com", "typed servers are kept");
        f.choose(Kind::Gmail);
        assert_eq!(f.browser_provider(), Some(Provider::Gmail));
        assert_eq!(f.chosen_color(Rgb(1, 2, 3)), account_color(1), "the kind's colour");
        f.color = Some(account_color(5));
        assert_eq!(f.chosen_color(Rgb(1, 2, 3)), account_color(5));
    }
}
