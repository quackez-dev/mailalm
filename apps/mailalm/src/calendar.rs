//! The calendar page (PLAN.md, sections 7 and 12): day, work week, week, month and list views of
//! every account's calendars, each in its colours and each shown or hidden; the details of the
//! event clicked; and, on demand, the time taken in every calendar of every account drawn over the
//! days (A3).
//!
//! Click an event: its details. Double-click it: its window. Double-click an empty time: a new
//! event there. A link of an event shows whole in its details (its domain in its block); it opens
//! in the browser only on a click.

use std::collections::{BTreeMap, HashSet};

use egui::{Align, Align2, Atom, Button, Color32, CornerRadius, Frame, Id, Layout, Margin, Painter, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use mailalm_engine::PimCommand;
use mailalm_model::AccountId;
use mailalm_model::pim::{BusyBlock, BusyStatus, Event as CalendarEvent, Freq, MeetingProvider, OnlineMeeting, Recurrence, Response, Until, occurrences};
use mailalm_model::query::{civil_from_days, days_from_civil};

use crate::agenda::look;
use crate::agenda::{AccountPim, Ctx, Pim, calendar_color, link_domain, open_link, sources};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme as t;
use crate::time;
use crate::zones::TzRules;

/// The hours the day and week views fit in their height when they open (the user's choice,
/// 2026-12-07: 07:00 to 17:00), and the least height of an hour; the time column's width; the
/// day header's height; an all-day line's height, and the most such lines shown.
const FIRST_HOUR: f32 = 7.0;
const LAST_HOUR: f32 = 17.0;
const MIN_HOUR_H: f32 = 44.0;
const TIME_W: f32 = 56.0;
const HEAD_H: f32 = 48.0;
const ALL_DAY_H: f32 = 22.0;
const MAX_ALL_DAY: usize = 4;
/// How many days the list view shows.
const LIST_DAYS: i64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Day,
    WorkWeek,
    Week,
    Month,
    List,
}

impl Mode {
    const ALL: [Mode; 5] = [Mode::Day, Mode::WorkWeek, Mode::Week, Mode::Month, Mode::List];

    fn label(self) -> &'static str {
        match self {
            Mode::Day => tr("Day"),
            Mode::WorkWeek => tr("Work week"),
            Mode::Week => tr("Week"),
            Mode::Month => tr("Month"),
            Mode::List => tr("List"),
        }
    }
}

/// The event whose details are shown: its account, calendar, identity and occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub account: AccountId,
    pub calendar: String,
    pub uid: String,
    pub remote: String,
    pub recurrence_id: Option<i64>,
    pub start: i64,
    pub end: i64,
}

/// One occurrence shown.
#[derive(Clone, Debug)]
struct Item {
    account: AccountId,
    /// Its event, in the account's events.
    event: usize,
    start: i64,
    end: i64,
    all_day: bool,
    title: String,
    calendar: String,
    /// Not answered yet, or answered "tentative": drawn lighter.
    tentative: bool,
    /// It takes the user's time (not free, cancelled or declined): it can clash.
    takes_time: bool,
    /// Its place, shown under its title.
    location: String,
    /// The domain of its online meeting's link ("meet.google.com"), when it has one.
    online: Option<String>,
    /// It is part of a series.
    repeats: bool,
    /// It has a reminder (its own or its calendar's).
    reminder: bool,
    /// How many guests it has, and its organizer's name (when the user isn't the organizer).
    guests: usize,
    organizer: String,
}

impl Item {
    /// Its title as shown: "(no title)" in the language shown when it has none.
    fn shown_title(&self) -> &str {
        if self.title.is_empty() { tr("(no title)") } else { &self.title }
    }

    /// The local days it covers: `[first, last]`.
    fn days(&self) -> (i64, i64) {
        if self.all_day {
            let first = self.start.div_euclid(86_400);
            (first, (self.end.div_euclid(86_400) - 1).max(first))
        } else {
            (time::local_day(self.start), time::local_day(self.end.saturating_sub(1).max(self.start)))
        }
    }
}

pub struct CalendarView {
    pub mode: Mode,
    /// The local day the view shows (or starts its week or month from).
    pub day: i64,
    hidden: HashSet<(AccountId, String)>,
    hidden_rev: u64,
    /// The time taken in every calendar is drawn over the days (A3).
    pub overlay: bool,
    selected: Option<Selected>,
    confirm_delete: bool,
    /// Ranges asked of the workers already.
    asked: HashSet<(AccountId, i64, i64)>,
    items: Vec<Item>,
    items_key: Option<(u64, i64, i64, u64)>,
    busy: Vec<BusyBlock>,
    busy_key: Option<(u64, i64, i64)>,
    scrolled: bool,
    /// The month the small calendar of the folder pane shows (its first day), when the user
    /// moved it; else the month of the days shown.
    mini: Option<i64>,
    /// The calendars shown or hidden changed: the app saves them in its settings.
    pub hidden_changed: bool,
}

impl Default for CalendarView {
    fn default() -> Self {
        CalendarView {
            mini: None,
            mode: Mode::Week,
            day: time::local_day(time::now()),
            hidden: HashSet::new(),
            hidden_rev: 0,
            overlay: false,
            selected: None,
            confirm_delete: false,
            asked: HashSet::new(),
            items: Vec::new(),
            items_key: None,
            busy: Vec::new(),
            busy_key: None,
            scrolled: false,
            hidden_changed: false,
        }
    }
}

/// What the user asked for on the page, done once the page is drawn.
enum Action {
    Select(Option<Selected>),
    New { start: i64, all_day: bool },
    Edit(Selected),
    Delete(Selected),
    Respond(Selected, Response),
    Open(String),
}

fn monday(day: i64) -> i64 {
    day - time::weekday_index(day)
}

fn first_of_month(day: i64) -> i64 {
    let (y, m, _) = civil_from_days(day);
    days_from_civil(y, m, 1)
}

/// A month later or earlier (`step` months), on its first day.
fn add_months(day: i64, step: i64) -> i64 {
    let (y, m, _) = civil_from_days(day);
    let total = y * 12 + (m - 1) + step;
    days_from_civil(total.div_euclid(12), total.rem_euclid(12) + 1, 1)
}

/// A colour made see-through.
fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// How many days a month has (given any day of it).
fn days_in_month(day: i64) -> i64 {
    let first = first_of_month(day);
    add_months(first, 1) - first
}

/// A UTC offset in seconds as the calendar's header shows it: "UTC−5", "UTC+5:30", "UTC".
fn utc_label(offset: i64) -> String {
    if offset == 0 {
        return "UTC".to_owned();
    }
    let sign = if offset < 0 { '\u{2212}' } else { '+' };
    let minutes = offset.abs() / 60;
    let (h, m) = (minutes / 60, minutes % 60);
    if m == 0 { format!("UTC{sign}{h}") } else { format!("UTC{sign}{h}:{m:02}") }
}

/// How many pairs of timed events of different accounts overlap: `(account, start, end)`, those
/// that take the user's time only.
fn cross_account_conflicts(events: &[(AccountId, i64, i64)]) -> usize {
    let mut n = 0;
    for (i, a) in events.iter().enumerate() {
        for b in events.iter().skip(i + 1) {
            if a.0 != b.0 && a.1 < b.2 && b.1 < a.2 {
                n += 1;
            }
        }
    }
    n
}

/// How a rule repeats, in words.
pub fn repeat_text(r: &Recurrence) -> String {
    let n = r.interval;
    let mut out = match (n > 1, r.freq) {
        (true, Freq::Daily) => trf!("Repeats every {count} days", count = n),
        (true, Freq::Weekly) => trf!("Repeats every {count} weeks", count = n),
        (true, Freq::Monthly) => trf!("Repeats every {count} months", count = n),
        (true, Freq::Yearly) => trf!("Repeats every {count} years", count = n),
        (false, Freq::Daily) => tr("Repeats daily").to_owned(),
        (false, Freq::Weekly) => tr("Repeats weekly").to_owned(),
        (false, Freq::Monthly) => tr("Repeats monthly").to_owned(),
        (false, Freq::Yearly) => tr("Repeats yearly").to_owned(),
    };
    if !r.by_day.is_empty() {
        let days: Vec<&str> = r.by_day.iter().map(|(_, w)| w.code()).collect();
        out.push_str(&format!(" ({})", days.join(", ")));
    }
    match (r.count, r.until) {
        (Some(c), _) => trf!("{rule}, {count} times", rule = out, count = c),
        (None, Some(Until::Date(d))) => trf!("{rule}, until {date}", rule = out, date = time::date(d)),
        (None, Some(Until::At(at) | Until::Local(at))) => trf!("{rule}, until {date}", rule = out, date = time::date(at.div_euclid(86_400))),
        (None, None) => out,
    }
}

pub fn busy_label(b: BusyStatus) -> &'static str {
    match b {
        BusyStatus::Free => tr("Free"),
        BusyStatus::Tentative => tr("Tentative"),
        BusyStatus::Busy => tr("Busy"),
        BusyStatus::OutOfOffice => tr("Out of office"),
    }
}

pub fn response_label(r: Response) -> &'static str {
    match r {
        Response::NeedsAction => tr("not answered"),
        Response::Accepted => tr("accepted"),
        Response::Tentative => tr("tentative"),
        Response::Declined => tr("declined"),
    }
}

/// The colour of a guest's answer: accepted, declined, tentative, not answered.
pub fn response_color(r: Response) -> Color32 {
    match r {
        Response::Accepted => t::ok(),
        Response::Declined => t::danger(),
        Response::Tentative => t::warn(),
        Response::NeedsAction => t::faint(),
    }
}

/// The colour of time taken, by how it is taken.
pub fn busy_color(b: BusyStatus) -> Color32 {
    match b {
        BusyStatus::Free => t::faint(),
        BusyStatus::Tentative => t::warn(),
        BusyStatus::Busy => t::danger(),
        BusyStatus::OutOfOffice => t::away(),
    }
}

/// The event an occurrence or a selection names.
fn find<'a>(data: &'a BTreeMap<AccountId, AccountPim>, sel: &Selected) -> Option<(&'a AccountPim, &'a CalendarEvent)> {
    let d = data.get(&sel.account)?;
    let e = d.events.iter().find(|e| {
        if sel.remote.is_empty() { e.remote.id.is_empty() && e.uid == sel.uid && e.recurrence_id == sel.recurrence_id } else { e.remote.id == sel.remote && e.calendar == sel.calendar }
    })?;
    Some((d, e))
}

impl CalendarView {
    /// The calendars hidden, as the settings keep them.
    pub fn set_hidden(&mut self, hidden: &[(AccountId, String)]) {
        self.hidden = hidden.iter().cloned().collect();
        self.hidden_rev += 1;
    }

    /// The calendars hidden, for the settings, in a stable order.
    pub fn hidden_list(&self) -> Vec<(AccountId, String)> {
        let mut out: Vec<(AccountId, String)> = self.hidden.iter().cloned().collect();
        out.sort();
        out
    }

    /// The first local day shown and how many.
    fn days(&self) -> (i64, i64) {
        match self.mode {
            Mode::Day => (self.day, 1),
            Mode::WorkWeek => (monday(self.day), 5),
            Mode::Week => (monday(self.day), 7),
            Mode::Month => (monday(first_of_month(self.day)), 42),
            Mode::List => (self.day, LIST_DAYS),
        }
    }

    fn step(&mut self, forward: bool) {
        self.mini = None;
        let s = if forward { 1 } else { -1 };
        self.day = match self.mode {
            Mode::Day => self.day + s,
            Mode::WorkWeek | Mode::Week => self.day + 7 * s,
            Mode::Month => add_months(self.day, s),
            Mode::List => self.day + 30 * s,
        };
    }

    fn title(&self) -> String {
        let (first, n) = self.days();
        match self.mode {
            Mode::Day => {
                let (y, m, d) = civil_from_days(self.day);
                trf!("{weekday}, {month} {day}, {year}", weekday = time::day_name(self.day), month = time::month_name(m), day = d, year = y)
            }
            Mode::WorkWeek | Mode::Week => {
                let last = first + n - 1;
                let ((y1, m1, d1), (y2, m2, d2)) = (civil_from_days(first), civil_from_days(last));
                if m1 == m2 {
                    trf!("{month} {first} – {last}, {year}", month = time::month_short(m1), first = d1, last = d2, year = y2)
                } else if y1 == y2 {
                    trf!("{month1} {first} – {month2} {last}, {year}", month1 = time::month_short(m1), first = d1, month2 = time::month_short(m2), last = d2, year = y2)
                } else {
                    trf!("{month1} {first}, {year1} – {month2} {last}, {year2}", month1 = time::month_short(m1), first = d1, year1 = y1, month2 = time::month_short(m2), last = d2, year2 = y2)
                }
            }
            Mode::Month => {
                let (y, m, _) = civil_from_days(self.day);
                format!("{} {y}", time::month_name(m))
            }
            Mode::List => trf!("From {weekday} {date}", weekday = time::day_short(self.day), date = time::date(self.day)),
        }
    }

    /// Asks the workers once for the events of the days shown (those outside what they keep are
    /// read from the provider).
    fn ask(&mut self, cx: &Ctx<'_>) {
        let (first, n) = self.days();
        let (from, to) = (time::day_start(first - 7), time::day_start(first + n + 7));
        for a in cx.ws.accounts() {
            if a.provider.has_server_calendar() && self.asked.insert((a.id, first, n)) {
                cx.send(a.id, PimCommand::Range { from, to });
            }
        }
    }

    /// The occurrences of the days shown, and the time taken there, worked out again when the
    /// calendars or the days change.
    fn refresh(&mut self, data: &BTreeMap<AccountId, AccountPim>, cx: &Ctx<'_>, generation: u64) {
        let (first, n) = self.days();
        let (from, to) = (time::day_start(first), time::day_start(first + n));
        let key = (generation, first, n, self.hidden_rev);
        if self.items_key != Some(key) {
            let mut items = Vec::new();
            for a in cx.ws.accounts() {
                let Some(d) = data.get(&a.id) else { continue };
                for o in occurrences(&d.events, from - 2 * 86_400, to + 2 * 86_400, &TzRules) {
                    let Some(e) = d.events.get(o.event) else { continue };
                    if self.hidden.contains(&(a.id, e.calendar.clone())) {
                        continue;
                    }
                    let cal = d.calendar(&e.calendar);
                    let organizer = match &e.organizer {
                        Some(o) if !e.is_organizer => if o.name.is_empty() { o.email.clone() } else { o.name.clone() },
                        _ => String::new(),
                    };
                    let item = Item {
                        account: a.id,
                        event: o.event,
                        start: o.start,
                        end: o.end,
                        all_day: e.all_day,
                        title: e.title.clone(),
                        calendar: e.calendar.clone(),
                        tentative: matches!(e.my_response, Some(Response::NeedsAction | Response::Tentative)) || e.busy == BusyStatus::Tentative,
                        takes_time: e.takes_time(),
                        location: e.location.clone(),
                        online: e.online.as_ref().and_then(|m| link_domain(&m.url)),
                        repeats: e.recurrence.is_some() || e.recurrence_id.is_some() || e.series.is_some(),
                        reminder: !e.reminders.is_empty() || (e.default_reminders && cal.is_some_and(|c| !c.default_reminders.is_empty())),
                        guests: e.attendees.len(),
                        organizer,
                    };
                    let (a_day, b_day) = item.days();
                    if a_day < first + n && b_day >= first {
                        items.push(item);
                    }
                }
            }
            items.sort_by_key(|i| (!i.all_day, i.start, i.end));
            self.items = items;
            self.items_key = Some(key);
        }
        if self.overlay && self.busy_key != Some((generation, from, to)) {
            self.busy = mailalm_engine::agenda::busy(&sources(data, cx.ws), from, to, &TzRules);
            self.busy_key = Some((generation, from, to));
        }
    }

    fn selection(&self, it: &Item, data: &BTreeMap<AccountId, AccountPim>) -> Option<Selected> {
        let e = data.get(&it.account)?.events.get(it.event)?;
        Some(Selected { account: it.account, calendar: e.calendar.clone(), uid: e.uid.clone(), remote: e.remote.id.clone(), recurrence_id: e.recurrence_id, start: it.start, end: it.end })
    }

    fn is_selected(&self, it: &Item, data: &BTreeMap<AccountId, AccountPim>) -> bool {
        self.selected.as_ref().is_some_and(|s| self.selection(it, data).is_some_and(|x| x == *s))
    }

    fn color(&self, it: &Item, data: &BTreeMap<AccountId, AccountPim>, cx: &Ctx<'_>) -> (Color32, Color32) {
        let cal = data.get(&it.account).and_then(|d| d.calendar(&it.calendar));
        (cx.color(it.account), calendar_color(cx, it.account, cal))
    }

    /// How many pairs of timed events of different accounts overlap in the days shown.
    fn conflicts(&self) -> usize {
        let timed: Vec<(AccountId, i64, i64)> = self.items.iter().filter(|i| !i.all_day && i.takes_time).map(|i| (i.account, i.start, i.end)).collect();
        cross_account_conflicts(&timed)
    }
}

/// An event's block, as the mockup draws it (the user's choice, 2026-12-07): filled with its
/// calendar's colour mixed into the panel, a bar of its account's colour on the left; its title
/// (600) with its hours on the right, then a line of icons (series, reminder, online meeting,
/// guests) and its place or its meeting's domain, then who organizes it and how many guests,
/// as its height allows. Outlined when selected. Not answered yet (or tentative): a dashed
/// outline of its calendar's colour on the panel, its title muted.
fn chip(p: &Painter, rect: Rect, colors: (Color32, Color32), it: &Item, selected: bool) {
    let p = p.with_clip_rect(rect.intersect(p.clip_rect()));
    let (account, calendar) = colors;
    if it.tentative {
        look::dashed_rect(&p, rect, calendar, 1.5);
    } else {
        p.rect_filled(rect, 6.0, look::mix(calendar, t::panel(), 0.34));
    }
    p.rect_filled(Rect::from_min_size(rect.min, vec2(4.0, rect.height())), CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, account);
    if selected {
        p.rect_stroke(rect, 6.0, Stroke::new(2.0, t::accent_text()), StrokeKind::Inside);
    }
    let (left, right) = (rect.left() + 10.0, rect.right() - 6.0);
    let width = (right - left).max(1.0);
    let title_color = if it.tentative { t::muted() } else { t::text() };
    let line1 = rect.top() + 4.0;
    // The hours on the right of the title when there is room, else on the line under it.
    let hours = if it.all_day { String::new() } else { format!("{} – {}", time::clock(it.start), time::clock(it.end)) };
    let hours_w = if hours.is_empty() { 0.0 } else { p.layout_no_wrap(hours.clone(), fonts::regular(11.0), t::muted()).size().x };
    let hours_beside = !hours.is_empty() && width >= hours_w + 70.0;
    let title_w = if hours_beside { width - hours_w - 8.0 } else { width };
    look::text_cut(&p, pos2(left, line1), Align2::LEFT_TOP, it.shown_title(), fonts::semibold(12.0), title_color, title_w);
    if hours_beside {
        p.text(pos2(right, line1 + 1.0), Align2::RIGHT_TOP, &hours, fonts::regular(11.0), t::muted());
    }
    let mut y = line1 + 17.0;
    if rect.bottom() - y < 13.0 {
        return;
    }
    // The line of icons, then the place (or the meeting's domain); the hours lead when they
    // didn't fit beside the title.
    let mut x = left;
    if !hours_beside && !hours.is_empty() {
        let r = p.text(pos2(x, y), Align2::LEFT_TOP, &hours, fonts::regular(11.0), t::muted());
        x = r.right() + 6.0;
    }
    let icons_shown = [(it.repeats, Icon::Repeat), (it.reminder, Icon::Bell), (it.online.is_some(), Icon::Video), (it.guests > 0, Icon::Users)];
    for (_, icon) in icons_shown.iter().filter(|(on, _)| *on) {
        if x + 12.0 > right {
            break;
        }
        icons::paint(&p, Rect::from_min_size(pos2(x, y + 1.0), Vec2::splat(12.0)), *icon, t::muted());
        x += 16.0;
    }
    let place = if !it.location.is_empty() { it.location.clone() } else { it.online.clone().unwrap_or_default() };
    if !place.is_empty() && right - x > 20.0 {
        look::text_cut(&p, pos2(x + 2.0, y), Align2::LEFT_TOP, &place, fonts::regular(11.0), t::muted(), right - x - 2.0);
    }
    y += 16.0;
    if rect.bottom() - y < 13.0 {
        return;
    }
    let who = match (it.organizer.is_empty(), it.guests) {
        (_, 0) if it.organizer.is_empty() => return,
        (true, n) => trf!("{count} guests", count = n),
        (false, 0) => trf!("Organizer: {organizer}", organizer = it.organizer),
        (false, n) => format!("{} · {}", trf!("Organizer: {organizer}", organizer = it.organizer), trf!("{count} guests", count = n)),
    };
    look::text_cut(&p, pos2(left, y), Align2::LEFT_TOP, &who, fonts::regular(11.0), t::muted(), width);
}

/// The colour the availability of every calendar is striped in, by how the time is taken.
fn overlay_color(b: BusyStatus) -> Color32 {
    match b {
        BusyStatus::Busy | BusyStatus::Free => t::muted(),
        other => busy_color(other),
    }
}

/// The view buttons, side by side in one outlined group (Day, Work week, Week, Month, List).
fn view_group(ui: &mut Ui, view: &mut CalendarView) {
    Frame::new().stroke(Stroke::new(1.0, t::line())).corner_radius(8).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.horizontal(|ui| {
            let last = Mode::ALL.len() - 1;
            for (i, m) in Mode::ALL.into_iter().enumerate() {
                let on = view.mode == m;
                let (l, r) = (if i == 0 { 7 } else { 0 }, if i == last { 7 } else { 0 });
                let radius = CornerRadius { nw: l, sw: l, ne: r, se: r };
                let text = RichText::new(m.label()).font(if on { fonts::semibold(13.0) } else { fonts::regular(13.0) }).color(if on { t::accent_text() } else { t::text() });
                let b = if on { Button::new(text).fill(t::folder_sel()) } else { Button::new(text).frame_when_inactive(false) };
                if look::add(ui, true, vec2(10.0, 5.0), b.corner_radius(radius)).clicked() {
                    view.mode = m;
                }
            }
        });
    });
}

/// The striped square of the availability button.
fn busy_swatch() -> Atom<'static> {
    Atom::paint(Vec2::splat(14.0), |ui, args| {
        let p = ui.painter().with_clip_rect(args.rect);
        look::hatch(&p, args.rect, t::muted(), 5.0, 2.0);
    })
}

impl Pim {
    /// The calendar's commands, in the command bar: new event or meeting, today, previous, next,
    /// the period shown, the views, and the availability of every calendar.
    pub fn calendar_commands(&mut self, ui: &mut Ui, cx: &Ctx<'_>) {
        ui.spacing_mut().item_spacing.x = 4.0;
        let mut new: Option<bool> = None;
        if look::primary(ui, true, Some(Icon::Plus), tr("New event")).clicked() {
            new = Some(false);
        }
        self.sync_button(ui);
        if look::flat(ui, true, Some(Icon::Video), tr("New meeting")).clicked() {
            new = Some(true);
        }
        look::separator(ui);
        let v = &mut self.calendar;
        if look::outline(ui, true, None, tr("Today")).clicked() {
            v.day = time::local_day(time::now());
            v.mini = None;
        }
        if look::icon_button(ui, Icon::ChevronLeft, 30.0, 16.0, tr("Previous")).clicked() {
            v.step(false);
        }
        if look::icon_button(ui, Icon::ChevronRight, 30.0, 16.0, tr("Next")).clicked() {
            v.step(true);
        }
        look::separator(ui);
        view_group(ui, v);
        ui.add_space(4.0);
        let on = v.overlay;
        let text = RichText::new(tr("Availability: all accounts")).font(fonts::regular(13.0)).color(if on { t::accent_text() } else { t::text() });
        let b = Button::new((busy_swatch(), text)).corner_radius(8).stroke(Stroke::new(1.0, if on { t::accent() } else { t::line() }));
        let b = if on { b.fill(t::folder_sel()) } else { b.frame_when_inactive(false) };
        if look::add(ui, true, vec2(10.0, 5.0), b).on_hover_text(tr("Draws the time taken in every calendar of every account, hidden ones too, beside each day.")).clicked() {
            v.overlay = !v.overlay;
        }
        let due = self.reminders.due.len();
        if due > 0 && !self.reminders.open && look::flat(ui, true, Some(Icon::Bell), &trf!("Reminders ({count})", count = due)).clicked() {
            self.show_reminders();
        }
        if let Some(meeting) = new {
            let start = next_half_hour(time::now());
            self.new_event(cx, None, start, false, meeting);
        }
    }

    /// The calendars of every account, in the folder pane: each shown or hidden.
    pub fn calendar_sidebar(&mut self, ui: &mut Ui, cx: &Ctx<'_>) {
        ui.add_space(6.0);
        mini_month(ui, &mut self.calendar);
        ui.add_space(6.0);
        for a in cx.ws.accounts() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                look::dot(ui, t::account(a.color), 8.0);
                ui.label(look::caps(&a.name));
            });
            let calendars = self.data.get(&a.id).map(|d| d.calendars.clone()).unwrap_or_default();
            if calendars.is_empty() {
                ui.label(RichText::new(tr("   Waiting for the calendar…")).size(12.0).color(t::faint()));
            }
            for c in calendars {
                let key = (a.id, c.id.clone());
                let mut shown = !self.calendar.hidden.contains(&key);
                let color = calendar_color(cx, a.id, Some(&c));
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    let changed = look::check(ui, &mut shown, c.name.as_str()).changed();
                    // A calendar of its own colour (Google's) shows it.
                    if color != t::account(a.color) {
                        look::dot(ui, color, 7.0);
                    }
                    if changed {
                        if shown {
                            self.calendar.hidden.remove(&key);
                        } else {
                            self.calendar.hidden.insert(key.clone());
                        }
                        self.calendar.hidden_rev += 1;
                        self.calendar.hidden_changed = true;
                    }
                });
            }
        }
        ui.add_space(14.0);
        ui.label(RichText::new(tr("IMAP accounts keep their calendar on this computer; invitations are sent and answered by mail.")).size(11.0).color(t::faint()));
    }

    /// The calendar page: the period shown and its clashes, the view chosen, and the details of
    /// the event selected.
    pub fn calendar_page(&mut self, ui: &mut Ui, cx: &Ctx<'_>) {
        self.calendar.ask(cx);
        self.calendar.refresh(&self.data, cx, self.generation);
        let mut actions: Vec<Action> = Vec::new();
        egui::CentralPanel::default().frame(Frame::new().fill(t::panel()).inner_margin(Margin { left: 18, right: 18, top: 12, bottom: 12 })).show(ui, |ui| {
            if let Some(sel) = self.calendar.selected.clone() {
                egui::Panel::right("mailalm-calendar-details")
                    .resizable(true)
                    .default_size(320.0)
                    .size_range(240.0..=520.0)
                    .frame(Frame::new().fill(t::panel2()).inner_margin(Margin::symmetric(16, 14)))
                    .show(ui, |ui| details(ui, &self.data, cx, &sel, &mut self.calendar.confirm_delete, &mut actions));
            }
            page_header(ui, &self.calendar);
            ui.add_space(8.0);
            let (first, n) = self.calendar.days();
            match self.calendar.mode {
                Mode::Day | Mode::WorkWeek | Mode::Week => grid(ui, &mut self.calendar, &self.data, cx, first, n, &mut actions),
                Mode::Month => month(ui, &mut self.calendar, &self.data, cx, first, &mut actions),
                Mode::List => list(ui, &self.calendar, &self.data, cx, &mut actions),
            }
        });
        for a in actions {
            self.act(a, cx);
        }
    }

    fn act(&mut self, a: Action, cx: &Ctx<'_>) {
        match a {
            Action::Select(s) => {
                self.calendar.selected = s;
                self.calendar.confirm_delete = false;
            }
            Action::New { start, all_day } => self.new_event(cx, None, start, all_day, false),
            Action::Edit(sel) => {
                if let Some((_, e)) = find(&self.data, &sel) {
                    let e = e.clone();
                    // The occurrence clicked, not the series' first (the user's report,
                    // 2026-12-07).
                    self.edit_event(cx, sel.account, &e, Some((sel.start, sel.end)));
                }
            }
            Action::Delete(sel) => {
                let Some((_, e)) = find(&self.data, &sel) else { return };
                let notify = e.is_organizer && e.is_meeting();
                if cx.send(sel.account, PimCommand::DeleteEvent { event: Box::new(e.clone()), notify }) {
                    self.say(if notify { tr("The event was deleted; its guests are told.") } else { tr("The event was deleted.") });
                }
                self.calendar.selected = None;
                self.calendar.confirm_delete = false;
            }
            Action::Respond(sel, answer) => {
                let Some((_, e)) = find(&self.data, &sel) else { return };
                let event = Box::new(e.clone());
                if cx.send(sel.account, PimCommand::Respond { event, answer, send: true, comment: String::new(), proposal: None }) {
                    self.say(trf!("Your answer ({response}) is being sent to the organizer.", response = response_label(answer)));
                }
            }
            Action::Open(url) => {
                if let Err(e) = open_link(&url) {
                    self.warn(e);
                }
            }
        }
    }
}

/// The page's heading: the period shown (20, bold), the time zone, and how many events of
/// different accounts clash in it.
fn page_header(ui: &mut Ui, view: &CalendarView) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.label(RichText::new(view.title()).font(fonts::bold(20.0)).color(t::text()));
        ui.label(RichText::new(format!("{} ({})", time::zone_name(), utc_label(time::offset(time::now())))).size(13.0).color(t::faint()));
        let clashes = if matches!(view.mode, Mode::List) { 0 } else { view.conflicts() };
        if clashes > 0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = if clashes == 1 { tr("1 conflict between accounts").to_owned() } else { trf!("{count} conflicts between accounts", count = clashes) };
                look::pill(ui, Some(Icon::Alert), &text, t::warn(), t::warn_bg()).on_hover_text(tr("Events of different accounts at the same time, in the days shown."));
            });
        }
    });
}

/// The small calendar of the folder pane: a month (moved with its arrows), today in the accent,
/// the days shown in the selection colour; a click shows that day.
fn mini_month(ui: &mut Ui, view: &mut CalendarView) {
    let month_first = view.mini.unwrap_or_else(|| first_of_month(view.day));
    let (y, m, _) = civil_from_days(month_first);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{} {y}", time::month_name(m))).font(fonts::semibold(13.0)).color(t::text()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if look::icon_button(ui, Icon::ChevronRight, 24.0, 13.0, tr("Next month")).clicked() {
                view.mini = Some(add_months(month_first, 1));
            }
            if look::icon_button(ui, Icon::ChevronLeft, 24.0, 13.0, tr("Previous month")).clicked() {
                view.mini = Some(add_months(month_first, -1));
            }
        });
    });
    ui.add_space(4.0);
    let start = monday(month_first);
    let weeks = (month_first - start + days_in_month(month_first) + 6) / 7;
    let width = ui.available_width();
    let gap = 2.0;
    let cell_w = ((width - 6.0 * gap) / 7.0).max(14.0);
    let (head_h, row_h) = (16.0, 22.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, head_h + weeks as f32 * (row_h + gap)), Sense::hover());
    let today = time::local_day(time::now());
    let (shown_first, shown_n) = view.days();
    let in_view = |d: i64| !matches!(view.mode, Mode::Month | Mode::List) && d >= shown_first && d < shown_first + shown_n;
    let mut picked: Option<i64> = None;
    for i in 0..7 {
        let x = rect.left() + i as f32 * (cell_w + gap) + cell_w / 2.0;
        let letter: String = time::day_short(start + i).chars().take(1).collect::<String>().to_uppercase();
        ui.painter().text(pos2(x, rect.top() + head_h / 2.0), Align2::CENTER_CENTER, letter, fonts::regular(11.0), t::faint());
    }
    for w in 0..weeks {
        for i in 0..7 {
            let d = start + w * 7 + i;
            let cell = Rect::from_min_size(pos2(rect.left() + i as f32 * (cell_w + gap), rect.top() + head_h + w as f32 * (row_h + gap)), vec2(cell_w, row_h));
            let response = ui.interact(cell, Id::unique(("mailalm-mini-month", d)), Sense::click());
            let (_, dm, dd) = civil_from_days(d);
            let (bg, fg, strong) = if d == today {
                (t::accent(), t::on_accent(), true)
            } else if in_view(d) {
                (t::folder_sel(), t::text(), true)
            } else if response.hovered() {
                (t::raised(), if dm == m { t::text() } else { t::faint() }, false)
            } else {
                (Color32::TRANSPARENT, if dm == m { t::text() } else { t::faint() }, false)
            };
            let p = ui.painter();
            p.rect_filled(cell, 4.0, bg);
            p.text(cell.center(), Align2::CENTER_CENTER, dd.to_string(), if strong { fonts::semibold(11.0) } else { fonts::regular(11.0) }, fg);
            if response.clicked() {
                picked = Some(d);
            }
        }
    }
    if let Some(d) = picked {
        view.day = d;
        view.mini = None;
    }
}

/// The next half hour from now, for a new event.
pub fn next_half_hour(now: i64) -> i64 {
    let local = time::local(now);
    let rounded = (local.div_euclid(1800) + 1) * 1800;
    time::utc_of_local(rounded)
}

/// The day, work week and week views: a header of days, a band of all-day events, then the hours.
fn grid(ui: &mut Ui, view: &mut CalendarView, data: &BTreeMap<AccountId, AccountPim>, cx: &Ctx<'_>, first: i64, n: i64, actions: &mut Vec<Action>) {
    let width = ui.available_width();
    let cols = n.max(1) as f32;
    let col_w = ((width - TIME_W) / cols).max(30.0);
    let today = time::local_day(time::now());
    let mut goto_day: Option<i64> = None;

    // The days: the weekday in capitals (11, faint), the day's number (18, 600); today's in an
    // accent circle. Each column has a line on its left; a line under the header.
    let (head, _) = ui.allocate_exact_size(vec2(width, HEAD_H), Sense::hover());
    ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, t::line()));
    for i in 0..n {
        let d = first + i;
        let x = head.left() + TIME_W + i as f32 * col_w;
        let (_, _, dd) = civil_from_days(d);
        let r = Rect::from_min_size(pos2(x, head.top()), vec2(col_w, HEAD_H));
        let response = ui.interact(r, Id::unique(("mailalm-calendar-head", d)), Sense::click()).on_hover_text(tr("Show this day"));
        let p = ui.painter();
        if response.hovered() {
            p.rect_filled(r.shrink2(vec2(1.0, 0.0)), 0.0, t::panel2());
        }
        p.vline(x + 0.5, head.y_range(), Stroke::new(1.0, t::line()));
        let is_today = d == today;
        p.text(pos2(x + 9.0, head.top() + 13.0), Align2::LEFT_CENTER, time::day_short(d).to_uppercase(), fonts::regular(11.0), if is_today { t::accent_text() } else { t::faint() });
        let number = pos2(x + 9.0 + 13.0, head.top() + 32.0);
        if is_today {
            p.circle_filled(number, 13.0, t::accent());
        }
        p.text(number, Align2::CENTER_CENTER, dd.to_string(), fonts::semibold(18.0), if is_today { t::on_accent() } else { t::text() });
        if response.clicked() {
            goto_day = Some(d);
        }
    }

    // All-day events, a few lines per day.
    let per_day: Vec<Vec<usize>> = (0..n)
        .map(|i| {
            let d = first + i;
            view.items.iter().enumerate().filter(|(_, it)| it.all_day && it.days().0 <= d && d <= it.days().1).map(|(k, _)| k).take(MAX_ALL_DAY).collect()
        })
        .collect();
    let rows = per_day.iter().map(Vec::len).max().unwrap_or(0);
    if rows > 0 {
        let (band, _) = ui.allocate_exact_size(vec2(width, rows as f32 * ALL_DAY_H + 4.0), Sense::hover());
        ui.painter().text(pos2(band.left() + TIME_W - 8.0, band.top() + 12.0), Align2::RIGHT_CENTER, tr("all day"), fonts::regular(11.0), t::faint());
        ui.painter().hline(band.x_range(), band.bottom() - 0.5, Stroke::new(1.0, t::line()));
        for (i, list) in per_day.iter().enumerate() {
            for (row, k) in list.iter().enumerate() {
                let Some(it) = view.items.get(*k) else { continue };
                let rect = Rect::from_min_size(pos2(band.left() + TIME_W + i as f32 * col_w + 1.0, band.top() + 2.0 + row as f32 * ALL_DAY_H), vec2(col_w - 2.0, ALL_DAY_H - 2.0));
                let response = ui.interact(rect, Id::unique(("mailalm-calendar-allday", it.account.0, it.event, it.start, i)), Sense::click());
                chip(ui.painter(), rect, view.color(it, data, cx), it, view.is_selected(it, data));
                item_clicks(&response, view, it, data, actions);
            }
        }
    }

    // The hours: 07:00 to 17:00 fill the height the view has (the user's choice), the others
    // a scroll away.
    let hour_h = (ui.available_height() / (LAST_HOUR - FIRST_HOUR)).max(MIN_HOUR_H).floor();
    let mut area = ScrollArea::vertical().id_salt("mailalm-calendar-grid").auto_shrink([false, false]);
    if !view.scrolled {
        area = area.vertical_scroll_offset(FIRST_HOUR * hour_h);
        view.scrolled = true;
    }
    area.show(ui, |ui| {
        let (rect, bg) = ui.allocate_exact_size(vec2(width, 24.0 * hour_h), Sense::click());
        let p = ui.painter_at(rect);
        // A line every hour, its time beside it (11, faint), a line on each column's left.
        for h in 0..24 {
            let y = rect.top() + h as f32 * hour_h;
            p.hline(rect.left() + TIME_W..=rect.right(), y + 0.5, Stroke::new(1.0, t::line()));
            let (at, anchor) = if h == 0 { (y + 2.0, Align2::RIGHT_TOP) } else { (y, Align2::RIGHT_CENTER) };
            p.text(pos2(rect.left() + TIME_W - 8.0, at), anchor, format!("{h:02}:00"), fonts::regular(11.0), t::faint());
        }
        for i in 0..n {
            let x = rect.left() + TIME_W + i as f32 * col_w;
            p.vline(x + 0.5, rect.y_range(), Stroke::new(1.0, t::line()));
        }
        let now = time::now();
        // y of an instant in a day's column.
        let y_of = |d: i64, at: i64| rect.top() + ((time::local(at) - d * 86_400) as f32 / 3600.0).clamp(0.0, 24.0) * hour_h;
        for i in 0..n {
            let d = first + i;
            let x = rect.left() + TIME_W + i as f32 * col_w;
            // The time taken in every calendar, striped on the day's left edge (A3).
            if view.overlay {
                let (ds, de) = (time::day_start(d), time::day_start(d + 1));
                for (k, b) in view.busy.iter().enumerate().filter(|(_, b)| b.start < de && b.end > ds) {
                    let (y0, y1) = (y_of(d, b.start.max(ds)), y_of(d, b.end.min(de)));
                    let strip = Rect::from_min_max(pos2(x + 1.0, y0), pos2(x + 6.0, y1.max(y0 + 2.0)));
                    look::hatch(&p, strip, alpha(overlay_color(b.status), 180), 5.0, 2.0);
                    ui.interact(strip, Id::unique(("mailalm-calendar-busy", d, k)), Sense::hover()).on_hover_text(trf!("{status} in one of your calendars", status = busy_label(b.status)));
                }
            }
        }
        if bg.clicked() {
            actions.push(Action::Select(None));
        }
        if bg.double_clicked()
            && let Some(pos) = bg.interact_pointer_pos()
        {
            let col = ((pos.x - rect.left() - TIME_W) / col_w).floor();
            if col >= 0.0 && col < cols {
                let d = first + col as i64;
                let half_hours = ((pos.y - rect.top()) / (hour_h / 2.0)).floor().clamp(0.0, 47.0) as i64;
                actions.push(Action::New { start: time::utc_of_local(d * 86_400 + half_hours * 1800), all_day: false });
            }
        }
        // Timed events, side by side where they overlap.
        for i in 0..n {
            let d = first + i;
            let x = rect.left() + TIME_W + i as f32 * col_w;
            let (ds, de) = (time::day_start(d), time::day_start(d + 1));
            let mut segs: Vec<(usize, f32, f32)> = view
                .items
                .iter()
                .enumerate()
                .filter(|(_, it)| !it.all_day && it.start < de && it.end.max(it.start + 1) > ds)
                .map(|(k, it)| {
                    let y0 = y_of(d, it.start.max(ds));
                    (k, y0, y_of(d, it.end.min(de)).max(y0 + 22.0))
                })
                .collect();
            segs.sort_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)));
            let lanes = lanes(&segs);
            // The mockup's blocks: 8 px from the column's left (the availability stripe), 4 from
            // its right, 3 between side-by-side ones.
            let (left, right, between) = (8.0, 4.0, 3.0);
            for (n_seg, (k, y0, y1)) in segs.iter().enumerate() {
                let Some(it) = view.items.get(*k) else { continue };
                let (lane, count) = lanes.get(n_seg).copied().unwrap_or((0, 1));
                let count = count.max(1) as f32;
                let w = ((col_w - left - right - between * (count - 1.0)) / count).max(6.0);
                let x0 = x + left + lane as f32 * (w + between);
                let r = Rect::from_min_max(pos2(x0, *y0 + 1.0), pos2(x0 + w, *y1 - 2.0));
                let response = ui.interact(r, Id::unique(("mailalm-calendar-item", it.account.0, it.event, it.start, d)), Sense::click());
                let span = format!("{} – {}", time::clock(it.start), time::clock(it.end));
                let place = if !it.location.is_empty() { it.location.clone() } else { it.online.clone().unwrap_or_default() };
                let sub = if place.is_empty() { span.clone() } else { format!("{span} · {place}") };
                chip(&p, r, view.color(it, data, cx), it, view.is_selected(it, data));
                let response = response.on_hover_text(format!("{}\n{}", it.shown_title(), sub));
                item_clicks(&response, view, it, data, actions);
            }
            // Now, across today's column: a line and a dot.
            if d == today {
                let y = y_of(d, now);
                p.hline(x..=x + col_w, y, Stroke::new(2.0, t::danger()));
                p.circle_filled(pos2(x + 1.0, y), 4.0, t::danger());
            }
        }
    });
    if let Some(d) = goto_day {
        view.mode = Mode::Day;
        view.day = d;
    }
}

/// Each block's lane and the number of lanes of the overlapping group it is in, for blocks sorted
/// by their top.
fn lanes(segs: &[(usize, f32, f32)]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(segs.len());
    let mut ends: Vec<f32> = Vec::new();
    let mut group_start = 0;
    let mut group_end = f32::MIN;
    for (k, (_, y0, y1)) in segs.iter().enumerate() {
        if *y0 >= group_end {
            let count = ends.len().max(1);
            for o in out.iter_mut().skip(group_start) {
                o.1 = count;
            }
            ends.clear();
            group_start = k;
            group_end = *y1;
        } else {
            group_end = group_end.max(*y1);
        }
        let lane = match ends.iter().position(|e| *e <= *y0) {
            Some(l) => {
                if let Some(e) = ends.get_mut(l) {
                    *e = *y1;
                }
                l
            }
            None => {
                ends.push(*y1);
                ends.len() - 1
            }
        };
        out.push((lane, 1));
    }
    let count = ends.len().max(1);
    for o in out.iter_mut().skip(group_start) {
        o.1 = count;
    }
    out
}

/// A click selects an event; a double click opens its window.
fn item_clicks(response: &egui::Response, view: &CalendarView, it: &Item, data: &BTreeMap<AccountId, AccountPim>, actions: &mut Vec<Action>) {
    if response.double_clicked() {
        if let Some(s) = view.selection(it, data) {
            actions.push(Action::Edit(s));
        }
    } else if response.clicked() {
        actions.push(Action::Select(view.selection(it, data)));
    }
}

/// The month view: six weeks, each day with the events it has.
fn month(ui: &mut Ui, view: &mut CalendarView, data: &BTreeMap<AccountId, AccountPim>, cx: &Ctx<'_>, first: i64, actions: &mut Vec<Action>) {
    let width = ui.available_width();
    let col_w = width / 7.0;
    let (_, this_month, _) = civil_from_days(view.day);
    let today = time::local_day(time::now());
    let (head, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
    for i in 0..7 {
        ui.painter().text(pos2(head.left() + i as f32 * col_w + 8.0, head.center().y), Align2::LEFT_CENTER, time::day_short(first + i).to_uppercase(), fonts::regular(11.0), t::faint());
    }
    let height = ui.available_height().max(6.0 * 72.0);
    let row_h = height / 6.0;
    let (rect, bg) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let p = ui.painter_at(rect);
    let lines = ((row_h - 24.0) / 16.0).floor().max(1.0) as usize;
    let mut goto_day: Option<i64> = None;
    for w in 0..6 {
        for i in 0..7 {
            let d = first + w * 7 + i;
            let cell = Rect::from_min_size(pos2(rect.left() + i as f32 * col_w, rect.top() + w as f32 * row_h), vec2(col_w, row_h));
            let (_, m, dd) = civil_from_days(d);
            if m != this_month {
                p.rect_filled(cell, 0.0, t::panel2());
            }
            p.rect_stroke(cell, 0.0, Stroke::new(1.0, t::line()), StrokeKind::Inside);
            let num_color = if d == today { t::on_accent() } else if m == this_month { t::text() } else { t::faint() };
            let center = pos2(cell.left() + 15.0, cell.top() + 12.0);
            if d == today {
                p.circle_filled(center, 10.0, t::accent());
            }
            let num = p.text(center, Align2::CENTER_CENTER, dd.to_string(), fonts::semibold(12.0), num_color);
            if ui.interact(num.expand(3.0), Id::unique(("mailalm-calendar-month-day", d)), Sense::click()).on_hover_text(tr("Show this day")).clicked() {
                goto_day = Some(d);
            }
            let here: Vec<usize> = view.items.iter().enumerate().filter(|(_, it)| it.days().0 <= d && d <= it.days().1).map(|(k, _)| k).collect();
            for (row, k) in here.iter().take(lines).enumerate() {
                let Some(it) = view.items.get(*k) else { continue };
                let line = Rect::from_min_size(pos2(cell.left() + 3.0, cell.top() + 24.0 + row as f32 * 16.0), vec2(col_w - 6.0, 15.0));
                let response = ui.interact(line, Id::unique(("mailalm-calendar-month-item", it.account.0, it.event, it.start, d)), Sense::click());
                let colors = view.color(it, data, cx);
                let lp = p.with_clip_rect(line);
                // Selected: the selection's blue, its own inks on it.
                let selected = view.is_selected(it, data);
                if selected {
                    lp.rect_filled(line, 4.0, t::sel());
                } else if response.hovered() {
                    lp.rect_filled(line, 4.0, t::raised());
                }
                lp.circle_filled(pos2(line.left() + 5.0, line.center().y), 3.5, colors.1);
                let label = if it.all_day { it.shown_title().to_owned() } else { format!("{} {}", time::clock(it.start), it.shown_title()) };
                let ink = match (selected, it.tentative) {
                    (true, true) => t::sel_muted(),
                    (true, false) => t::sel_text(),
                    (false, true) => t::muted(),
                    (false, false) => t::text(),
                };
                look::text_cut(&lp, pos2(line.left() + 12.0, line.center().y), Align2::LEFT_CENTER, &label, fonts::regular(11.5), ink, line.width() - 14.0);
                item_clicks(&response, view, it, data, actions);
            }
            if here.len() > lines {
                let more = p.text(pos2(cell.left() + 8.0, cell.bottom() - 9.0), Align2::LEFT_CENTER, trf!("+{count} more", count = here.len() - lines), fonts::medium(11.0), t::accent_text());
                if ui.interact(more.expand(2.0), Id::unique(("mailalm-calendar-month-more", d)), Sense::click()).clicked() {
                    goto_day = Some(d);
                }
            }
        }
    }
    if bg.clicked() {
        actions.push(Action::Select(None));
    }
    if bg.double_clicked()
        && let Some(pos) = bg.interact_pointer_pos()
    {
        let (i, w) = (((pos.x - rect.left()) / col_w).floor().clamp(0.0, 6.0) as i64, ((pos.y - rect.top()) / row_h).floor().clamp(0.0, 5.0) as i64);
        actions.push(Action::New { start: time::utc_of_local((first + w * 7 + i) * 86_400 + 9 * 3600), all_day: false });
    }
    if let Some(d) = goto_day {
        view.mode = Mode::Day;
        view.day = d;
    }
}

/// The list view: the coming days' events, day by day.
fn list(ui: &mut Ui, view: &CalendarView, data: &BTreeMap<AccountId, AccountPim>, cx: &Ctx<'_>, actions: &mut Vec<Action>) {
    ScrollArea::vertical().id_salt("mailalm-calendar-list").auto_shrink([false, false]).show(ui, |ui| {
        let (first, n) = view.days();
        let mut any = false;
        for d in first..first + n {
            let here: Vec<&Item> = view.items.iter().filter(|it| it.days().0 <= d && d <= it.days().1).collect();
            if here.is_empty() {
                continue;
            }
            any = true;
            ui.add_space(10.0);
            ui.label(RichText::new(format!("{} {}", time::day_name(d), time::date(d))).font(fonts::semibold(13.0)).color(t::accent_text()));
            ui.add_space(2.0);
            for it in here {
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                let p = ui.painter_at(rect);
                // Selected: the selection's blue, its own inks on it.
                let selected = view.is_selected(it, data);
                if selected {
                    p.rect_filled(rect, 6.0, t::sel());
                } else if response.hovered() {
                    p.rect_filled(rect, 6.0, t::raised());
                }
                let (text, muted, faint) = if selected { (t::sel_text(), t::sel_muted(), t::sel_muted()) } else { (t::text(), t::muted(), t::faint()) };
                let when = if it.all_day { tr("all day").to_owned() } else { format!("{} – {}", time::clock(it.start), time::clock(it.end)) };
                p.text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, when, fonts::regular(12.0), muted);
                let colors = view.color(it, data, cx);
                p.rect_filled(Rect::from_center_size(pos2(rect.left() + 122.0, rect.center().y), vec2(3.0, 18.0)), 1.0, colors.1);
                let title = p.text(pos2(rect.left() + 132.0, rect.center().y), Align2::LEFT_CENTER, it.shown_title(), fonts::semibold(13.0), if it.tentative { muted } else { text });
                p.text(pos2(title.right() + 10.0, rect.center().y), Align2::LEFT_CENTER, cx.name(it.account), fonts::regular(11.5), faint);
                item_clicks(&response, view, it, data, actions);
            }
        }
        if !any {
            ui.add_space(30.0);
            ui.label(RichText::new(trf!("Nothing in the {days} days from {date}.", days = LIST_DAYS, date = time::date(first))).color(t::faint()));
        }
    });
}

/// An event's reminders, in minutes before its start: its own, or its calendar's when it keeps
/// them (Google's `useDefault`).
pub fn reminders_of(e: &CalendarEvent, calendar: Option<&mailalm_model::pim::Calendar>) -> Vec<u32> {
    if e.reminders.is_empty() && e.default_reminders { calendar.map(|c| c.default_reminders.clone()).unwrap_or_default() } else { e.reminders.clone() }
}

/// A reminder as said: "At the start", "10 minutes before", "1 day before"…
pub fn reminder_label(minutes: u32) -> String {
    match minutes {
        0 => tr("At the start").to_owned(),
        60 => tr("1 hour before").to_owned(),
        1440 => tr("1 day before").to_owned(),
        10_080 => tr("1 week before").to_owned(),
        m if m % 1440 == 0 => trf!("{count} days before", count = m / 1440),
        m if m % 60 == 0 => trf!("{count} hours before", count = m / 60),
        m => trf!("{count} minutes before", count = m),
    }
}

/// The service of an online meeting, as its Join button names it: Google Meet, Microsoft Teams,
/// or its link's domain.
pub fn meeting_service(o: &OnlineMeeting) -> String {
    match o.provider {
        MeetingProvider::Meet => "Google Meet".to_owned(),
        MeetingProvider::Teams => "Microsoft Teams".to_owned(),
        MeetingProvider::Link => link_domain(&o.url).unwrap_or_default(),
    }
}

/// A person as shown: their name, else their address.
fn who(a: &mailalm_model::pim::Attendee) -> &str {
    if a.name.trim().is_empty() { &a.email } else { &a.name }
}

/// The details of the event selected, as the mockup lays them out (the user's choice,
/// 2026-12-07): its account and calendar; its title; Join (its online meeting); when and how it
/// repeats; its meeting's link, shown; its place; its reminder and how it shows; its organizer;
/// its participants and their answers; the user's answer; its notes; Open and Delete.
fn details(ui: &mut Ui, data: &BTreeMap<AccountId, AccountPim>, cx: &Ctx<'_>, sel: &Selected, confirm_delete: &mut bool, actions: &mut Vec<Action>) {
    let Some((d, e)) = find(data, sel) else {
        ui.label(RichText::new(tr("This event is no longer in the calendar.")).color(t::faint()));
        if ui.button(tr("Close")).clicked() {
            actions.push(Action::Select(None));
        }
        return;
    };
    let cal = d.calendar(&e.calendar);
    ScrollArea::vertical().id_salt("mailalm-calendar-details-scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (bar, _) = ui.allocate_exact_size(vec2(3.0, 14.0), Sense::hover());
            ui.painter().rect_filled(bar, 2.0, cx.color(sel.account));
            let (sw, _) = ui.allocate_exact_size(vec2(9.0, 14.0), Sense::hover());
            ui.painter().rect_filled(Rect::from_center_size(sw.center(), Vec2::splat(9.0)), 3.0, calendar_color(cx, sel.account, cal));
            ui.label(RichText::new(format!("{} · {}", cx.name(sel.account), cal.map_or(tr("Calendar"), |c| c.name.as_str()))).size(12.0).color(t::muted()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if look::icon_button(ui, Icon::Close, 26.0, 15.0, tr("Close")).clicked() {
                    actions.push(Action::Select(None));
                }
            });
        });
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(if e.title.is_empty() { tr("(no title)") } else { e.title.as_str() }).font(fonts::semibold(18.0)).color(t::text())).wrap());
        ui.add_space(8.0);
        // Join: the meeting's link opens in the browser, on a click only.
        if let Some(o) = e.online.as_ref().filter(|o| !o.url.is_empty()) {
            if look::primary(ui, true, Some(Icon::Video), &trf!("Join {service}", service = meeting_service(o))).on_hover_text(o.url.as_str()).clicked() {
                actions.push(Action::Open(o.url.clone()));
            }
            ui.add_space(8.0);
        }

        let mut when = time::span(sel.start, sel.end, e.all_day);
        if let Some(r) = &e.recurrence {
            when = format!("{when}\n{}", repeat_text(r));
        } else if e.recurrence_id.is_some() || e.series.is_some() {
            when = format!("{when}\n{}", tr("One occurrence of a series"));
        }
        info_row(ui, Icon::Clock, &when);
        if let Some(o) = &e.online {
            if o.url.is_empty() {
                info_row(ui, Icon::Video, tr("Online meeting: the link is being made by the provider."));
            } else {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
                    icons::paint(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(15.0)), Icon::Video, t::muted());
                    let shown = o.url.split_once("://").map_or(o.url.as_str(), |(_, rest)| rest);
                    if ui.add(egui::Label::new(RichText::new(shown).size(13.0).color(t::accent_text()).underline()).sense(Sense::click()).selectable(false).wrap()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr("Open in the browser")).clicked() {
                        actions.push(Action::Open(o.url.clone()));
                    }
                });
                ui.add_space(2.0);
            }
        }
        if e.location.trim().is_empty() {
            info_row_faint(ui, Icon::Pin, tr("No location"));
        } else {
            info_row(ui, Icon::Pin, &e.location);
        }
        let reminders = reminders_of(e, cal);
        let reminder = if reminders.is_empty() { tr("No reminder").to_owned() } else { reminders.iter().map(|m| reminder_label(*m)).collect::<Vec<_>>().join(", ") };
        info_row(ui, Icon::Bell, &format!("{reminder} · {}", trf!("Shows as: {status}", status = busy_label(e.busy))));
        if let Some(o) = e.organizer.as_ref().filter(|_| e.is_meeting()) {
            let text = if o.name.trim().is_empty() { format!("{} · {}", o.email, tr("Organizer")) } else { format!("{} · {}\n{}", o.name, tr("Organizer"), o.email) };
            info_row(ui, Icon::User, &text);
        }
        // The participants: the organizer first (when the provider doesn't list them), then
        // the guests, each with their answer.
        let mut people: Vec<&mailalm_model::pim::Attendee> = Vec::new();
        if let Some(o) = e.organizer.as_ref().filter(|o| !e.attendees.is_empty() && !e.attendees.iter().any(|a| a.is(&o.email))) {
            people.push(o);
        }
        people.extend(e.attendees.iter());
        if !people.is_empty() {
            let count = |r: Response| people.iter().filter(|a| a.response == r).count();
            let (yes, maybe, no, waiting) = (count(Response::Accepted), count(Response::Tentative), count(Response::Declined), count(Response::NeedsAction));
            let mut parts = Vec::new();
            for (n, text) in [(yes, tr("{count} yes")), (maybe, tr("{count} maybe")), (no, tr("{count} no")), (waiting, tr("{count} waiting"))] {
                if n > 0 {
                    parts.push(text.replace("{count}", &n.to_string()));
                }
            }
            info_row(ui, Icon::Users, &format!("{} · {}", trf!("{count} participants", count = people.len()), parts.join(", ")));
            let organizer = e.organizer.as_ref().map(|o| o.email.as_str()).unwrap_or_default();
            for a in people.iter().take(30) {
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    ui.spacing_mut().item_spacing.x = 6.0;
                    look::dot(ui, response_color(a.response), 7.0);
                    let role = if a.is(organizer) { format!(" · {}", tr("Organizer")) } else { String::new() };
                    ui.add(egui::Label::new(RichText::new(format!("{}{role}", who(a))).size(12.0).color(t::text())).wrap()).on_hover_text(a.email.as_str());
                    ui.label(RichText::new(response_label(a.response)).size(12.0).color(t::faint()));
                });
            }
            if people.len() > 30 {
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    ui.label(RichText::new(trf!("… and {count} more", count = people.len() - 30)).size(12.0).color(t::faint()));
                });
            }
        }
        let can_edit = cal.is_some_and(|c| c.can_edit);
        if let Some(mine) = e.my_response.filter(|_| !e.is_organizer && can_edit) {
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            ui.label(RichText::new(trf!("Your answer: {response}", response = response_label(mine))).font(fonts::semibold(13.0)));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                for (label, answer, icon) in [(tr("Accept"), Response::Accepted, Icon::Check), (tr("Tentative"), Response::Tentative, Icon::Help), (tr("Decline"), Response::Declined, Icon::Close)] {
                    let r = if answer == Response::Accepted { look::primary(ui, mine != answer, Some(icon), label) } else { look::raised(ui, mine != answer, Some(icon), label) };
                    if r.on_hover_text(tr("Answer, and tell the organizer")).clicked() {
                        actions.push(Action::Respond(sel.clone(), answer));
                    }
                }
            });
        }
        if !e.description.trim().is_empty() {
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(&e.description).size(13.0)).selectable(true).wrap());
        }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if look::outline(ui, true, Some(Icon::External), tr("Open")).on_hover_text(tr("Open the event in its window (or double-click it)")).clicked() {
                actions.push(Action::Edit(sel.clone()));
            }
            if can_edit && look::outline(ui, true, Some(Icon::Trash), tr("Delete…")).clicked() {
                *confirm_delete = true;
            }
        });
        if *confirm_delete {
            ui.add_space(8.0);
            Frame::new().fill(t::warn_bg()).corner_radius(8).inner_margin(Margin::same(12)).show(ui, |ui| {
                let question = if e.recurrence.is_some() { tr("Delete this event and every occurrence of its series?") } else { tr("Delete this event?") };
                ui.horizontal_wrapped(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Alert, t::warn());
                    ui.label(RichText::new(question).font(fonts::semibold(13.0)).color(t::warn()));
                });
                if e.is_organizer && e.is_meeting() {
                    ui.label(RichText::new(tr("Its guests are told it is cancelled.")).size(12.0).color(t::warn()));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if look::primary(ui, true, Some(Icon::Trash), tr("Delete")).clicked() {
                        actions.push(Action::Delete(sel.clone()));
                    }
                    if look::outline(ui, true, None, tr("Cancel")).clicked() {
                        *confirm_delete = false;
                    }
                });
            });
        }
    });
}

/// A line of an event's details in faint text (what it lacks: "No location").
fn info_row_faint(ui: &mut Ui, icon: Icon, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (r, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(15.0)), icon, t::faint());
        ui.label(RichText::new(text).size(13.0).color(t::faint()));
    });
    ui.add_space(2.0);
}

/// A line of an event's details: an icon (16, muted) and its text, wrapped.
fn info_row(ui: &mut Ui, icon: Icon, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (r, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(15.0)), icon, t::muted());
        ui.add(egui::Label::new(RichText::new(text).size(13.0).color(t::text())).wrap());
    });
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_blocks_share_their_width() {
        // a and b overlap; c overlaps b only; d is alone.
        let segs = [(0, 0.0, 40.0), (1, 10.0, 60.0), (2, 45.0, 80.0), (3, 100.0, 120.0)];
        let l = lanes(&segs);
        assert_eq!(l, [(0, 2), (1, 2), (0, 2), (0, 1)]);
    }

    #[test]
    fn months_move_by_their_first_day() {
        let nov25 = days_from_civil(2026, 11, 25);
        assert_eq!(add_months(nov25, 1), days_from_civil(2026, 12, 1));
        assert_eq!(add_months(nov25, 2), days_from_civil(2027, 1, 1));
        assert_eq!(add_months(nov25, -11), days_from_civil(2025, 12, 1));
        assert_eq!(time::weekday_index(monday(nov25)), 0);
        let r = Recurrence { interval: 2, count: Some(5), ..Recurrence::new(Freq::Weekly) };
        assert_eq!(repeat_text(&r), "Repeats every 2 weeks, 5 times");
        assert_eq!(days_in_month(nov25), 30);
        assert_eq!(days_in_month(days_from_civil(2028, 2, 10)), 29);
        assert_eq!(days_in_month(days_from_civil(2026, 12, 31)), 31);
    }

    #[test]
    fn the_zone_shows_its_offset() {
        assert_eq!(utc_label(0), "UTC");
        assert_eq!(utc_label(-5 * 3600), "UTC\u{2212}5");
        assert_eq!(utc_label(5 * 3600 + 1800), "UTC+5:30");
    }

    #[test]
    fn only_overlaps_between_accounts_are_conflicts() {
        let (a, b) = (AccountId(1), AccountId(2));
        // a's two events overlap each other (not a conflict between accounts); b's meets the
        // second at its end (not an overlap); b's second overlaps a's first.
        let events = [(a, 0, 100), (a, 50, 150), (b, 150, 200), (b, 90, 95)];
        assert_eq!(cross_account_conflicts(&events), 2, "b@90 overlaps both of a's");
        assert_eq!(cross_account_conflicts(&events[..3]), 0);
    }
}
