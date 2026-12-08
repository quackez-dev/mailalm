//! The calendars, tasks and contacts of every account, as the interface keeps them from the
//! engine's events (phase 6), and what the pages, windows and panels that show them share: the
//! calendar page (`calendar.rs`), the event windows (`event_window.rs`), the reminders
//! (`reminders.rs`), the tasks (`tasks.rs`), the contacts (`contacts.rs`), the invitations in the
//! reading pane (`invitation.rs`) and the addresses offered in the recipient fields
//! (`autocomplete.rs`).
//!
//! Everything here came from a server or from mail: the model's readers cleaned and capped it;
//! the pages show it as text, and a link only by its domain until the user clicks it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use egui::Color32;
use mailalm_engine::agenda::{AddressBook, Source};
use mailalm_engine::{Command, Engine, Event as EngineEvent, PimCommand};
use mailalm_model::pim::{Calendar, Contact, Event as CalendarEvent, Task, TaskList, web_link};
use mailalm_model::{Account, AccountId, Person, Provider, Workspace};

use crate::calendar::CalendarView;
use crate::contacts::ContactsView;
use crate::event_window::EventEditor;
use crate::i18n::tr;
use crate::icons::Icon;
use crate::invitation::InvitationState;
use crate::mailbox::{Mailboxes, MessageKey};
use crate::reminders::Reminders;
use crate::tasks::TasksView;
use crate::theme as t;

/// How often the addresses offered are gathered again from the mail cache (at most).
const BOOK_EVERY: Duration = Duration::from_secs(10);

/// One account's calendars, events, task lists, tasks and contacts, as its cache has them.
#[derive(Debug, Default)]
pub struct AccountPim {
    pub calendars: Vec<Calendar>,
    pub events: Vec<CalendarEvent>,
    pub lists: Vec<TaskList>,
    pub tasks: Vec<Task>,
    pub contacts: Vec<Contact>,
}

impl AccountPim {
    pub fn calendar(&self, id: &str) -> Option<&Calendar> {
        self.calendars.iter().find(|c| c.id == id)
    }
}

/// What the pages need from the main window.
pub struct Ctx<'a> {
    pub ws: &'a Workspace,
    pub engine: &'a Engine,
}

impl Ctx<'_> {
    pub fn account(&self, id: AccountId) -> Option<&Account> {
        self.ws.account(id)
    }

    pub fn color(&self, id: AccountId) -> Color32 {
        self.account(id).map_or(t::faint(), |a| t::account(a.color))
    }

    pub fn name(&self, id: AccountId) -> String {
        self.account(id).map(|a| a.name.clone()).unwrap_or_default()
    }

    pub fn provider(&self, id: AccountId) -> Option<Provider> {
        self.account(id).map(|a| a.provider)
    }

    /// Sends a calendar or task command to the account's worker; `false` when it isn't running.
    pub fn send(&self, id: AccountId, c: PimCommand) -> bool {
        self.engine.send(id, Command::Pim(c))
    }
}

/// The pages of the navigation bar besides Mail (PLAN.md, section 12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PimPage {
    Calendar,
    Contacts,
    Tasks,
}

impl PimPage {
    pub fn title(self) -> &'static str {
        match self {
            PimPage::Calendar => tr("Calendar"),
            PimPage::Contacts => tr("Contacts"),
            PimPage::Tasks => tr("Tasks"),
        }
    }
}

/// The calendar an event can go to: an account's calendar that can be changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarChoice {
    pub account: AccountId,
    pub calendar: String,
    pub label: String,
    pub provider: Provider,
    /// Its account's address (the organizer of the meetings planned there).
    pub address: String,
}

/// The calendars, tasks and contacts of every account, and the pages and windows that show them.
#[derive(Default)]
pub struct Pim {
    pub data: BTreeMap<AccountId, AccountPim>,
    /// Goes up at every change of the data: what is worked out from it is worked out again.
    pub generation: u64,
    pub calendar: CalendarView,
    pub editors: Vec<EventEditor>,
    pub next_editor: u64,
    pub tasks: TasksView,
    pub contacts: ContactsView,
    /// The invitations read from messages: (message, part) → what was read.
    pub invitations: HashMap<(MessageKey, usize), InvitationState>,
    pub reminders: Reminders,
    /// The addresses offered in the recipient fields.
    pub book: AddressBook,
    book_key: (u64, u64),
    book_at: Option<Instant>,
    /// What to say in the status bar (text, whether it is a problem).
    pub notices: Vec<(String, bool)>,
    /// A message to write to someone (from the contacts page): the account and the person.
    pub compose_to: Option<(AccountId, Person)>,
    /// "Sync" was clicked in a page's commands: the app sends and receives all.
    pub sync_asked: bool,
}

impl Pim {
    pub fn new() -> Pim {
        Pim { reminders: Reminders::load(), ..Pim::default() }
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.notices.push((text.into(), false));
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        self.notices.push((text.into(), true));
    }

    /// Takes the engine's calendar, task, contact and invitation events; gives the others back.
    pub fn take(&mut self, e: EngineEvent) -> Option<EngineEvent> {
        match e {
            EngineEvent::Calendars { account, calendars, events } => {
                let d = self.data.entry(account).or_default();
                d.calendars = calendars;
                d.events = events;
            }
            EngineEvent::Tasks { account, lists, tasks } => {
                let d = self.data.entry(account).or_default();
                d.lists = lists;
                d.tasks = tasks;
            }
            EngineEvent::Contacts { account, contacts } => self.data.entry(account).or_default().contacts = contacts,
            EngineEvent::Invitation { account, folder, uid, index, result } => {
                self.invitations.insert((MessageKey { account, folder, uid }, index), InvitationState::read(result));
                return None;
            }
            other => return Some(other),
        }
        self.generation += 1;
        None
    }

    /// "Sync", after a page's "New" (as the mail page has it).
    pub fn sync_button(&mut self, ui: &mut egui::Ui) {
        if look::flat(ui, true, Some(Icon::Refresh), tr("Sync")).on_hover_text(tr("Send and receive all accounts (F9)")).clicked() {
            self.sync_asked = true;
        }
    }

    /// A page's commands, in the command bar.
    pub fn commands(&mut self, ui: &mut egui::Ui, page: PimPage, cx: &Ctx<'_>) {
        match page {
            PimPage::Calendar => self.calendar_commands(ui, cx),
            PimPage::Contacts => self.contacts_commands(ui),
            PimPage::Tasks => self.tasks_commands(ui, cx),
        }
    }

    /// A page's part of the folder pane: calendars, address books, task lists.
    pub fn sidebar(&mut self, ui: &mut egui::Ui, page: PimPage, cx: &Ctx<'_>) {
        match page {
            PimPage::Calendar => self.calendar_sidebar(ui, cx),
            PimPage::Contacts => self.contacts_sidebar(ui, cx),
            PimPage::Tasks => self.tasks_sidebar(ui, cx),
        }
    }

    /// A page.
    pub fn page(&mut self, ui: &mut egui::Ui, page: PimPage, cx: &Ctx<'_>) {
        match page {
            PimPage::Calendar => self.calendar_page(ui, cx),
            PimPage::Contacts => self.contacts_page(ui, cx),
            PimPage::Tasks => self.tasks_page(ui, cx),
        }
    }

    /// Forgets a removed account.
    pub fn forget(&mut self, id: AccountId) {
        self.data.remove(&id);
        self.editors.retain(|e| e.account() != id);
        self.invitations.retain(|(k, _), _| k.account != id);
        self.generation += 1;
    }

    /// Gathers the addresses offered again, when the contacts or the mail changed (at most every
    /// ten seconds): every account's contacts, then the people seen in the cached mail but those
    /// `forgotten` (lower case).
    pub fn refresh_book(&mut self, boxes: &Mailboxes, forgotten: &[String]) {
        let key = (self.generation, boxes.generation);
        if key == self.book_key || self.book_at.is_some_and(|at| at.elapsed() < BOOK_EVERY) {
            return;
        }
        let forgotten: HashSet<&str> = forgotten.iter().map(String::as_str).collect();
        let mut book = AddressBook::new();
        for d in self.data.values() {
            for c in &d.contacts {
                let name = c.display();
                for e in &c.emails {
                    book.add_from(&name, e, Some(c.origin));
                }
            }
        }
        for state in boxes.accounts.values() {
            for list in state.summaries.values() {
                for s in list {
                    for p in std::iter::once(&s.from).chain(&s.to).chain(&s.cc) {
                        if forgotten.is_empty() || !forgotten.contains(p.address.trim().to_lowercase().as_str()) {
                            book.add(&p.name, &p.address, false);
                        }
                    }
                }
            }
        }
        self.book = book;
        self.book_key = key;
        self.book_at = Some(Instant::now());
    }

    /// The addresses offered are gathered again at the next [`Pim::refresh_book`], without
    /// waiting (an address was forgotten).
    pub fn rebuild_book(&mut self) {
        self.book_key = (u64::MAX, u64::MAX);
        self.book_at = None;
    }
}

/// Every account's data, as the agenda's computations take it.
pub fn sources<'a>(data: &'a BTreeMap<AccountId, AccountPim>, ws: &Workspace) -> Vec<Source<'a>> {
    ws.accounts()
        .iter()
        .filter_map(|a| data.get(&a.id).map(|d| Source { account: a.id, calendars: &d.calendars, events: &d.events, tasks: &d.tasks }))
        .collect()
}

/// The calendars that can be changed, of every account, each account's primary one first.
pub fn choices(data: &BTreeMap<AccountId, AccountPim>, ws: &Workspace) -> Vec<CalendarChoice> {
    let mut out = Vec::new();
    for a in ws.accounts() {
        let Some(d) = data.get(&a.id) else { continue };
        let mut cals: Vec<&Calendar> = d.calendars.iter().filter(|c| c.can_edit).collect();
        cals.sort_by_key(|c| !c.primary);
        for c in cals {
            out.push(CalendarChoice {
                account: a.id,
                calendar: c.id.clone(),
                label: format!("{} · {}", a.name, c.name),
                provider: a.provider,
                address: a.address.clone(),
            });
        }
    }
    out
}

/// The colour an event is drawn with: its calendar's when it has one, else its account's.
pub fn calendar_color(cx: &Ctx<'_>, account: AccountId, calendar: Option<&Calendar>) -> Color32 {
    calendar.and_then(|c| c.color).map_or_else(|| cx.color(account), t::account)
}

/// A link's host, as shown in place of the link itself.
pub fn link_domain(url: &str) -> Option<String> {
    let url = web_link(url)?;
    let rest = url.get(8..)?;
    Some(rest.split(['/', '?', '#', ':']).next().unwrap_or("").to_ascii_lowercase())
}

/// Opens a link of an event in the browser, on the user's click only: `https` links that pass
/// the model's check alone.
pub fn open_link(url: &str) -> Result<(), String> {
    let url = web_link(url).ok_or(tr("This is not a secure web link: MailALM doesn't open it."))?;
    crate::accounts::open_in_browser(&url)
}

/// The look the agenda's pages and windows share, as the validated mockups draw it (Calendar,
/// Invitation, MeetingScheduler, Tasks, AttachmentReview): their buttons, chips, check boxes,
/// fields, labels and stripes, in the theme's colours.
pub mod look {
    use egui::epaint::Shape;
    use egui::{Align2, Atom, Button, Color32, Margin, Painter, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2, pos2, vec2};

    use crate::fonts;
    use crate::icons::{self, Icon};
    use crate::theme as t;

    /// `a` laid over `b`, `share` of it (0 to 1): the mockups' `color-mix(in srgb, a 20%, b)`.
    pub fn mix(a: Color32, b: Color32, share: f32) -> Color32 {
        let f = share.clamp(0.0, 1.0);
        let m = |x: u8, y: u8| (x as f32 * f + y as f32 * (1.0 - f)).round() as u8;
        Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
    }

    /// An icon in a widget's label, in a colour of its own (a label's icon otherwise takes the
    /// theme's text colour, wrong on an accent button).
    pub fn icon(icon: Icon, size: f32, color: Color32) -> Atom<'static> {
        Atom::paint(Vec2::splat(size), move |ui, args| icons::paint(ui.painter(), args.rect, icon, color))
    }

    /// A button with the mockups' padding (`padding: 7px 12px` is `vec2(12.0, 7.0)`).
    pub fn add(ui: &mut Ui, enabled: bool, padding: Vec2, button: Button<'_>) -> Response {
        let old = ui.spacing().button_padding;
        ui.spacing_mut().button_padding = padding;
        let r = ui.add_enabled(enabled, button);
        ui.spacing_mut().button_padding = old;
        r
    }

    fn label(text: &str, size: f32, semibold: bool, color: Color32) -> RichText {
        RichText::new(text).font(if semibold { fonts::semibold(size) } else { fonts::regular(size) }).color(color)
    }

    fn with_icon<'a>(icon: Option<Icon>, size: f32, color: Color32, text: RichText) -> Button<'a> {
        match icon {
            Some(i) => Button::new((self::icon(i, size, color), text)),
            None => Button::new(text),
        }
    }

    /// The accent button: New event, Accept, Send invitations, Dismiss.
    pub fn primary(ui: &mut Ui, enabled: bool, icon: Option<Icon>, text: &str) -> Response {
        let b = with_icon(icon, 16.0, t::on_accent(), label(text, 13.0, true, t::on_accent()));
        add(ui, enabled, vec2(12.0, 7.0), b.fill(t::accent()).corner_radius(6))
    }

    /// A button outlined in the line colour, filled on hover: Today, Snooze, Save without sending.
    pub fn outline(ui: &mut Ui, enabled: bool, icon: Option<Icon>, text: &str) -> Response {
        let b = with_icon(icon, 15.0, t::text(), label(text, 13.0, false, t::text()));
        add(ui, enabled, vec2(10.0, 6.0), b.stroke(Stroke::new(1.0, t::line())).frame_when_inactive(false).corner_radius(6))
    }

    /// A raised button outlined in the line colour: Tentative, Decline, Propose a new time.
    pub fn raised(ui: &mut Ui, enabled: bool, icon: Option<Icon>, text: &str) -> Response {
        let b = with_icon(icon, 15.0, t::text(), label(text, 13.0, false, t::text()));
        add(ui, enabled, vec2(14.0, 8.0), b.fill(t::raised()).stroke(Stroke::new(1.0, t::line())).corner_radius(8))
    }

    /// A flat button, framed on hover only: New meeting, Close.
    pub fn flat(ui: &mut Ui, enabled: bool, icon: Option<Icon>, text: &str) -> Response {
        let b = with_icon(icon, 16.0, t::text(), label(text, 13.0, false, t::text()));
        add(ui, enabled, vec2(10.0, 7.0), b.frame_when_inactive(false).corner_radius(6))
    }

    /// A choice among a few, as a chip: outlined in the accent and filled with the selection
    /// colour when chosen (Organizer account, Online meeting, Suggested times). `dot`: a round
    /// mark of that colour before the text.
    pub fn choice(ui: &mut Ui, enabled: bool, on: bool, lead: Lead, text: &str, radius: u8) -> Response {
        let color = if on { t::accent_text() } else { t::text() };
        let text = label(text, 13.0, on, color);
        let b = match lead {
            Lead::None => Button::new(text),
            Lead::Dot(c) => Button::new((dot_atom(c, 8.0), text)),
            Lead::Icon(i) => Button::new((self::icon(i, 15.0, color), text)),
        };
        let b = b.fill(if on { t::sel() } else { Color32::TRANSPARENT }).stroke(Stroke::new(1.0, if on { t::accent() } else { t::line() })).corner_radius(radius);
        add(ui, enabled, vec2(12.0, 6.0), b)
    }

    /// What comes before a chip's text.
    #[derive(Clone, Copy)]
    pub enum Lead {
        None,
        Dot(Color32),
        Icon(Icon),
    }

    /// A round mark, as an atom.
    pub fn dot_atom(color: Color32, size: f32) -> Atom<'static> {
        Atom::paint(Vec2::splat(size), move |ui, args| {
            ui.painter().circle_filled(args.rect.center(), args.rect.width().min(args.rect.height()) / 2.0, color);
        })
    }

    /// A round mark in the line of widgets.
    pub fn dot(ui: &mut Ui, color: Color32, size: f32) {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        ui.painter().circle_filled(r.center(), size / 2.0, color);
    }

    /// The mockups' vertical separator between groups of commands.
    pub fn separator(ui: &mut Ui) {
        ui.add_space(6.0);
        let (r, _) = ui.allocate_exact_size(vec2(1.0, 22.0), Sense::hover());
        ui.painter().rect_filled(r, 0.0, t::line());
        ui.add_space(6.0);
    }

    /// A small heading in capitals: CALENDARS, WHAT DO YOU WANT TO DO?
    pub fn caps(text: &str) -> RichText {
        RichText::new(text.to_uppercase()).font(fonts::semibold(11.0)).color(t::faint())
    }

    /// A field's label above it (12, muted).
    pub fn field_label(ui: &mut Ui, text: &str) {
        ui.label(RichText::new(text).size(12.0).color(t::muted()));
    }

    /// A text field as the mockups draw it: on the second panel colour, roomy.
    pub fn field<'t>(text: &'t mut dyn egui::TextBuffer) -> TextEdit<'t> {
        TextEdit::singleline(text).background_color(t::panel2()).margin(Margin::symmetric(10, 7))
    }

    /// A pill: a short status on a tinted ground (`1 conflict between accounts`, `Sender verified`).
    pub fn pill(ui: &mut Ui, icon: Option<Icon>, text: &str, fg: Color32, bg: Color32) -> Response {
        egui::Frame::new()
            .fill(bg)
            .corner_radius(10)
            .inner_margin(Margin { left: 8, right: 10, top: 3, bottom: 3 })
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.horizontal(|ui| {
                    if let Some(i) = icon {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                        icons::paint(ui.painter(), r, i, fg);
                    }
                    ui.label(RichText::new(text).size(12.0).color(fg));
                });
            })
            .response
    }

    /// A check box as the mockups draw it (the accent filled with a check when ticked), with its
    /// text. Changes `on` when clicked.
    pub fn check(ui: &mut Ui, on: &mut bool, text: impl Into<egui::WidgetText>) -> Response {
        let text: egui::WidgetText = text.into();
        let galley = text.into_galley(ui, Some(egui::TextWrapMode::Truncate), ui.available_width() - 24.0, egui::TextStyle::Body);
        let size = vec2(16.0 + 8.0 + galley.size().x, galley.size().y.max(18.0));
        let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
        if response.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        let p = ui.painter();
        let b = Rect::from_center_size(pos2(rect.left() + 8.0, rect.center().y), Vec2::splat(15.0));
        if *on {
            p.rect_filled(b, 3.0, t::accent());
            icons::paint_with(p, b.shrink(2.0), Icon::Check, t::on_accent(), 3.0);
        } else {
            let edge = if response.hovered() { t::muted() } else { t::faint() };
            p.rect(b, 3.0, t::panel2(), Stroke::new(1.5, edge), StrokeKind::Inside);
        }
        p.galley(pos2(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0), galley, t::text());
        response
    }

    /// The round check of a task: a ring, filled with the accent and a check when done.
    pub fn round_check(ui: &mut Ui, done: bool) -> Response {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
        let p = ui.painter();
        let r = 9.0;
        if done {
            p.circle_filled(rect.center(), r + 1.0, t::accent());
            icons::paint_with(p, Rect::from_center_size(rect.center(), Vec2::splat(12.0)), Icon::Check, t::on_accent(), 3.0);
        } else {
            let ring = if response.hovered() { t::accent() } else { t::faint() };
            p.circle_stroke(rect.center(), r, Stroke::new(2.0, ring));
        }
        response
    }

    /// Diagonal stripes in `rect` (the mockups' "busy" and "not shared" grounds): lines `gap`
    /// apart, `width` wide, rising to the right.
    pub fn hatch(p: &Painter, rect: Rect, color: Color32, gap: f32, width: f32) {
        let p = p.with_clip_rect(rect.intersect(p.clip_rect()));
        let h = rect.height();
        let mut x = rect.left() - h;
        while x < rect.right() {
            p.line_segment([pos2(x, rect.bottom()), pos2(x + h, rect.top())], Stroke::new(width, color));
            x += gap.max(2.0);
        }
    }

    /// A dashed outline around `rect` (an invitation not in the calendar yet).
    pub fn dashed_rect(p: &Painter, rect: Rect, color: Color32, width: f32) {
        let r = rect.shrink(width / 2.0);
        let points = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
        p.extend(Shape::dashed_line(&points, Stroke::new(width, color), 5.0, 3.0));
    }

    /// Text drawn at `pos`, cut with an ellipsis to `max_width`. The rect it took.
    pub fn text_cut(p: &Painter, pos: Pos2, anchor: Align2, text: &str, font: egui::FontId, color: Color32, max_width: f32) -> Rect {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_width.max(1.0));
        let galley = p.layout_job(job);
        let rect = anchor.anchor_size(pos, galley.size());
        p.galley(rect.min, galley, color);
        rect
    }

    /// A small square icon button (30 x 30 in the mockups), framed on hover.
    pub fn icon_button(ui: &mut Ui, icon: Icon, side: f32, icon_size: f32, tooltip: &str) -> Response {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(rect, 6.0, t::raised());
        }
        icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(icon_size)), icon, t::text());
        response.on_hover_text(tooltip)
    }
}
