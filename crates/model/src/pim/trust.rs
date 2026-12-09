//! Whether a meeting message received by mail may change the calendar (R-2). Anyone can write
//! one, with any UID, ORGANIZER and SEQUENCE: an update or a cancellation is taken only from the
//! organizer the calendar already has for the meeting, never for a meeting the user organizes,
//! never older than what the calendar has; a guest's answer only for the guest who sent it, in a
//! meeting the user organizes.
//!
//! The verdict says why a message is refused, and what the user should be told beside one that
//! isn't ([`Warning`]), for the interface to say it.

use super::Event;
use super::ical::Method;

/// Why a meeting message received may not change the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// It changes or cancels a meeting the user organizes: only the user does.
    YouOrganize,
    /// Its organizer isn't the one the calendar has for the meeting (or the calendar's event
    /// has none: it is no one's meeting).
    NotTheOrganizer,
    /// It is older than the meeting the calendar has (a lower `SEQUENCE`).
    Outdated,
    /// A guest's answer to a meeting the user doesn't organize, or one the calendar lacks.
    NotYourMeeting,
    /// A guest's answer that doesn't come from a guest of the meeting, or isn't the sender's own.
    NotFromTheGuest,
}

/// What the user should be told about a message that may change the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warning {
    /// An update or a cancellation whose sender (its `From`) isn't the organizer it names. Google
    /// Calendar and Outlook send some for the organizer from other addresses; a forger can name
    /// any organizer.
    SenderNotOrganizer,
}

/// What [`check`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// Why the calendar may not take it in; `None`: it may.
    pub refusal: Option<Refusal>,
    pub warnings: Vec<Warning>,
}

impl Verdict {
    /// The calendar may take it in.
    pub fn allowed(&self) -> bool {
        self.refusal.is_none()
    }

    /// Why the user may not answer the invitation. An older one may be answered: the answer is
    /// about the meeting as the calendar has it, which the invitation doesn't change.
    pub fn answer_refusal(&self) -> Option<Refusal> {
        self.refusal.filter(|r| *r != Refusal::Outdated)
    }
}

/// The event of `events` a message about `received` is checked against: the same event (or
/// occurrence); else, for an occurrence, its series; else, for a series, one of its occurrences
/// (a calendar read a window at a time keeps those alone). `None` when the calendar lacks it.
pub fn stored_for<'a>(events: &'a [Event], received: &Event) -> Option<&'a Event> {
    if received.uid.is_empty() {
        return None;
    }
    let same_uid = |e: &&Event| e.uid == received.uid;
    events.iter().filter(same_uid).find(|e| e.recurrence_id == received.recurrence_id).or_else(|| {
        if received.recurrence_id.is_some() {
            events.iter().filter(same_uid).find(|e| e.recurrence_id.is_none())
        } else {
            events.iter().find(same_uid)
        }
    })
}

/// Whether `received`, in a message of `method` sent by `sender` (its `From` address; `None`
/// when not known, as for an answer the user gives in the calendar), may change the calendar,
/// which has `stored` for it ([`stored_for`]).
///
/// An invitation not in the calendar yet may be answered whoever sent it. An update or a
/// cancellation of one it has is taken from the organizer it has alone, never for a meeting
/// the user organizes, never with a lower `SEQUENCE` than the same event's. A guest's answer (or proposal) is taken
/// only in a meeting the user organizes, from a guest of it, for that guest.
pub fn check(method: Method, received: &Event, stored: Option<&Event>, sender: Option<&str>) -> Verdict {
    let mut warnings = Vec::new();
    let refusal = match method {
        Method::Reply | Method::Counter => match stored {
            Some(s) if s.is_organizer => {
                let guest = sender.map(str::trim).filter(|g| !g.is_empty());
                match guest {
                    Some(g) if s.attendee(g).is_some() && received.attendee(g).is_some() => None,
                    _ => Some(Refusal::NotFromTheGuest),
                }
            }
            _ => Some(Refusal::NotYourMeeting),
        },
        _ => {
            if let Some(s) = sender
                && !received.organizer.as_ref().is_some_and(|o| o.is(s))
            {
                warnings.push(Warning::SenderNotOrganizer);
            }
            match stored {
                None => None,
                Some(s) if s.is_organizer => Some(Refusal::YouOrganize),
                Some(s) if !same_organizer(s, received) => Some(Refusal::NotTheOrganizer),
                // A sequence counts for its own event: an occurrence's isn't its series'.
                Some(s) if s.recurrence_id == received.recurrence_id && received.sequence < s.sequence => Some(Refusal::Outdated),
                Some(_) => None,
            }
        }
    };
    Verdict { refusal, warnings }
}

/// Both name the same organizer (an address, any case).
fn same_organizer(a: &Event, b: &Event) -> bool {
    match (&a.organizer, &b.organizer) {
        (Some(x), Some(y)) => !x.email.trim().is_empty() && x.is(&y.email),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pim::Attendee;
    use crate::pim::Response;

    fn meeting() -> Event {
        Event {
            uid: "m1@calendar.example".into(),
            start: 1_000,
            end: 2_000,
            organizer: Some(Attendee::new("ann@studio.example", "Ann")),
            attendees: vec![Attendee::new("ann@studio.example", "Ann"), Attendee::new("me@mail.example", ""), Attendee::new("zoe@studio.example", "Zoe")],
            sequence: 2,
            ..Event::default()
        }
    }

    #[test]
    fn updates_and_cancellations_come_from_the_organizer_the_calendar_has() {
        let stored = meeting();
        let ok = check(Method::Request, &Event { sequence: 3, start: 5_000, ..meeting() }, Some(&stored), Some("Ann@Studio.example"));
        assert_eq!(ok, Verdict { refusal: None, warnings: Vec::new() });
        // A guest who knows the UID cancels, naming themselves organizer, or the real one.
        let forged = Event { organizer: Some(Attendee::new("zoe@studio.example", "")), ..meeting() };
        assert_eq!(check(Method::Cancel, &forged, Some(&stored), Some("zoe@studio.example")).refusal, Some(Refusal::NotTheOrganizer));
        let named = check(Method::Cancel, &meeting(), Some(&stored), Some("zoe@studio.example"));
        assert_eq!((named.refusal, named.warnings), (None, vec![Warning::SenderNotOrganizer]));
        // An older update.
        let older = check(Method::Request, &Event { sequence: 1, ..meeting() }, Some(&stored), Some("ann@studio.example"));
        assert_eq!((older.refusal, older.answer_refusal()), (Some(Refusal::Outdated), None), "not taken in, but answered");
        // A meeting the user organizes is the user's alone.
        let mine = Event { is_organizer: true, ..meeting() };
        assert_eq!(check(Method::Cancel, &meeting(), Some(&mine), Some("ann@studio.example")).answer_refusal(), Some(Refusal::YouOrganize));
        // A personal event with the same UID is no one's meeting.
        let personal = Event { organizer: None, attendees: Vec::new(), ..meeting() };
        assert_eq!(check(Method::Request, &meeting(), Some(&personal), None).refusal, Some(Refusal::NotTheOrganizer));
        // Not in the calendar yet: an invitation, answered whoever sent it.
        assert!(check(Method::Request, &meeting(), None, None).allowed());
    }

    #[test]
    fn an_answer_counts_for_the_guest_who_sent_it() {
        let mine = Event { is_organizer: true, ..meeting() };
        let mut answer = meeting();
        answer.attendees = vec![Attendee { response: Response::Accepted, ..Attendee::new("zoe@studio.example", "") }];
        assert!(check(Method::Reply, &answer, Some(&mine), Some("zoe@studio.example")).allowed());
        assert_eq!(check(Method::Reply, &answer, Some(&mine), Some("eve@elsewhere.example")).refusal, Some(Refusal::NotFromTheGuest));
        assert_eq!(check(Method::Reply, &answer, Some(&mine), Some("me@mail.example")).refusal, Some(Refusal::NotFromTheGuest), "not the sender's own answer");
        assert_eq!(check(Method::Reply, &answer, Some(&mine), None).refusal, Some(Refusal::NotFromTheGuest));
        assert_eq!(check(Method::Reply, &answer, Some(&meeting()), Some("zoe@studio.example")).refusal, Some(Refusal::NotYourMeeting));
        assert_eq!(check(Method::Reply, &answer, None, Some("zoe@studio.example")).refusal, Some(Refusal::NotYourMeeting));
    }

    #[test]
    fn the_stored_event_is_the_same_one_else_its_series_or_an_occurrence() {
        let series = meeting();
        let moved = Event { recurrence_id: Some(1_000), start: 1_500, ..meeting() };
        let other = Event { uid: "other@calendar.example".into(), ..meeting() };
        let events = vec![other.clone(), series.clone(), moved.clone()];
        assert_eq!(stored_for(&events, &moved), Some(&moved));
        assert_eq!(stored_for(&events, &Event { recurrence_id: Some(9_000), ..meeting() }), Some(&series));
        assert_eq!(stored_for(&events, &series), Some(&series));
        assert_eq!(stored_for(std::slice::from_ref(&moved), &series), Some(&moved));
        assert_eq!(stored_for(&events, &Event { uid: String::new(), ..meeting() }), None);
        assert_eq!(stored_for(&[other], &series), None);
    }
}
