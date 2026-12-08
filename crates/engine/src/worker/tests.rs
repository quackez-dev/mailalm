//! The worker's clock: what is due when, on a server that pushes new mail (IDLE) and on one that
//! doesn't.

use std::time::{Duration, Instant};

use mailalm_model::later::{FollowUp, Later, Mark, Snoozed};

use super::*;

#[test]
fn without_idle_the_inbox_is_looked_at_every_three_minutes() {
    let t0 = Instant::now();
    let mut c = Clock::new(t0);
    assert_eq!(c.due(t0 + Duration::from_secs(60), false), None);
    assert_eq!(c.due(t0 + CHECK_EVERY, false), Some(Job::Check));
    assert_eq!(c.next(t0, false, None), t0 + CHECK_EVERY);
    // With IDLE, not by the clock: when the server says so.
    assert_eq!(c.due(t0 + CHECK_EVERY, true), None);
    assert_eq!(c.next(t0, true, None), t0 + SYNC_ALL_EVERY);
    // Every folder every half hour either way, which looks for new mail too.
    assert_eq!(c.due(t0 + SYNC_ALL_EVERY, true), Some(Job::SyncAll));
    c.done(Job::SyncAll, t0 + SYNC_ALL_EVERY);
    assert_eq!(c.due(t0 + SYNC_ALL_EVERY + Duration::from_secs(1), false), None);
    assert_eq!(c.next(t0 + SYNC_ALL_EVERY, false, None), t0 + SYNC_ALL_EVERY + CHECK_EVERY);
}

#[test]
fn a_change_the_server_tells_of_is_looked_at_soon_but_not_in_a_loop() {
    let t0 = Instant::now();
    let mut c = Clock::new(t0);
    let told = t0 + Duration::from_secs(600);
    c.want_check(told, MIN_CHECK_GAP);
    assert_eq!(c.due(told, true), Some(Job::Check), "long after the last look: at once");
    c.done(Job::Check, told);
    assert_eq!(c.check_at, None);
    // Told again right after: once the gap has passed, and the wait ends for it.
    let again = told + Duration::from_secs(2);
    c.want_check(again, MIN_CHECK_GAP);
    assert_eq!(c.due(again, true), None);
    assert_eq!(c.next(again, true, None), told + MIN_CHECK_GAP);
    assert_eq!(c.due(told + MIN_CHECK_GAP, true), Some(Job::Check));
    // IDLE lost the connection: opened again a minute after the last look at the soonest.
    let checked = told + MIN_CHECK_GAP;
    c.done(Job::Check, checked);
    let lost = checked + Duration::from_secs(5);
    c.want_check(lost, RETRY_GAP);
    assert_eq!(c.due(lost, false), None);
    assert_eq!(c.next(lost, false, None), checked + RETRY_GAP);
    assert_eq!(c.due(checked + RETRY_GAP, false), Some(Job::Check));
}

#[test]
fn what_is_snoozed_or_followed_ends_the_wait_when_due() {
    let mut waiting = Later::default();
    assert_eq!(later_in(&waiting, 1_000), None, "nothing waiting: no wait ended for it");
    waiting.snoozed.push(Snoozed { mark: Mark::default(), until: 1_600, since: 900 });
    waiting.follow_ups.push(FollowUp {
        mark: Mark::default(),
        thread: String::new(),
        folder: "INBOX".into(),
        uid: 1,
        by: 1_300,
        since: 900,
        fired: false,
    });
    assert_eq!(later_in(&waiting, 1_000), Some(Duration::from_secs(300)));
    for f in &mut waiting.follow_ups {
        f.fired = true;
    }
    assert_eq!(later_in(&waiting, 1_000), Some(Duration::from_secs(600)), "a reminder given is not waited for");
    assert_eq!(later_in(&waiting, 2_000), Some(Duration::ZERO), "due already");

    let t0 = Instant::now();
    let c = Clock::new(t0);
    // Due now: looked at a minute after the last look at the soonest (what can't be done yet, a
    // snoozed message whose folder isn't listed, is not tried in a loop).
    assert_eq!(c.next(t0, true, Some(Duration::ZERO)), t0 + later::EVERY);
    assert_eq!(c.next(t0, true, Some(Duration::from_secs(300))), t0 + Duration::from_secs(300));
    // Far off, or too far for the clock: the half-hourly sync comes first.
    assert_eq!(c.next(t0, true, Some(Duration::from_secs(86_400))), t0 + SYNC_ALL_EVERY);
    assert_eq!(c.next(t0, true, Some(Duration::MAX)), t0 + SYNC_ALL_EVERY);
}
