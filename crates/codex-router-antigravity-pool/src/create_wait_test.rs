use super::{
    AccountSlotEvent, DoorEpoch, ModelFamily, Ordering, PoolError, ProfileProbes, bind_profiles,
    enrolled_profiles, test_clock,
};
use crate::DEFAULT_CREATE_WAIT_BUDGET;
use central_engine_test_support::reach::ReachTracker;
use futures_util::poll;
use hegel::generators as gs;
use router_clock::RuntimeClock;
use std::{collections::VecDeque, sync::Arc, time::Duration};

#[derive(Debug, Clone, Copy)]
enum Schedule {
    Fifo,
    Cancel,
    CancelOnRelease,
    Timeout,
    Retire,
    ExhaustBoth,
    ExhaustOne,
    OtherFamilyIdle,
    OtherFamilyExhausted,
}

const SCHEDULES: [Schedule; 9] = [
    Schedule::Fifo,
    Schedule::Cancel,
    Schedule::CancelOnRelease,
    Schedule::Timeout,
    Schedule::Retire,
    Schedule::ExhaustBoth,
    Schedule::ExhaustOne,
    Schedule::OtherFamilyIdle,
    Schedule::OtherFamilyExhausted,
];

impl Schedule {
    fn mixes_families(self) -> bool {
        matches!(self, Self::OtherFamilyIdle | Self::OtherFamilyExhausted)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Fifo => "fifo after 15 seconds",
            Self::Cancel => "cancel parked",
            Self::CancelOnRelease => "cancel notified",
            Self::Timeout => "independent timeout",
            Self::Retire => "retirement",
            Self::ExhaustBoth => "none eligible",
            Self::ExhaustOne => "one eligible",
            Self::OtherFamilyIdle => "other family claims idle profile",
            Self::OtherFamilyExhausted => "other family immediately ineligible",
        }
    }
}

async fn exercise_waiters(schedule: Schedule, reverse: bool, hold_secs: u64, commit: bool) {
    if schedule.mixes_families() {
        return exercise_other_family(schedule, reverse).await;
    }
    let clock = test_clock();
    let cli = Arc::new(ProfileProbes::default());
    let (_root, pool, ids) = enrolled_profiles(clock.clone(), cli.clone()).await;
    bind_profiles(&pool, ids);
    let reserve = |family, budget| pool.select_and_reserve_waiting(family, budget);
    let (one, two) = tokio::join!(
        reserve(ModelFamily::ThirdParty, DEFAULT_CREATE_WAIT_BUDGET),
        reserve(ModelFamily::ThirdParty, DEFAULT_CREATE_WAIT_BUDGET)
    );
    let (mut first, mut second) = (one.unwrap(), two.unwrap());
    assert_ne!(first.id(), second.id());
    if reverse {
        std::mem::swap(&mut first, &mut second);
    }
    // Both usage snapshots are stale, so an accidental probe would run both commands.
    clock.advance(Duration::from_secs(301)).unwrap();

    // Oracle: active quota marks exclude a slot for Gemini alone. Only the
    // surviving tickets can take the remaining profiles, in release order.
    let exhausted = match schedule {
        Schedule::ExhaustBoth => vec![first.id(), second.id()],
        Schedule::ExhaustOne => vec![second.id()],
        _ => Vec::new(),
    };
    for &id in &exhausted {
        pool.inspector(id).unwrap().coded_exhaustion("gemini");
    }
    cli.calls.store(0, Ordering::SeqCst);
    cli.usage_calls.store(0, Ordering::SeqCst);
    let probes = || {
        (
            cli.calls.load(Ordering::SeqCst),
            cli.usage_calls.load(Ordering::SeqCst),
        )
    };
    let short = Duration::from_secs(10);
    let mut third = Box::pin(reserve(
        ModelFamily::Gemini,
        if matches!(schedule, Schedule::Timeout) {
            short
        } else {
            DEFAULT_CREATE_WAIT_BUDGET
        },
    ));
    if exhausted.len() == 2 {
        assert!(matches!(
            poll!(&mut third),
            std::task::Poll::Ready(Err(PoolError::NoEligible(_)))
        ));
        assert_eq!(probes(), (0, 0));
        return;
    }
    let mut fourth = Box::pin(reserve(ModelFamily::Gemini, DEFAULT_CREATE_WAIT_BUDGET));
    assert!(poll!(&mut third).is_pending());
    assert!(poll!(&mut fourth).is_pending());
    assert_eq!(probes(), (0, 0));
    let mut tickets = VecDeque::from([(3, third), (4, fourth)]);
    if matches!(schedule, Schedule::Retire) {
        for (id, door_epoch) in ids.into_iter().zip([DoorEpoch(1), DoorEpoch(2)]) {
            pool.transition_slot(id, AccountSlotEvent::ProcessExited { door_epoch })
                .unwrap();
        }
        for (_, mut waiter) in tickets.into_iter().rev() {
            assert!(matches!(
                poll!(&mut waiter),
                std::task::Poll::Ready(Err(PoolError::EndpointRetired))
            ));
        }
        assert_eq!(probes(), (0, 0));
        return;
    }
    if matches!(schedule, Schedule::Timeout) {
        clock.advance(short).unwrap();
        let (_, mut expired) = tickets.pop_front().unwrap();
        assert!(matches!(
            poll!(&mut expired),
            std::task::Poll::Ready(Err(PoolError::Busy))
        ));
        clock.advance(short).unwrap();
    } else {
        if matches!(schedule, Schedule::Cancel) {
            drop(tickets.pop_front());
        }
        clock.advance(Duration::from_secs(hold_secs)).unwrap();
    }
    for (_, waiter) in tickets.iter_mut().rev() {
        assert!(poll!(waiter).is_pending());
    }
    assert_eq!(probes(), (0, 0));
    let released = first.id();
    if commit {
        first.commit_to_live_session();
    }
    drop(first);
    if matches!(schedule, Schedule::CancelOnRelease) {
        drop(tickets.pop_front());
    }
    let (position, next) = tickets.pop_front().unwrap();
    // Give a barging follower a chance to take the free slot first.
    for (_, waiter) in &mut tickets {
        assert!(poll!(waiter).is_pending());
    }
    let claimed = next.await.unwrap();
    assert_eq!(claimed.id(), released, "ticket {position}");
    assert_eq!(probes(), (1, 1));
    if let Some((_, mut last)) = tickets.pop_front() {
        assert!(poll!(&mut last).is_pending());
        assert_eq!(probes(), (1, 1));
        if exhausted.is_empty() {
            let id = second.id();
            drop(second);
            assert_eq!(last.await.unwrap().id(), id);
        } else {
            drop(claimed);
            assert_eq!(last.await.unwrap().id(), released);
        }
    }
}

async fn exercise_other_family(schedule: Schedule, reverse: bool) {
    let (waiting, other) = if reverse {
        (ModelFamily::ThirdParty, ModelFamily::Gemini)
    } else {
        (ModelFamily::Gemini, ModelFamily::ThirdParty)
    };
    let clock = test_clock();
    let cli = Arc::new(ProfileProbes::default());
    let (_root, pool, ids) = enrolled_profiles(clock.clone(), cli.clone()).await;
    bind_profiles(&pool, ids);
    let reserve = |family| pool.select_and_reserve_waiting(family, DEFAULT_CREATE_WAIT_BUDGET);
    let first = reserve(waiting).await.unwrap();
    let remaining = ids.into_iter().find(|id| *id != first.id()).unwrap();
    let second = if matches!(schedule, Schedule::OtherFamilyExhausted) {
        let held = reserve(waiting).await.unwrap();
        assert_eq!(held.id(), remaining);
        pool.set_session_family("empty".into(), other);
        for id in ids {
            pool.inspector(id).unwrap().coded_exhaustion("empty");
        }
        Some(held)
    } else {
        pool.set_session_family("empty".into(), waiting);
        pool.inspector(remaining).unwrap().coded_exhaustion("empty");
        None
    };

    let start = clock.monotonic_now();
    cli.calls.store(0, Ordering::SeqCst);
    cli.usage_calls.store(0, Ordering::SeqCst);
    let mut parked = Box::pin(reserve(waiting));
    // Poll the head first, then wait until its active probes have finished.
    tokio::select! {
        biased;
        _ = &mut parked => panic!("the first family should be waiting for its profile"),
        _round = pool.probe_round.lock() => {}
    }
    let idle_count = usize::from(second.is_none());
    assert_eq!(cli.calls.load(Ordering::SeqCst), idle_count);
    // An independent caller must finish in its first probe round. If it
    // parks instead, the round lock is free while its result is pending.
    let result = tokio::select! {
        biased;
        result = reserve(other) => result,
        _round = pool.probe_round.lock() => panic!("other family blocked behind a parked caller"),
    };
    let claimed = if second.is_some() {
        assert!(matches!(result, Err(PoolError::NoEligible(_))));
        None
    } else {
        let guard = result.unwrap();
        assert_eq!(guard.id(), remaining);
        Some(guard)
    };
    assert_eq!(clock.monotonic_now(), start);
    assert_eq!(cli.calls.load(Ordering::SeqCst), 2 * idle_count);
    assert_eq!(cli.usage_calls.load(Ordering::SeqCst), 0);
    assert!(poll!(&mut parked).is_pending());
    let released = first.id();
    drop(first);
    assert_eq!(parked.await.unwrap().id(), released);
    drop((second, claimed));
}

#[tokio::test]
async fn third_party_claims_idle_profile_while_gemini_waits() {
    exercise_other_family(Schedule::OtherFamilyIdle, false).await;
}

#[tokio::test]
async fn third_party_reports_no_eligible_profile_while_gemini_waits() {
    exercise_other_family(Schedule::OtherFamilyExhausted, false).await;
}

#[tokio::test]
async fn both_family_heads_wake_but_only_one_takes_each_released_profile() {
    let cli = Arc::new(ProfileProbes::default());
    let (_root, pool, ids) = enrolled_profiles(test_clock(), cli.clone()).await;
    bind_profiles(&pool, ids);
    let reserve = |family| pool.select_and_reserve_waiting(family, DEFAULT_CREATE_WAIT_BUDGET);
    let first = reserve(ModelFamily::Gemini).await.unwrap();
    let second = reserve(ModelFamily::ThirdParty).await.unwrap();
    let mut gemini = Box::pin(reserve(ModelFamily::Gemini));
    let mut third_party = Box::pin(reserve(ModelFamily::ThirdParty));
    assert!(poll!(&mut gemini).is_pending());
    assert!(poll!(&mut third_party).is_pending());
    cli.calls.store(0, Ordering::SeqCst);

    let released = first.id();
    drop(first);
    let (winner, mut waiting) = tokio::select! {
        guard = &mut gemini => (guard.unwrap(), third_party),
        guard = &mut third_party => (guard.unwrap(), gemini),
    };
    assert_eq!(winner.id(), released);
    assert!(poll!(&mut waiting).is_pending());
    assert_eq!(cli.calls.load(Ordering::SeqCst), 1);

    let remaining = second.id();
    drop(second);
    assert_eq!(waiting.await.unwrap().id(), remaining);
    assert_ne!(winner.id(), remaining);
}

#[tokio::test]
async fn two_simultaneous_creates_release_to_waiters_in_order() {
    assert_eq!(DEFAULT_CREATE_WAIT_BUDGET, Duration::from_secs(60));
    for schedule in SCHEDULES {
        // The two named regressions start with Gemini. Pin the reverse direction here.
        exercise_waiters(schedule, schedule.mixes_families(), 25, false).await;
    }
}

#[tokio::test]
async fn a_release_during_an_idle_probe_acquires_a_fresh_verified_lease() {
    use super::{AntigravityCliPort, Probe, Usage};
    use std::path::Path;
    use tokio::sync::Notify;

    #[derive(Default)]
    struct HeldProbe {
        cli: ProfileProbes,
        entered: Notify,
        release: Notify,
    }

    impl AntigravityCliPort for HeldProbe {
        fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>> {
            Box::pin(async move {
                if home.ends_with("second") && self.cli.calls.load(Ordering::SeqCst) >= 2 {
                    self.entered.notify_one();
                    self.release.notified().await;
                    return Ok(None);
                }
                self.cli.status(home).await
            })
        }

        fn usage<'a>(&'a self, home: &'a Path) -> Probe<'a, Usage> {
            self.cli.usage(home)
        }
    }
    let cli = Arc::new(HeldProbe::default());
    let (_root, pool, ids) = enrolled_profiles(test_clock(), cli.clone()).await;
    bind_profiles(&pool, ids);
    let held = pool.select_and_reserve(ModelFamily::Gemini).await.unwrap();
    assert_eq!(held.id(), ids[0]);
    let release = async {
        cli.entered.notified().await;
        assert_eq!(cli.cli.calls.load(Ordering::SeqCst), 2);
        drop(held);
        cli.release.notify_one();
    };
    let (claim, ()) = tokio::join!(pool.select_and_reserve(ModelFamily::Gemini), release);
    assert_eq!(claim.unwrap().id(), ids[0]);
    assert_eq!(cli.cli.calls.load(Ordering::SeqCst), 3);
}

#[test]
fn generated_waiter_lifetimes_preserve_fifo_and_family_eligibility() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut reach = ReachTracker::new(&SCHEDULES.map(Schedule::label));
    hegel::Hegel::new(|case| {
        let schedule = case.draw(gs::sampled_from(&SCHEDULES[..]));
        let reverse = case.draw(gs::booleans());
        let seconds = case.draw(gs::integers::<u64>().min_value(16).max_value(59));
        let commit = case.draw(gs::booleans());
        runtime.block_on(exercise_waiters(schedule, reverse, seconds, commit));
        reach.mark(schedule.label());
    })
    .settings(hegel::Settings::new().test_cases(64).seed(Some(0xa681)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
