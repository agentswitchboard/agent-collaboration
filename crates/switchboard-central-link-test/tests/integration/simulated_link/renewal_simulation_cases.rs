//! The Mac's enrollment renewal across a sign-in answer stalled past the real
//! 30-second sign-in wait, lost answers, transient unavailability, and seeded
//! fault schedules. Each case runs the real sign-in client, refresh owner,
//! lease source and SQLite enrollment store, and ends on the real Central over
//! Turmoil TCP.
//!
//! The scripted Sign-in's replay window is a parameter here. Sign-in's actual
//! server-side replay window is validated on the `switchboard-public` side
//! (`verification-standard.md`). After a stalled answer the Mac retries 60
//! seconds after the original request (the 30-second sign-in wait, then the
//! 30-second retry with no `Retry-After`), so these cases converge only when
//! that window is at least 60 seconds.
#![expect(
    clippy::panic,
    reason = "A schedule that names a non-transient step is a broken case."
)]

use std::{future::Future, sync::Arc, time::Duration};

use central_link_client::EnrollmentEnd;
use collaboration_central_tokio::test_support::MachineLinkFixture;
use router_clock::ManualClock;
use switchboard_machine_enrollment::EnrollmentEnd as StoredEnding;
use tokio::sync::watch;

use super::{
    CENTRAL, MAC,
    fault_dice::FaultDice,
    renewal_rig::{RenewalRig, SIGN_IN_WAIT, UNNAMED_RETRY},
    renewal_sign_in::{
        Delivery, FamilyEffect, FamilySnapshot, INITIAL_REFRESH, SignInConfig, SignInExchange,
        SignInStep,
    },
    serve_central,
};

pub(super) const ROTATED_REFRESH: &str = "sim-refresh-1";
/// Longer than the Mac's 60-second retry after a stalled answer.
const REPLAY_WINDOW_ABOVE_RETRY: Duration = Duration::from_secs(90);
/// Shorter than that retry: the retry arrives after the family forgot it.
const REPLAY_WINDOW_BELOW_RETRY: Duration = Duration::from_secs(45);
const SWEEP_SEEDS: u64 = 16;

pub(super) fn run_renewal_case<Case, Running>(seed: u64, case: Case)
where
    Case: FnOnce(Arc<ManualClock>, Arc<MachineLinkFixture>) -> Running + 'static,
    Running: Future<Output = ()> + 'static,
{
    let clock = Arc::new(ManualClock::new("2030-03-17T17:46:40Z".parse().unwrap()));
    let mut simulation = turmoil::Builder::new()
        .enable_tokio_io()
        .rng_seed(seed)
        .simulation_duration(Duration::from_secs(300))
        .build();
    let (ready, mut central) = watch::channel(None);
    let (stop, stopped) = watch::channel(false);
    let (closed, mut central_closed) = watch::channel(false);
    simulation.host(CENTRAL, {
        let clock = clock.clone();
        move || {
            serve_central(
                clock.clone(),
                None,
                ready.clone(),
                stopped.clone(),
                closed.clone(),
            )
        }
    });
    simulation.client(MAC, async move {
        let fixture = central.wait_for(Option::is_some).await?.clone().unwrap();
        case(clock, fixture).await;
        stop.send_replace(true);
        let _ = central_closed.wait_for(|closed| *closed).await?;
        Ok(())
    });
    let outcome = simulation.run();
    assert!(outcome.is_ok(), "seed {seed}: {outcome:?}");
}

pub(super) fn config(replay_window: Duration, steps: Vec<SignInStep>) -> SignInConfig {
    SignInConfig {
        replay_window,
        revoked: false,
        steps,
    }
}

pub(super) fn assert_exchange(
    exchange: &SignInExchange,
    presented: &str,
    effect: FamilyEffect,
    delivery: Delivery,
) {
    assert_eq!(
        (
            exchange.presented.as_str(),
            exchange.effect,
            exchange.delivery
        ),
        (presented, effect, delivery),
        "{exchange:?}"
    );
}

/// Lets the Mac's real sign-in wait expire on a held answer, then moves the
/// clock to the driver's next lease request, which still presents the
/// replaced token: 30 seconds of sign-in wait plus the 30-second retry.
///
/// The endpoint stalls refusals too, so the held answer must be the one that
/// rotated the family: otherwise the retry presents a token that was never
/// replaced and nothing here would test the replay window.
async fn outlast_stalled_answer(rig: &RenewalRig, stalled: &SignInExchange) {
    assert_exchange(
        stalled,
        INITIAL_REFRESH,
        FamilyEffect::Rotated,
        Delivery::Stalled,
    );
    rig.assert_sign_in_wait_armed(stalled.at);
    rig.advance_to(stalled.at.after(SIGN_IN_WAIT));
    let retry = rig.next_lease_retry().await;
    assert_eq!(retry, stalled.at.after(SIGN_IN_WAIT + UNNAMED_RETRY));
    // The lost answer left the stored credential untouched.
    rig.assert_stored_refresh(1, INITIAL_REFRESH).await;
    assert_eq!(rig.dials(), 0);
    // Read before the clock reaches the retry, so the retry cannot have run:
    // the stalled answer rotated the family and nothing has revoked it yet.
    assert_eq!(
        rig.sign_in.family().await,
        FamilySnapshot {
            current: ROTATED_REFRESH.to_owned(),
            rotations: 1,
            revoked: false,
        },
        "the stalled answer rotated the family before the Mac gave up"
    );
    rig.advance_to(retry);
}

pub(super) async fn assert_one_rotation_kept(rig: &mut RenewalRig) {
    rig.wait_connected().await;
    rig.assert_stored_refresh(2, ROTATED_REFRESH).await;
    assert_eq!(
        rig.sign_in.family().await,
        FamilySnapshot {
            current: ROTATED_REFRESH.to_owned(),
            rotations: 1,
            revoked: false,
        }
    );
    assert_eq!(rig.dials(), 1, "one dial after one renewal");
    rig.assert_never_faulted().await;
    rig.sign_in.assert_script_spent().await;
    rig.sign_in.assert_quiet();
}

/// The refused key is retired in SQLite and the driver never asks for it again.
pub(super) async fn assert_ended_and_never_redialed(rig: &mut RenewalRig) {
    assert_eq!(rig.wait_ended().await, EnrollmentEnd::LeaseRefused);
    assert_eq!(rig.wait_stored_ending().await, StoredEnding::RefreshRefused);
    let acquired = rig.acquisitions();
    for _ in 0..4 {
        rig.wait_for_driver_poll().await;
        rig.advance_to(rig.now().after(UNNAMED_RETRY));
    }
    rig.wait_for_driver_poll().await;
    assert_eq!(
        rig.acquisitions(),
        acquired,
        "the retired key was leased again"
    );
    assert_eq!(rig.dials(), 0, "the retired key was dialed");
    rig.sign_in.assert_quiet();
}

#[test]
fn a_refresh_answer_stalled_past_the_sign_in_wait_converges_on_the_replayed_rotation() {
    run_renewal_case(42, |clock, central| async move {
        let steps = vec![SignInStep::CommitThenStall];
        let mut rig =
            RenewalRig::start(clock, central, config(REPLAY_WINDOW_ABOVE_RETRY, steps)).await;
        let stalled = rig.sign_in.next_exchange().await;
        outlast_stalled_answer(&rig, &stalled).await;

        let replay = rig.sign_in.next_exchange().await;
        assert_exchange(
            &replay,
            INITIAL_REFRESH,
            FamilyEffect::Replayed,
            Delivery::Answered,
        );
        assert!(replay.at.saturating_duration_since(stalled.at) > SIGN_IN_WAIT);
        assert_one_rotation_kept(&mut rig).await;
        rig.close().await;
    });
}

#[test]
fn a_replay_window_shorter_than_the_retry_ends_the_enrollment_instead_of_converging() {
    run_renewal_case(42, |clock, central| async move {
        let steps = vec![SignInStep::CommitThenStall];
        let mut rig =
            RenewalRig::start(clock, central, config(REPLAY_WINDOW_BELOW_RETRY, steps)).await;
        let stalled = rig.sign_in.next_exchange().await;
        outlast_stalled_answer(&rig, &stalled).await;

        // The retry presents the token the stalled rotation replaced, after
        // the family stopped remembering it.
        let late = rig.sign_in.next_exchange().await;
        assert!(
            late.at.saturating_duration_since(stalled.at) > REPLAY_WINDOW_BELOW_RETRY,
            "the retry must arrive after the replay window: {late:?}"
        );
        assert_exchange(
            &late,
            INITIAL_REFRESH,
            FamilyEffect::Refused,
            Delivery::Answered,
        );
        assert_eq!(
            rig.sign_in.family().await,
            FamilySnapshot {
                current: ROTATED_REFRESH.to_owned(),
                rotations: 1,
                revoked: true,
            },
            "reusing the replaced token past the window revokes the family"
        );
        assert_ended_and_never_redialed(&mut rig).await;
        rig.close().await;
    });
}

#[test]
fn a_revoked_refresh_family_ends_the_enrollment_and_never_redials_its_key() {
    run_renewal_case(42, |clock, central| async move {
        let refused = SignInConfig {
            replay_window: REPLAY_WINDOW_ABOVE_RETRY,
            revoked: true,
            steps: Vec::new(),
        };
        let mut rig = RenewalRig::start(clock, central, refused).await;
        let exchange = rig.sign_in.next_exchange().await;
        assert_exchange(
            &exchange,
            INITIAL_REFRESH,
            FamilyEffect::Refused,
            Delivery::Answered,
        );
        assert_ended_and_never_redialed(&mut rig).await;
        rig.close().await;
    });
}

/// Drives one request that had no effect on the family and checks the
/// driver waits exactly `retry_after` before asking again.
async fn outlast_transient(rig: &RenewalRig, step: SignInStep, exchange: &SignInExchange) {
    let (delivery, retry_after) = match step {
        SignInStep::Unavailable {
            retry_after: Some(seconds),
        } => (Delivery::Unavailable, Duration::from_secs(seconds)),
        SignInStep::Unavailable { retry_after: None } => (Delivery::Unavailable, UNNAMED_RETRY),
        SignInStep::CutBeforeEffect => (Delivery::Cut, UNNAMED_RETRY),
        other => panic!("{other:?} is not a transient step"),
    };
    assert_exchange(exchange, INITIAL_REFRESH, FamilyEffect::None, delivery);
    let retry = rig.next_lease_retry().await;
    assert_eq!(retry, exchange.at.after(retry_after), "{step:?}");
    rig.assert_stored_refresh(1, INITIAL_REFRESH).await;
    rig.advance_to(retry);
}

#[test]
fn transient_unavailability_and_cut_requests_recover_without_a_restart_or_a_lost_secret() {
    run_renewal_case(42, |clock, central| async move {
        let transient = [
            SignInStep::Unavailable {
                retry_after: Some(7),
            },
            SignInStep::CutBeforeEffect,
            SignInStep::Unavailable { retry_after: None },
        ];
        let mut steps = transient.to_vec();
        steps.push(SignInStep::Answer);
        let mut rig =
            RenewalRig::start(clock, central, config(REPLAY_WINDOW_ABOVE_RETRY, steps)).await;
        for step in transient {
            let exchange = rig.sign_in.next_exchange().await;
            outlast_transient(&rig, step, &exchange).await;
        }
        let renewed = rig.sign_in.next_exchange().await;
        assert_exchange(
            &renewed,
            INITIAL_REFRESH,
            FamilyEffect::Rotated,
            Delivery::Answered,
        );
        assert_one_rotation_kept(&mut rig).await;
        rig.close().await;
    });
}

/// Up to three transient failures before any effect, then at most one lost
/// answer after the rotation commits, then an answered request.
fn fault_schedule(seed: u64) -> (Vec<SignInStep>, Option<SignInStep>) {
    let mut dice = FaultDice::new(seed);
    let transient = (0..dice.below(4))
        .map(|_| match dice.below(3) {
            0 => SignInStep::Unavailable {
                retry_after: Some(1 + dice.below(40)),
            },
            1 => SignInStep::Unavailable { retry_after: None },
            _ => SignInStep::CutBeforeEffect,
        })
        .collect();
    let lost = match dice.below(3) {
        0 => None,
        1 => Some(SignInStep::CommitThenCut),
        _ => Some(SignInStep::CommitThenStall),
    };
    (transient, lost)
}

#[test]
fn sixteen_seeded_renewal_fault_schedules_each_converge_on_one_rotation() {
    let mut lost_kinds = std::collections::BTreeSet::new();
    for seed in 0..SWEEP_SEEDS {
        let (transient, lost) = fault_schedule(seed);
        lost_kinds.insert(format!("{lost:?}"));
        let mut steps = transient.clone();
        steps.extend(lost);
        steps.push(SignInStep::Answer);
        run_renewal_case(seed, move |clock, central| async move {
            let mut rig =
                RenewalRig::start(clock, central, config(REPLAY_WINDOW_ABOVE_RETRY, steps)).await;
            for step in transient {
                let exchange = rig.sign_in.next_exchange().await;
                outlast_transient(&rig, step, &exchange).await;
            }
            let final_effect = match lost {
                None => FamilyEffect::Rotated,
                Some(SignInStep::CommitThenCut) => {
                    let cut = rig.sign_in.next_exchange().await;
                    assert_exchange(&cut, INITIAL_REFRESH, FamilyEffect::Rotated, Delivery::Cut);
                    let retry = rig.next_lease_retry().await;
                    assert_eq!(retry, cut.at.after(UNNAMED_RETRY), "seed {seed}");
                    rig.assert_stored_refresh(1, INITIAL_REFRESH).await;
                    rig.advance_to(retry);
                    FamilyEffect::Replayed
                }
                Some(_) => {
                    let stalled = rig.sign_in.next_exchange().await;
                    outlast_stalled_answer(&rig, &stalled).await;
                    FamilyEffect::Replayed
                }
            };
            let answered = rig.sign_in.next_exchange().await;
            assert_exchange(&answered, INITIAL_REFRESH, final_effect, Delivery::Answered);
            assert_one_rotation_kept(&mut rig).await;
            rig.close().await;
        });
    }
    assert_eq!(
        lost_kinds.len(),
        3,
        "the sweep must cover no loss, a cut answer and a stalled answer: {lost_kinds:?}"
    );
}
