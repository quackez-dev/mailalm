//! The event window (PLAN.md, sections 7 and 12): a separate window, like the compose window, to
//! plan an event or a meeting: its calendar (any account's), title, times and zone, place,
//! notes, guests (the contacts offered), reminder, repetition, online meeting (Google Meet from a
//! Gmail calendar, Teams from an Outlook one when Microsoft offers it, or a link) and how it shows
//! the user's time. What it clashes with in every calendar of every account is shown while it is
//! planned (A3).

use egui::{Align, Align2, Color32, ComboBox, Frame, Id, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId, pos2, vec2};
use mailalm_engine::PimCommand;
use mailalm_engine::agenda::{self, Clash, Source};
use mailalm_model::pim::{
    Attendee, AttendeeKind, BusyStatus, Event as CalendarEvent, Freq, MAX_LINE, MAX_TEXT, MeetingProvider, OnlineMeeting, Recurrence, Response, Until, clean_line, clean_text, local_time, parse_date, utc_time,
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum Reminder {
    None,
    Minutes(u32),
    /// The calendar's own (Google).
    CalendarDefault,
    /// What the event had, not among the choices.
    Kept(Vec<u32>),
}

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
    Respond(AccountId, Box<CalendarEvent>, Response),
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
    repeat: Repeat,
    interval: u32,
    repeat_end: RepeatEnd,
    count: u32,
    until: String,
    online: Online,
    link: String,
    busy: BusyStatus,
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
            repeat: Repeat::Never,
            interval: 1,
            repeat_end: RepeatEnd::Never,
            count: 10,
            until: String::new(),
            online: Online::None,
            link: String::new(),
            busy: BusyStatus::Busy,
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
        ed.occurrence = at.filter(|(s, end)| e.recurrence.is_some() && *end > *s && (*s, *end) != (e.start, e.end));
        let (start, end) = ed.occurrence.unwrap_or((e.start, e.end));
        ed.set_times(start, end, e.all_day);
        ed.calendar_reminders = calendar_reminders;
        ed.title = e.title.clone();
        ed.location = e.location.clone();
        ed.description = e.description.clone();
        let organizer = e.organizer.as_ref().map(|o| o.email.clone()).unwrap_or_default();
        ed.guests = e.attendees.iter().filter(|a| !a.is(&organizer)).map(|a| mailalm_mime::format_person(&Person { name: a.name.clone(), address: a.email.clone() })).collect::<Vec<_>>().join(", ");
        ed.reminder = match e.reminders.as_slice() {
            [] if e.default_reminders => Reminder::CalendarDefault,
            [] => Reminder::None,
            [m] if REMINDERS.iter().any(|(_, x)| x == m) => Reminder::Minutes(*m),
            other => Reminder::Kept(other.to_vec()),
        };
        ed.repeat = match &e.recurrence {
            None => Repeat::Never,
            Some(r) if r.by_day.is_empty() && r.by_month_day.is_empty() && r.by_month.is_empty() && r.by_set_pos.is_empty() && !matches!(r.until, Some(Until::At(_) | Until::Local(_))) => {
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
        ed.original = Some(e.clone());
        ed.initial = ed.snapshot();
        ed
    }

    pub fn account(&self) -> AccountId {
        self.account
    }

    /// The user answered the invitation: the window shows it.
    fn answered(&mut self, answer: Response) {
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
        format!(
            "{:?}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{:?}|{:?}|{}|{:?}|{}|{}|{:?}|{}|{:?}",
            self.account,
            self.calendar,
            self.title,
            self.all_day,
            self.start_date,
            self.start_time,
            self.end_date,
            self.end_time,
            self.zone,
            self.location,
            self.description,
            self.reminder,
            self.repeat,
            self.interval,
            self.repeat_end,
            self.count,
            self.until,
            self.online,
            self.guests,
            self.busy
        )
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
        (e.reminders, e.default_reminders) = match &self.reminder {
            Reminder::None => (Vec::new(), false),
            Reminder::Minutes(m) => (vec![*m], false),
            Reminder::CalendarDefault => (Vec::new(), true),
            Reminder::Kept(v) => (v.clone(), false),
        };
        if e.recurrence_id.is_none() {
            e.recurrence = match self.repeat {
                Repeat::Never => None,
                Repeat::Kept => self.original.as_ref().and_then(|o| o.recurrence.clone()),
                Repeat::Every(freq) => {
                    let mut r = Recurrence::new(freq);
                    r.interval = self.interval.clamp(1, 999);
                    match self.repeat_end {
                        RepeatEnd::Never => {}
                        RepeatEnd::After => r.count = Some(self.count.clamp(1, 999)),
                        RepeatEnd::Until => r.until = Some(Until::Date(parse_date(&self.until).ok_or(tr("The last day of the repetition is not a date: write it as 2026-12-31."))?)),
                    }
                    Some(r)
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
        Ok(e)
    }

    /// Shows the window. `choices` are the calendars that can be changed, `sources` every
    /// account's calendars (for the clashes), `suggest` the addresses offered.
    pub fn show(&mut self, ctx: &egui::Context, choices: &[CalendarChoice], accounts: &[AccountLook], sources: &[Source<'_>], generation: u64, suggest: &dyn Fn(&str) -> Vec<Person>) -> EditorAction {
        let title = if self.title.trim().is_empty() { if self.original.is_some() { tr("Event") } else { tr("New event") }.to_owned() } else { self.title.trim().to_owned() };
        let builder = ViewportBuilder::default().with_title(format!("{title} · MailALM")).with_app_id("mailalm").with_inner_size([1080.0, 780.0]).with_min_inner_size([520.0, 460.0]);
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
                action = self.body(ui, choices, accounts, suggest);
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

    fn body(&mut self, ui: &mut Ui, choices: &[CalendarChoice], accounts: &[AccountLook], suggest: &dyn Fn(&str) -> Vec<Person>) -> EditorAction {
        let mut action = EditorAction::None;
        let choice = choices.iter().find(|c| c.account == self.account && c.calendar == self.calendar).cloned();
        let provider = choice.as_ref().map(|c| c.provider);
        let me = choice.as_ref().map(|c| c.address.clone()).unwrap_or_default();
        let is_meeting_guest = self.original.as_ref().is_some_and(|o| o.is_meeting() && !o.is_organizer);
        let can_save = choice.is_some() && !is_meeting_guest;
        let has_guests = !self.guests.trim().is_empty();
        let imap = matches!(provider, Some(Provider::Imap(_)));
        let mut save: Option<bool> = None;

        // The commands, at the top as eM Client has them (the user's choice, 2026-12-07): Save
        // and close (or Send), the calendar, Join the meeting, the guest's answer, Delete.
        egui::Panel::top(Id::unique(("mailalm-event-tools", self.id))).frame(Frame::new().fill(t::panel()).stroke(Stroke::new(1.0, t::line())).inner_margin(Margin::symmetric(16, 10))).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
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
                // The calendar it is in.
                let color = accounts.iter().find(|a| a.id == self.account).map_or(t::muted(), |a| a.color);
                let label = choice.as_ref().map_or_else(|| tr("(a calendar that can't be changed)").to_owned(), |c| c.label.clone());
                Frame::new().fill(t::panel2()).corner_radius(10).inner_margin(Margin { left: 8, right: 10, top: 4, bottom: 4 }).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        look::dot(ui, color, 8.0);
                        ui.label(RichText::new(&label).size(12.0).color(t::muted()));
                    });
                });
                if let Some(o) = self.original.as_ref().and_then(|o| o.online.clone()).filter(|o| !o.url.is_empty())
                    && look::raised(ui, true, Some(Icon::Video), &trf!("Join {service}", service = meeting_service(&o))).on_hover_text(o.url.as_str()).clicked()
                    && let Err(e) = open_link(&o.url)
                {
                    self.error = Some(e);
                }
                if is_meeting_guest && let Some(o) = &self.original {
                    let mine = o.my_response.unwrap_or_default();
                    ui.add_space(6.0);
                    for (label, answer, icon) in [(tr("Accept"), Response::Accepted, Icon::Check), (tr("Tentative"), Response::Tentative, Icon::Help), (tr("Decline"), Response::Declined, Icon::Close)] {
                        if look::choice(ui, true, mine == answer, Lead::Icon(icon), label, 8).on_hover_text(tr("Answer, and tell the organizer")).clicked() && mine != answer {
                            action = EditorAction::Respond(self.account, Box::new(o.clone()), answer);
                        }
                    }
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

        // The scheduling assistant beside the fields when the window is wide, under them else.
        let wide = ui.available_width() >= 900.0;
        if wide {
            egui::Panel::right(Id::unique(("mailalm-event-assistant", self.id)))
                .resizable(false)
                .exact_size((ui.available_width() - 640.0).max(380.0))
                .frame(Frame::new().fill(t::panel2()).inner_margin(Margin::symmetric(24, 20)))
                .show(ui, |ui| {
                    ScrollArea::vertical().id_salt(("mailalm-event-assistant-scroll", self.id)).auto_shrink([false, false]).show(ui, |ui| {
                        self.assistant(ui, accounts);
                    });
                });
        }
        ScrollArea::vertical().id_salt(("mailalm-event-scroll", self.id)).auto_shrink([false, false]).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(24, 20)).show(ui, |ui| {
                ui.set_max_width(620.0);
                self.fields(ui, choices, accounts, provider, &me, suggest);
                if !wide {
                    ui.add_space(16.0);
                    ui.separator();
                    ui.add_space(10.0);
                    self.assistant(ui, accounts);
                }
            });
        });
        action
    }

    /// The fields, one under the other as the mockup lays them out: title, organizer account,
    /// guests, date and times, online meeting, location, reminder and calendar, repetition and
    /// how it shows, description.
    fn fields(&mut self, ui: &mut Ui, choices: &[CalendarChoice], accounts: &[AccountLook], provider: Option<Provider>, me: &str, suggest: &dyn Fn(&str) -> Vec<Person>) {
        let id = self.id;
        ui.spacing_mut().item_spacing.y = 4.0;
        let gap = 14.0;
        // A guest sees the meeting as its organizer set it: only the organizer changes it.
        let guest = self.original.as_ref().is_some_and(|o| o.is_meeting() && !o.is_organizer);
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
            ui.add_space(gap);
        }

        ui.add_enabled_ui(!guest, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            look::field_label(ui, tr("Title"));
            ui.add(TextEdit::singleline(&mut self.title).background_color(t::panel2()).margin(Margin::symmetric(12, 9)).font(fonts::semibold(16.0)).desired_width(f32::INFINITY).hint_text(tr("What is it?")));
        });
        ui.add_space(gap);
        if self.occurrence_note(ui) {
            ui.add_space(gap);
        }
        ui.add_enabled_ui(!guest, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;

            // The organizer account (a new event only: an event stays in its calendar).
            if self.original.is_none() {
                look::field_label(ui, tr("Organizer account"));
                let mut picked: Option<AccountId> = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for a in accounts.iter().filter(|a| choices.iter().any(|c| c.account == a.id)) {
                        if look::choice(ui, true, a.id == self.account, Lead::Dot(a.color), &a.name, 8).clicked() {
                            picked = Some(a.id);
                        }
                    }
                });
                if let Some(a) = picked
                    && a != self.account
                    && let Some(c) = choices.iter().find(|c| c.account == a)
                {
                    self.pick_calendar(c.account, c.calendar.clone());
                }
                ui.add_space(gap);
            }

            if !guest {
                look::field_label(ui, tr("Guests"));
                let width = ui.available_width();
                autocomplete::field(ui, Id::unique(("mailalm-event-guests", id)), &mut self.guests, width, tr("name@example.com, …"), suggest);
                ui.add_space(gap);
            }

            // Dates and times, side by side.
            let all_day = self.all_day;
            ui.columns(if all_day { 2 } else { 4 }, |cols| {
                let mut col = 0;
                let mut cell = |cols: &mut [Ui], label: &str, text: &mut String, hint: &str| {
                    if let Some(ui) = cols.get_mut(col) {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        look::field_label(ui, label);
                        ui.add(look::field(text).desired_width(f32::INFINITY).hint_text(hint.to_owned()));
                    }
                    col += 1;
                };
                cell(cols, tr("Start date"), &mut self.start_date, "2026-11-25");
                if !all_day {
                    cell(cols, tr("Start"), &mut self.start_time, "14:00");
                }
                cell(cols, tr("End date"), &mut self.end_date, "2026-11-25");
                if !all_day {
                    cell(cols, tr("End"), &mut self.end_time, "15:00");
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if look::check(ui, &mut self.all_day, tr("All day")).changed() {
                    self.check_dates();
                }
                if !self.all_day {
                    ui.add_space(12.0);
                    ui.label(RichText::new(tr("Time zone")).size(12.0).color(t::muted()));
                    ui.add(look::field(&mut self.zone).desired_width(190.0).hint_text("America/Toronto"));
                    let z = self.zone.trim();
                    if !z.is_empty() && !zones::known(z) {
                        ui.label(RichText::new(tr("unknown zone")).size(12.0).color(t::danger()));
                    }
                }
            });
        });
        ui.add_space(gap);

        look::field_label(ui, tr("Online meeting"));
        if !guest {
            self.online_choice(ui, provider);
        } else if !self.link_row(ui) {
            ui.label(RichText::new(tr("No online meeting.")).size(13.0).color(t::faint()));
        }
        ui.add_space(gap);

        ui.add_enabled_ui(!guest, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            look::field_label(ui, tr("Location"));
            ui.add(look::field(&mut self.location).desired_width(f32::INFINITY).hint_text(tr("A place, a room")));
            ui.add_space(gap);

            ui.columns(2, |cols| {
                if let [left, right] = cols {
                    left.spacing_mut().item_spacing.y = 4.0;
                    right.spacing_mut().item_spacing.y = 4.0;
                    look::field_label(left, tr("Reminder"));
                    self.reminder_choice(left, provider);
                    look::field_label(right, tr("Calendar"));
                    self.calendar_choice(right, choices);
                }
            });
            ui.add_space(gap);

            look::field_label(ui, tr("Repeat"));
            self.repeat_choice(ui);
            ui.add_space(gap);

            look::field_label(ui, tr("Show as"));
            ComboBox::from_id_salt(("mailalm-event-busy", id)).selected_text(busy_label(self.busy)).width(200.0).show_ui(ui, |ui| {
                for b in [BusyStatus::Free, BusyStatus::Tentative, BusyStatus::Busy, BusyStatus::OutOfOffice] {
                    ui.selectable_value(&mut self.busy, b, busy_label(b));
                }
            });
        });
        ui.add_space(gap);

        if self.participants(ui, me) {
            ui.add_space(gap);
        }

        look::field_label(ui, tr("Description"));
        if guest {
            // Read, selectable: the organizer's notes.
            Frame::new().fill(t::panel2()).corner_radius(6).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(160.0);
                let text = if self.description.trim().is_empty() { RichText::new(tr("No description.")).color(t::faint()) } else { RichText::new(&self.description).color(t::text()) };
                ui.add(egui::Label::new(text.size(13.0)).selectable(true).wrap());
            });
        } else {
            ui.add(TextEdit::multiline(&mut self.description).background_color(t::panel2()).margin(Margin::symmetric(10, 8)).desired_width(f32::INFINITY).desired_rows(10).hint_text(tr("Notes, plain text")));
        }
    }

    /// The occurrence a series was opened from, and how the series repeats since its first
    /// (as eM Client says it); whether there was one to say.
    fn occurrence_note(&self, ui: &mut Ui) -> bool {
        let Some(o) = &self.original else { return false };
        let Some(r) = &o.recurrence else { return false };
        let day = |at: i64| if o.all_day { at.div_euclid(86_400) } else { time::local_day(at) };
        let said = |at: i64| format!("{} {}", time::day_short(day(at)), time::date(day(at)));
        look::field_label(ui, tr("Occurrence"));
        Frame::new().fill(t::panel2()).corner_radius(6).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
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
        true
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
    /// their part (organizer, the user, optional, a room) and their answer; whether the event is
    /// a meeting.
    fn participants(&self, ui: &mut Ui, me: &str) -> bool {
        let Some(o) = self.original.as_ref().filter(|o| o.is_meeting()) else { return false };
        let mut people: Vec<&Attendee> = Vec::new();
        if let Some(org) = o.organizer.as_ref().filter(|x| !o.attendees.iter().any(|a| a.is(&x.email))) {
            people.push(org);
        }
        people.extend(o.attendees.iter());
        // The organizer first.
        let organizer = o.organizer.as_ref().map(|x| x.email.clone()).unwrap_or_default();
        people.sort_by_key(|a| !a.is(&organizer));
        look::field_label(ui, tr("Participants"));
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
        true
    }

    /// Moves a new event to another calendar.
    fn pick_calendar(&mut self, account: AccountId, calendar: String) {
        if account != self.account && matches!(self.online, Online::Meet | Online::Teams) {
            // A meeting made by one provider can't be asked of another.
            self.online = Online::None;
        }
        self.account = account;
        self.calendar = calendar;
    }

    /// The calendar: the organizer account's calendars to choose from (a new event), else the
    /// event's own.
    fn calendar_choice(&mut self, ui: &mut Ui, choices: &[CalendarChoice]) {
        let current = choices.iter().find(|c| c.account == self.account && c.calendar == self.calendar).map_or_else(|| tr("(a calendar that can't be changed)").to_owned(), |c| c.label.clone());
        if self.original.is_some() {
            ui.label(RichText::new(current).size(13.0));
            return;
        }
        let mut picked: Option<(AccountId, String)> = None;
        ComboBox::from_id_salt(("mailalm-event-calendar", self.id)).selected_text(current).width(ui.available_width()).show_ui(ui, |ui| {
            for c in choices {
                let on = c.account == self.account && c.calendar == self.calendar;
                if ui.selectable_label(on, c.label.as_str()).clicked() {
                    picked = Some((c.account, c.calendar.clone()));
                }
            }
        });
        if let Some((a, c)) = picked {
            self.pick_calendar(a, c);
        }
    }

    /// Keeps the end on or after the start when the event becomes all-day.
    fn check_dates(&mut self) {
        if let (Some(a), Some(b)) = (parse_date(&self.start_date), parse_date(&self.end_date))
            && b < a
        {
            self.end_date = self.start_date.clone();
        }
    }

    /// The online meeting, as chips: in person only, the meeting the event has, Google Meet (a
    /// Gmail organizer only), Microsoft Teams (an Outlook organizer only), another link.
    fn online_choice(&mut self, ui: &mut Ui, provider: Option<Provider>) {
        let meet = provider == Some(Provider::Gmail);
        let teams = provider == Some(Provider::Outlook);
        let mut options: Vec<(Online, String, Icon, bool)> = vec![(Online::None, tr("In person only").to_owned(), Icon::Pin, true)];
        if let Some(o) = self.original.as_ref().and_then(|o| o.online.as_ref()).filter(|o| o.provider != MeetingProvider::Link) {
            let what = match link_domain(&o.url) {
                Some(d) => trf!("Keep the meeting ({domain})", domain = d),
                None => tr("Keep the meeting being made").to_owned(),
            };
            options.push((Online::Kept, what, Icon::Video, true));
        }
        options.push((Online::Meet, "Google Meet".to_owned(), Icon::Video, meet));
        options.push((Online::Teams, "Microsoft Teams".to_owned(), Icon::Video, teams));
        options.push((Online::Link, tr("Other link").to_owned(), Icon::Link, true));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (o, label, icon, enabled) in &options {
                let r = look::choice(ui, *enabled, self.online == *o, Lead::Icon(*icon), label, 8);
                let r = match o {
                    Online::Meet => r.on_disabled_hover_text(tr("Google Meet needs a Gmail organizer.")),
                    Online::Teams => r.on_disabled_hover_text(tr("Teams needs an Outlook organizer.")),
                    _ => r,
                };
                if r.clicked() {
                    self.online = *o;
                }
            }
        });
        let note = match self.online {
            Online::Teams => tr("Microsoft makes the Teams link if this account offers it; if it doesn't, saving says so and nothing is made."),
            Online::Meet => tr("Google makes the Meet link when the event is saved."),
            Online::None => tr("No online meeting. Location only."),
            Online::Link => tr("Paste a link from any service. It is shown to guests as is."),
            Online::Kept => "",
        };
        let need = match (meet, teams) {
            (false, false) => tr(" Google Meet needs a Gmail organizer; Teams needs an Outlook organizer."),
            (true, false) => tr(" Teams needs an Outlook organizer."),
            _ => tr(" Google Meet needs a Gmail organizer."),
        };
        ui.add_space(2.0);
        ui.label(RichText::new(format!("{note}{need}").trim()).size(12.0).color(t::muted()));
        if self.online == Online::Kept {
            ui.add_space(4.0);
            self.link_row(ui);
        }
        if self.online == Online::Link {
            ui.add_space(4.0);
            ui.add(look::field(&mut self.link).desired_width(f32::INFINITY).hint_text("https://…"));
            if let Some(d) = link_domain(&self.link) {
                ui.label(RichText::new(trf!("Guests will see a link to {domain}.", domain = d)).size(12.0).color(t::faint()));
            }
        }
    }

    fn reminder_choice(&mut self, ui: &mut Ui, provider: Option<Provider>) {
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
        ComboBox::from_id_salt(("mailalm-event-reminder", self.id)).selected_text(current).width(220.0).show_ui(ui, |ui| {
            for (r, label) in &options {
                ui.selectable_value(&mut self.reminder, r.clone(), label.as_str());
            }
        });
    }

    fn repeat_choice(&mut self, ui: &mut Ui) {
        if self.original.as_ref().is_some_and(|o| o.recurrence_id.is_some()) {
            ui.label(RichText::new(tr("One occurrence of a series: changes apply to it alone.")).size(12.0).color(t::faint()));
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
        ui.horizontal(|ui| {
            ComboBox::from_id_salt(("mailalm-event-repeat", self.id)).selected_text(label(self.repeat)).show_ui(ui, |ui| {
                for r in options {
                    ui.selectable_value(&mut self.repeat, r, label(r));
                }
            });
            if matches!(self.repeat, Repeat::Every(_)) {
                ui.label(tr("every"));
                ui.add(egui::DragValue::new(&mut self.interval).range(1..=99));
                let unit = match self.repeat {
                    Repeat::Every(Freq::Daily) => tr("day(s)"),
                    Repeat::Every(Freq::Weekly) => tr("week(s)"),
                    Repeat::Every(Freq::Monthly) => tr("month(s)"),
                    _ => tr("year(s)"),
                };
                ui.label(unit);
            }
        });
        match self.repeat {
            Repeat::Kept => {
                if let Some(r) = self.original.as_ref().and_then(|o| o.recurrence.as_ref()) {
                    ui.label(RichText::new(repeat_text(r)).size(12.0).color(t::faint()));
                }
            }
            Repeat::Every(_) => {
                ui.horizontal(|ui| {
                    ui.label(tr("Ends"));
                    ComboBox::from_id_salt(("mailalm-event-repeat-end", self.id))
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
                            ui.add(egui::DragValue::new(&mut self.count).range(1..=999));
                            ui.label(tr("times"));
                        }
                        RepeatEnd::Until => {
                            ui.add(TextEdit::singleline(&mut self.until).desired_width(100.0).hint_text("2026-12-31"));
                        }
                        RepeatEnd::Never => {}
                    }
                });
            }
            Repeat::Never => {}
        }
    }

    /// The scheduling assistant: the event's day from eight hours around it, the time taken in
    /// every calendar of every account in one row (each in its account's colour), the guests
    /// (whose availability MailALM does not ask for), the time chosen; then free times nearby to
    /// pick, and what the event clashes with.
    fn assistant(&mut self, ui: &mut Ui, accounts: &[AccountLook]) {
        let Ok((start, end)) = self.times() else {
            ui.label(RichText::new(tr("Scheduling assistant")).font(fonts::semibold(16.0)).color(t::text()));
            ui.label(RichText::new(tr("Write a date and times to see your day.")).size(12.0).color(t::faint()));
            return;
        };
        let day = time::local_day(start);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(RichText::new(trf!("Scheduling assistant · {weekday} {date}", weekday = time::day_short(day), date = time::date(day))).font(fonts::semibold(16.0)).color(t::text()));
            let n = accounts.len();
            let note = if n == 1 { tr("Your row shows your account").to_owned() } else { trf!("Your row combines all {count} accounts", count = n) };
            ui.label(RichText::new(note).size(13.0).color(t::faint()));
        });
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

    /// What the event clashes with in every calendar of every account.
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

    /// Shows the event windows, and sends what they save or delete.
    pub fn event_windows(&mut self, ctx: &egui::Context, cx: &Ctx<'_>) {
        if self.editors.is_empty() {
            return;
        }
        let list = choices(&self.data, cx.ws);
        let accounts: Vec<AccountLook> = cx.ws.accounts().iter().map(|a| AccountLook { id: a.id, name: a.name.clone(), color: t::account(a.color) }).collect();
        let srcs = sources(&self.data, cx.ws);
        let book = &self.book;
        let suggest = |typed: &str| book.suggest(typed, 8);
        let generation = self.generation;
        let mut done: Vec<usize> = Vec::new();
        let mut sends: Vec<(AccountId, PimCommand, String)> = Vec::new();
        for (n, ed) in self.editors.iter_mut().enumerate() {
            match ed.show(ctx, &list, &accounts, &srcs, generation, &suggest) {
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
}
