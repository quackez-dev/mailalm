//! The event window (PLAN.md, sections 7 and 12): a separate window, like the compose window, to
//! plan an event or a meeting, laid out as eM Client's (the user's choice, 2026-12-08): Save and
//! close, the calendar (any account's) and the kind of event (standard, or an online meeting:
//! Google Meet from a Gmail calendar, Teams from an Outlook one when Microsoft offers it, or a
//! link) at the top; then a compact form: title, times and zone, reminders, repetition, place,
//! guests (the contacts offered), and behind "Show advanced" how it shows the user's time, who
//! sees its details and what its guests may do; the notes last. What it clashes with in every
//! calendar of every account is said under its times, and the scheduling assistant opens beside
//! the form (A3).

use egui::{
    Align, Align2, Button, Color32, ComboBox, Frame, Id, Layout, Margin, Rect, Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId, pos2,
    vec2,
};
use mailalm_engine::PimCommand;
use mailalm_engine::agenda::{self, Clash, Source};
use mailalm_model::pim::{
    Attendee, AttendeeKind, BusyStatus, Event as CalendarEvent, Freq, GuestRights, MAX_LINE, MAX_TEXT, MeetingProvider, OnlineMeeting, Recurrence, Response as Answer, Until, Visibility, clean_line,
    clean_text, local_time, parse_date, utc_time,
};
use mailalm_model::{AccountId, Person, Provider};

use crate::agenda::look::{self, Lead};
use crate::agenda::{CalendarChoice, Ctx, Pim, choices, link_domain, open_link, sources};
use crate::autocomplete;
use crate::calendar::{busy_label, meeting_service, reminder_label, repeat_text, response_color, response_label};
use crate::fonts;
use crate::i18n::{tr, tr_key, trf};
use crate::icons::{self, Icon};
use crate::theme as t;
use crate::time;
use crate::ui::controls;
use crate::zones::{self, TzRules};

/// The reminders offered: label (translated where shown), minutes before.
const REMINDERS: [(&str, u32); 9] = [
    (tr_key("At the start"), 0),
    (tr_key("5 minutes before"), 5),
    (tr_key("10 minutes before"), 10),
    (tr_key("15 minutes before"), 15),
    (tr_key("30 minutes before"), 30),
    (tr_key("1 hour before"), 60),
    (tr_key("2 hours before"), 120),
    (tr_key("1 day before"), 1440),
    (tr_key("1 week before"), 10_080),
];

/// The most reminders an event takes here (Google's limit; Outlook takes one).
const MAX_EVENT_REMINDERS: usize = 5;

/// The width of the form's first column of labels (the mockup's grid: label, field, label, field).
const LABEL: f32 = 104.0;
/// The width of its second column of labels.
const LABEL2: f32 = 118.0;
/// The space between its columns.
const GAP: f32 = 12.0;
/// A row's height: a field's.
const ROW: f32 = 32.0;
/// The form's widest (the mockup's 1040, less its margins).
const FORM_MAX: f32 = 992.0;
/// The height of the commands at the top (the tabs' line is their bottom edge).
const TOOLBAR: f32 = 48.0;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Reminder {
    None,
    Minutes(u32),
    /// The calendar's own (Google).
    CalendarDefault,
    /// What the event had, not among the choices.
    Kept(Vec<u32>),
}

/// The most periods between occurrences the repetition's choices take.
const MAX_INTERVAL: u32 = 99;
/// The most occurrences the repetition's choices take.
const MAX_COUNT: u32 = 999;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Repeat {
    Never,
    Every(Freq),
    /// The event's own rule, not among the choices.
    Kept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RepeatEnd {
    Never,
    After,
    Until,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Online {
    None,
    Meet,
    Teams,
    Link,
    /// The meeting the event has (made by its provider).
    Kept,
}

pub enum EditorAction {
    None,
    Close,
    Save(AccountId, Box<CalendarEvent>, bool),
    Delete(AccountId, Box<CalendarEvent>, bool),
    /// The user, a guest, answers the invitation (the window stays open).
    Respond(AccountId, Box<CalendarEvent>, Answer),
}

/// One event being planned or changed, in its window.
pub struct EventEditor {
    id: u64,
    account: AccountId,
    calendar: String,
    /// The event as it was, when changing one.
    original: Option<CalendarEvent>,
    /// The occurrence opened, when the event is a series opened from one of its occurrences: its
    /// start and end. The fields show it; saving moves the whole series by as much as it moved.
    occurrence: Option<(i64, i64)>,
    /// The reminders of the event's calendar, for "the calendar's own" (Google).
    calendar_reminders: Vec<u32>,
    title: String,
    all_day: bool,
    start_date: String,
    start_time: String,
    end_date: String,
    end_time: String,
    zone: String,
    location: String,
    description: String,
    guests: String,
    reminder: Reminder,
    /// The reminders after the first (each among [`REMINDERS`]), when the first is one of them.
    extra_reminders: Vec<u32>,
    repeat: Repeat,
    interval: u32,
    repeat_end: RepeatEnd,
    count: u32,
    until: String,
    online: Online,
    link: String,
    busy: BusyStatus,
    visibility: Visibility,
    guests_can: GuestRights,
    /// The time zone is shown ("+ Add time zone" was clicked, or the event is in another zone
    /// than the viewer's).
    zone_shown: bool,
    /// Show as, Visibility and Guests can are shown.
    advanced: bool,
    /// The scheduling assistant is open.
    assistant_open: bool,
    error: Option<String>,
    confirm_delete: bool,
    confirm_close: bool,
    /// What the fields said when the window opened (to ask before closing over changes).
    initial: String,
    clashes: Vec<Clash>,
    clash_key: Option<(i64, i64, u64)>,
    /// What takes the user's time on the event's day, every account (the scheduling assistant).
    day_taken: Vec<Clash>,
    day_key: Option<(i64, u64)>,
}

/// The wall-clock date and time of `t` in `zone` (the viewer's when empty).
fn split(t: i64, zone: &str) -> (String, String) {
    let local = local_time(&TzRules, zone, t);
    (time::date(local.div_euclid(86_400)), {
        let s = local.rem_euclid(86_400);
        format!("{:02}:{:02}", s / 3600, s % 3600 / 60)
    })
}

/// The reminder choices for an event's reminders: the calendar's own, none, the first of the
/// choices offered with the others after it, or the list kept as it was when one of them isn't
/// offered (or there are too many).
fn reminders_of(minutes: &[u32], calendar_default: bool) -> (Reminder, Vec<u32>) {
    let offered = |m: &u32| REMINDERS.iter().any(|(_, x)| x == m);
    match minutes {
        [] if calendar_default => (Reminder::CalendarDefault, Vec::new()),
        [] => (Reminder::None, Vec::new()),
        [first, rest @ ..] if minutes.len() <= MAX_EVENT_REMINDERS && minutes.iter().all(offered) => (Reminder::Minutes(*first), rest.to_vec()),
        other => (Reminder::Kept(other.to_vec()), Vec::new()),
    }
}

/// The reminders to save for these choices (minutes before, each once, the first first), and
/// whether the calendar's own apply.
fn reminder_list(first: &Reminder, extra: &[u32]) -> (Vec<u32>, bool) {
    match first {
        Reminder::None => (Vec::new(), false),
        Reminder::Minutes(m) => {
            let mut out = vec![*m];
            for x in extra {
                if !out.contains(x) {
                    out.push(*x);
                }
            }
            out.truncate(MAX_EVENT_REMINDERS);
            (out, false)
        }
        Reminder::CalendarDefault => (Vec::new(), true),
        Reminder::Kept(v) => (v.clone(), false),
    }
}

/// Whether the organizer's calendar takes more than one reminder an event (Outlook's takes one).
fn several_reminders(provider: Option<Provider>) -> bool {
    provider != Some(Provider::Outlook)
}

/// The online meeting the "Online meeting" tab starts with: the event's own when its provider
/// made one, else what the organizer's provider makes (Meet for Gmail, Teams for Outlook), else
/// a link of the user's.
fn default_online(provider: Option<Provider>, has_own: bool) -> Online {
    if has_own {
        return Online::Kept;
    }
    match provider {
        Some(Provider::Gmail) => Online::Meet,
        Some(Provider::Outlook) => Online::Teams,
        _ => Online::Link,
    }
}

/// How the calendar picker names a calendar: its account and the account's address for the
/// account's first calendar (its main one), its account and its name for the others.
fn calendar_label(c: &CalendarChoice, account_name: &str, choices: &[CalendarChoice]) -> String {
    let first = choices.iter().find(|x| x.account == c.account).is_some_and(|x| x.calendar == c.calendar);
    if first && !c.address.is_empty() && !account_name.is_empty() { format!("{account_name} · {}", c.address) } else { c.label.clone() }
}

/// How the window names a visibility.
fn visibility_label(v: Visibility) -> &'static str {
    match v {
        Visibility::Default => tr("Calendar's default"),
        Visibility::Public => tr("Public"),
        Visibility::Private => tr("Private"),
        Visibility::Confidential => tr("Confidential"),
    }
}

impl EventEditor {
    fn blank(id: u64, choice: &CalendarChoice) -> EventEditor {
        EventEditor {
            id,
            account: choice.account,
            calendar: choice.calendar.clone(),
            original: None,
            occurrence: None,
            calendar_reminders: Vec::new(),
            title: String::new(),
            all_day: false,
            start_date: String::new(),
            start_time: String::new(),
            end_date: String::new(),
            end_time: String::new(),
            zone: time::zone_name(),
            location: String::new(),
            description: String::new(),
            guests: String::new(),
            reminder: Reminder::Minutes(15),
            extra_reminders: Vec::new(),
            repeat: Repeat::Never,
            interval: 1,
            repeat_end: RepeatEnd::Never,
            count: 10,
            until: String::new(),
            online: Online::None,
            link: String::new(),
            busy: BusyStatus::Busy,
            visibility: Visibility::Default,
            guests_can: GuestRights::default(),
            zone_shown: false,
            advanced: false,
            assistant_open: false,
            error: None,
            confirm_delete: false,
            confirm_close: false,
            initial: String::new(),
            clashes: Vec::new(),
            clash_key: None,
            day_taken: Vec::new(),
            day_key: None,
        }
    }

    /// A new event in `choice`'s calendar, from `start` (an hour, or the day).
    fn new(id: u64, choice: &CalendarChoice, start: i64, all_day: bool) -> EventEditor {
        let mut ed = EventEditor::blank(id, choice);
        ed.set_times(start, if all_day { start + 86_400 } else { start + 3600 }, all_day);
        ed.until = ed.start_date.clone();
        ed.initial = ed.snapshot();
        ed
    }

    /// The window of an event of `account`, opened from its occurrence `at` (start, end) when it
    /// is a series (the occurrence clicked, not the series' first: the user's report,
    /// 2026-12-07); `calendar_reminders` are its calendar's own reminders.
    fn edit(id: u64, account: AccountId, e: &CalendarEvent, at: Option<(i64, i64)>, calendar_reminders: Vec<u32>) -> EventEditor {
        let choice = CalendarChoice { account, calendar: e.calendar.clone(), label: String::new(), provider: Provider::Gmail, address: String::new() };
        let mut ed = EventEditor::blank(id, &choice);
        ed.zone = if e.all_day || e.time_zone.trim().is_empty() || !zones::known(&e.time_zone) { time::zone_name() } else { e.time_zone.clone() };
        ed.zone_shown = !e.all_day && ed.zone != time::zone_name();
        ed.occurrence = at.filter(|(s, end)| e.recurrence.is_some() && *end > *s && (*s, *end) != (e.start, e.end));
        let (start, end) = ed.occurrence.unwrap_or((e.start, e.end));
        ed.set_times(start, end, e.all_day);
        ed.calendar_reminders = calendar_reminders;
        ed.title = e.title.clone();
        ed.location = e.location.clone();
        ed.description = e.description.clone();
        let organizer = e.organizer.as_ref().map(|o| o.email.clone()).unwrap_or_default();
        ed.guests = e.attendees.iter().filter(|a| !a.is(&organizer)).map(|a| mailalm_mime::format_person(&Person { name: a.name.clone(), address: a.email.clone() })).collect::<Vec<_>>().join(", ");
        (ed.reminder, ed.extra_reminders) = reminders_of(&e.reminders, e.default_reminders);
        ed.repeat = match &e.recurrence {
            None => Repeat::Never,
            // A rule the choices can't hold whole (every 100 weeks, 2000 times) is kept
            // as it is, not cut down to them on the next save (CAL-8).
            Some(r)
                if r.by_day.is_empty()
                    && r.by_month_day.is_empty()
                    && r.by_month.is_empty()
                    && r.by_set_pos.is_empty()
                    && !matches!(r.until, Some(Until::At(_) | Until::Local(_)))
                    && r.interval <= MAX_INTERVAL
                    && r.count.is_none_or(|n| (1..=MAX_COUNT).contains(&n)) =>
            {
                ed.interval = r.interval.max(1);
                match (r.count, r.until) {
                    (Some(n), _) => {
                        ed.repeat_end = RepeatEnd::After;
                        ed.count = n;
                    }
                    (None, Some(Until::Date(d))) => {
                        ed.repeat_end = RepeatEnd::Until;
                        ed.until = time::date(d);
                    }
                    _ => {}
                }
                Repeat::Every(r.freq)
            }
            Some(_) => Repeat::Kept,
        };
        if ed.until.is_empty() {
            ed.until = ed.start_date.clone();
        }
        ed.online = match &e.online {
            None => Online::None,
            Some(o) if o.provider == MeetingProvider::Link => {
                ed.link = o.url.clone();
                Online::Link
            }
            Some(_) => Online::Kept,
        };
        ed.busy = e.busy;
        ed.visibility = e.visibility;
        ed.guests_can = e.guests_can;
        // What isn't as usual shows at once.
        ed.advanced = e.busy != BusyStatus::Busy || e.visibility != Visibility::Default || e.guests_can != GuestRights::default();
        ed.original = Some(e.clone());
        ed.initial = ed.snapshot();
        ed
    }

    pub fn account(&self) -> AccountId {
        self.account
    }

    /// The user answered the invitation: the window shows it.
    fn answered(&mut self, answer: Answer) {
        if let Some(o) = &mut self.original {
            o.my_response = Some(answer);
        }
    }

    /// Whether this window shows `e` of `account`.
    fn shows(&self, account: AccountId, e: &CalendarEvent) -> bool {
        self.account == account && self.original.as_ref().is_some_and(|o| o.uid == e.uid && o.remote.id == e.remote.id && o.recurrence_id == e.recurrence_id)
    }

    fn set_times(&mut self, start: i64, end: i64, all_day: bool) {
        self.all_day = all_day;
        if all_day {
            let first = start.div_euclid(86_400);
            let last = (end.div_euclid(86_400) - 1).max(first);
            (self.start_date, self.end_date) = (time::date(first), time::date(last));
            (self.start_time, self.end_time) = ("09:00".to_owned(), "10:00".to_owned());
        } else {
            (self.start_date, self.start_time) = split(start, &self.zone);
            (self.end_date, self.end_time) = split(end, &self.zone);
        }
    }

    /// Every field, as one text (to see whether anything changed).
    fn snapshot(&self) -> String {
        let when = (&self.title, self.all_day, &self.start_date, &self.start_time, &self.end_date, &self.end_time, &self.zone, &self.location, &self.description, &self.guests);
        let how = (&self.reminder, &self.extra_reminders, self.repeat, self.interval, self.repeat_end, self.count, &self.until, self.online, &self.link, self.busy, self.visibility, self.guests_can);
        format!("{:?}|{}|{when:?}|{how:?}", self.account, self.calendar)
    }

    /// The times typed, in UTC: (start, end).
    fn times(&self) -> Result<(i64, i64), String> {
        let first = parse_date(&self.start_date).ok_or(tr("The start date is not a date: write it as 2026-11-25."))?;
        let last = parse_date(&self.end_date).ok_or(tr("The end date is not a date: write it as 2026-11-25."))?;
        if self.all_day {
            if last < first {
                return Err(tr("The event ends before it starts.").to_owned());
            }
            return Ok((first * 86_400, (last + 1) * 86_400));
        }
        let a = time::parse_clock(&self.start_time).ok_or(tr("The start time is not a time: write it as 14:30."))?;
        let b = time::parse_clock(&self.end_time).ok_or(tr("The end time is not a time: write it as 15:30."))?;
        let zone = self.zone.trim();
        if !zone.is_empty() && !zones::known(zone) {
            return Err(trf!("MailALM doesn't know the time zone \"{zone}\": write a name like America/Toronto.", zone = zone));
        }
        let (start, end) = (utc_time(&TzRules, zone, first * 86_400 + a), utc_time(&TzRules, zone, last * 86_400 + b));
        if end <= start {
            return Err(tr("The event ends before it starts.").to_owned());
        }
        Ok((start, end))
    }

    /// The times to save, from those typed: a series opened from one of its occurrences keeps
    /// its own start and end, moved by as much as the occurrence was.
    fn series_times(&self, (start, end): (i64, i64)) -> Result<(i64, i64), String> {
        let (Some((at_start, at_end)), Some(o)) = (self.occurrence, self.original.as_ref()) else { return Ok((start, end)) };
        if (start, end) == (at_start, at_end) {
            return Ok((o.start, o.end));
        }
        let (a, b) = (o.start.saturating_add(start - at_start), o.end.saturating_add(end - at_end));
        if b <= a {
            return Err(tr("The event ends before it starts.").to_owned());
        }
        Ok((a, b))
    }

    /// The event the fields describe.
    fn build(&self, me: &str) -> Result<CalendarEvent, String> {
        let (start, end) = self.series_times(self.times()?)?;
        let mut e = self.original.clone().unwrap_or_else(|| CalendarEvent { calendar: self.calendar.clone(), is_organizer: true, ..CalendarEvent::default() });
        e.title = clean_line(&self.title, MAX_LINE);
        (e.start, e.end, e.all_day) = (start, end, self.all_day);
        e.time_zone = if self.all_day { String::new() } else { self.zone.trim().to_owned() };
        e.location = clean_line(&self.location, MAX_LINE);
        e.description = clean_text(&self.description, MAX_TEXT);
        let people = mailalm_mime::parse_recipients(&self.guests)?;
        let mut guests: Vec<Attendee> = Vec::new();
        for p in people {
            if p.address.eq_ignore_ascii_case(me) || guests.iter().any(|g| g.is(&p.address)) {
                continue;
            }
            // A guest already invited keeps their answer.
            let kept = e.attendees.iter().find(|a| a.is(&p.address)).cloned();
            guests.push(kept.unwrap_or_else(|| Attendee::new(&p.address, &p.name)));
        }
        if let Some(o) = e.organizer.clone().filter(|o| e.attendees.iter().any(|a| a.is(&o.email))) {
            // The organizer stays among the guests as the provider listed them.
            guests.insert(0, e.attendees.iter().find(|a| a.is(&o.email)).cloned().unwrap_or(o));
        }
        e.attendees = guests;
        (e.reminders, e.default_reminders) = reminder_list(&self.reminder, &self.extra_reminders);
        if e.recurrence_id.is_none() {
            e.recurrence = match self.repeat {
                Repeat::Never => None,
                Repeat::Kept => self.original.as_ref().and_then(|o| o.recurrence.clone()),
                Repeat::Every(freq) => {
                    let mut r = Recurrence::new(freq);
                    r.interval = self.interval.clamp(1, MAX_INTERVAL);
                    match self.repeat_end {
                        RepeatEnd::Never => {}
                        RepeatEnd::After => r.count = Some(self.count.clamp(1, MAX_COUNT)),
                        RepeatEnd::Until => r.until = Some(Until::Date(parse_date(&self.until).ok_or(tr("The last day of the repetition is not a date: write it as 2026-12-31."))?)),
                    }
                    // Unchanged, the series' own rule goes back whole (its WKST
                    // and all), not one rebuilt from the choices (CAL-8).
                    let own = self.original.as_ref().and_then(|o| o.recurrence.as_ref());
                    let same = own.filter(|o| o.freq == r.freq && o.interval.max(1) == r.interval && o.count == r.count && o.until == r.until);
                    Some(same.cloned().unwrap_or(r))
                }
            };
        }
        e.online = match self.online {
            Online::None => None,
            Online::Meet => Some(OnlineMeeting::request(MeetingProvider::Meet)),
            Online::Teams => Some(OnlineMeeting::request(MeetingProvider::Teams)),
            Online::Link => Some(OnlineMeeting::at(&self.link).ok_or(tr("The meeting link must be a secure web address (https://…)."))?),
            Online::Kept => self.original.as_ref().and_then(|o| o.online.clone()),
        };
        e.busy = self.busy;
        e.visibility = self.visibility;
        e.guests_can = self.guests_can;
        Ok(e)
    }

    /// Shows the window. `choices` are the calendars that can be changed, `sources` every
    /// account's calendars (for the clashes), `people` the people search of the guests field.
    pub fn show(&mut self, ctx: &egui::Context, choices: &[CalendarChoice], accounts: &[AccountLook], sources: &[Source<'_>], generation: u64, people: &autocomplete::People<'_>) -> EditorAction {
        let title = if self.title.trim().is_empty() { if self.original.is_some() { tr("Event") } else { tr("New event") }.to_owned() } else { self.title.trim().to_owned() };
        let builder = ViewportBuilder::default().with_title(format!("{title} · MailALM")).with_app_id("mailalm").with_inner_size([1080.0, 780.0]).with_min_inner_size([640.0, 480.0]);
        ctx.show_viewport_immediate(ViewportId::from_hash_of(("mailalm-event", self.id)), builder, |ui, _class| {
            if ui.ctx().input(|i| i.viewport().close_requested()) {
                if self.snapshot() == self.initial {
                    return EditorAction::Close;
                }
                ui.ctx().send_viewport_cmd(ViewportCommand::CancelClose);
                self.confirm_close = true;
            }
            self.update_clashes(sources, generation);
            let mut action = EditorAction::None;
            egui::CentralPanel::default().frame(Frame::new().fill(t::panel()).inner_margin(Margin::ZERO)).show(ui, |ui| {
                action = self.body(ui, choices, accounts, people);
            });
            action
        })
    }

    fn update_clashes(&mut self, sources: &[Source<'_>], generation: u64) {
        let Ok((start, end)) = self.times() else {
            self.clashes.clear();
            self.clash_key = None;
            self.day_taken.clear();
            self.day_key = None;
            return;
        };
        let uid = self.original.as_ref().map(|o| o.uid.clone()).unwrap_or_default();
        if self.clash_key != Some((start, end, generation)) {
            self.clashes = agenda::clashes(sources, start, end, &uid, &TzRules);
            self.clash_key = Some((start, end, generation));
        }
        let day = time::local_day(start);
        if self.day_key != Some((day, generation)) {
            self.day_taken = agenda::clashes(sources, time::day_start(day), time::day_start(day + 1), &uid, &TzRules);
            self.day_key = Some((day, generation));
        }
    }

    fn body(&mut self, ui: &mut Ui, choices: &[CalendarChoice], accounts: &[AccountLook], people: &autocomplete::People<'_>) -> EditorAction {
        let mut action = EditorAction::None;
        let choice = choices.iter().find(|c| c.account == self.account && c.calendar == self.calendar).cloned();
        let provider = choice.as_ref().map(|c| c.provider);
        let me = choice.as_ref().map(|c| c.address.clone()).unwrap_or_default();
        let is_meeting_guest = self.original.as_ref().is_some_and(|o| o.is_meeting() && !o.is_organizer);
        let can_save = choice.is_some() && !is_meeting_guest;
        let has_guests = !self.guests.trim().is_empty();
        let imap = matches!(provider, Some(Provider::Imap(_)));
        let mut save: Option<bool> = None;
        if !several_reminders(provider) {
            self.extra_reminders.clear();
        }

        // The commands, at the top as eM Client has them (the user's choices, 2026-12-07 and
        // 2026-12-08): Save and close (or Send), the calendar, Join the meeting, the guest's
        // answer; the kind of event in the middle; Delete and Cancel on the right.
        egui::Panel::top(Id::unique(("mailalm-event-tools", self.id))).frame(Frame::new().fill(t::panel()).stroke(Stroke::new(1.0, t::line())).inner_margin(Margin::symmetric(16, 0))).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                // The row's height first: what follows is centred in it.
                let _ = ui.allocate_exact_size(vec2(0.0, TOOLBAR), Sense::hover());
                if !is_meeting_guest {
                    if has_guests {
                        let label = if self.original.is_some() { tr("Save and send the update") } else { tr("Send invitations") };
                        if look::primary(ui, can_save, Some(Icon::Send), label).clicked() {
                            save = Some(true);
                        }
                        if imap && look::outline(ui, can_save, None, tr("Save without sending")).clicked() {
                            save = Some(false);
                        }
                    } else if look::primary(ui, can_save, Some(Icon::Check), tr("Save and close")).clicked() {
                        save = Some(false);
                    }
                }
                self.calendar_picker(ui, choices, accounts, choice.as_ref());
                if let Some(o) = self.original.as_ref().and_then(|o| o.online.clone()).filter(|o| !o.url.is_empty())
                    && look::raised(ui, true, Some(Icon::Video), &trf!("Join {service}", service = meeting_service(&o))).on_hover_text(o.url.as_str()).clicked()
                    && let Err(e) = open_link(&o.url)
                {
                    self.error = Some(e);
                }
                if is_meeting_guest && let Some(o) = &self.original {
                    let mine = o.my_response.unwrap_or_default();
                    ui.add_space(6.0);
                    for (label, answer, icon) in [(tr("Accept"), Answer::Accepted, Icon::Check), (tr("Tentative"), Answer::Tentative, Icon::Help), (tr("Decline"), Answer::Declined, Icon::Close)] {
                        if look::choice(ui, true, mine == answer, Lead::Icon(icon), label, 8).on_hover_text(tr("Answer, and tell the organizer")).clicked() && mine != answer {
                            action = EditorAction::Respond(self.account, Box::new(o.clone()), answer);
                        }
                    }
                }
                if !is_meeting_guest {
                    self.kind_tabs(ui, provider);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let close = if is_meeting_guest { tr("Close") } else { tr("Cancel") };
                    if look::flat(ui, true, None, close).clicked() {
                        if self.snapshot() == self.initial {
                            action = EditorAction::Close;
                        } else {
                            self.confirm_close = true;
                        }
                    }
                    if self.original.is_some() && look::outline(ui, true, Some(Icon::Trash), tr("Delete…")).clicked() {
                        self.confirm_delete = true;
                    }
                });
            });
        });

        // What needs saying at the foot: a question before closing or deleting, an error, who
        // sends the invitations.
        let hint = has_guests && !is_meeting_guest;
        if self.confirm_close || self.confirm_delete || self.error.is_some() || hint {
            egui::Panel::bottom(Id::unique(("mailalm-event-foot", self.id))).frame(Frame::new().fill(t::panel()).stroke(Stroke::new(1.0, t::line())).inner_margin(Margin::symmetric(24, 10))).show(ui, |ui| {
                if self.confirm_close {
                    warn_frame(ui, |ui| {
                        ui.label(RichText::new(tr("Close without saving? Your changes are lost.")).color(t::warn()));
                        if look::primary(ui, true, None, tr("Close")).clicked() {
                            action = EditorAction::Close;
                        }
                        if look::outline(ui, true, None, tr("Keep editing")).clicked() {
                            self.confirm_close = false;
                        }
                    });
                }
                if self.confirm_delete
                    && let Some(o) = &self.original
                {
                    let tell = o.is_organizer && o.is_meeting();
                    warn_frame(ui, |ui| {
                        ui.label(RichText::new(if o.recurrence.is_some() { tr("Delete this event and every occurrence of its series?") } else { tr("Delete this event?") }).color(t::warn()));
                        if look::primary(ui, true, Some(Icon::Trash), tr("Delete")).clicked() {
                            action = EditorAction::Delete(self.account, Box::new(o.clone()), tell);
                        }
                        if look::outline(ui, true, None, tr("Keep it")).clicked() {
                            self.confirm_delete = false;
                        }
                    });
                }
                if let Some(e) = &self.error {
                    ui.label(RichText::new(e.as_str()).color(t::danger()));
                    ui.add_space(4.0);
                }
                if hint {
                    let text = match provider {
                        Some(Provider::Outlook) => tr("Outlook sends the invitations."),
                        Some(Provider::Gmail) => tr("Google Calendar sends the invitations."),
                        _ => tr("MailALM sends the invitations by mail from this account."),
                    };
                    ui.label(RichText::new(text).size(12.0).color(t::faint()));
                }
            });
        }
        if let Some(notify) = save {
            match self.build(&me) {
                Ok(e) => {
                    let notify = notify && e.is_meeting();
                    action = EditorAction::Save(self.account, Box::new(e), notify);
                }
                Err(err) => self.error = Some(err),
            }
        }

        // The scheduling assistant, opened by Schedule…: beside the form when the window is wide
        // enough for both, under the form else.
        let wide = ui.available_width() >= 1000.0;
        if self.assistant_open && wide {
            egui::Panel::right(Id::unique(("mailalm-event-assistant", self.id)))
                .resizable(false)
                .exact_size(420.0)
                .frame(Frame::new().fill(t::panel2()).inner_margin(Margin::symmetric(24, 20)))
                .show(ui, |ui| {
                    ScrollArea::vertical().id_salt(("mailalm-event-assistant-scroll", self.id)).auto_shrink([false, false]).show(ui, |ui| {
                        self.assistant(ui, accounts);
                    });
                });
        }
        ScrollArea::vertical().id_salt(("mailalm-event-scroll", self.id)).auto_shrink([false, false]).show(ui, |ui| {
            // The form in the middle, at most the mockup's width.
            let room = ui.available_width();
            let width = (room - 48.0).min(FORM_MAX);
            let side = ((room - width) / 2.0).max(0.0);
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    self.fields(ui, provider, &me, has_guests, people);
                    if self.assistant_open && !wide {
                        ui.add_space(16.0);
                        ui.separator();
                        ui.add_space(10.0);
                        self.assistant(ui, accounts);
                    }
                });
            });
            ui.add_space(24.0);
        });
        action
    }

    /// The calendar the event goes in, as one picker of every account's calendars ("● Gmail ·
    /// alex@gmail.com"); an event saved stays in its calendar, shown alone.
    fn calendar_picker(&mut self, ui: &mut Ui, choices: &[CalendarChoice], accounts: &[AccountLook], current: Option<&CalendarChoice>) {
        let look_of = |a: AccountId| accounts.iter().find(|x| x.id == a);
        let color_of = |a: AccountId| look_of(a).map_or(t::muted(), |x| x.color);
        let name_of = |a: AccountId| look_of(a).map_or("", |x| x.name.as_str());
        let label = current.map_or_else(|| tr("(a calendar that can't be changed)").to_owned(), |c| calendar_label(c, name_of(c.account), choices));
        let color = color_of(self.account);
        if self.original.is_some() || choices.len() < 2 {
            Frame::new().fill(t::panel2()).corner_radius(10).inner_margin(Margin { left: 8, right: 10, top: 4, bottom: 4 }).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    look::dot(ui, color, 8.0);
                    ui.label(RichText::new(&label).size(12.0).color(t::muted()));
                });
            });
            return;
        }
        let button = Button::new((look::dot_atom(color, 8.0), RichText::new(&label).size(13.0).color(t::text()), look::icon(Icon::ChevronDown, 12.0, t::muted())));
        let r = look::add(ui, true, vec2(10.0, 7.0), button.stroke(Stroke::new(1.0, t::line())).frame_when_inactive(false).corner_radius(8)).on_hover_text(tr("The calendar it goes in"));
        let mut picked: Option<CalendarChoice> = None;
        let _ = egui::Popup::menu(&r).show(|ui| {
            for c in choices {
                let on = c.account == self.account && c.calendar == self.calendar;
                let text = RichText::new(calendar_label(c, name_of(c.account), choices));
                if ui.add(Button::selectable(on, (look::dot_atom(color_of(c.account), 8.0), text))).on_hover_text(c.label.as_str()).clicked() {
                    picked = Some(c.clone());
                }
            }
        });
        if let Some(c) = picked
            && (c.account != self.account || c.calendar != self.calendar)
        {
            self.pick_calendar(&c);
        }
    }

    /// The two tabs in the middle of the commands: a standard event, or an online meeting (the
    /// one the organizer's provider makes, or the event's own).
    fn kind_tabs(&mut self, ui: &mut Ui, provider: Option<Provider>) {
        let (standard, online) = (tr("Standard event"), tr("Online meeting"));
        let measure = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), fonts::semibold(13.0), t::text()).size().x;
        let width = tab_width(measure(standard)) + tab_width(measure(online)) + 4.0;
        let start = ui.max_rect().center().x - width / 2.0;
        let x = ui.cursor().min.x;
        if start > x {
            ui.add_space(start - x);
        }
        let on = self.online != Online::None;
        ui.spacing_mut().item_spacing.x = 4.0;
        if kind_tab(ui, Icon::Calendar, standard, !on).clicked() {
            self.online = Online::None;
        }
        ui.spacing_mut().item_spacing.x = 8.0;
        if kind_tab(ui, Icon::Video, online, on).clicked() && !on {
            let own = self.original.as_ref().and_then(|o| o.online.as_ref()).is_some_and(|o| o.provider != MeetingProvider::Link);
            self.online = default_online(provider, own);
        }
    }

    /// The form, as the mockup lays it out (eM Client's): a label on the left of each row, two
    /// fields a row where they pair (Reminder and Repeat, Location and Online meeting, Show as and
    /// Visibility), the others across.
    fn fields(&mut self, ui: &mut Ui, provider: Option<Provider>, me: &str, has_guests: bool, people: &autocomplete::People<'_>) {
        let id = self.id;
        let f = Form::new(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        // A guest sees the meeting as its organizer set it: only the organizer changes it.
        let guest = self.original.as_ref().is_some_and(|o| o.is_meeting() && !o.is_organizer);
        let edit = !guest;
        if guest {
            let organizer = self.original.as_ref().and_then(|o| o.organizer.as_ref()).map(|o| if o.name.trim().is_empty() { o.email.clone() } else { o.name.clone() }).unwrap_or_default();
            Frame::new().fill(t::panel2()).corner_radius(8).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Info, t::muted());
                    ui.add(egui::Label::new(RichText::new(trf!("You are a guest: only the organizer, {organizer}, can change this meeting. Answer it with the buttons above.", organizer = organizer)).size(12.5).color(t::muted())).wrap());
                });
            });
        }

        // The title, and All day on the right.
        let mut all_day_changed = false;
        row(ui, tr("Title"), edit, |ui| {
            ui.add(look::field(&mut self.title).font(fonts::semibold(14.0)).desired_width(f.wide()).hint_text(tr("What is it?")));
            cell(ui, f.field, Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                all_day_changed = controls::switch(ui, &mut self.all_day, tr("All day")).changed();
                ui.label(RichText::new(tr("All day")).size(13.0).color(t::muted()));
            });
        });
        if all_day_changed {
            self.check_dates();
        }
        if self.original.as_ref().is_some_and(|o| o.recurrence.is_some()) {
            row(ui, tr("Occurrence"), true, |ui| self.occurrence_note(ui, f.span()));
        }

        // The start and the end: a date and a time each (dates alone for an all-day event), and
        // the time zone behind its link.
        let all_day = self.all_day;
        let date_w = if all_day { f.field } else { ((f.field - GAP) * 0.58).floor() };
        let time_w = f.field - GAP - date_w;
        let mut add_zone = false;
        row(ui, tr("Start"), edit, |ui| {
            ui.add(look::field(&mut self.start_date).desired_width(date_w).hint_text("2026-11-25"));
            if !all_day {
                ui.add(look::field(&mut self.start_time).desired_width(time_w).hint_text("14:00"));
                if !self.zone_shown {
                    add_zone = link(ui, tr("+ Add time zone")).clicked();
                }
            }
        });
        if add_zone {
            self.zone_shown = true;
        }
        row(ui, tr("End"), edit, |ui| {
            ui.add(look::field(&mut self.end_date).desired_width(date_w).hint_text("2026-11-25"));
            if !all_day {
                ui.add(look::field(&mut self.end_time).desired_width(time_w).hint_text("15:00"));
                if self.zone_shown {
                    label_cell(ui, LABEL2, tr("Time zone"));
                    ui.add(look::field(&mut self.zone).desired_width(f.field).hint_text("America/Toronto"));
                }
            }
        });
        let zone = self.zone.trim();
        if !all_day && self.zone_shown && !zone.is_empty() && !zones::known(zone) {
            row(ui, "", true, |ui| {
                ui.add_space(f.field + LABEL2 + 2.0 * GAP);
                ui.label(RichText::new(tr("unknown zone")).size(12.0).color(t::danger()));
            });
        }
        if edit && !self.clashes.is_empty() {
            let mut open = false;
            let summary = self.clash_summary();
            row(ui, "", true, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                icons::paint(ui.painter(), r, Icon::Alert, t::warn());
                cell(ui, (f.span() - 120.0).max(80.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(summary).size(12.5).color(t::warn())).truncate());
                });
                if !self.assistant_open {
                    open = link(ui, tr("Schedule…")).clicked();
                }
            });
            if open {
                self.assistant_open = true;
            }
        }

        // The reminder and the repetition; the reminders after the first, and + Add reminder.
        row(ui, tr("Reminder"), edit, |ui| {
            self.reminder_choice(ui, provider, f.field);
            label_cell(ui, LABEL2, tr("Repeat"));
            self.repeat_choice(ui, f.field);
        });
        if matches!(self.reminder, Reminder::Minutes(_)) && several_reminders(provider) {
            let mut remove: Option<usize> = None;
            for n in 0..self.extra_reminders.len() {
                row(ui, "", edit, |ui| {
                    let current = self.extra_reminders.get(n).copied().unwrap_or(0);
                    ComboBox::from_id_salt(("mailalm-event-reminder-more", id, n)).selected_text(reminder_label(current)).width(f.field - 40.0).show_ui(ui, |ui| {
                        for (label, m) in &REMINDERS {
                            if ui.selectable_label(current == *m, tr(*label)).clicked()
                                && let Some(x) = self.extra_reminders.get_mut(n)
                            {
                                *x = *m;
                            }
                        }
                    });
                    if look::icon_button(ui, Icon::Close, 28.0, 14.0, tr("Remove this reminder")).clicked() {
                        remove = Some(n);
                    }
                });
            }
            if let Some(n) = remove
                && n < self.extra_reminders.len()
            {
                self.extra_reminders.remove(n);
            }
            if 1 + self.extra_reminders.len() < MAX_EVENT_REMINDERS {
                let mut add = false;
                row(ui, "", edit, |ui| add = link(ui, tr("+ Add reminder")).clicked());
                if add {
                    self.add_reminder();
                }
            }
        }
        self.repeat_details(ui, edit);

        // The place, and the online meeting beside it (the Online meeting tab).
        if guest {
            row(ui, tr("Location"), false, |ui| {
                ui.add(look::field(&mut self.location).desired_width(f.span()));
            });
            row(ui, tr("Online meeting"), true, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(f.span());
                    if !self.link_row(ui) {
                        ui.label(RichText::new(tr("No online meeting.")).size(13.0).color(t::faint()));
                    }
                });
            });
        } else {
            let online = self.online != Online::None;
            row(ui, tr("Location"), true, |ui| {
                ui.add(look::field(&mut self.location).desired_width(if online { f.field } else { f.span() }).hint_text(tr("A place, a room")));
                if online {
                    label_cell(ui, LABEL2, tr("Online meeting"));
                    self.online_choice(ui, provider, f.field);
                }
            });
            self.online_details(ui, f, has_guests);
        }

        // The guests, and the scheduling assistant's button.
        if edit {
            row(ui, tr("Guests"), true, |ui| {
                autocomplete::field(ui, Id::unique(("mailalm-event-guests", id)), &mut self.guests, f.wide(), tr("name@example.com, …"), people);
                if look::choice(ui, true, self.assistant_open, Lead::Icon(Icon::Calendar), tr("Schedule…"), 6).on_hover_text(tr("The scheduling assistant: your day, and free times")).clicked() {
                    self.assistant_open = !self.assistant_open;
                }
            });
        }
        if self.original.as_ref().is_some_and(|o| o.is_meeting()) {
            row(ui, tr("Participants"), true, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(f.span());
                    self.participants(ui, me);
                });
            });
        }

        // Show as, Visibility and Guests can, behind Show advanced.
        let mut toggle = false;
        row(ui, "", true, |ui| toggle = link(ui, if self.advanced { tr("Hide advanced") } else { tr("Show advanced") }).clicked());
        if toggle {
            self.advanced = !self.advanced;
        }
        if self.advanced {
            row(ui, tr("Show as"), edit, |ui| {
                ComboBox::from_id_salt(("mailalm-event-busy", id)).selected_text(busy_label(self.busy)).width(f.field).show_ui(ui, |ui| {
                    for b in [BusyStatus::Free, BusyStatus::Tentative, BusyStatus::Busy, BusyStatus::OutOfOffice] {
                        ui.selectable_value(&mut self.busy, b, busy_label(b));
                    }
                });
                label_cell(ui, LABEL2, tr("Visibility"));
                self.visibility_choice(ui, provider, f.field);
            });
            // Google Calendar's own settings: Microsoft and iCalendar have none.
            if provider == Some(Provider::Gmail) {
                row(ui, tr("Guests can"), edit, |ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;
                    look::check(ui, &mut self.guests_can.see_guests, tr("See the guest list"));
                    look::check(ui, &mut self.guests_can.invite, tr("Invite others"));
                    look::check(ui, &mut self.guests_can.modify, tr("Change the event"));
                });
            }
        }

        // The notes, across.
        row(ui, tr("Description"), true, |ui| {
            if guest {
                // Read, selectable: the organizer's notes.
                Frame::new().fill(t::panel2()).corner_radius(6).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(f.span() - 20.0);
                    ui.set_min_height(160.0);
                    let text = if self.description.trim().is_empty() { RichText::new(tr("No description.")).color(t::faint()) } else { RichText::new(&self.description).color(t::text()) };
                    ui.add(egui::Label::new(text.size(13.0)).selectable(true).wrap());
                });
            } else {
                ui.add(TextEdit::multiline(&mut self.description).background_color(t::panel2()).margin(Margin::symmetric(10, 8)).desired_width(f.span()).desired_rows(8).hint_text(tr("Notes, plain text")));
            }
        });
    }

    /// What the event clashes with, in a line: how many, and the first ones' titles.
    fn clash_summary(&self) -> String {
        let n = self.clashes.len();
        let heading = if n > 1 { trf!("Clashes with {count} events in your calendars:", count = n) } else { trf!("Clashes with {count} event in your calendars:", count = n) };
        let titles: Vec<&str> = self.clashes.iter().take(3).map(|c| c.title.as_str()).collect();
        let more = if n > 3 { ", …" } else { "" };
        format!("{heading} {}{more}", titles.join(", "))
    }

    /// The occurrence a series was opened from, and how the series repeats since its first
    /// (as eM Client says it), in a box `width` wide.
    fn occurrence_note(&self, ui: &mut Ui, width: f32) {
        let Some(o) = &self.original else { return };
        let Some(r) = &o.recurrence else { return };
        let day = |at: i64| if o.all_day { at.div_euclid(86_400) } else { time::local_day(at) };
        let said = |at: i64| format!("{} {}", time::day_short(day(at)), time::date(day(at)));
        Frame::new().fill(t::panel2()).corner_radius(6).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.set_width(width - 24.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Repeat, t::muted());
                if let Some((at, _)) = self.occurrence {
                    ui.label(RichText::new(trf!("This occurrence: {date}", date = said(at))).font(fonts::semibold(13.0)).color(t::text()));
                }
                ui.label(RichText::new(trf!("{rule}, since {date}", rule = repeat_text(r), date = said(o.start))).size(12.5).color(t::muted()));
            });
            if self.occurrence.is_some() && o.is_organizer {
                ui.label(RichText::new(tr("A change of the times here moves every occurrence of the series as much.")).size(12.0).color(t::faint()));
            }
        });
    }

    /// The online meeting's link, shown and opened on a click, with its service; whether the
    /// event has one.
    fn link_row(&mut self, ui: &mut Ui) -> bool {
        let Some(o) = self.original.as_ref().and_then(|o| o.online.clone()) else { return false };
        if o.url.is_empty() {
            ui.label(RichText::new(tr("Online meeting: the link is being made by the provider.")).size(13.0).color(t::muted()));
            return true;
        }
        let mut open = false;
        Frame::new().fill(t::panel2()).corner_radius(6).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Video, t::muted());
                let link = egui::Label::new(RichText::new(o.url.as_str()).size(13.0).color(t::accent_text()).underline()).sense(Sense::click()).selectable(false).wrap();
                open = ui.add(link).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr("Open in the browser")).clicked();
            });
            ui.label(RichText::new(meeting_service(&o)).size(12.0).color(t::faint()));
        });
        if open && let Err(e) = open_link(&o.url) {
            self.error = Some(e);
        }
        true
    }

    /// Who is invited, as eM Client lists them: the organizer first, each with their address,
    /// their part (organizer, the user, optional, a room) and their answer.
    fn participants(&self, ui: &mut Ui, me: &str) {
        let Some(o) = self.original.as_ref().filter(|o| o.is_meeting()) else { return };
        let mut people: Vec<&Attendee> = Vec::new();
        if let Some(org) = o.organizer.as_ref().filter(|x| !o.attendees.iter().any(|a| a.is(&x.email))) {
            people.push(org);
        }
        people.extend(o.attendees.iter());
        // The organizer first.
        let organizer = o.organizer.as_ref().map(|x| x.email.clone()).unwrap_or_default();
        people.sort_by_key(|a| !a.is(&organizer));
        for a in people.iter().take(60) {
            let name = if a.name.trim().is_empty() { a.email.as_str() } else { a.name.as_str() };
            let role = if a.is(&organizer) {
                Some(tr("Organizer"))
            } else if !me.is_empty() && a.is(me) {
                Some(tr("You"))
            } else {
                match a.kind {
                    AttendeeKind::Optional => Some(tr("Optional")),
                    AttendeeKind::Resource => Some(tr("Room")),
                    AttendeeKind::Required => None,
                }
            };
            Frame::new().fill(t::panel2()).corner_radius(6).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    // Their initials in a disc.
                    let (disc, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                    ui.painter().circle_filled(disc.center(), 13.0, t::raised());
                    let initials: String = name.split_whitespace().filter_map(|w| w.chars().next()).take(2).flat_map(char::to_uppercase).collect();
                    ui.painter().text(disc.center(), Align2::CENTER_CENTER, initials, fonts::semibold(11.0), t::muted());
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new(name).font(fonts::semibold(13.0)).color(t::text()));
                        if !a.name.trim().is_empty() {
                            ui.label(RichText::new(a.email.as_str()).size(11.5).color(t::faint()));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(RichText::new(response_label(a.response)).size(12.0).color(t::muted()));
                        look::dot(ui, response_color(a.response), 8.0);
                        if let Some(role) = role {
                            look::pill(ui, None, role, t::muted(), t::raised());
                        }
                    });
                });
            });
            ui.add_space(2.0);
        }
        if people.len() > 60 {
            ui.label(RichText::new(trf!("… and {count} more", count = people.len() - 60)).size(12.0).color(t::faint()));
        }
    }

    /// Moves a new event to another calendar. A meeting asked of one provider (Meet, Teams) can't
    /// be asked of another: the new one's own takes its place.
    fn pick_calendar(&mut self, c: &CalendarChoice) {
        if c.account != self.account && matches!(self.online, Online::Meet | Online::Teams) {
            self.online = default_online(Some(c.provider), false);
        }
        if !several_reminders(Some(c.provider)) {
            self.extra_reminders.clear();
        }
        self.account = c.account;
        self.calendar = c.calendar.clone();
    }

    /// Keeps the end on or after the start when the event becomes all-day.
    fn check_dates(&mut self) {
        if let (Some(a), Some(b)) = (parse_date(&self.start_date), parse_date(&self.end_date))
            && b < a
        {
            self.end_date = self.start_date.clone();
        }
    }

    /// The online meeting, as a list `width` wide: the meeting the event has, Google Meet (a
    /// Gmail organizer only), Microsoft Teams (an Outlook organizer only), another link. Those
    /// the organizer's provider can't make are greyed, and say why.
    fn online_choice(&mut self, ui: &mut Ui, provider: Option<Provider>, width: f32) {
        let meet = provider == Some(Provider::Gmail);
        let teams = provider == Some(Provider::Outlook);
        let mut options: Vec<(Online, String, bool, &str)> = Vec::new();
        if let Some(o) = self.original.as_ref().and_then(|o| o.online.as_ref()).filter(|o| o.provider != MeetingProvider::Link) {
            let what = match link_domain(&o.url) {
                Some(d) => trf!("Keep the meeting ({domain})", domain = d),
                None => tr("Keep the meeting being made").to_owned(),
            };
            options.push((Online::Kept, what, true, ""));
        }
        let meet_label = if meet { "Google Meet".to_owned() } else { format!("Google Meet ({})", tr("needs a Gmail organizer")) };
        let teams_label = if teams { "Microsoft Teams".to_owned() } else { format!("Microsoft Teams ({})", tr("needs an Outlook organizer")) };
        options.push((Online::Meet, meet_label, meet, tr("Google Meet needs a Gmail organizer.")));
        options.push((Online::Teams, teams_label, teams, tr("Teams needs an Outlook organizer.")));
        options.push((Online::Link, tr("Other link…").to_owned(), true, ""));
        let current = options.iter().find(|(o, ..)| *o == self.online).map_or_else(String::new, |(_, label, ..)| label.clone());
        ComboBox::from_id_salt(("mailalm-event-online", self.id)).selected_text(current).width(width).show_ui(ui, |ui| {
            for (o, label, enabled, why) in &options {
                let r = ui.add_enabled(*enabled, Button::selectable(self.online == *o, label.as_str()));
                let r = if why.is_empty() { r } else { r.on_disabled_hover_text(*why) };
                if r.clicked() {
                    self.online = *o;
                }
            }
        });
    }

    /// What goes under Location and Online meeting: the link (one of the user's own, or the one
    /// the event has), and what becomes of the meeting.
    fn online_details(&mut self, ui: &mut Ui, f: Form, has_guests: bool) {
        match self.online {
            Online::Link => {
                row(ui, tr("Link"), true, |ui| {
                    ui.add(look::field(&mut self.link).desired_width(f.span()).hint_text("https://…"));
                });
            }
            Online::Kept => {
                row(ui, "", true, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(f.span());
                        self.link_row(ui);
                    });
                });
            }
            _ => {}
        }
        let note = match self.online {
            Online::Meet => tr("Google Calendar creates the Meet link when you save; guests see it in their invitation.").to_owned(),
            Online::Teams => tr("Microsoft makes the Teams link if this account offers it; if it doesn't, saving says so and nothing is made.").to_owned(),
            Online::Link => match link_domain(&self.link) {
                Some(d) => trf!("Guests will see a link to {domain}.", domain = d),
                None => tr("Paste a link from any service. It is shown to guests as is.").to_owned(),
            },
            Online::None if has_guests => tr("No online meeting: guests meet at this place.").to_owned(),
            _ => String::new(),
        };
        if !note.is_empty() {
            row(ui, "", true, |ui| {
                cell(ui, f.span(), Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(note).size(12.0).color(t::faint())).wrap());
                });
            });
        }
    }

    /// The first reminder, as a list `width` wide: none, the times offered, the calendar's own
    /// (Google), or what the event had.
    fn reminder_choice(&mut self, ui: &mut Ui, provider: Option<Provider>, width: f32) {
        let mut options: Vec<(Reminder, String)> = vec![(Reminder::None, tr("None").to_owned())];
        options.extend(REMINDERS.iter().map(|(l, m)| (Reminder::Minutes(*m), tr(*l).to_owned())));
        if provider == Some(Provider::Gmail) || self.reminder == Reminder::CalendarDefault {
            // Said with what the calendar's reminders are ("10 minutes before (the calendar's
            // own)"), not as "the calendar's own" alone: the user's report, 2026-12-07.
            let label = if self.calendar_reminders.is_empty() {
                tr("The calendar's own").to_owned()
            } else {
                let list: Vec<String> = self.calendar_reminders.iter().map(|m| reminder_label(*m)).collect();
                trf!("{reminders} (the calendar's own)", reminders = list.join(", "))
            };
            options.push((Reminder::CalendarDefault, label));
        }
        if let Reminder::Kept(v) = &self.reminder {
            let list: Vec<String> = v.iter().map(|m| trf!("{minutes} min", minutes = m)).collect();
            options.push((self.reminder.clone(), trf!("As it was ({list})", list = list.join(", "))));
        }
        let current = options.iter().find(|(r, _)| *r == self.reminder).map_or_else(|| tr("None").to_owned(), |(_, l)| l.clone());
        ComboBox::from_id_salt(("mailalm-event-reminder", self.id)).selected_text(current).width(width).show_ui(ui, |ui| {
            for (r, label) in &options {
                ui.selectable_value(&mut self.reminder, r.clone(), label.as_str());
            }
        });
    }

    /// One more reminder: the first offered that isn't set yet.
    fn add_reminder(&mut self) {
        let Reminder::Minutes(first) = &self.reminder else { return };
        let first = *first;
        if let Some((_, m)) = REMINDERS.iter().find(|(_, m)| *m != first && !self.extra_reminders.contains(m)) {
            self.extra_reminders.push(*m);
        }
    }

    /// Whether the event is one occurrence of a series (its repetition is the series').
    fn is_occurrence(&self) -> bool {
        self.original.as_ref().is_some_and(|o| o.recurrence_id.is_some())
    }

    /// The repetition, as a list `width` wide: never, every day, week, month or year, or the
    /// event's own rule. One occurrence of a series says so instead.
    fn repeat_choice(&mut self, ui: &mut Ui, width: f32) {
        if self.is_occurrence() {
            cell(ui, width, Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(tr("One occurrence of a series: changes apply to it alone.")).size(12.0).color(t::faint())).wrap());
            });
            return;
        }
        let label = |r: Repeat| match r {
            Repeat::Never => tr("Never").to_owned(),
            Repeat::Every(Freq::Daily) => tr("Every day").to_owned(),
            Repeat::Every(Freq::Weekly) => tr("Every week").to_owned(),
            Repeat::Every(Freq::Monthly) => tr("Every month").to_owned(),
            Repeat::Every(Freq::Yearly) => tr("Every year").to_owned(),
            Repeat::Kept => tr("As it was").to_owned(),
        };
        let mut options = vec![Repeat::Never, Repeat::Every(Freq::Daily), Repeat::Every(Freq::Weekly), Repeat::Every(Freq::Monthly), Repeat::Every(Freq::Yearly)];
        if self.original.as_ref().is_some_and(|o| o.recurrence.is_some()) && self.repeat == Repeat::Kept {
            options.push(Repeat::Kept);
        }
        ComboBox::from_id_salt(("mailalm-event-repeat", self.id)).selected_text(label(self.repeat)).width(width).show_ui(ui, |ui| {
            for r in options {
                ui.selectable_value(&mut self.repeat, r, label(r));
            }
        });
    }

    /// Under Reminder and Repeat: how often the event repeats and until when, or the event's own
    /// rule.
    fn repeat_details(&mut self, ui: &mut Ui, edit: bool) {
        if self.is_occurrence() {
            return;
        }
        match self.repeat {
            Repeat::Kept => {
                if let Some(r) = self.original.as_ref().and_then(|o| o.recurrence.as_ref()) {
                    let text = repeat_text(r);
                    row(ui, "", true, |ui| {
                        ui.label(RichText::new(text).size(12.0).color(t::faint()));
                    });
                }
            }
            Repeat::Every(freq) => {
                let id = self.id;
                row(ui, "", edit, |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(tr("every"));
                    ui.add(egui::DragValue::new(&mut self.interval).range(1..=MAX_INTERVAL));
                    let unit = match freq {
                        Freq::Daily => tr("day(s)"),
                        Freq::Weekly => tr("week(s)"),
                        Freq::Monthly => tr("month(s)"),
                        _ => tr("year(s)"),
                    };
                    ui.label(unit);
                    ui.add_space(12.0);
                    ui.label(tr("Ends"));
                    ComboBox::from_id_salt(("mailalm-event-repeat-end", id))
                        .selected_text(match self.repeat_end {
                            RepeatEnd::Never => tr("never"),
                            RepeatEnd::After => tr("after"),
                            RepeatEnd::Until => tr("on"),
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.repeat_end, RepeatEnd::Never, tr("never"));
                            ui.selectable_value(&mut self.repeat_end, RepeatEnd::After, tr("after"));
                            ui.selectable_value(&mut self.repeat_end, RepeatEnd::Until, tr("on"));
                        });
                    match self.repeat_end {
                        RepeatEnd::After => {
                            ui.add(egui::DragValue::new(&mut self.count).range(1..=MAX_COUNT));
                            ui.label(tr("times"));
                        }
                        RepeatEnd::Until => {
                            ui.add(look::field(&mut self.until).desired_width(120.0).hint_text("2026-12-31"));
                        }
                        RepeatEnd::Never => {}
                    }
                });
            }
            Repeat::Never => {}
        }
    }

    /// Who sees the event's details, as a list `width` wide: the calendar's default, private,
    /// public (not for Outlook, whose "normal" is its default), and confidential when the event
    /// already is.
    fn visibility_choice(&mut self, ui: &mut Ui, provider: Option<Provider>, width: f32) {
        let mut options = vec![Visibility::Default, Visibility::Private];
        if provider != Some(Provider::Outlook) || self.visibility == Visibility::Public {
            options.push(Visibility::Public);
        }
        if self.visibility == Visibility::Confidential {
            options.push(Visibility::Confidential);
        }
        ComboBox::from_id_salt(("mailalm-event-visibility", self.id)).selected_text(visibility_label(self.visibility)).width(width).show_ui(ui, |ui| {
            for v in options {
                ui.selectable_value(&mut self.visibility, v, visibility_label(v));
            }
        });
    }

    /// The scheduling assistant: the event's day from eight hours around it, the time taken in
    /// the user's own calendars of every account in one row (each in its account's colour), the guests
    /// (whose availability MailALM does not ask for), the time chosen; then free times nearby to
    /// pick, and what the event clashes with. Its X closes it.
    fn assistant(&mut self, ui: &mut Ui, accounts: &[AccountLook]) {
        let times = self.times();
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            match &times {
                Ok((start, _)) => {
                    let day = time::local_day(*start);
                    ui.label(RichText::new(trf!("Scheduling assistant · {weekday} {date}", weekday = time::day_short(day), date = time::date(day))).font(fonts::semibold(16.0)).color(t::text()));
                    let n = accounts.len();
                    let note = if n == 1 { tr("Your row shows your account").to_owned() } else { trf!("Your row combines all {count} accounts", count = n) };
                    ui.label(RichText::new(note).size(13.0).color(t::faint()));
                }
                Err(_) => {
                    ui.label(RichText::new(tr("Scheduling assistant")).font(fonts::semibold(16.0)).color(t::text()));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = look::icon_button(ui, Icon::Close, 28.0, 14.0, tr("Close the scheduling assistant")).clicked();
            });
        });
        if close {
            self.assistant_open = false;
        }
        let Ok((start, end)) = times else {
            ui.label(RichText::new(tr("Write a date and times to see your day.")).size(12.0).color(t::faint()));
            return;
        };
        let day = time::local_day(start);
        ui.add_space(10.0);
        if self.all_day {
            ui.label(RichText::new(tr("An all-day event takes the whole day.")).size(12.0).color(t::faint()));
        } else {
            self.availability(ui, accounts, day, start, end);
            self.suggestions(ui, day, start, end);
        }
        ui.add_space(12.0);
        self.clash_list(ui);
    }

    /// The hours around the event, a row for the user and one for each guest.
    fn availability(&self, ui: &mut Ui, accounts: &[AccountLook], day: i64, start: i64, end: i64) {
        let hours = 8i64;
        let start_hour = (time::local(start) - day * 86_400).div_euclid(3600);
        let end_hour = (time::local(end) - day * 86_400 + 3599).div_euclid(3600);
        let first = if start_hour >= 9 && end_hour <= 17 { 9 } else { (start_hour - 2).clamp(0, 24 - hours) };
        let from = day * 86_400 + first * 3600;
        let span = (hours * 3600) as f32;
        let name_w = 150.0;
        let width = ui.available_width();
        let grid_w = (width - name_w).max(160.0);
        // x of a local wall-clock time.
        let x_of = |left: f32, local: i64| left + ((local - from) as f32 / span).clamp(0.0, 1.0) * grid_w;

        // The hours.
        let (head, _) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
        for h in 0..hours {
            let x = head.left() + name_w + h as f32 * grid_w / hours as f32;
            ui.painter().text(pos2(x, head.center().y), Align2::LEFT_CENTER, format!("{:02}:00", first + h), fonts::regular(11.0), t::faint());
        }
        let guests = mailalm_mime::parse_recipients(&self.guests).unwrap_or_default();
        let mut rows: Vec<(String, String, bool)> = vec![(tr("You").to_owned(), if accounts.len() == 1 { tr("Your account").to_owned() } else { trf!("All {count} accounts", count = accounts.len()) }, true)];
        rows.extend(guests.iter().take(12).map(|p| (if p.name.is_empty() { p.address.clone() } else { p.name.clone() }, tr("Not known").to_owned(), false)));
        for (name, note, mine) in rows {
            ui.add_space(6.0);
            let (row, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
            let p = ui.painter();
            look::text_cut(p, pos2(row.left(), row.top() + 2.0), Align2::LEFT_TOP, &name, fonts::semibold(12.0), t::text(), name_w - 10.0);
            look::text_cut(p, pos2(row.left(), row.top() + 17.0), Align2::LEFT_TOP, &note, fonts::regular(11.0), t::faint(), name_w - 10.0);
            let track = Rect::from_min_size(pos2(row.left() + name_w, row.top() + 1.0), vec2(grid_w, 30.0));
            p.rect_filled(track, 4.0, t::panel());
            for h in 1..hours {
                let x = track.left() + h as f32 * grid_w / hours as f32;
                p.vline(x, track.y_range(), Stroke::new(1.0, t::line()));
            }
            // The time chosen, across every row.
            let (x0, x1) = (x_of(track.left(), time::local(start)), x_of(track.left(), time::local(end)));
            if x1 > x0 {
                let sel = Rect::from_min_max(pos2(x0, track.top()), pos2(x1, track.bottom()));
                p.rect_filled(sel, 0.0, t::sel());
                p.vline(x0 + 1.0, track.y_range(), Stroke::new(2.0, t::accent()));
                p.vline(x1 - 1.0, track.y_range(), Stroke::new(2.0, t::accent()));
            }
            if mine {
                for c in &self.day_taken {
                    let (a, b) = (x_of(track.left(), time::local(c.start)), x_of(track.left(), time::local(c.end)));
                    if b - a < 1.0 {
                        continue;
                    }
                    let color = accounts.iter().find(|x| x.id == c.account).map_or(t::muted(), |x| x.color);
                    let block = Rect::from_min_max(pos2(a, track.top() + 5.0), pos2(b, track.bottom() - 5.0));
                    p.rect_filled(block, 4.0, alpha(color, 217));
                }
            } else {
                look::hatch(p, track.shrink2(vec2(0.0, 4.0)), alpha(t::line(), 204), 7.0, 3.0);
            }
        }
        ui.add_space(8.0);
        // The legend.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let swatch = |ui: &mut Ui, kind: u8, text: &str| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, 10.0), Sense::hover());
                    let p = ui.painter();
                    match kind {
                        0 => {
                            p.rect_filled(r, 2.0, t::muted());
                        }
                        1 => look::hatch(p, r, t::line(), 5.0, 2.0),
                        _ => {
                            p.rect(r, 2.0, t::sel(), Stroke::new(1.0, t::accent()), StrokeKind::Inside);
                        }
                    }
                    ui.label(RichText::new(text).size(12.0).color(t::muted()));
                });
            };
            swatch(ui, 0, tr("Busy"));
            if !guests.is_empty() {
                swatch(ui, 1, tr("Availability not known"));
            }
            swatch(ui, 2, tr("Selected time"));
        });
        if !guests.is_empty() {
            ui.label(RichText::new(tr("MailALM does not ask the providers for your guests' availability.")).size(12.0).color(t::faint()));
        }
    }

    /// Free times nearby on the event's day, between 08:00 and 18:00, to pick with a click.
    fn suggestions(&mut self, ui: &mut Ui, day: i64, start: i64, end: i64) {
        let length = end - start;
        let taken: Vec<(i64, i64)> = self.day_taken.iter().map(|c| (c.start, c.end)).collect();
        let candidates: Vec<i64> = (16..36i64).map(|k| day * 86_400 + k * 1800).filter(|l| l + length <= day * 86_400 + 18 * 3600).map(time::utc_of_local).collect();
        let free = free_starts(&taken, &candidates, length, start, 3);
        let clear = self.clashes.is_empty();
        ui.add_space(12.0);
        look::field_label(ui, tr("Suggested times"));
        let mut picked: Option<i64> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            let label = |s: i64| format!("{} – {}", time::clock(s), time::clock(s + length));
            look::choice(ui, true, true, Lead::None, &label(start), 16);
            for s in &free {
                if look::choice(ui, true, false, Lead::None, &label(*s), 16).clicked() {
                    picked = Some(*s);
                }
            }
        });
        let note = match (clear, free.is_empty()) {
            (true, false) => tr("No known conflict at these times."),
            (true, true) => tr("No known conflict at this time."),
            (false, false) => tr("The time chosen clashes with your calendars; the others are free."),
            (false, true) => tr("The time chosen clashes with your calendars, and no other time is free that day."),
        };
        ui.label(RichText::new(note).size(12.0).color(if clear { t::faint() } else { t::warn() }));
        if let Some(s) = picked {
            let zone = self.zone.clone();
            (self.start_date, self.start_time) = split(s, &zone);
            (self.end_date, self.end_time) = split(s + length, &zone);
        }
    }

    /// What the event clashes with in the user's own calendars of every account.
    fn clash_list(&self, ui: &mut Ui) {
        if self.times().is_err() {
            return;
        }
        if self.clashes.is_empty() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                icons::paint(ui.painter(), r, Icon::CheckCircle, t::ok());
                ui.label(RichText::new(tr("No clash in your calendars, all accounts.")).size(12.5).color(t::ok()));
            });
            return;
        }
        let n = self.clashes.len();
        let heading = if n > 1 { trf!("Clashes with {count} events in your calendars:", count = n) } else { trf!("Clashes with {count} event in your calendars:", count = n) };
        Frame::new().fill(t::warn_bg()).corner_radius(8).inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                icons::paint(ui.painter(), r, Icon::Alert, t::warn());
                ui.label(RichText::new(heading).font(fonts::semibold(13.0)).color(t::warn()));
            });
            for c in self.clashes.iter().take(20) {
                ui.label(RichText::new(format!("• {} — {} ({})", c.title, time::span(c.start, c.end, false), busy_label(c.status))).size(12.0).color(t::warn()));
            }
        });
    }
}

/// An account as the event window shows it: its name and colour.
pub struct AccountLook {
    pub id: AccountId,
    pub name: String,
    pub color: Color32,
}

/// The form's columns for a form `width` wide: the two fields share what the labels and the gaps
/// leave.
#[derive(Clone, Copy, Debug)]
struct Form {
    /// A field's width.
    field: f32,
}

impl Form {
    fn new(width: f32) -> Form {
        Form { field: ((width - LABEL - LABEL2 - 3.0 * GAP) / 2.0).max(140.0) }
    }

    /// From the first field to the end of the row (a field across).
    fn span(self) -> f32 {
        2.0 * self.field + LABEL2 + 2.0 * GAP
    }

    /// The first field and the second label together (the title, the guests).
    fn wide(self) -> f32 {
        self.field + LABEL2 + GAP
    }
}

/// One row of the form: its label on the left, then what `add` puts after it, left to right,
/// [`GAP`] apart. Not `enabled`: read only (a guest's view).
fn row<R>(ui: &mut Ui, label: &str, enabled: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        if !enabled {
            ui.disable();
        }
        ui.spacing_mut().item_spacing.x = GAP;
        label_cell(ui, LABEL, label);
        add(ui)
    })
    .inner
}

/// A label right-aligned in a column `width` wide, as tall as a field (what follows in the row
/// is centred on it; a taller field starts at its top).
fn label_cell(ui: &mut Ui, width: f32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
    if !text.is_empty() {
        look::text_cut(ui.painter(), pos2(rect.right(), rect.center().y), Align2::RIGHT_CENTER, text, fonts::regular(13.0), t::muted(), width);
    }
}

/// A cell `width` wide in a row, its widgets laid out by `layout`.
fn cell<R>(ui: &mut Ui, width: f32, layout: Layout, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(width, ROW), layout, |ui| {
        ui.set_min_width(width);
        add(ui)
    })
    .inner
}

/// A link in the accent's colour: "+ Add time zone", "+ Add reminder", "Show advanced".
fn link(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Label::new(RichText::new(text).size(13.0).color(t::accent_text())).sense(Sense::click()).selectable(false)).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A tab's width for a text `text_width` wide: its margins, its icon and the space after it.
fn tab_width(text_width: f32) -> f32 {
    16.0 + 16.0 + 8.0 + text_width + 16.0
}

/// One of the two tabs in the middle of the commands (Standard event, Online meeting): its icon
/// and text, in the accent with a line under it when chosen.
fn kind_tab(ui: &mut Ui, icon: Icon, text: &str, on: bool) -> Response {
    let color = if on { t::accent_text() } else { t::muted() };
    let font = if on { fonts::semibold(13.0) } else { fonts::regular(13.0) };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let (rect, response) = ui.allocate_exact_size(vec2(tab_width(galley.size().x), TOOLBAR), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, text));
    let p = ui.painter();
    if response.hovered() && !on {
        p.rect_filled(rect.shrink2(vec2(0.0, 7.0)), 6.0, t::raised());
    }
    let icon_rect = Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), Vec2::splat(16.0));
    icons::paint(p, icon_rect, icon, color);
    let size = galley.size();
    p.galley(pos2(icon_rect.right() + 8.0, rect.center().y - size.y / 2.0), galley, color);
    if on {
        p.rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.right_bottom()), 0.0, t::accent());
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A colour made see-through.
fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Up to `n` starts among `candidates` for an event `length` seconds long that clash with none
/// of the `taken` spans, the nearest to `current` (left out) first chosen, then in time order.
fn free_starts(taken: &[(i64, i64)], candidates: &[i64], length: i64, current: i64, n: usize) -> Vec<i64> {
    let mut free: Vec<i64> = candidates.iter().copied().filter(|s| *s != current && taken.iter().all(|(a, b)| !(*s < *b && *a < *s + length))).collect();
    free.sort_by_key(|s| ((s - current).abs(), *s));
    free.truncate(n);
    free.sort_unstable();
    free
}

fn warn_frame(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new().fill(t::warn_bg()).corner_radius(8).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            add(ui);
        });
    });
    ui.add_space(8.0);
}

impl Pim {
    /// Opens a window for a new event or meeting, from `start` (an hour, or the day), in
    /// `account`'s calendar (else the focused account's, else the first one that can be changed).
    pub fn new_event(&mut self, cx: &Ctx<'_>, account: Option<AccountId>, start: i64, all_day: bool, meeting: bool) {
        let list = choices(&self.data, cx.ws);
        let wanted = account.or_else(|| cx.ws.focused_account().map(|a| a.id));
        let Some(choice) = list.iter().find(|c| Some(c.account) == wanted).or_else(|| list.first()) else {
            self.warn(tr("No calendar can be added to yet: wait for the accounts' calendars to be read."));
            return;
        };
        let id = self.next_editor;
        self.next_editor += 1;
        let mut ed = EventEditor::new(id, choice, start, all_day);
        if meeting {
            ed.online = match choice.provider {
                Provider::Gmail => Online::Meet,
                Provider::Outlook => Online::Teams,
                Provider::Imap(_) => Online::None,
            };
            ed.initial = ed.snapshot();
        }
        self.editors.push(ed);
    }

    /// Opens the window of an event of `account` (once), at its occurrence `at` (start, end)
    /// when it is a series opened from one of them.
    pub fn edit_event(&mut self, _cx: &Ctx<'_>, account: AccountId, e: &CalendarEvent, at: Option<(i64, i64)>) {
        if self.editors.iter().any(|ed| ed.shows(account, e)) {
            return;
        }
        let id = self.next_editor;
        self.next_editor += 1;
        let calendar_reminders = self.data.get(&account).and_then(|d| d.calendar(&e.calendar)).map(|c| c.default_reminders.clone()).unwrap_or_default();
        self.editors.push(EventEditor::edit(id, account, e, at, calendar_reminders));
    }

    /// Shows the event windows, and sends what they save or delete. `picture` gives a person's
    /// picture for the guests' search, when it is ready; what the search noted is returned.
    pub fn event_windows(&mut self, ctx: &egui::Context, cx: &Ctx<'_>, picture: &dyn Fn(&str) -> Option<egui::TextureId>) -> autocomplete::Noted {
        if self.editors.is_empty() {
            return autocomplete::Noted::default();
        }
        let list = choices(&self.data, cx.ws);
        let accounts: Vec<AccountLook> = cx.ws.accounts().iter().map(|a| AccountLook { id: a.id, name: a.name.clone(), color: t::account(a.color) }).collect();
        let srcs = sources(&self.data, cx.ws);
        let book = &self.book;
        let suggest = |typed: &str| book.suggest(typed, 8);
        let people = autocomplete::People::new(&suggest, picture);
        let generation = self.generation;
        let mut done: Vec<usize> = Vec::new();
        let mut sends: Vec<(AccountId, PimCommand, String)> = Vec::new();
        for (n, ed) in self.editors.iter_mut().enumerate() {
            match ed.show(ctx, &list, &accounts, &srcs, generation, &people) {
                EditorAction::None => {}
                EditorAction::Close => done.push(n),
                EditorAction::Save(account, event, notify) => {
                    let text = if notify { tr("The event was saved; its guests are invited.") } else { tr("The event was saved.") };
                    sends.push((account, PimCommand::SaveEvent { event, notify }, text.to_owned()));
                    done.push(n);
                }
                EditorAction::Delete(account, event, notify) => {
                    sends.push((account, PimCommand::DeleteEvent { event, notify }, tr("The event was deleted.").to_owned()));
                    done.push(n);
                }
                EditorAction::Respond(account, event, answer) => {
                    // The window shows the answer given at once.
                    ed.answered(answer);
                    let text = trf!("Your answer ({response}) is being sent to the organizer.", response = response_label(answer));
                    sends.push((account, PimCommand::Respond { event, answer, send: true, comment: String::new(), proposal: None }, text));
                }
            }
        }
        let noted = people.noted();
        drop(srcs);
        for n in done.into_iter().rev() {
            if n < self.editors.len() {
                self.editors.remove(n);
            }
        }
        for (account, command, text) in sends {
            if cx.send(account, command) {
                self.say(text);
            } else {
                self.warn(tr("The account is not running: nothing was changed."));
            }
        }
        noted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice() -> CalendarChoice {
        CalendarChoice { account: AccountId(1), calendar: "local".into(), label: "Bell · Calendar".into(), provider: Provider::Imap(mailalm_model::ImapPreset::Bell), address: "me@bell.net".into() }
    }

    #[test]
    fn the_fields_make_the_event() {
        let mut ed = EventEditor::new(1, &choice(), 1_795_600_800, false);
        ed.zone = "UTC".into();
        ed.start_date = "2026-11-25".into();
        ed.start_time = "14:00".into();
        ed.end_date = "2026-11-25".into();
        ed.end_time = "15:30".into();
        ed.title = "Mix\nreview".into();
        ed.guests = "Zoe <zoe@studio.example>, me@bell.net".into();
        ed.repeat = Repeat::Every(Freq::Weekly);
        ed.repeat_end = RepeatEnd::After;
        ed.count = 4;
        ed.reminder = Reminder::Minutes(10);
        let e = ed.build("me@bell.net").expect("an event");
        assert_eq!(e.title, "Mix review", "one line");
        assert_eq!(e.end - e.start, 5400);
        assert_eq!(e.start % 86_400, 14 * 3600);
        assert_eq!(e.attendees.len(), 1, "not the organizer");
        assert_eq!(e.recurrence.as_ref().and_then(|r| r.count), Some(4));
        assert_eq!(e.reminders, vec![10]);
        assert!(e.is_organizer);

        ed.end_time = "13:00".into();
        assert!(ed.build("me@bell.net").is_err(), "ends before it starts");
        ed.end_time = "15:30".into();
        ed.zone = "Mars/Olympus".into();
        assert!(ed.build("me@bell.net").is_err(), "unknown zone");
        ed.zone = "UTC".into();
        ed.online = Online::Link;
        ed.link = "http://insecure.example/room".into();
        assert!(ed.build("me@bell.net").is_err(), "https only");
        ed.link = "https://zoom.us/j/123".into();
        assert!(ed.build("me@bell.net").is_ok());
    }

    /// A series opened from one of its occurrences shows that occurrence; saved unchanged, it
    /// keeps its own times; moved an hour, the whole series moves an hour.
    #[test]
    fn a_series_opens_at_the_occurrence_clicked() {
        let mut ed = EventEditor::new(4, &choice(), 1_795_600_800, false);
        ed.zone = "UTC".into();
        ed.start_date = "2026-01-14".into();
        ed.start_time = "14:00".into();
        ed.end_date = "2026-01-14".into();
        ed.end_time = "15:00".into();
        ed.repeat = Repeat::Every(Freq::Weekly);
        let series = ed.build("me@bell.net").expect("a series");
        let week = 7 * 86_400;
        let at = (series.start + 47 * week, series.end + 47 * week);
        let mut opened = EventEditor::edit(5, AccountId(1), &series, Some(at), vec![10]);
        opened.zone = "UTC".into();
        opened.set_times(at.0, at.1, false);
        assert_eq!(opened.start_date, "2026-12-09", "the occurrence, not the series' first day");
        let kept = opened.build("me@bell.net").expect("saved");
        assert_eq!((kept.start, kept.end), (series.start, series.end));
        opened.start_time = "15:00".into();
        opened.end_time = "16:00".into();
        let moved = opened.build("me@bell.net").expect("moved");
        assert_eq!((moved.start, moved.end), (series.start + 3600, series.end + 3600));
        assert!(EventEditor::edit(6, AccountId(1), &series, None, Vec::new()).occurrence.is_none());
    }

    /// A rule beyond the choices (every 120 weeks, 2000 times) is kept whole; one within them,
    /// saved unchanged, keeps what the choices don't show (its WKST) (CAL-8).
    #[test]
    fn a_series_saved_unchanged_keeps_its_rule() {
        let mut ed = EventEditor::new(7, &choice(), 1_795_600_800, false);
        ed.zone = "UTC".into();
        ed.start_date = "2026-01-14".into();
        ed.start_time = "14:00".into();
        ed.end_date = "2026-01-14".into();
        ed.end_time = "15:00".into();
        ed.repeat = Repeat::Every(Freq::Weekly);
        let mut series = ed.build("me@bell.net").expect("a series");
        for rule in ["FREQ=WEEKLY;INTERVAL=120", "FREQ=DAILY;COUNT=2000", "FREQ=WEEKLY;INTERVAL=2;COUNT=10;WKST=SU"] {
            series.recurrence = Recurrence::parse(rule);
            let mut opened = EventEditor::edit(8, AccountId(1), &series, None, Vec::new());
            opened.zone = "UTC".into();
            let saved = opened.build("me@bell.net").expect("saved");
            assert_eq!(saved.recurrence, series.recurrence, "{rule}");
        }
        let mut opened = EventEditor::edit(9, AccountId(1), &series, None, Vec::new());
        opened.zone = "UTC".into();
        opened.count = 12;
        assert_eq!(opened.build("me@bell.net").expect("saved").recurrence.map(|r| r.to_rrule()).as_deref(), Some("FREQ=WEEKLY;INTERVAL=2;COUNT=12"));
    }

    #[test]
    fn free_times_are_the_nearest_clear_ones() {
        // Half-hours from 0 to 8 (units of 1800 s), an hour-long event at 4; taken: [2, 3) and
        // [5.5, 7).
        let h = 1800;
        let candidates: Vec<i64> = (0..=8).map(|k| k * h).collect();
        let taken = [(2 * h, 3 * h), (11 * h / 2, 7 * h)];
        // 3 (ends at 5, before 5.5) is free, 4 is the current one, 1 and 2 clash with [2, 3),
        // 5 runs into [5.5, 7), 7 and 8 are clear; 0 clashes? No: it ends at 2.
        assert_eq!(free_starts(&taken, &candidates, 2 * h, 4 * h, 3), vec![0, 3 * h, 7 * h]);
        assert_eq!(free_starts(&taken, &candidates, 2 * h, 4 * h, 1), vec![3 * h]);
        assert!(free_starts(&[(0, 9 * h)], &candidates, 2 * h, 4 * h, 3).is_empty());
    }

    #[test]
    fn an_all_day_event_takes_whole_days() {
        let mut ed = EventEditor::new(2, &choice(), 1_795_564_800, true);
        ed.start_date = "2026-11-25".into();
        ed.end_date = "2026-11-26".into();
        let e = ed.build("me@bell.net").expect("an event");
        assert!(e.all_day && e.time_zone.is_empty());
        assert_eq!(e.end - e.start, 2 * 86_400);
        let reopened = EventEditor::edit(3, AccountId(1), &e, None, Vec::new());
        assert_eq!((reopened.start_date.as_str(), reopened.end_date.as_str()), ("2026-11-25", "2026-11-26"));
        assert_eq!(reopened.snapshot(), reopened.initial);
    }

    /// Several reminders: the first and the others offered; a list with one not offered, or too
    /// long, kept as it was; saved each once, the first first.
    #[test]
    fn several_reminders_go_and_come_back() {
        assert_eq!(reminders_of(&[], true), (Reminder::CalendarDefault, Vec::new()));
        assert_eq!(reminders_of(&[], false), (Reminder::None, Vec::new()));
        assert_eq!(reminders_of(&[10, 60, 1440], false), (Reminder::Minutes(10), vec![60, 1440]));
        assert_eq!(reminders_of(&[10, 7], false), (Reminder::Kept(vec![10, 7]), Vec::new()), "7 isn't offered");
        assert_eq!(reminders_of(&[0, 5, 10, 15, 30, 60], false), (Reminder::Kept(vec![0, 5, 10, 15, 30, 60]), Vec::new()), "more than five");
        assert_eq!(reminder_list(&Reminder::Minutes(10), &[60, 10, 60, 1440]), (vec![10, 60, 1440], false));
        assert_eq!(reminder_list(&Reminder::CalendarDefault, &[60]), (Vec::new(), true));
        assert_eq!(reminder_list(&Reminder::None, &[60]), (Vec::new(), false), "the others go with the first");
        assert_eq!(reminder_list(&Reminder::Kept(vec![7, 9]), &[]), (vec![7, 9], false));

        let mut ed = EventEditor::new(7, &choice(), 1_795_600_800, false);
        ed.zone = "UTC".into();
        ed.reminder = Reminder::Minutes(15);
        ed.add_reminder();
        ed.add_reminder();
        assert_eq!(ed.extra_reminders, vec![0, 5], "the first ones offered not set yet");
        let e = ed.build("me@bell.net").expect("an event");
        assert_eq!(e.reminders, vec![15, 0, 5]);
        let reopened = EventEditor::edit(8, AccountId(1), &e, None, Vec::new());
        assert_eq!((reopened.reminder.clone(), reopened.extra_reminders.clone()), (Reminder::Minutes(15), vec![0, 5]));
        assert!(several_reminders(Some(Provider::Gmail)) && several_reminders(None) && !several_reminders(Some(Provider::Outlook)));
    }

    /// The visibility and the guests' rights are saved, and shown again (behind Show advanced,
    /// opened since they aren't as usual).
    #[test]
    fn visibility_and_guest_rights_are_kept() {
        let mut ed = EventEditor::new(9, &choice(), 1_795_600_800, false);
        ed.zone = "UTC".into();
        assert!(!ed.advanced);
        ed.visibility = Visibility::Private;
        ed.guests_can.modify = true;
        assert_ne!(ed.snapshot(), ed.initial, "a change to see");
        let e = ed.build("me@bell.net").expect("an event");
        assert_eq!((e.visibility, e.guests_can.modify, e.guests_can.invite), (Visibility::Private, true, true));
        let reopened = EventEditor::edit(10, AccountId(1), &e, None, Vec::new());
        assert_eq!((reopened.visibility, reopened.guests_can), (Visibility::Private, e.guests_can));
        assert!(reopened.advanced);
        assert_eq!(reopened.snapshot(), reopened.initial);
        let plain = EventEditor::edit(11, AccountId(1), &CalendarEvent { visibility: Visibility::Default, guests_can: GuestRights::default(), ..e }, None, Vec::new());
        assert!(!plain.advanced);
    }

    /// The Online meeting tab starts with the event's own meeting, else the organizer's
    /// provider's; a new calendar of another provider asks for its own.
    #[test]
    fn the_online_meeting_follows_the_organizer() {
        assert_eq!(default_online(Some(Provider::Gmail), false), Online::Meet);
        assert_eq!(default_online(Some(Provider::Outlook), false), Online::Teams);
        assert_eq!(default_online(Some(Provider::Imap(mailalm_model::ImapPreset::Bell)), false), Online::Link);
        assert_eq!(default_online(Some(Provider::Gmail), true), Online::Kept);
        let mut ed = EventEditor::new(12, &choice(), 1_795_600_800, false);
        ed.online = Online::Meet;
        ed.extra_reminders = vec![60];
        let outlook = CalendarChoice { account: AccountId(2), calendar: "c".into(), label: "Outlook · Calendar".into(), provider: Provider::Outlook, address: "me@outlook.example".into() };
        ed.pick_calendar(&outlook);
        assert_eq!((ed.account, ed.calendar.as_str(), ed.online), (AccountId(2), "c", Online::Teams));
        assert!(ed.extra_reminders.is_empty(), "Outlook takes one reminder");
        ed.link = "https://zoom.us/j/1".into();
        let before = ed.snapshot();
        ed.link = "https://zoom.us/j/2".into();
        assert_ne!(ed.snapshot(), before, "the link counts as a change");
    }

    /// The picker names an account's first calendar by its account and address, the others by
    /// their own names.
    #[test]
    fn the_calendar_picker_names_calendars() {
        let gmail = |calendar: &str, label: &str| CalendarChoice { account: AccountId(3), calendar: calendar.into(), label: label.into(), provider: Provider::Gmail, address: "alex@gmail.com".into() };
        let list = [gmail("primary", "Gmail · Alex"), gmail("team", "Gmail · Team")];
        assert_eq!(calendar_label(&list[0], "Gmail", &list), "Gmail · alex@gmail.com");
        assert_eq!(calendar_label(&list[1], "Gmail", &list), "Gmail · Team");
        assert_eq!(calendar_label(&list[0], "", &list), "Gmail · Alex", "no account name known");
    }
}
