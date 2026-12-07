//! R46 / V14: a rate limit or a gateway outage at Sign-in (429, 500, 502, 503,
//! 504), answered with any page, backs the Mac off and never faults or ends
//! the link; the excluded statuses and refusals stay terminal. Each case runs
//! the real sign-in client, refresh owner, lease source and SQLite enrollment
//! store, and ends on the real Central over Turmoil TCP.
//!
//! The dial loop waits the named `Retry-After` (at least one second) or the
//! 30-second fallback. A welcomed socket whose renewal meets a transient answer
//! keeps serving on its existing lease and does not ask again before that
//! lease's deadline. The scripted Sign-in's 300-second replay window decides
//! whether a retry after a lost rotation converges or retires the enrollment.

use std::time::Duration;

use central_link_client::{EnrollmentEnd, LinkFault};
use router_clock::ClockInstant;
use switchboard_central_link::link_policy::LinkStatus;
use switchboard_machine_enrollment::EnrollmentEnd as StoredEnding;

use super::{
    renewal_rig::{RenewalRig, UNNAMED_RETRY},
    renewal_sign_in::{
        Delivery, FamilyEffect, FamilySnapshot, GatewayPage, INITIAL_REFRESH, SignInExchange,
        SignInStep, TerminalAnswer,
    },
    renewal_simulation_cases::{
        ROTATED_REFRESH, assert_ended_and_never_redialed, assert_exchange,
        assert_one_rotation_kept, config, run_renewal_case,
    },
};

const REPLAY_WINDOW: Duration = Duration::from_secs(300);
const SECOND_REFRESH: &str = "sim-refresh-2";
/// The dial loop's floor under a `Retry-After` of zero.
const MIN_LEASE_RETRY: Duration = Duration::from_secs(1);
/// Central's welcome deadline for the fixture's 600-second access token, and
/// the link's renewal 60 seconds before it.
const WELCOME_LIFETIME: Duration = Duration::from_secs(600);
const RENEWAL_LEAD: Duration = Duration::from_secs(60);
/// The link client's heartbeat cadence; the socket wakes at least this often.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(20);
/// The link client's first redial backoff after its socket closes.
const FIRST_REDIAL: Duration = Duration::from_secs(1);
/// The longest redial backoff the link client may add after its socket closes.
const REDIAL_ALLOWANCE: Duration = Duration::from_secs(30);

const fn transient(status: u16, retry_after: Option<u64>, page: GatewayPage) -> SignInStep {
    SignInStep::Transient {
        status,
        retry_after,
        page,
    }
}

/// One transient answer that had no effect on the family; the driver must
/// arm exactly one lease retry `delay` later and keep the stored secret.
async fn outlast_dial_transient(rig: &RenewalRig, exchange: &SignInExchange, delay: Duration) {
    assert_exchange(
        exchange,
        INITIAL_REFRESH,
        FamilyEffect::None,
        Delivery::Unavailable,
    );
    let retry = rig.next_lease_retry().await;
    assert_eq!(retry, exchange.at.after(delay), "{exchange:?}");
    rig.assert_stored_refresh(1, INITIAL_REFRESH).await;
    rig.advance_to(retry);
}

#[test]
fn every_transient_status_backs_off_the_dial_loop_and_recovers_without_a_fault() {
    let schedule = [
        (transient(429, Some(0), GatewayPage::Empty), MIN_LEASE_RETRY),
        (transient(500, None, GatewayPage::Html), UNNAMED_RETRY),
        (
            transient(502, Some(7), GatewayPage::OversizedHtml),
            Duration::from_secs(7),
        ),
        (
            transient(503, Some(41), GatewayPage::Html),
            Duration::from_secs(41),
        ),
        (
            transient(504, None, GatewayPage::OversizedHtml),
            UNNAMED_RETRY,
        ),
    ];
    run_renewal_case(42, move |clock, central| async move {
        let mut steps: Vec<_> = schedule.iter().map(|(step, _)| *step).collect();
        steps.push(SignInStep::Answer);
        let mut rig = RenewalRig::start(clock, central, config(REPLAY_WINDOW, steps)).await;
        for (_, delay) in schedule {
            let exchange = rig.sign_in.next_exchange().await;
            outlast_dial_transient(&rig, &exchange, delay).await;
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

/// The rotation commits at Sign-in but its answer is lost; the Mac's retry
/// meets a transient answer naming `retry_after`, so its next retry presents
/// the replaced token `30 + retry_after` seconds after the rotation.
async fn lose_rotation_then_back_off(rig: &mut RenewalRig, retry_after: Duration) -> ClockInstant {
    let cut = rig.sign_in.next_exchange().await;
    assert_exchange(&cut, INITIAL_REFRESH, FamilyEffect::Rotated, Delivery::Cut);
    let retry = rig.next_lease_retry().await;
    assert_eq!(retry, cut.at.after(UNNAMED_RETRY));
    rig.assert_stored_refresh(1, INITIAL_REFRESH).await;
    rig.advance_to(retry);
    let unavailable = rig.sign_in.next_exchange().await;
    assert_eq!(unavailable.at, retry);
    outlast_dial_transient(rig, &unavailable, retry_after).await;
    assert_eq!(
        rig.sign_in.family().await,
        FamilySnapshot {
            current: ROTATED_REFRESH.to_owned(),
            rotations: 1,
            revoked: false,
        },
        "the transient answer had no effect on the committed rotation"
    );
    cut.at
}

/// The backed-off retry lands exactly on the replay window's inclusive edge.
#[test]
fn a_lost_rotation_retried_at_exactly_the_replay_window_keeps_the_same_successor() {
    run_renewal_case(42, |clock, central| async move {
        let steps = vec![
            SignInStep::CommitThenCut,
            transient(502, Some(270), GatewayPage::Html),
            SignInStep::Answer,
        ];
        let mut rig = RenewalRig::start(clock, central, config(REPLAY_WINDOW, steps)).await;
        let rotated_at = lose_rotation_then_back_off(&mut rig, Duration::from_secs(270)).await;
        let replay = rig.sign_in.next_exchange().await;
        assert_eq!(
            replay.at.saturating_duration_since(rotated_at),
            REPLAY_WINDOW
        );
        assert_exchange(
            &replay,
            INITIAL_REFRESH,
            FamilyEffect::Replayed,
            Delivery::Answered,
        );
        assert_one_rotation_kept(&mut rig).await;
        rig.close().await;
    });
}

/// The backed-off retry lands one second past the replay window.
#[test]
fn a_lost_rotation_retried_one_second_past_the_replay_window_retires_the_enrollment() {
    run_renewal_case(42, |clock, central| async move {
        let steps = vec![
            SignInStep::CommitThenCut,
            transient(504, Some(271), GatewayPage::Empty),
            SignInStep::Answer,
        ];
        let mut rig = RenewalRig::start(clock, central, config(REPLAY_WINDOW, steps)).await;
        let rotated_at = lose_rotation_then_back_off(&mut rig, Duration::from_secs(271)).await;
        let late = rig.sign_in.next_exchange().await;
        assert_eq!(
            late.at.saturating_duration_since(rotated_at),
            REPLAY_WINDOW + Duration::from_secs(1)
        );
        assert_exchange(
            &late,
            INITIAL_REFRESH,
            FamilyEffect::Refused,
            Delivery::Answered,
        );
        assert_ended_and_never_redialed(&mut rig).await;
        rig.close().await;
    });
}

/// The refused renewal left the socket welcomed on its existing lease, the
/// stored secret unchanged, and no fault published.
async fn assert_still_welcomed(rig: &mut RenewalRig) {
    let status = rig.current_status();
    assert!(matches!(status, LinkStatus::Connected { .. }), "{status:?}");
    rig.assert_never_faulted().await;
    rig.assert_stored_refresh(2, ROTATED_REFRESH).await;
    assert_eq!(rig.dials(), 1);
    rig.sign_in.assert_quiet();
}

/// The welcomed socket's renewal meets a transient `status`, naming
/// `retry_after` or nothing. The socket keeps serving on its existing lease and
/// asks for nothing more until that lease's deadline; then the dial loop asks
/// again once both the deadline and any named retry have passed.
fn welcomed_renewal_case(status: u16, retry_after: Option<u64>) {
    run_renewal_case(42, move |clock, central| async move {
        let steps = vec![
            SignInStep::Answer,
            transient(status, retry_after, GatewayPage::Html),
            SignInStep::Answer,
        ];
        let mut rig = RenewalRig::start(clock, central, config(REPLAY_WINDOW, steps)).await;
        let first = rig.sign_in.next_exchange().await;
        assert_exchange(
            &first,
            INITIAL_REFRESH,
            FamilyEffect::Rotated,
            Delivery::Answered,
        );
        rig.wait_connected().await;
        rig.wait_lease_settled(1).await;
        let deadline = first.at.after(WELCOME_LIFETIME);
        let renewal_at = first.at.after(WELCOME_LIFETIME - RENEWAL_LEAD);
        // One jump: the socket sends at most one heartbeat on the way, and
        // Central answers it while the case waits on real I/O below.
        rig.advance_to(renewal_at);

        let renewal = rig.sign_in.next_exchange().await;
        assert_eq!(renewal.at, renewal_at);
        assert_exchange(
            &renewal,
            ROTATED_REFRESH,
            FamilyEffect::None,
            Delivery::Unavailable,
        );
        rig.wait_lease_settled(2).await;
        assert_still_welcomed(&mut rig).await;

        // Past the named retry for a short `Retry-After`, still before the
        // deadline: the socket wakes and asks Sign-in for nothing.
        rig.advance_to(renewal_at.after(HEARTBEAT_INTERVAL));
        rig.wait_for_driver_poll().await;
        assert_eq!(rig.acquisitions(), 2, "the refused renewal was retried");
        assert_still_welcomed(&mut rig).await;

        rig.advance_to(deadline);
        let left = rig.wait_left_connected().await;
        assert!(matches!(left, LinkStatus::Connecting), "{left:?}");
        let backoff_until = renewal_at.after(Duration::from_secs(retry_after.unwrap_or(0)));
        let renewed = rig
            .advance_until_exchange(backoff_until.max(deadline).after(REDIAL_ALLOWANCE))
            .await;
        if backoff_until > deadline {
            assert_eq!(
                renewed.at, backoff_until,
                "the named retry outlasts the lease"
            );
        } else {
            assert_eq!(
                renewed.at,
                deadline.after(FIRST_REDIAL),
                "the lease deadline, not the elapsed retry, decides the next request"
            );
        }
        assert_exchange(
            &renewed,
            ROTATED_REFRESH,
            FamilyEffect::Rotated,
            Delivery::Answered,
        );
        rig.wait_connected().await;
        rig.assert_stored_refresh(3, SECOND_REFRESH).await;
        assert_eq!(
            rig.sign_in.family().await,
            FamilySnapshot {
                current: SECOND_REFRESH.to_owned(),
                rotations: 2,
                revoked: false,
            }
        );
        rig.assert_never_faulted().await;
        rig.sign_in.assert_script_spent().await;
        rig.sign_in.assert_quiet();
        rig.close().await;
    });
}

#[test]
fn a_renewal_retry_shorter_than_the_remaining_lease_waits_for_the_deadline() {
    welcomed_renewal_case(503, Some(10));
}

#[test]
fn a_renewal_retry_longer_than_the_remaining_lease_outlasts_the_deadline() {
    welcomed_renewal_case(503, Some(90));
}

#[test]
fn a_rate_limited_renewal_with_no_named_retry_waits_for_the_deadline() {
    welcomed_renewal_case(429, None);
}

#[test]
fn a_rate_limited_renewal_naming_a_retry_past_the_deadline_outlasts_it() {
    welcomed_renewal_case(429, Some(90));
}

#[test]
fn excluded_statuses_and_malformed_or_oversized_grants_fault_without_a_retry() {
    for answer in [
        TerminalAnswer::MalformedGrant,
        TerminalAnswer::OversizedGrant,
        TerminalAnswer::NotImplemented,
    ] {
        run_renewal_case(42, move |clock, central| async move {
            let steps = vec![SignInStep::Terminal(answer)];
            let mut rig = RenewalRig::start(clock, central, config(REPLAY_WINDOW, steps)).await;
            let exchange = rig.sign_in.next_exchange().await;
            assert_exchange(
                &exchange,
                INITIAL_REFRESH,
                FamilyEffect::None,
                Delivery::Answered,
            );
            assert_eq!(rig.wait_fault().await, LinkFault::LeaseSource, "{answer:?}");
            rig.assert_stored_refresh(1, INITIAL_REFRESH).await;
            rig.wait_for_driver_poll().await;
            assert_eq!(rig.dials(), 0, "{answer:?}");
            rig.sign_in.assert_quiet();
            rig.close().await;
        });
    }
}

#[test]
fn an_invalid_client_refusal_retires_the_enrollment() {
    run_renewal_case(42, |clock, central| async move {
        let steps = vec![SignInStep::Terminal(TerminalAnswer::InvalidClient)];
        let mut rig = RenewalRig::start(clock, central, config(REPLAY_WINDOW, steps)).await;
        let exchange = rig.sign_in.next_exchange().await;
        assert_exchange(
            &exchange,
            INITIAL_REFRESH,
            FamilyEffect::None,
            Delivery::Answered,
        );
        assert_eq!(rig.wait_ended().await, EnrollmentEnd::LeaseRefused);
        assert_eq!(
            rig.wait_stored_ending().await,
            StoredEnding::RefreshClientDisabled
        );
        assert_eq!(rig.dials(), 0);
        rig.close().await;
    });
}
