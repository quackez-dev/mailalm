//! An invitation in the reading pane (PLAN.md, section 7): when a message has a calendar part (an
//! invitation, an update, a cancellation, an answer), that part alone is decoded at the reading
//! pane's request and read with MailALM's own iCalendar reader (`mailalm_model::pim::ical`), which
//! cleans and caps everything. The panel shows the date, time, place, link (by its domain, opened
//! only on a click), organizer, guests, and what it clashes with in the user's own calendars of every
//! account; then Accept, Tentative, Decline and Propose another time, the reply to the organizer
//! ticked by default. Nothing enters the calendar before the user answers; an update or a
//! cancellation shows what changes, and is applied only once confirmed.

use egui::{Align2, Button, Color32, CornerRadius, Frame, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use mailalm_engine::agenda::{Clash, Source, clashes};
use mailalm_engine::{Command, PimCommand, is_calendar_part};
use mailalm_mime::Parsed;
use mailalm_model::pim::ical::{Invitation, Method};
use mailalm_model::pim::{Event as CalendarEvent, Response, parse_date, trust};
use mailalm_model::{AccountId, Provider};
use mailalm_model::query::civil_from_days;

use crate::agenda::{Ctx, Pim, link_domain, look, open_link, sources};
use crate::calendar::{busy_label, repeat_text, response_color, response_label};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::mailbox::MessageKey;
use crate::theme as t;
use crate::time;
use crate::zones::TzRules;

/// What was read of a message's calendar part.
pub enum InvitationState {
    Loading,
    Failed(String),
    Ready(Box<Ready>),
}

/// An invitation read, and the user's choices on it.
pub struct Ready {
    invitation: Invitation,
    send: bool,
    comment: String,
    proposing: bool,
    proposal_date: String,
    proposal_start: String,
    proposal_end: String,
    confirm: bool,
    /// The answer buttons opened again, for an invitation already answered.
    changing: bool,
    /// What is wrong with the time proposed.
    problem: Option<String>,
    /// What was done (the panel then only says so).
    done: Option<String>,
    /// What the calendars hold against it, worked out once for each version of them (CAL-6).
    seen: Option<Seen>,
}

/// What every account's calendars hold against an invitation: its clashes (in its first year
/// at most), and what each account has in the timeline's hours (each block's title, perhaps
/// empty).
struct Seen {
    /// [`Pim::generation`] when worked out.
    generation: u64,
    clashes: Vec<Clash>,
    rows: Vec<(AccountId, Vec<(i64, i64, String)>)>,
}

/// The hours the timeline shows.
const TIMELINE_HOURS: i64 = 5;
/// The longest stretch of an invitation looked at for clashes: a year (CAL-6).
const MAX_CLASH_SPAN: i64 = 366 * 86_400;

impl InvitationState {
    pub fn read(result: Result<Box<Invitation>, String>) -> InvitationState {
        match result {
            Err(e) => InvitationState::Failed(e),
            Ok(invitation) => {
                let main = main_event(&invitation).cloned().unwrap_or_default();
                let (date, start, end) = if main.all_day {
                    (time::date(main.start.div_euclid(86_400)), "09:00".to_owned(), "10:00".to_owned())
                } else {
                    (time::date(time::local_day(main.start)), time::clock(main.start), time::clock(main.end))
                };
                InvitationState::Ready(Box::new(Ready {
                    invitation: *invitation,
                    send: true,
                    comment: String::new(),
                    proposing: false,
                    proposal_date: date,
                    proposal_start: start,
                    proposal_end: end,
                    confirm: false,
                    changing: false,
                    problem: None,
                    done: None,
                    seen: None,
                }))
            }
        }
    }
}

/// The event an invitation is about: its series (or single event), else its first.
fn main_event(inv: &Invitation) -> Option<&CalendarEvent> {
    inv.events.iter().find(|e| e.recurrence_id.is_none()).or_else(|| inv.events.first())
}

/// The calendar's version of what `ev` is about, from `stored` ([`trust::stored_for`]): the same
/// event, else, for an occurrence the calendar keeps in its series, that occurrence as the series
/// has it (CAL-5).
fn as_stored(stored: &CalendarEvent, ev: &CalendarEvent) -> CalendarEvent {
    match (ev.recurrence_id, stored.recurrence_id) {
        (Some(at), None) => CalendarEvent {
            start: at,
            end: at.saturating_add(stored.duration()),
            recurrence: None,
            exdates: Vec::new(),
            rdates: Vec::new(),
            recurrence_id: Some(at),
            ..stored.clone()
        },
        _ => stored.clone(),
    }
}

/// What a calendar's update changes, in words.
fn changes(old: &CalendarEvent, new: &CalendarEvent) -> Vec<String> {
    let mut out = Vec::new();
    if old.start != new.start || old.end != new.end || old.all_day != new.all_day {
        out.push(trf!("Time: {old} → {new}", old = time::span(old.start, old.end, old.all_day), new = time::span(new.start, new.end, new.all_day)));
    }
    if old.location != new.location {
        let (was, now) = (if old.location.is_empty() { tr("(none)") } else { old.location.as_str() }, if new.location.is_empty() { tr("(none)") } else { new.location.as_str() });
        out.push(trf!("Place: {old} → {new}", old = was, new = now));
    }
    if old.title != new.title {
        out.push(trf!("Title: {old} → {new}", old = old.title, new = new.title));
    }
    if old.recurrence != new.recurrence {
        out.push(tr("Repetition changed").to_owned());
    }
    out
}

/// What the user did on the panel, done once it is drawn.
enum Action {
    Respond(Response, Option<(i64, i64)>),
    Apply(Method),
    Open(String),
}

impl Pim {
    /// The invitation panel of the message shown in the reading pane, if it has a calendar part
    /// (asked of the account's worker the first time).
    pub fn invitation_panel(&mut self, ui: &mut Ui, cx: &Ctx<'_>, key: &MessageKey, parsed: &Parsed) {
        let Some(index) = parsed.attachments.iter().position(|a| is_calendar_part(&a.declared_type, &a.name)) else { return };
        let k = (key.clone(), index);
        if !self.invitations.contains_key(&k) {
            let asked = cx.engine.send(key.account, Command::Pim(PimCommand::Invitation { folder: key.folder.clone(), uid: key.uid, index }));
            self.invitations.insert(k.clone(), if asked { InvitationState::Loading } else { InvitationState::Failed(tr("The account is not running.").to_owned()) });
        }
        let me = cx.account(key.account).map(|a| a.address.clone()).unwrap_or_default();
        // Who sent it: an update or a cancellation is taken from the organizer the calendar has,
        // an answer from the guest it is for (R-2).
        let sender = parsed.from.address.clone();
        let provider = cx.provider(key.account);
        let my_color = cx.color(key.account);
        let all = sources(&self.data, cx.ws);
        let generation = self.generation;
        let mut actions: Vec<Action> = Vec::new();
        ui.add_space(12.0);
        // The card: rounded, outlined, on the second panel colour, as wide as 860 at most.
        Frame::new().fill(t::panel2()).stroke(Stroke::new(1.0, t::line())).corner_radius(12).inner_margin(Margin::ZERO).show(ui, |ui| {
            ui.set_width(ui.available_width().min(860.0));
            let Some(state) = self.invitations.get_mut(&k) else { return };
            let r = match state {
                InvitationState::Loading => {
                    Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(tr("Reading the invitation…")).color(t::muted()));
                        });
                    });
                    return;
                }
                InvitationState::Failed(e) => {
                    Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                        ui.label(RichText::new(trf!("This message carries a calendar MailALM could not read: {error}", error = e)).color(t::warn()));
                    });
                    return;
                }
                InvitationState::Ready(r) => r,
            };
            let Some(ev) = main_event(&r.invitation).cloned() else { return };
            let method = r.invitation.method.unwrap_or(Method::Request);
            let stored = self.data.get(&key.account).and_then(|d| trust::stored_for(&d.events, &ev)).cloned();
            let existing = stored.as_ref().map(|s| as_stored(s, &ev));
            let i_organize = ev.organizer.as_ref().is_some_and(|o| o.is(&me));
            // Whether it may change the calendar; refused, its buttons are off (R-2).
            // The bands at the top of the card say why, and warn of a sender who isn't the
            // organizer the message names (`verdict.warnings`).
            let verdict = trust::check(method, &ev, stored.as_ref(), Some(sender.as_str()));
            let allowed = verdict.allowed();
            let may_answer = verdict.answer_refusal().is_none();
            // Why its buttons are off, and who sent it when not the organizer it names: the
            // meeting named as the calendar has it, when it has it.
            let bands = {
                let title = existing.as_ref().map_or(ev.title.as_str(), |e| e.title.as_str());
                let title = if title.is_empty() { tr("(no title)") } else { title };
                let organizer = stored.as_ref().and_then(|s| s.organizer.as_ref()).map(|o| if o.name.trim().is_empty() { o.email.as_str() } else { o.name.as_str() }).filter(|o| !o.trim().is_empty());
                let named = ev.organizer.as_ref().map(|o| o.email.as_str()).filter(|o| !o.trim().is_empty());
                let from = Sender { address: sender.as_str(), is_me: !me.is_empty() && sender.trim().eq_ignore_ascii_case(me.trim()) };
                trust_bands(method, &verdict, title, organizer, named, &from)
            };
            for (n, b) in bands.iter().enumerate() {
                let (fill, color, icon) = match b.tone {
                    Tone::Danger => (t::danger_bg(), t::danger(), Icon::Shield),
                    Tone::Warn => (t::warn_bg(), t::warn(), Icon::Alert),
                    Tone::Neutral => (t::raised(), t::muted(), Icon::Info),
                };
                top_band(ui, n == 0, fill, |ui| notice_line(ui, icon, &b.text, color, false));
                if let Some(under) = &b.under {
                    Frame::new().inner_margin(Margin { left: 15, right: 14, top: 8, bottom: 0 }).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(under.as_str()).size(12.0).color(t::muted())).wrap());
                    });
                }
            }
            // A cancellation shows the meeting as the calendar has it, not as the message says.
            let shown = match (method, &existing) {
                (Method::Cancel, Some(old)) => old.clone(),
                _ => ev.clone(),
            };
            let heading = match method {
                Method::Request if existing.is_some() => tr("Meeting update"),
                Method::Request => tr("Meeting invitation"),
                Method::Cancel => tr("Meeting cancelled"),
                Method::Reply => tr("Answer to your meeting"),
                Method::Counter => tr("New time proposed"),
                _ => tr("Calendar"),
            };

            // The day's tile, then what, when, where, who.
            Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;
                    let first_day = if shown.all_day { shown.start.div_euclid(86_400) } else { time::local_day(shown.start) };
                    day_tile(ui, first_day, my_color);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.label(look::caps(heading).color(t::accent_text()));
                        ui.add(egui::Label::new(RichText::new(if shown.title.is_empty() { tr("(no title)") } else { shown.title.as_str() }).font(fonts::semibold(16.0)).color(t::text())).wrap());
                        ui.add_space(4.0);
                        egui::Grid::new(("mailalm-invitation-facts", &key.folder, key.uid, index)).num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                            let mut when = time::span(shown.start, shown.end, shown.all_day);
                            if let Some(rule) = &shown.recurrence {
                                when = format!("{when} · {}", repeat_text(rule));
                            }
                            fact(ui, tr("When"));
                            ui.add(egui::Label::new(RichText::new(when).font(fonts::semibold(13.0)).color(t::text())).wrap());
                            ui.end_row();
                            let online = shown.online.as_ref().map(|o| o.url.clone()).filter(|u| !u.is_empty()).and_then(|u| link_domain(&u).map(|d| (u, d)));
                            if !shown.location.is_empty() || online.is_some() {
                                fact(ui, tr("Where"));
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    if !shown.location.is_empty() {
                                        ui.label(RichText::new(&shown.location).size(13.0).color(t::text()));
                                    }
                                    if let Some((url, domain)) = &online {
                                        let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                                        icons::paint(ui.painter(), r, Icon::Video, t::text());
                                        ui.label(RichText::new(trf!("Online meeting at {domain}", domain = domain)).size(13.0).color(t::muted()));
                                        if look::outline(ui, true, Some(Icon::External), tr("Open in the browser")).on_hover_text(url.as_str()).clicked() {
                                            actions.push(Action::Open(url.clone()));
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                            if let Some(o) = &shown.organizer {
                                fact(ui, tr("Organizer"));
                                ui.add(egui::Label::new(RichText::new(if o.name.is_empty() { o.email.clone() } else { format!("{} <{}>", o.name, o.email) }).size(13.0)).wrap());
                                ui.end_row();
                            }
                            if !shown.attendees.is_empty() {
                                let names: Vec<String> = shown.attendees.iter().take(6).map(|a| if a.name.is_empty() { a.email.clone() } else { a.name.clone() }).collect();
                                let mut guests = if shown.attendees.len() > 6 { trf!("{names} and {count} more", names = names.join(", "), count = shown.attendees.len() - 6) } else { names.join(", ") };
                                let accepted = shown.attendees.iter().filter(|a| a.response == Response::Accepted).count();
                                if accepted > 0 {
                                    guests = trf!("{guests} · {count} accepted", guests = guests, count = accepted);
                                }
                                fact(ui, tr("Guests"));
                                ui.add(egui::Label::new(RichText::new(guests).size(13.0)).wrap());
                                ui.end_row();
                            }
                            fact(ui, tr("Shows as"));
                            ui.label(RichText::new(busy_label(shown.busy)).size(13.0));
                            ui.end_row();
                        });
                    });
                });
            });

            // What it changes, for an update of a meeting already in the calendar.
            if let (Method::Request, Some(old)) = (method, &existing) {
                let diff = changes(old, &ev);
                if !diff.is_empty() {
                    band(ui, t::warn_bg(), None, |ui| {
                        notice_line(ui, Icon::Alert, tr("What changes:"), t::warn(), true);
                        for d in diff {
                            ui.label(RichText::new(format!("• {d}")).size(12.5).color(t::warn()));
                        }
                    });
                }
            }
            // Not in the calendar before an answer.
            if method == Method::Request && existing.is_none() && !i_organize {
                band(ui, t::raised(), Some(t::line()), |ui| {
                    notice_line(ui, Icon::Info, tr("Not in your calendar yet. It is added only when you accept or answer tentatively."), t::muted(), false);
                });
            }

            // Clashes with the user's own calendars of every account (not those they only read), and the hours around it.
            if matches!(method, Method::Request | Method::Counter) {
                if r.seen.as_ref().is_some_and(|s| s.generation != generation) {
                    r.seen = None;
                }
                let seen = r.seen.get_or_insert_with(|| {
                    let (a, b) = if ev.all_day { (time::day_start(ev.start.div_euclid(86_400)), time::day_start(ev.end.div_euclid(86_400))) } else { (ev.start, ev.end) };
                    // An invitation lasting for ages is looked at for its first year.
                    let b = b.min(a.saturating_add(MAX_CLASH_SPAN));
                    Seen { generation, clashes: clashes(&all, a, b, &ev.uid, &TzRules), rows: if ev.all_day { Vec::new() } else { timeline_rows(&all, &ev) } }
                });
                let clashes = &seen.clashes;
                if clashes.is_empty() {
                    band(ui, t::ok_bg(), None, |ui| {
                        notice_line(ui, Icon::CheckCircle, tr("No clash in your calendars, all accounts."), t::ok(), true);
                    });
                } else {
                    band(ui, t::warn_bg(), None, |ui| {
                        for c in clashes.iter().take(8) {
                            let text = trf!("Conflicts with “{title}” in your {account} calendar, {time}", title = c.title, account = cx.name(c.account), time = time::span(c.start, c.end, false));
                            notice_line(ui, Icon::Alert, &text, t::warn(), true);
                        }
                        if clashes.len() > 8 {
                            ui.label(RichText::new(trf!("… and {count} more", count = clashes.len() - 8)).size(12.0).color(t::warn()));
                        }
                    });
                }
                if !ev.all_day {
                    Frame::new().inner_margin(Margin { left: 18, right: 18, top: 14, bottom: 4 }).show(ui, |ui| {
                        timeline(ui, cx, &seen.rows, &ev, my_color);
                    });
                }
            }

            Frame::new().inner_margin(Margin { left: 18, right: 18, top: 14, bottom: 18 }).show(ui, |ui| {
                if let Some(done) = &r.done {
                    notice_line(ui, Icon::CheckCircle, done, t::ok(), false);
                    return;
                }
                let mine = existing.as_ref().and_then(|e| e.my_response).or_else(|| ev.attendee(&me).map(|a| a.response));
                match method {
                    Method::Request if i_organize => {
                        ui.label(RichText::new(tr("You organize this meeting.")).color(t::muted()));
                    }
                    Method::Request => {
                        // Already answered: the answer, in a band; the buttons only on asking.
                        let answered = mine.filter(|m| *m != Response::NeedsAction);
                        if let Some(m) = answered {
                            let (icon, color, fill) = match m {
                                Response::Accepted => (Icon::CheckCircle, t::ok(), t::ok_bg()),
                                Response::Tentative => (Icon::Help, t::warn(), t::warn_bg()),
                                _ => (Icon::CrossCircle, t::muted(), t::raised()),
                            };
                            Frame::new().fill(fill).corner_radius(8).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                notice_line(ui, icon, answered_text(m), color, true);
                            });
                            ui.add_space(8.0);
                        }
                        if existing.is_some() && matches!(provider, Some(Provider::Imap(_))) {
                            if look::outline(ui, allowed, Some(Icon::Refresh), tr("Apply the update to my calendar")).clicked() {
                                actions.push(Action::Apply(Method::Request));
                            }
                            ui.add_space(6.0);
                        } else if existing.is_some() {
                            ui.label(RichText::new(tr("The provider has updated the calendar already.")).size(12.0).color(t::faint()));
                            ui.add_space(4.0);
                        }
                        if answered.is_some() && !r.changing {
                            if look::outline(ui, may_answer, Some(Icon::ChevronDown), tr("Change my answer")).clicked() {
                                r.changing = true;
                            }
                            return;
                        }
                        // Accept, Tentative, Decline, Propose a new time.
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                            if look::add(ui, may_answer, vec2(14.0, 8.0), Button::new((look::icon(Icon::Check, 15.0, t::on_accent()), RichText::new(tr("Accept")).font(fonts::semibold(13.0)).color(t::on_accent()))).fill(t::accent()).corner_radius(8)).clicked() {
                                actions.push(Action::Respond(Response::Accepted, None));
                            }
                            if look::raised(ui, may_answer, Some(Icon::Help), tr("Tentative")).clicked() {
                                actions.push(Action::Respond(Response::Tentative, None));
                            }
                            if look::raised(ui, may_answer, Some(Icon::Close), tr("Decline")).clicked() {
                                actions.push(Action::Respond(Response::Declined, None));
                            }
                            if look::raised(ui, may_answer, Some(Icon::Clock), tr("Propose a new time")).clicked() {
                                r.proposing = !r.proposing;
                            }
                        });
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(18.0, 8.0);
                            look::check(ui, &mut r.send, tr("Send my response to the organizer"));
                            if r.send {
                                ui.add(look::field(&mut r.comment).background_color(t::panel()).desired_width(ui.available_width().max(240.0)).hint_text(tr("Add a note to your response (optional)")));
                            }
                        });
                        if r.proposing {
                            ui.add_space(10.0);
                            Frame::new().fill(t::panel()).stroke(Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(Margin::same(12)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.label(tr("Propose"));
                                    ui.add(look::field(&mut r.proposal_date).desired_width(110.0));
                                    ui.label(tr("from"));
                                    ui.add(look::field(&mut r.proposal_start).desired_width(64.0));
                                    ui.label(tr("to"));
                                    ui.add(look::field(&mut r.proposal_end).desired_width(64.0));
                                    if look::primary(ui, may_answer, Some(Icon::Send), tr("Send the proposal")).clicked() {
                                        match proposal(&r.proposal_date, &r.proposal_start, &r.proposal_end) {
                                            Some(p) => actions.push(Action::Respond(Response::Tentative, Some(p))),
                                            None => r.problem = Some(tr("Write the day as 2026-11-25 and the times as 14:00, the end after the start.").to_owned()),
                                        }
                                    }
                                });
                                if let Some(p) = &r.problem {
                                    ui.label(RichText::new(p.as_str()).color(t::danger()));
                                }
                                ui.label(RichText::new(tr("Your answer is tentative meanwhile; the proposal always goes to the organizer.")).size(12.0).color(t::faint()));
                            });
                        }
                    }
                    Method::Cancel => match &existing {
                        Some(_) if !r.confirm => {
                            if look::outline(ui, allowed, Some(Icon::Trash), tr("Remove it from my calendar…")).clicked() {
                                r.confirm = true;
                            }
                        }
                        Some(_) => {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(RichText::new(tr("Remove this meeting from your calendar?")).color(t::warn()));
                                if look::primary(ui, allowed, Some(Icon::Trash), tr("Remove")).clicked() {
                                    actions.push(Action::Apply(Method::Cancel));
                                }
                                if look::outline(ui, true, None, tr("Keep it")).clicked() {
                                    r.confirm = false;
                                }
                            });
                        }
                        None => {
                            ui.label(RichText::new(tr("It is not in your calendar.")).color(t::faint()));
                        }
                    },
                    Method::Reply => {
                        // The sender's own answer alone: it answers for no one else.
                        for a in ev.attendees.iter().filter(|a| a.is(&sender)).take(10) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                look::dot(ui, response_color(a.response), 7.0);
                                ui.label(trf!("{name} {response}", name = if a.name.is_empty() { &a.email } else { &a.name }, response = response_label(a.response)));
                            });
                        }
                        match (&existing, provider) {
                            (Some(e), Some(Provider::Imap(_))) if e.is_organizer => {
                                ui.add_space(6.0);
                                if look::primary(ui, allowed, Some(Icon::Check), tr("Record the answer in my calendar")).clicked() {
                                    actions.push(Action::Apply(Method::Reply));
                                }
                            }
                            (Some(_), Some(Provider::Outlook | Provider::Gmail)) => {
                                ui.label(RichText::new(tr("The provider records the answer in the calendar by itself.")).size(12.0).color(t::faint()));
                            }
                            _ => {}
                        }
                    }
                    Method::Counter => {
                        ui.label(RichText::new(tr("To take this time, change the meeting's time in the calendar: its guests are told.")).size(12.0).color(t::faint()));
                    }
                    _ => {}
                }
            });
        });
        if actions.is_empty() {
            return;
        }
        let Some(InvitationState::Ready(r)) = self.invitations.get_mut(&k) else { return };
        let Some(ev) = main_event(&r.invitation).cloned() else { return };
        let mut opened: Option<Result<(), String>> = None;
        for a in actions {
            match a {
                Action::Respond(answer, proposal) => {
                    let command = PimCommand::Respond { event: Box::new(ev.clone()), answer, send: r.send || proposal.is_some(), comment: r.comment.clone(), proposal };
                    let sent = cx.send(key.account, command);
                    // An IMAP calendar keeps the series' changed occurrences the invitation
                    // carries beside it (CAL-5).
                    let moved: Vec<CalendarEvent> = r.invitation.events.iter().filter(|e| e.uid == ev.uid && e.recurrence_id.is_some() && e.recurrence_id != ev.recurrence_id).cloned().collect();
                    if sent && answer != Response::Declined && !moved.is_empty() && matches!(provider, Some(Provider::Imap(_))) {
                        cx.send(key.account, PimCommand::ApplyInvitation { method: Method::Request, events: moved, sender: sender.clone() });
                    }
                    r.done = Some(if sent {
                        match (proposal, r.send) {
                            (Some(_), _) => tr("Your proposal is being sent to the organizer.").to_owned(),
                            (None, true) => trf!("Your answer ({response}) is being sent to the organizer.", response = response_label(answer)),
                            (None, false) => trf!("Answered {response} without telling the organizer.", response = response_label(answer)),
                        }
                    } else {
                        tr("The account is not running: nothing was done.").to_owned()
                    });
                }
                Action::Apply(method) => {
                    let events = r.invitation.events.clone();
                    r.done = Some(if cx.send(key.account, PimCommand::ApplyInvitation { method, events, sender: sender.clone() }) { tr("Your calendar is being updated.").to_owned() } else { tr("The account is not running: nothing was done.").to_owned() });
                }
                Action::Open(url) => opened = Some(open_link(&url)),
            }
        }
        if let Some(Err(e)) = opened {
            self.warn(e);
        }
    }
}

/// What the user answered to an invitation, said to them.
fn answered_text(r: Response) -> &'static str {
    match r {
        Response::Accepted => tr("You accepted this meeting."),
        Response::Tentative => tr("You answered tentatively."),
        Response::Declined => tr("You declined this meeting."),
        Response::NeedsAction => tr("not answered"),
    }
}

/// A fact's name, in the card's left column.
fn fact(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).size(13.0).color(t::muted()));
}

/// The theme's text or panel colour, whichever reads better on `c`.
fn on_color(c: Color32) -> Color32 {
    let lum = |x: Color32| 0.299 * x.r() as f32 + 0.587 * x.g() as f32 + 0.114 * x.b() as f32;
    let (a, b) = (t::text(), t::panel());
    if (lum(a) - lum(c)).abs() > (lum(b) - lum(c)).abs() { a } else { b }
}

/// The day's tile: the month on a band of the account's colour, the day's number (28, bold), the
/// weekday.
fn day_tile(ui: &mut Ui, day: i64, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(72.0, 80.0), Sense::hover());
    let (_, m, d) = civil_from_days(day);
    let p = ui.painter();
    p.rect_filled(rect, 10.0, t::raised());
    let band = Rect::from_min_size(rect.min, vec2(rect.width(), 20.0));
    p.rect_filled(band, CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }, color);
    p.text(band.center(), Align2::CENTER_CENTER, time::month_short(m).to_uppercase(), fonts::bold(11.0), on_color(color));
    p.text(pos2(rect.center().x, band.bottom() + 22.0), Align2::CENTER_CENTER, d.to_string(), fonts::bold(28.0), t::text());
    p.text(pos2(rect.center().x, rect.bottom() - 11.0), Align2::CENTER_CENTER, time::day_name(day), fonts::regular(11.0), t::muted());
    p.rect_stroke(rect, 10.0, Stroke::new(1.0, t::line()), StrokeKind::Inside);
}

/// A band across the card (18 from its sides): a tinted ground, rounded, outlined or not.
fn band(ui: &mut Ui, fill: Color32, stroke: Option<Color32>, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .outer_margin(Margin { left: 18, right: 18, top: 0, bottom: 10 })
        .fill(fill)
        .stroke(stroke.map_or(Stroke::NONE, |c| Stroke::new(1.0, c)))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            add(ui);
        });
}

/// An icon and a text, in one colour, wrapped.
fn notice_line(ui: &mut Ui, icon: Icon, text: &str, color: Color32, strong: bool) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
        icons::paint(ui.painter(), r, icon, color);
        let font = if strong { fonts::semibold(13.0) } else { fonts::regular(13.0) };
        ui.add(egui::Label::new(RichText::new(text).font(font).color(color)).wrap());
    });
}

/// A band at the top of the card: who sent a meeting message, when the panel must say it (R-2).
#[derive(Clone, Debug, PartialEq, Eq)]
struct TrustBand {
    tone: Tone,
    text: String,
    /// A small line under the band.
    under: Option<String>,
}

/// A trust band's colours: red (someone else's message passed off as the organizer's or the
/// guest's), amber (a warning), neutral (why the calendar can't take it in).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Danger,
    Warn,
    Neutral,
}

/// What a meeting message's sender is, as [`trust_bands`] reads it.
struct Sender<'a> {
    /// Its From address.
    address: &'a str,
    /// It is the user's own address (a message of theirs, as in Sent).
    is_me: bool,
}

/// The bands that say why a meeting message of `method` was refused (`verdict.refusal`: its
/// buttons are off), and that it was sent by someone other than the organizer it names
/// (`verdict.warnings`). `title`: the meeting's, as the panel shows it; `organizer`: the
/// calendar's organizer for it (its name, else its address), when the calendar has the meeting
/// and the meeting has one; `named`: the organizer the message names (its address).
fn trust_bands(method: Method, verdict: &trust::Verdict, title: &str, organizer: Option<&str>, named: Option<&str>, sender: &Sender<'_>) -> Vec<TrustBand> {
    let mut bands = Vec::new();
    let sent_by = (!sender.address.is_empty()).then(|| trf!("Sent by {sender}.", sender = sender.address));
    let refused = match verdict.refusal {
        // The user's own message, as kept in Sent: nothing to warn of.
        Some(trust::Refusal::YouOrganize | trust::Refusal::NotYourMeeting) if sender.is_me => None,
        Some(trust::Refusal::NotTheOrganizer) => Some(match (method, organizer) {
            (Method::Cancel, Some(name)) => TrustBand {
                tone: Tone::Danger,
                text: trf!("This cancellation for {title} does not come from its organizer, {name}. Your calendar was not changed.", title = title, name = name),
                under: (!sender.address.is_empty()).then(|| trf!("Sent by {sender}. If {name} did cancel, ask them to send it again themselves.", sender = sender.address, name = name)),
            },
            (Method::Cancel, None) => TrustBand {
                tone: Tone::Danger,
                text: trf!("This cancellation for {title} does not come from an organizer: the event in your calendar has none. Your calendar was not changed.", title = title),
                under: sent_by,
            },
            (_, Some(name)) => TrustBand {
                tone: Tone::Danger,
                text: trf!("This update for {title} does not come from its organizer, {name}: it can't change your calendar, and it can't be answered.", title = title, name = name),
                under: (!sender.address.is_empty()).then(|| trf!("Sent by {sender}. If {name} did change it, ask them to send it again themselves.", sender = sender.address, name = name)),
            },
            (_, None) => TrustBand {
                tone: Tone::Danger,
                text: trf!("This update for {title} does not come from an organizer: the event in your calendar has none. It can't change your calendar, and it can't be answered.", title = title),
                under: sent_by,
            },
        }),
        Some(trust::Refusal::YouOrganize) => Some(TrustBand {
            tone: Tone::Neutral,
            text: match method {
                Method::Cancel => trf!("You organize {title}: only you can cancel it. Your calendar was not changed.", title = title),
                _ => trf!("You organize {title}: only you change it. This message can't change your calendar.", title = title),
            },
            under: sent_by,
        }),
        Some(trust::Refusal::Outdated) => Some(TrustBand {
            tone: Tone::Neutral,
            text: match method {
                Method::Cancel => trf!("This cancellation for {title} is older than the meeting in your calendar. Your calendar was not changed.", title = title),
                _ => tr("This update is older than the meeting in your calendar: it can't change it. You can still answer.").to_owned(),
            },
            under: None,
        }),
        Some(trust::Refusal::NotYourMeeting) => Some(TrustBand {
            tone: Tone::Neutral,
            text: tr("This answer is about a meeting you don't organize, or one not in your calendar: it can't change your calendar.").to_owned(),
            under: None,
        }),
        Some(trust::Refusal::NotFromTheGuest) => Some(TrustBand {
            tone: Tone::Danger,
            text: tr("This answer doesn't come from the guest it answers for: it can't change your calendar.").to_owned(),
            under: sent_by,
        }),
        None => None,
    };
    // The sender isn't the organizer the message names: said unless the refusal says more.
    let warned = verdict.warnings.contains(&trust::Warning::SenderNotOrganizer) && matches!(verdict.refusal, None | Some(trust::Refusal::Outdated));
    if warned && !sender.address.is_empty() {
        let text = match (method, named) {
            (Method::Request, Some(o)) => trf!("Sent by {sender}, not by the organizer it names ({organizer}). Check before you answer: answering tells the organizer.", sender = sender.address, organizer = o),
            (Method::Request, None) => trf!("Sent by {sender}, and it names no organizer. Check before you answer.", sender = sender.address),
            (Method::Cancel, Some(o)) => trf!("Sent by {sender}, not by the organizer it names ({organizer}). Check before you remove it from your calendar.", sender = sender.address, organizer = o),
            (_, Some(o)) => trf!("Sent by {sender}, not by the organizer it names ({organizer}).", sender = sender.address, organizer = o),
            (_, None) => trf!("Sent by {sender}, and it names no organizer.", sender = sender.address),
        };
        bands.push(TrustBand { tone: Tone::Warn, text, under: None });
    }
    bands.extend(refused);
    bands
}

/// A band across the top of the card, in the card's own top corners when it is the first.
fn top_band(ui: &mut Ui, first: bool, fill: Color32, add: impl FnOnce(&mut Ui)) {
    let corners = if first { CornerRadius { nw: 11, ne: 11, sw: 0, se: 0 } } else { CornerRadius::same(0) };
    Frame::new()
        .outer_margin(Margin { left: 1, right: 1, top: if first { 1 } else { 0 }, bottom: 0 })
        .fill(fill)
        .corner_radius(corners)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            add(ui);
        });
}

/// The engine's texts for a meeting message it refused ([`mailalm_engine::refusal_text`]), shown
/// in the status bar: keys here, so that the table translates them (`crate::i18n::tr_text`).
#[cfg(test)]
const ENGINE_REFUSALS: [&str; 5] = [
    crate::i18n::tr_key("This message changes a meeting you organize: only you change it, so nothing was done."),
    crate::i18n::tr_key("This message doesn't come from the organizer your calendar has for this meeting: nothing was done."),
    crate::i18n::tr_key("This message is older than the meeting in your calendar: nothing was done."),
    crate::i18n::tr_key("This answer is about a meeting you don't organize: nothing was done."),
    crate::i18n::tr_key("This answer doesn't come from the guest it answers for: nothing was done."),
];

/// The hours around the invitation: its own row (dashed: not in the calendar), then each
/// account's row with what takes its time then, in the account's colour.
fn timeline(ui: &mut Ui, cx: &Ctx<'_>, taken: &[(AccountId, Vec<(i64, i64, String)>)], ev: &CalendarEvent, color: Color32) {
    let hours = TIMELINE_HOURS;
    let (first, from_local) = timeline_hours(ev);
    let name_w = 150.0;
    let width = ui.available_width();
    let grid_w = (width - name_w).max(120.0);
    let span = (hours * 3600) as f32;
    let x_of = |left: f32, at: i64| left + ((time::local(at) - from_local) as f32 / span).clamp(0.0, 1.0) * grid_w;
    let (head, _) = ui.allocate_exact_size(vec2(width, 14.0), Sense::hover());
    for h in 0..hours {
        let x = head.left() + name_w + h as f32 * grid_w / hours as f32;
        ui.painter().text(pos2(x, head.center().y), Align2::LEFT_CENTER, format!("{:02}:00", first + h), fonts::regular(11.0), t::faint());
    }
    let title = if ev.title.is_empty() { tr("(no title)").to_owned() } else { ev.title.clone() };
    let mut rows: Vec<(String, Color32, Vec<(i64, i64, String)>, bool)> = vec![(tr("This invitation").to_owned(), color, vec![(ev.start, ev.end, title)], true)];
    for (account, blocks) in taken {
        let blocks = blocks.iter().map(|(a, b, title)| (*a, *b, if title.is_empty() { tr("Busy").to_owned() } else { title.clone() })).collect();
        rows.push((cx.name(*account), cx.color(*account), blocks, false));
    }
    for (label, c, blocks, ghost) in rows {
        ui.add_space(6.0);
        let (row, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
        let p = ui.painter();
        p.circle_filled(pos2(row.left() + 4.0, row.center().y), 4.0, c);
        look::text_cut(p, pos2(row.left() + 14.0, row.center().y), Align2::LEFT_CENTER, &label, fonts::regular(12.0), t::muted(), name_w - 20.0);
        let track = Rect::from_min_size(pos2(row.left() + name_w, row.top()), vec2(grid_w, 24.0));
        p.rect_filled(track, 4.0, t::panel());
        for (a, b, text) in blocks {
            let (x0, x1) = (x_of(track.left(), a), x_of(track.left(), b));
            if x1 - x0 < 1.0 {
                continue;
            }
            let block = Rect::from_min_max(pos2(x0, track.top() + 3.0), pos2(x1, track.bottom() - 3.0));
            if ghost {
                look::dashed_rect(p, block, c, 1.5);
            } else {
                p.rect_filled(block, 4.0, look::mix(c, t::panel(), 0.3));
            }
            look::text_cut(&p.with_clip_rect(block), pos2(block.left() + 6.0, block.center().y), Align2::LEFT_CENTER, &text, fonts::regular(11.0), t::text(), block.width() - 8.0);
        }
    }
}

/// The timeline's first hour around the invitation's start, and that hour as a local time.
fn timeline_hours(ev: &CalendarEvent) -> (i64, i64) {
    let day = time::local_day(ev.start);
    let start_hour = (time::local(ev.start) - day * 86_400).div_euclid(3600);
    let first = (start_hour - 2).clamp(0, 24 - TIMELINE_HOURS);
    (first, day * 86_400 + first * 3600)
}

/// What each account's calendars take in the timeline's hours.
fn timeline_rows(all: &[Source<'_>], ev: &CalendarEvent) -> Vec<(AccountId, Vec<(i64, i64, String)>)> {
    let (_, from_local) = timeline_hours(ev);
    let (from, to) = (time::utc_of_local(from_local), time::utc_of_local(from_local + TIMELINE_HOURS * 3600));
    all.iter().map(|s| (s.account, clashes(std::slice::from_ref(s), from, to, &ev.uid, &TzRules).into_iter().map(|c| (c.start, c.end, c.title)).collect())).collect()
}

/// A time proposed: a day and two times, here; `None` when one isn't one, or it ends first.
fn proposal(date: &str, start: &str, end: &str) -> Option<(i64, i64)> {
    let day = parse_date(date)?;
    let (a, b) = (time::parse_clock(start)?, time::parse_clock(end)?);
    let (s, e) = (time::utc_of_local(day * 86_400 + a), time::utc_of_local(day * 86_400 + b));
    (e > s).then_some((s, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mailalm_model::pim::UtcOnly;

    const GOOGLE: &str = "BEGIN:VCALENDAR\nMETHOD:REQUEST\nBEGIN:VEVENT\nDTSTART:20261125T140000Z\nDTEND:20261125T150000Z\nUID:abc@google.com\n\
ORGANIZER;CN=Ann:mailto:ann@gmail.example\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@videotron.ca\nSUMMARY:Standup\n\
LOCATION:Room 4\nEND:VEVENT\nEND:VCALENDAR\n";

    #[test]
    fn an_invitation_read_offers_its_own_time_to_change() {
        let inv = mailalm_model::pim::ical::parse(GOOGLE, &UtcOnly);
        let state = InvitationState::read(Ok(Box::new(inv)));
        let InvitationState::Ready(r) = state else { panic!("read") };
        assert!(r.send, "the reply is ticked by default");
        assert_eq!(main_event(&r.invitation).map(|e| e.title.as_str()), Some("Standup"));
        assert!(parse_date(&r.proposal_date).is_some());
        assert!(matches!(InvitationState::read(Err("no".into())), InvitationState::Failed(_)));
    }

    #[test]
    fn an_update_says_what_changes() {
        let old = CalendarEvent { title: "Standup".into(), start: 0, end: 3600, location: "Room 4".into(), ..CalendarEvent::default() };
        let new = CalendarEvent { start: 3600, end: 7200, location: "Room 5".into(), ..old.clone() };
        let c = changes(&old, &new);
        assert_eq!(c.len(), 2);
        assert!(c[1].contains("Room 4 → Room 5"));
        assert!(proposal("2026-11-25", "15:00", "14:00").is_none());
        assert!(proposal("2026-11-25", "14:00", "15:00").is_some());
    }

    #[test]
    fn the_panel_says_why_a_meeting_message_was_refused() {
        use mailalm_model::pim::trust::{Refusal, Verdict, Warning};
        let other = Sender { address: "updates@calendar-mail.example", is_me: false };
        let refused = |refusal: Refusal| Verdict { refusal: Some(refusal), warnings: Vec::new() };
        // A cancellation from someone else than the calendar's organizer: red, and who sent it.
        let bands = trust_bands(Method::Cancel, &refused(Refusal::NotTheOrganizer), "Quarterly planning", Some("Ana Lima"), Some("ana@studio.example"), &other);
        assert_eq!(bands.len(), 1);
        assert_eq!(bands[0].tone, Tone::Danger);
        assert!(bands[0].text.contains("Quarterly planning") && bands[0].text.contains("Ana Lima"));
        assert!(bands[0].under.as_deref().is_some_and(|u| u.contains("updates@calendar-mail.example")));
        // Every refusal says something, for every method that can bring it.
        for (method, refusal) in [
            (Method::Request, Refusal::NotTheOrganizer),
            (Method::Request, Refusal::YouOrganize),
            (Method::Request, Refusal::Outdated),
            (Method::Cancel, Refusal::YouOrganize),
            (Method::Cancel, Refusal::Outdated),
            (Method::Cancel, Refusal::NotTheOrganizer),
            (Method::Reply, Refusal::NotYourMeeting),
            (Method::Reply, Refusal::NotFromTheGuest),
            (Method::Counter, Refusal::NotFromTheGuest),
        ] {
            let bands = trust_bands(method, &refused(refusal), "Standup", None, None, &other);
            assert!(bands.len() == 1 && !bands[0].text.is_empty(), "{method:?} {refusal:?}");
        }
        // The user's own answer or meeting, as kept in Sent: nothing to say.
        let me = Sender { address: "me@mail.example", is_me: true };
        assert!(trust_bands(Method::Reply, &refused(Refusal::NotYourMeeting), "Standup", None, None, &me).is_empty());
        assert!(trust_bands(Method::Request, &refused(Refusal::YouOrganize), "Standup", None, None, &me).is_empty());
        // A sender who isn't the organizer it names: a warning, alone or beside an older update.
        let warned = |refusal: Option<Refusal>| Verdict { refusal, warnings: vec![Warning::SenderNotOrganizer] };
        let bands = trust_bands(Method::Request, &warned(None), "Board review", None, Some("ceo@studio.example"), &Sender { address: "events@promo.example", is_me: false });
        assert_eq!(bands.iter().map(|b| b.tone).collect::<Vec<_>>(), vec![Tone::Warn]);
        assert!(bands[0].text.contains("events@promo.example") && bands[0].text.contains("ceo@studio.example"));
        assert_eq!(trust_bands(Method::Request, &warned(Some(Refusal::Outdated)), "Standup", None, Some("ann@studio.example"), &other).len(), 2);
        // A refusal that says more replaces the warning.
        assert_eq!(trust_bands(Method::Cancel, &warned(Some(Refusal::NotTheOrganizer)), "Standup", Some("Ann"), Some("ann@studio.example"), &other).len(), 1);
        // Allowed, from the organizer: nothing.
        assert!(trust_bands(Method::Request, &Verdict::default(), "Standup", None, Some("ann@studio.example"), &other).is_empty());
    }

    #[test]
    fn the_engine_refusals_are_keys_of_the_table() {
        use mailalm_model::pim::trust::Refusal;
        for r in [Refusal::YouOrganize, Refusal::NotTheOrganizer, Refusal::Outdated, Refusal::NotYourMeeting, Refusal::NotFromTheGuest] {
            assert!(ENGINE_REFUSALS.contains(&mailalm_engine::refusal_text(r)), "{r:?}");
        }
    }
}
