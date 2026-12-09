//! Sending (C1, PLAN.md section 8): the compose windows and what they ask, the undo bar (a
//! message sent waits for its delay, with a countdown, Undo and Send now), the scheduled messages
//! (sent when due; those whose time passed while MailALM was closed are sent at start, and said),
//! and the drafts kept on the server.
//!
//! A message handed to its account's worker is kept until the worker answers ([`InFlight`]):
//! sent, its draft is deleted (and a scheduled one leaves the schedule); not sent, its window
//! comes back (a scheduled one goes back to the schedule, with why). The drafts are saved one at
//! a time per window, each save with its own request, so that a window never makes two drafts,
//! and a draft that comes back after its message went is deleted.

use std::time::Duration;

use egui::{Align2, Frame, Id, Margin, RichText, Sense, Stroke, Ui, Vec2, vec2};
use mailalm_compose::Document;
use mailalm_engine::{Command, SizeLimit};
use mailalm_mime::Outgoing;
use mailalm_model::AccountId;

use super::MailApp;
use crate::autocomplete::{Noted, People};
use crate::compose::{self, AccountChoice, ButtonLook, Compose, ComposeAction, ComposeCtx, DraftAnswer, draw_button};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::send_queue::{Schedule, Scheduled, UndoQueue, sent_late};
use crate::settings::Settings;
use crate::theme as t;
use crate::time;

/// How long a draft's save is waited for (seconds on the interface's clock) before its window
/// is told, and given back if it was closing: a worker stopped meanwhile never answers.
const DRAFT_WAIT: f64 = 120.0;

/// A message waiting for its undo delay, with its window to bring back.
pub(super) struct Waiting {
    compose: Box<Compose>,
    message: Box<Outgoing>,
}

/// A message handed to its account's worker, kept until the worker says it was sent or not.
struct InFlight {
    account: AccountId,
    /// What was handed over: [`mailalm_engine::Event::SendFailed`] gives it back as it was,
    /// [`mailalm_engine::Event::Sent`] names it by its subject.
    message: Box<Outgoing>,
    from: Origin,
}

/// Where a message handed to a worker came from.
enum Origin {
    /// Its window, after the undo delay: brought back if the message is not sent.
    Window(Box<Compose>),
    /// The schedule: its id there, when it was due, and whether it went late (its time passed
    /// while MailALM was closed).
    Scheduled { id: u64, at: i64, late: bool },
}

/// What the main window keeps about sending.
pub(super) struct Sending {
    undo: UndoQueue<Waiting>,
    schedule: Schedule,
    /// The messages handed to the workers, until they answer.
    in_flight: Vec<InFlight>,
    /// The drafts' saves not yet answered: request, and the window it is for.
    draft_requests: Vec<(u64, u64)>,
    next_request: u64,
    /// Windows scheduled while their draft was being saved: the window, and the scheduled
    /// message that is to get that draft.
    scheduled_drafts: Vec<(u64, u64)>,
    /// The interface's clock at this frame (seconds).
    clock: f64,
    /// Scheduled messages sent at start, their time passed while MailALM was closed.
    late: Vec<String>,
    /// Antidote's connector is installed (looked at once, at start).
    pub antidote: bool,
}

impl Sending {
    /// The scheduled messages kept in the cache folder; what went wrong reading them.
    pub(super) fn load() -> (Sending, Option<String>) {
        let (schedule, problem) = Schedule::load(Settings::cache_dir().join("scheduled.json"));
        let sending = Sending {
            undo: UndoQueue::default(),
            schedule,
            in_flight: Vec::new(),
            draft_requests: Vec::new(),
            next_request: 1,
            scheduled_drafts: Vec::new(),
            clock: 0.0,
            late: Vec::new(),
            antidote: mailalm_antidote::installed().is_ok(),
        };
        (sending, problem)
    }

    /// The window `compose` of a message waiting for its undo delay, or handed to its worker.
    fn window_mut(&mut self, compose: u64) -> Option<&mut Compose> {
        if let Some(p) = self.undo.iter_mut().find(|p| p.item.compose.id == compose) {
            return Some(&mut *p.item.compose);
        }
        self.in_flight.iter_mut().find_map(|f| match &mut f.from {
            Origin::Window(c) if c.id == compose => Some(&mut **c),
            _ => None,
        })
    }

    /// The message handed to `account`'s worker that an answer is about: the one given back
    /// (not sent), else the oldest with this subject (sent).
    fn take_in_flight(&mut self, account: AccountId, message: Option<&Outgoing>, subject: &str) -> Option<InFlight> {
        let at = match message {
            Some(m) => self.in_flight.iter().position(|f| f.account == account && *f.message == *m),
            None => self.in_flight.iter().position(|f| f.account == account && f.message.subject == subject),
        }?;
        Some(self.in_flight.remove(at))
    }

    /// CraftTools: D-1. What has not left yet and would be lost if MailALM closed now, in the
    /// order the closing dialog lists it: the messages in their undo delay, those handed to their
    /// workers, then the windows (`composes`) whose draft is being saved or that have changes
    /// their draft lacks. Not the scheduled messages: they are kept on disk.
    pub(super) fn unsent(&self, composes: &[Compose]) -> Vec<Unsent> {
        let first = |o: &Outgoing| o.to.iter().chain(&o.cc).chain(&o.bcc).next().map(|p| p.display().to_owned());
        let mut out = Vec::new();
        for p in self.undo.iter() {
            let left = (p.due - self.clock).max(0.0).ceil() as u64;
            let m = &p.item.message;
            out.push(Unsent { account: p.item.compose.account, subject: m.subject.trim().to_owned(), to: first(&**m), window: Some(p.item.compose.id), state: UnsentState::Undo(left) });
        }
        for f in &self.in_flight {
            let window = match &f.from {
                Origin::Window(c) => Some(c.id),
                Origin::Scheduled { .. } => None,
            };
            out.push(Unsent { account: f.account, subject: f.message.subject.trim().to_owned(), to: first(&*f.message), window, state: UnsentState::Sending });
        }
        for c in composes {
            let state = if c.closing || c.draft_saving.is_some() {
                UnsentState::SavingDraft
            } else if c.unsaved() {
                UnsentState::Unsaved
            } else {
                continue;
            };
            let to = c.first_recipient().map(|p| p.display().to_owned());
            out.push(Unsent { account: c.account, subject: c.subject().trim().to_owned(), to, window: Some(c.id), state });
        }
        out
    }

    /// CraftTools: D-1. Some messages are scheduled (kept on disk, said by the closing dialog).
    pub(super) fn has_scheduled(&self) -> bool {
        !self.schedule.list().is_empty()
    }

    /// CraftTools: UI-7. What an account has waiting, that removing it drops: its windows
    /// (`composes`), its messages in their undo delay or handed to its worker, its scheduled
    /// messages.
    pub(super) fn account_waiting(&self, composes: &[Compose], account: AccountId) -> AccountWaiting {
        let mut scheduled: Vec<i64> = self.schedule.list().iter().filter(|s| s.account == account).map(|s| s.at).collect();
        scheduled.sort_unstable();
        AccountWaiting {
            undo: self.undo.iter().filter(|p| p.item.compose.account == account).count(),
            in_flight: self.in_flight.iter().filter(|f| f.account == account).count(),
            scheduled,
            windows: composes.iter().filter(|c| c.account == account).count(),
        }
    }
}

/// CraftTools: UI-7. What an account has waiting ([`Sending::account_waiting`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct AccountWaiting {
    pub undo: usize,
    pub in_flight: usize,
    /// The scheduled messages' times, the first first.
    pub scheduled: Vec<i64>,
    pub windows: usize,
}

/// The scheduled times named in the removal's list; the others are "…".
const TIMES_SHOWN: usize = 3;

impl AccountWaiting {
    /// The lines of the removal's dialog, each with its icon: nothing when nothing waits.
    pub(super) fn lines(&self) -> Vec<(Icon, String)> {
        let mut out = Vec::new();
        match self.undo {
            0 => {}
            1 => out.push((Icon::Send, tr("1 message being sent (Undo period)").to_owned())),
            n => out.push((Icon::Send, trf!("{count} messages being sent (Undo period)", count = n))),
        }
        match self.in_flight {
            0 => {}
            1 => out.push((Icon::Send, tr("1 message handed to the server, not yet confirmed").to_owned())),
            n => out.push((Icon::Send, trf!("{count} messages handed to the server, not yet confirmed", count = n))),
        }
        if !self.scheduled.is_empty() {
            let mut times: Vec<String> = self.scheduled.iter().take(TIMES_SHOWN).map(|at| time::long(*at)).collect();
            if self.scheduled.len() > TIMES_SHOWN {
                times.push("…".to_owned());
            }
            let times = times.join(", ");
            out.push(match self.scheduled.len() {
                1 => (Icon::Clock, trf!("1 scheduled message ({times})", times = times)),
                n => (Icon::Clock, trf!("{count} scheduled messages ({times})", count = n, times = times)),
            });
        }
        match self.windows {
            0 => {}
            1 => out.push((Icon::Mail, tr("1 open message window").to_owned())),
            n => out.push((Icon::Mail, trf!("{count} open message windows", count = n))),
        }
        out
    }
}

/// CraftTools: D-1. Something that has not left yet, as the closing dialog lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Unsent {
    pub account: AccountId,
    pub subject: String,
    /// The first recipient, for a message without a subject.
    pub to: Option<String>,
    /// Its window, if it has one (a scheduled message being sent has none).
    pub window: Option<u64>,
    pub state: UnsentState,
}

/// CraftTools: D-1. Where something that has not left yet is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UnsentState {
    /// In its undo delay: the seconds left.
    Undo(u64),
    /// Handed to its account's worker, its answer not in yet.
    Sending,
    /// Its draft being saved, the answer not in yet (a window open, or closed).
    SavingDraft,
    /// A window open with changes its draft lacks.
    Unsaved,
}

impl MailApp {
    /// A compose window for `o` from `account`: `doc` is its text when the caller built it (a new
    /// message, a reply, a forward). The account's signature goes in.
    pub(super) fn compose(&mut self, account: AccountId, o: Outgoing, doc: Option<Document>) {
        let id = self.next_compose;
        self.next_compose += 1;
        let mut c = Compose::new(id, account, &o, None, doc, self.settings.plain_text);
        c.put_signature(self.settings.writing(account));
        self.composes.push(c);
        self.create_menu = None;
    }

    pub(super) fn compose_windows(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.sending.clock = ctx.input(|i| i.time);
        self.drafts_overdue();
        if self.composes.iter().any(|c| c.draft_saving.is_some()) {
            // A closed window waits for its draft's answer: looked at again even when nothing happens.
            ctx.request_repaint_after(Duration::from_secs(5));
        }
        if !self.composes.is_empty() || !self.pim.editors.is_empty() {
            self.pim.refresh_book(&self.boxes, &self.settings.forgotten_addresses);
        }
        let accounts: Vec<AccountChoice> = self
            .ws
            .accounts()
            .iter()
            .map(|a| AccountChoice { id: a.id, name: a.name.clone(), address: a.address.clone(), color: t::account(a.color), limit: SizeLimit::of(a.provider) })
            .collect();
        let mut results: Vec<(usize, ComposeAction)> = Vec::new();
        let noted = {
            let book = &self.pim.book;
            let senders = &self.senders;
            let suggest = |typed: &str| book.suggest(typed, 8);
            let picture = |address: &str| senders.person_picture(address);
            let people = People::new(&suggest, &picture);
            // CraftTools: UI-4. Who corresponds with an account, from its cached mail.
            let boxes = &self.boxes;
            let known = |account: AccountId, address: &str| boxes.account(account).is_some_and(|s| s.knows(address));
            let cx = ComposeCtx {
                accounts: &accounts,
                writing: &self.settings.writing,
                people: &people,
                antidote: self.sending.antidote,
                anti_oups: self.settings.anti_oups,
                undo_delay: self.settings.undo_delay(),
                known: &known,
            };
            for (n, c) in self.composes.iter_mut().enumerate() {
                if c.closing {
                    continue;
                }
                let a = c.show(&ctx, &cx);
                if !matches!(a, ComposeAction::None) {
                    results.push((n, a));
                }
            }
            people.noted()
        };
        self.people_noted(noted);
        // From the last, so that the indexes stay right as windows go.
        for (n, a) in results.into_iter().rev() {
            match a {
                ComposeAction::None => {}
                ComposeAction::Send(message) => {
                    let mut compose = Box::new(self.composes.remove(n));
                    compose.closing = true;
                    let delay = self.settings.undo_delay();
                    let now = ctx.input(|i| i.time);
                    let subject = message.subject.clone();
                    self.sending.undo.push(Waiting { compose, message }, now, f64::from(delay));
                    self.say(trf!("\"{subject}\" goes in {delay} seconds: Undo brings it back.", subject = subject, delay = delay));
                }
                ComposeAction::Schedule(message, at) => {
                    let draft = self.composes.get(n).and_then(|c| c.draft.clone());
                    let account = self.composes.get(n).map_or(AccountId(0), |c| c.account);
                    // A draft on another account than the sender's stays where it is.
                    let draft_id = draft.filter(|(a, _)| *a == account).map(|(_, id)| id);
                    match self.sending.schedule.add(account, at, &message, draft_id) {
                        Ok(scheduled) => {
                            let mut c = self.composes.remove(n);
                            c.close_antidote();
                            if c.draft_saving.is_some() {
                                // Its draft, saved after all, goes with the scheduled message.
                                self.sending.scheduled_drafts.push((c.id, scheduled));
                            }
                            self.say(trf!("\"{subject}\" will go on {date}. MailALM sends it then if it is running, else as soon as it starts.", subject = message.subject, date = time::long(at)));
                        }
                        Err(e) => {
                            if let Some(c) = self.composes.get_mut(n) {
                                c.reopen_with_error(e);
                            }
                        }
                    }
                }
                ComposeAction::SaveDraft(message) => self.save_draft(n, message),
                ComposeAction::Close(message) => {
                    if let Some(c) = self.composes.get_mut(n) {
                        c.close_antidote();
                    }
                    self.save_draft(n, message);
                }
                ComposeAction::Discard => {
                    let mut c = self.composes.remove(n);
                    c.close_antidote();
                    if let Some((account, id)) = c.draft.take() {
                        self.engine.send(account, Command::DeleteDraft(id));
                    }
                }
            }
        }
    }

    /// Acts on what the people fields of the windows noted: the pictures they showed are looked
    /// up, and the addresses forgotten are kept in the settings and offered no more.
    pub(super) fn people_noted(&mut self, noted: Noted) {
        for address in &noted.wanted {
            self.senders.want_person(address);
        }
        let mut forgot = false;
        for address in &noted.forgotten {
            forgot |= self.settings.forget_address(address);
        }
        if forgot {
            self.pim.rebuild_book();
            if let Err(e) = self.settings.save() {
                self.warn(e);
            }
        }
    }

    /// Asks the account's worker to keep window `n`'s draft, in place of the one saved before.
    /// While a save is under way the text waits for it: one save at a time per window.
    fn save_draft(&mut self, n: usize, message: Box<Outgoing>) {
        let Some(c) = self.composes.get_mut(n) else { return };
        if c.draft_saving.is_some() {
            c.draft_next = Some(message);
            return;
        }
        let account = c.account;
        if let Some((a, id)) = c.draft.take_if(|d| d.0 != account) {
            // Saved before from another account: deleted there.
            self.engine.send(a, Command::DeleteDraft(id));
        }
        let replace = c.draft.as_ref().map(|(_, id)| id.clone());
        let request = self.sending.next_request;
        self.sending.next_request += 1;
        // CraftTools: D-1. What this save keeps: the window's changes are in its draft once it is.
        let saving = compose::mark(&message);
        if self.engine.send(account, Command::SaveDraft { compose: request, message, replace }) {
            c.draft_saving = Some((request, self.sending.clock));
            c.saving_mark = Some(saving);
            self.sending.draft_requests.push((request, c.id));
        } else if c.closing {
            c.reopen_with_error(tr("The account is not running: the draft could not be kept on the server.").to_owned());
        } else {
            c.draft_failed(tr("The account is not running: the draft could not be kept on the server.").to_owned());
        }
    }

    /// The answer to a draft's save (`request`) from `account`: said in its window; a window
    /// closed is forgotten once its draft is kept, and shown again if it could not be. A draft
    /// whose message went meanwhile follows it: kept with a scheduled one, else deleted.
    pub(super) fn draft_saved(&mut self, account: AccountId, request: u64, result: Result<String, String>) {
        let Some(at) = self.sending.draft_requests.iter().position(|(r, _)| *r == request) else {
            if let Ok(id) = result {
                self.engine.send(account, Command::DeleteDraft(id));
            }
            return;
        };
        let (_, compose) = self.sending.draft_requests.remove(at);
        if let Some(n) = self.composes.iter().position(|c| c.id == compose) {
            let Some(c) = self.composes.get_mut(n) else { return };
            match c.draft_answered(account, request, result) {
                DraftAnswer::Old(Some(id)) => {
                    self.engine.send(account, Command::DeleteDraft(id));
                }
                DraftAnswer::Old(None) => {}
                DraftAnswer::Current(outcome) => {
                    if let Some(next) = c.draft_next.take() {
                        // The text written since: saved in its turn (a closed window waits for it).
                        self.save_draft(n, next);
                        return;
                    }
                    match (c.closing, outcome) {
                        (true, Ok(())) => {
                            let c = self.composes.remove(n);
                            self.say(trf!("\"{subject}\" was kept in Drafts.", subject = c.subject().trim()));
                        }
                        (true, Err(e)) => c.reopen_with_error(e),
                        (false, Err(e)) => c.draft_failed(e),
                        (false, Ok(())) => {}
                    }
                }
            }
            return;
        }
        if let Some(c) = self.sending.window_mut(compose) {
            // Its message waits for its delay, or went to the worker: the draft is deleted once it
            // is sent, and stays with the window if it comes back.
            c.draft_next = None;
            if let DraftAnswer::Old(Some(id)) = c.draft_answered(account, request, result) {
                self.engine.send(account, Command::DeleteDraft(id));
            }
            return;
        }
        let Ok(id) = result else { return };
        if let Some(at) = self.sending.scheduled_drafts.iter().position(|(c, _)| *c == compose) {
            let (_, scheduled) = self.sending.scheduled_drafts.remove(at);
            let sender = self.sending.schedule.list().iter().find(|s| s.id == scheduled).map(|s| s.account);
            match sender {
                // A draft on another account than the sender's stays where it is, as when it is scheduled.
                Some(a) if a != account => {}
                Some(_) => match self.sending.schedule.set_draft(scheduled, id.clone()) {
                    Ok(true) => {}
                    Ok(false) => {
                        self.engine.send(account, Command::DeleteDraft(id));
                    }
                    Err(e) => self.warn(e),
                },
                None => {
                    self.engine.send(account, Command::DeleteDraft(id));
                }
            }
            return;
        }
        // The window is gone: discarded, or its message sent.
        self.engine.send(account, Command::DeleteDraft(id));
    }

    /// The drafts' saves not answered in [`DRAFT_WAIT`]: given up waiting for, and said (a
    /// closed window comes back, its text kept); the text written since is saved.
    fn drafts_overdue(&mut self) {
        let now = self.sending.clock;
        for n in (0..self.composes.len()).rev() {
            let Some(c) = self.composes.get_mut(n) else { continue };
            if !c.draft_saving.is_some_and(|(_, asked)| now - asked > DRAFT_WAIT) {
                continue;
            }
            c.draft_saving = None;
            if let Some(next) = c.draft_next.take() {
                self.save_draft(n, next);
                continue;
            }
            let text = tr("The server has not said in two minutes whether the draft was kept: it may not be in Drafts.").to_owned();
            if c.closing {
                c.reopen_with_error(text);
            } else {
                c.draft_failed(text);
            }
        }
    }

    /// The undo delays and the scheduled times: what is due goes. Then the undo bar, the
    /// scheduled list and the late messages.
    pub(super) fn sending_tick(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        for w in self.sending.undo.take_due(now) {
            self.send_waiting(w);
        }
        match self.sending.schedule.take_due(time::now()) {
            Ok(due) => {
                for s in due {
                    self.send_scheduled(s);
                }
            }
            Err(e) => self.warn(e),
        }
        if !self.sending.undo.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if !self.sending.schedule.list().is_empty() {
            ctx.request_repaint_after(Duration::from_secs(15));
        }
        self.send_bar(&ctx);
        self.late_dialog(&ctx);
    }

    /// A message whose undo delay passed: to the account's worker, its window kept until the
    /// worker answers (its draft is deleted once the message is sent).
    fn send_waiting(&mut self, w: Waiting) {
        let Waiting { mut compose, message } = w;
        let account = compose.account;
        let subject = message.subject.clone();
        if self.engine.send(account, Command::Send(message.clone())) {
            compose.close_antidote();
            self.sending.in_flight.push(InFlight { account, message, from: Origin::Window(compose) });
            self.say(trf!("Sending \"{subject}\"…", subject = subject));
        } else {
            compose.reopen_with_error(tr("The account is not running: the message was not sent.").to_owned());
            self.composes.push(*compose);
        }
    }

    /// A scheduled message whose time came (or passed while MailALM was closed, or "Send now"),
    /// marked as being sent in the schedule: to the account's worker. It stays in the schedule,
    /// with its draft, until the worker says it was sent.
    fn send_scheduled(&mut self, s: Scheduled) {
        let Some(message) = s.message.outgoing() else {
            let (_, written) = self.sending.schedule.sent(s.id);
            if let Err(e) = written {
                self.warn(e);
            }
            self.warn(trf!("The message scheduled for {date} was damaged on disk and was not sent.", date = time::long(s.at)));
            return;
        };
        let message = Box::new(message);
        if self.engine.send(s.account, Command::Send(message.clone())) {
            let late = sent_late(s.at, time::now());
            self.sending.in_flight.push(InFlight { account: s.account, message, from: Origin::Scheduled { id: s.id, at: s.at, late } });
        } else {
            let text = trf!("The message scheduled for {date} was not sent: its account is not running.", date = time::long(s.at));
            self.back_to_schedule(s.id, &text);
            self.warn(text);
        }
    }

    /// A scheduled message not sent: back in the schedule with why (the scheduled messages list
    /// it, to send again or edit).
    fn back_to_schedule(&mut self, id: u64, problem: &str) {
        if let Err(e) = self.sending.schedule.failed(id, problem) {
            self.warn(e);
        }
    }

    /// A worker sent a message (`subject`): the one handed over leaves for good, its draft
    /// deleted (a scheduled one leaves the schedule).
    pub(super) fn message_sent(&mut self, account: AccountId, subject: String) {
        let sent = trf!("Sent: {subject}", subject = subject);
        let Some(f) = self.sending.take_in_flight(account, None, &subject) else {
            self.say(sent);
            return;
        };
        match f.from {
            Origin::Window(mut compose) => {
                // A save under way is deleted when it is answered: its window is gone.
                if let Some((a, id)) = compose.draft.take() {
                    self.engine.send(a, Command::DeleteDraft(id));
                }
                self.say(sent);
            }
            Origin::Scheduled { id, at, late } => {
                let (item, written) = self.sending.schedule.sent(id);
                if let Some(draft) = item.and_then(|s| s.draft) {
                    self.engine.send(account, Command::DeleteDraft(draft));
                }
                if let Err(e) = written {
                    self.warn(e);
                } else if late {
                    self.sending.late.push(trf!("\"{subject}\", planned for {date}", subject = subject, date = time::long(at)));
                } else {
                    self.say(trf!("Scheduled message sent: \"{subject}\".", subject = subject));
                }
            }
        }
    }

    /// A worker did not send a message: it comes back so nothing typed is lost, in its own
    /// window (its draft with it), or to the schedule, with why.
    pub(super) fn send_failed(&mut self, account: AccountId, text: String, message: Box<Outgoing>) {
        match self.sending.take_in_flight(account, Some(message.as_ref()), "").map(|f| f.from) {
            Some(Origin::Window(mut compose)) => {
                compose.reopen_with_error(text.clone());
                self.composes.push(*compose);
                self.warn(text);
            }
            Some(Origin::Scheduled { id, at, .. }) => {
                self.back_to_schedule(id, &text);
                self.warn(trf!("The message scheduled for {date} was not sent: {error} It stays in the scheduled messages: send it again, or edit it.", date = time::long(at), error = text));
            }
            None => {
                // Not one of the windows' (an MCP agent's): it opens in a window.
                let id = self.next_compose;
                self.next_compose += 1;
                let plain = message.html.is_none();
                self.composes.push(Compose::new(id, account, &message, Some(text.clone()), None, plain));
                self.warn(text);
            }
        }
    }

    /// The messages waiting for their undo delay (countdown, Undo, Send now) and the scheduled
    /// ones, above the status bar.
    fn send_bar(&mut self, ctx: &egui::Context) {
        let waiting: Vec<(u64, String, f64)> =
            self.sending.undo.iter().map(|p| (p.id, p.item.message.subject.clone(), self.sending.undo.remaining(p.id, ctx.input(|i| i.time)).unwrap_or(0.0))).collect();
        let scheduled: Vec<(u64, String, i64, bool, Option<String>)> =
            self.sending.schedule.list().iter().map(|s| (s.id, s.message.subject.clone(), s.at, s.sending, s.problem.clone())).collect();
        if waiting.is_empty() && scheduled.is_empty() {
            return;
        }
        let mut undo: Option<u64> = None;
        let mut now: Option<u64> = None;
        let mut edit: Option<u64> = None;
        let mut send_scheduled: Option<u64> = None;
        egui::Area::new(Id::unique("mailalm-send-bar")).order(egui::Order::Foreground).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -36.0)).show(ctx, |ui| {
            // The mockup's undo toast: the send icon, the countdown, Undo outlined.
            let frame = Frame::new()
                .fill(t::raised())
                .stroke(Stroke::new(1.0, t::line()))
                .corner_radius(10)
                .inner_margin(Margin { left: 16, right: 12, top: 10, bottom: 10 })
                .shadow(ui.visuals().popup_shadow);
            frame.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for (id, subject, left) in &waiting {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        let (icon, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        icons::paint(ui.painter(), icon, Icon::Send, t::accent_text());
                        let subject = if subject.trim().is_empty() { tr("(no subject)") } else { subject.as_str() };
                        let seconds = left.ceil() as u64;
                        let text = trf!("Sending \"{subject}\" in {seconds} s", subject = subject, seconds = seconds);
                        ui.label(RichText::new(text).font(fonts::regular(13.0)).color(t::text()));
                        if draw_button(ui, None, tr("Undo"), false, &ButtonLook::outlined(t::accent_text())).clicked() {
                            undo = Some(*id);
                        }
                        if draw_button(ui, None, tr("Send now"), false, &ButtonLook::text(t::muted())).clicked() {
                            now = Some(*id);
                        }
                    });
                }
                if !scheduled.is_empty() {
                    let count = scheduled.len();
                    let label = if count == 1 { tr("1 scheduled message").to_owned() } else { trf!("{count} scheduled messages", count = count) };
                    let _ = ui.menu_button(label, |ui| {
                        ui.label(RichText::new(tr("Sent by MailALM at their time if it is running, else as soon as it starts.")).size(11.5).color(t::faint()));
                        for (id, subject, at, sending, problem) in &scheduled {
                            ui.horizontal(|ui| {
                                ui.label(format!("{} · {}", time::long(*at), if subject.trim().is_empty() { tr("(no subject)") } else { subject.as_str() }));
                                if *sending {
                                    // Handed to the account: it stays here until it is sent.
                                    ui.label(RichText::new(tr("Sending…")).color(t::faint()));
                                    return;
                                }
                                if let Some(problem) = problem {
                                    ui.label(RichText::new(tr("Not sent")).color(t::warn())).on_hover_text(problem.as_str());
                                }
                                if ui.small_button(tr("Edit")).on_hover_text(tr("Take it out of the schedule, back in its window")).clicked() {
                                    edit = Some(*id);
                                    ui.close();
                                }
                                if ui.small_button(tr("Send now")).clicked() {
                                    send_scheduled = Some(*id);
                                    ui.close();
                                }
                            });
                        }
                    });
                }
            });
        });
        if let Some(id) = undo
            && let Some(w) = self.sending.undo.take(id)
        {
            let mut c = *w.compose;
            c.reopen(tr("Not sent. Change it and send it again, or discard it."));
            self.composes.push(c);
        }
        if let Some(id) = now
            && let Some(w) = self.sending.undo.take(id)
        {
            self.send_waiting(w);
        }
        if let Some(id) = send_scheduled {
            match self.sending.schedule.start(id) {
                Ok(Some(s)) => self.send_scheduled(Scheduled { at: time::now(), ..s }),
                Ok(None) => {}
                Err(e) => self.warn(e),
            }
        }
        if let Some(id) = edit {
            match self.sending.schedule.take(id) {
                Ok(Some(s)) => match s.message.outgoing() {
                    Some(message) => {
                        let cid = self.next_compose;
                        self.next_compose += 1;
                        let mut c = Compose::new(cid, s.account, &message, None, None, message.html.is_none());
                        c.draft = s.draft.map(|d| (s.account, d));
                        c.reopen(tr("Taken out of the schedule: send it, or schedule it again."));
                        self.composes.push(c);
                    }
                    None => self.warn(tr("This scheduled message was damaged on disk.")),
                },
                Ok(None) => {}
                Err(e) => self.warn(e),
            }
        }
    }

    /// The scheduled messages sent at start, their time passed while MailALM was closed.
    fn late_dialog(&mut self, ctx: &egui::Context) {
        if self.sending.late.is_empty() {
            return;
        }
        let mut ok = false;
        let m = egui::Modal::new(Id::unique("mailalm-sent-late")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.heading(tr("Scheduled messages sent late"));
            ui.add_space(6.0);
            ui.label(tr("Their time passed while MailALM was closed: MailALM sent them as it started, just now."));
            ui.add_space(6.0);
            for line in &self.sending.late {
                ui.label(RichText::new(line).strong());
            }
            ui.add_space(10.0);
            if ui.button(tr("OK")).clicked() {
                ok = true;
            }
        });
        if ok || m.should_close() {
            self.sending.late.clear();
        }
    }

    /// CraftTools: D-1. Before MailALM closes: the messages in their undo delay go now (`send`),
    /// or go back to their windows, kept as drafts; every window with changes its draft lacks, or
    /// a save under way, is closed and kept as a draft (a window the user did not send is never
    /// sent). Their answers come as usual: a window kept is forgotten, one not kept comes back.
    pub(super) fn settle_for_closing(&mut self, send: bool) {
        // The ids first: the queue's borrow ends before each message is taken out.
        let ids: Vec<u64> = self.sending.undo.iter().map(|p| p.id).collect();
        for id in ids {
            let Some(w) = self.sending.undo.take(id) else { continue };
            if send {
                self.send_waiting(w);
            } else {
                let Waiting { mut compose, message } = w;
                // Still closing: forgotten once its draft is kept, back if it is not.
                compose.close_antidote();
                self.composes.push(*compose);
                let n = self.composes.len() - 1;
                self.save_draft(n, message);
            }
        }
        for n in 0..self.composes.len() {
            let Some(c) = self.composes.get_mut(n) else { continue };
            if c.closing || (c.draft_saving.is_none() && !c.unsaved()) {
                continue;
            }
            match c.draft_message() {
                Ok(o) => {
                    c.close_antidote();
                    c.closing = true;
                    self.save_draft(n, Box::new(o));
                }
                // It stays open, with why: MailALM does not close.
                Err(e) => c.draft_failed(trf!("The draft could not be kept: {error}", error = e)),
            }
        }
    }

    /// Forgets what an account removed had waiting.
    pub(super) fn forget_sending(&mut self, account: AccountId) {
        if let Err(e) = self.sending.schedule.forget(account) {
            self.warn(e);
        }
        // CraftTools: UI-7. Dropped, not sent: the windows of the messages handed over or in their
        // undo delay end their conversation with Antidote, and their drafts' saves are forgotten.
        let mut windows: Vec<u64> = Vec::new();
        for f in self.sending.in_flight.iter_mut().filter(|f| f.account == account) {
            if let Origin::Window(c) = &mut f.from {
                c.close_antidote();
                windows.push(c.id);
            }
        }
        self.sending.in_flight.retain(|f| f.account != account);
        loop {
            // The id is taken first: the search's borrow ends before the message is taken out.
            let next = self.sending.undo.iter().find(|p| p.item.compose.account == account).map(|p| p.id);
            let Some(id) = next else { break };
            if let Some(mut w) = self.sending.undo.take(id) {
                w.compose.close_antidote();
                windows.push(w.compose.id);
            }
        }
        windows.extend(self.composes.iter().filter(|c| c.account == account).map(|c| c.id));
        self.sending.draft_requests.retain(|(_, c)| !windows.contains(c));
        let left: Vec<u64> = self.sending.schedule.list().iter().map(|s| s.id).collect();
        self.sending.scheduled_drafts.retain(|(_, s)| left.contains(s));
    }
}

#[cfg(test)]
mod tests {
    use mailalm_model::Person;

    use super::*;

    fn empty() -> Sending {
        Sending {
            undo: UndoQueue::default(),
            schedule: Schedule::default(),
            in_flight: Vec::new(),
            draft_requests: Vec::new(),
            next_request: 1,
            scheduled_drafts: Vec::new(),
            clock: 100.0,
            late: Vec::new(),
            antidote: false,
        }
    }

    fn message(subject: &str, to: &str) -> Outgoing {
        Outgoing { subject: subject.into(), to: vec![Person { name: String::new(), address: to.into() }], ..Outgoing::default() }
    }

    /// CraftTools: D-1. What closing MailALM would lose: the messages in their undo delay and
    /// those handed to their workers, the windows with changes their draft lacks and those
    /// waiting for their draft's save; not a window untouched, nor one whose draft has it all.
    #[test]
    fn what_has_not_left_is_listed_before_closing() {
        let mut s = empty();
        let mut waiting = Compose::new(1, AccountId(1), &message("Budget", "sam@example.com"), None, None, true);
        waiting.closing = true;
        s.undo.push(Waiting { compose: Box::new(waiting), message: Box::new(message("Budget", "sam@example.com")) }, 96.2, 10.0);
        let handed = Compose::new(2, AccountId(2), &message("", "zoe@studio.example"), None, None, true);
        s.in_flight.push(InFlight { account: AccountId(2), message: Box::new(message("", "zoe@studio.example")), from: Origin::Window(Box::new(handed)) });
        s.in_flight.push(InFlight { account: AccountId(1), message: Box::new(message("Later", "sam@example.com")), from: Origin::Scheduled { id: 4, at: 0, late: false } });

        let fresh = Compose::new(5, AccountId(1), &Outgoing::default(), None, None, true);
        let written = Compose::new(6, AccountId(1), &message("Notes", "sam@example.com"), Some("Not sent.".into()), None, true);
        let mut closed = Compose::new(7, AccountId(2), &Outgoing::default(), None, None, true);
        closed.closing = true;
        closed.draft_saving = Some((3, 90.0));
        let mut kept = Compose::new(8, AccountId(1), &message("Kept", "sam@example.com"), Some("Not sent.".into()), None, true);
        assert!(kept.unsaved(), "nothing kept yet");
        kept.draft_saving = Some((9, 95.0));
        kept.saving_mark = Some(compose::mark(&kept.draft_message().expect("a draft")));
        assert_eq!(kept.draft_answered(AccountId(1), 9, Ok("d-1".into())), DraftAnswer::Current(Ok(())));
        assert!(!kept.unsaved(), "its draft has it all");

        let item = |account: u32, subject: &str, to: Option<&str>, window: Option<u64>, state: UnsentState| Unsent {
            account: AccountId(account),
            subject: subject.to_owned(),
            to: to.map(str::to_owned),
            window,
            state,
        };
        assert_eq!(
            s.unsent(&[fresh, written, closed, kept]),
            vec![
                item(1, "Budget", Some("sam@example.com"), Some(1), UnsentState::Undo(7)),
                item(2, "", Some("zoe@studio.example"), Some(2), UnsentState::Sending),
                item(1, "Later", Some("sam@example.com"), None, UnsentState::Sending),
                item(1, "Notes", Some("sam@example.com"), Some(6), UnsentState::Unsaved),
                item(2, "", None, Some(7), UnsentState::SavingDraft),
            ]
        );
        assert!(!s.has_scheduled());
    }

    /// CraftTools: UI-7. Removing an account lists what it has waiting, each kind once, with the
    /// scheduled messages' times; nothing when nothing waits.
    #[test]
    fn what_an_account_has_waiting_is_listed_before_removing_it() {
        let mut s = empty();
        let mine = AccountId(1);
        let window = |id: u64, account: AccountId| Compose::new(id, account, &message("Notes", "sam@example.com"), None, None, true);
        s.undo.push(Waiting { compose: Box::new(window(1, mine)), message: Box::new(message("Budget", "sam@example.com")) }, 100.0, 10.0);
        s.undo.push(Waiting { compose: Box::new(window(2, AccountId(2))), message: Box::new(message("Other", "sam@example.com")) }, 100.0, 10.0);
        s.in_flight.push(InFlight { account: AccountId(2), message: Box::new(message("Other", "sam@example.com")), from: Origin::Scheduled { id: 1, at: 0, late: false } });
        for (account, at) in [(mine, 3_000_000), (AccountId(2), 1_000_000), (mine, 2_000_000)] {
            s.schedule.add(account, at, &Outgoing::default(), None).expect("kept in memory");
        }
        let windows = [window(3, mine), window(4, mine), window(5, AccountId(2))];
        let w = s.account_waiting(&windows, mine);
        assert_eq!(w, AccountWaiting { undo: 1, in_flight: 0, scheduled: vec![2_000_000, 3_000_000], windows: 2 });
        let lines: Vec<String> = w.lines().into_iter().map(|(_, text)| text).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "1 message being sent (Undo period)");
        assert!(lines[1].starts_with("2 scheduled messages (") && lines[1].contains(", "), "{}", lines[1]);
        assert_eq!(lines[2], "2 open message windows");
        assert!(s.account_waiting(&[], AccountId(3)).lines().is_empty(), "nothing waits");
    }
}
