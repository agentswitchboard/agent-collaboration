//! R46 / V14 on an already welcomed socket: its renewal, 60 seconds before the
//! welcome deadline, meets a transient Sign-in answer (429 or a 5xx, with or
//! without `Retry-After`) or loses the answer to a rotation Sign-in committed.
//! The socket keeps serving on its existing lease, asks Sign-in for nothing
//! more before that lease's deadline, publishes no fault, and then the dial
//! loop asks again. Each case runs the real sign-in client, refresh owner,
//! lease source and SQLite enrollment store against the real Central over
//! Turmoil TCP.

use std::time::Duration;

use central_link_client::EnrollmentEnd;
use router_clock::ClockInstant;
use switchboard_central_link::link_policy::LinkStatus;
use switchboard_machine_enrollment::EnrollmentEnd as StoredEnding;

use super::{
    renewal_rig::{RenewalRig, UNNAMED_RETRY},
    renewal_sign_in::{
        Delivery, FamilyEffect, FamilySnapshot, GatewayPage, INITIAL_REFRESH, SignInStep,
    },
    renewal_simulation_cases::{ROTATED_REFRESH, assert_exchange, config, run_renewal_case},
    transient_status_cases::{REPLAY_WINDOW, transient},
};

const SECOND_REFRESH: &str = "sim-refresh-2";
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

/// The welcomed socket's lease timeline, from the first rotation's instant.
struct WelcomedLease {
    renewal_at: ClockInstant,
    deadline: ClockInstant,
}

/// The first request rotates the family and the link is welcomed; then the
/// clock jumps once to the renewal instant. One jump means the socket sends at
/// most one heartbeat on the way, and Central answers it while the case waits
/// on real I/O afterwards.
async fn welcome_then_reach_renewal(rig: &mut RenewalRig) -> WelcomedLease {
    let first = rig.sign_in.next_exchange().await;
    assert_exchange(
        &first,
        INITIAL_REFRESH,
        FamilyEffect::Rotated,
        Delivery::Answered,
    );
    rig.wait_connected().await;
    rig.wait_lease_settled(1).await;
    let lease = WelcomedLease {
        renewal_at: first.at.after(WELCOME_LIFETIME - RENEWAL_LEAD),
        deadline: first.at.after(WELCOME_LIFETIME),
    };
    rig.advance_to(lease.renewal_at);
    lease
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

/// After the failed renewal settles, the socket stays welcomed through a
/// heartbeat wake past any short retry, asks Sign-in for nothing, and leaves
/// only at the existing deadline.
async fn hold_until_the_deadline(rig: &mut RenewalRig, lease: &WelcomedLease) {
    rig.wait_lease_settled(2).await;
    assert_still_welcomed(rig).await;
    rig.advance_to(lease.renewal_at.after(HEARTBEAT_INTERVAL));
    rig.wait_for_driver_poll().await;
    assert_eq!(rig.acquisitions(), 2, "the refused renewal was retried");
    assert_still_welcomed(rig).await;
    rig.advance_to(lease.deadline);
    let left = rig.wait_left_connected().await;
    assert!(matches!(left, LinkStatus::Connecting), "{left:?}");
}

/// The redial rotated the family again and the link is back on generation 3.
async fn assert_reconnected_on_the_second_successor(rig: &mut RenewalRig) {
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
    assert_eq!(rig.dials(), 2);
    rig.assert_never_faulted().await;
    rig.sign_in.assert_script_spent().await;
    rig.sign_in.assert_quiet();
}

/// The welcomed socket's renewal meets a transient `status`, naming
/// `retry_after` or nothing. The dial loop asks again once both the deadline
/// and any named retry have passed.
fn welcomed_renewal_case(status: u16, retry_after: Option<u64>) {
    run_renewal_case(42, move |clock, central| async move {
        let steps = vec![
            SignInStep::Answer,
            transient(status, retry_after, GatewayPage::Html),
            SignInStep::Answer,
        ];
        let mut rig = RenewalRig::start(clock, central, config(REPLAY_WINDOW, steps)).await;
        let lease = welcome_then_reach_renewal(&mut rig).await;
        let renewal = rig.sign_in.next_exchange().await;
        assert_eq!(renewal.at, lease.renewal_at);
        assert_exchange(
            &renewal,
            ROTATED_REFRESH,
            FamilyEffect::None,
            Delivery::Unavailable,
        );
        hold_until_the_deadline(&mut rig, &lease).await;

        let backoff_until = lease
            .renewal_at
            .after(Duration::from_secs(retry_after.unwrap_or(0)));
        let renewed = rig
            .advance_until_exchange(backoff_until.max(lease.deadline).after(REDIAL_ALLOWANCE))
            .await;
        if backoff_until > lease.deadline {
            assert_eq!(
                renewed.at, backoff_until,
                "the named retry outlasts the lease"
            );
        } else {
            assert_eq!(
                renewed.at,
                lease.deadline.after(FIRST_REDIAL),
                "the lease deadline, not the elapsed retry, decides the next request"
            );
        }
        assert_exchange(
            &renewed,
            ROTATED_REFRESH,
            FamilyEffect::Rotated,
            Delivery::Answered,
        );
        assert_reconnected_on_the_second_successor(&mut rig).await;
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
fn a_headerless_gateway_outage_at_renewal_waits_for_the_deadline() {
    welcomed_renewal_case(503, None);
}

#[test]
fn a_rate_limited_renewal_with_no_named_retry_waits_for_the_deadline() {
    welcomed_renewal_case(429, None);
}

#[test]
fn a_rate_limited_renewal_naming_a_retry_past_the_deadline_outlasts_it() {
    welcomed_renewal_case(429, Some(90));
}

/// The welcomed socket's renewal rotates the family at Sign-in but the answer
/// is lost. The socket holds until its deadline; the redial meets a transient
/// answer whose named retry lands `past_window` seconds after the replay
/// window's inclusive edge, measured from the lost rotation. On the edge the
/// replaced token is replayed; past it Sign-in refuses it.
async fn lose_welcomed_rotation(rig: &mut RenewalRig, lease: &WelcomedLease, past_window: u64) {
    let cut = rig.sign_in.next_exchange().await;
    assert_eq!(cut.at, lease.renewal_at);
    assert_exchange(&cut, ROTATED_REFRESH, FamilyEffect::Rotated, Delivery::Cut);
    hold_until_the_deadline(rig, lease).await;

    let redial = rig
        .advance_until_exchange(lease.deadline.after(REDIAL_ALLOWANCE))
        .await;
    assert_eq!(redial.at, lease.deadline.after(FIRST_REDIAL));
    assert_exchange(
        &redial,
        ROTATED_REFRESH,
        FamilyEffect::None,
        Delivery::Unavailable,
    );
    rig.assert_stored_refresh(2, ROTATED_REFRESH).await;
    assert_eq!(
        rig.sign_in.family().await,
        FamilySnapshot {
            current: SECOND_REFRESH.to_owned(),
            rotations: 2,
            revoked: false,
        },
        "the lost answer's rotation stands; the transient answer changed nothing"
    );
    let retry_at = cut
        .at
        .after(REPLAY_WINDOW + Duration::from_secs(past_window));
    let late = rig.advance_until_exchange(retry_at).await;
    assert_eq!(late.at, retry_at);
    let effect = if past_window == 0 {
        FamilyEffect::Replayed
    } else {
        FamilyEffect::Refused
    };
    assert_exchange(&late, ROTATED_REFRESH, effect, Delivery::Answered);
}

/// The redial's transient answer names the retry that lands the replaced
/// token's next presentation `past_window` seconds past the replay window.
fn redial_retry_for(past_window: u64) -> u64 {
    (REPLAY_WINDOW + Duration::from_secs(past_window) - RENEWAL_LEAD - FIRST_REDIAL).as_secs()
}

#[test]
fn a_welcomed_rotation_lost_then_retried_at_exactly_the_replay_window_keeps_its_successor() {
    run_renewal_case(42, |clock, central| async move {
        let steps = vec![
            SignInStep::Answer,
            SignInStep::CommitThenCut,
            transient(502, Some(redial_retry_for(0)), GatewayPage::Html),
            SignInStep::Answer,
        ];
        let mut rig = RenewalRig::start(clock, central, config(REPLAY_WINDOW, steps)).await;
        let lease = welcome_then_reach_renewal(&mut rig).await;
        lose_welcomed_rotation(&mut rig, &lease, 0).await;
        // The replay hands back the lost successor; the store keeps it.
        assert_reconnected_on_the_second_successor(&mut rig).await;
        rig.close().await;
    });
}

#[test]
fn a_welcomed_rotation_lost_then_retried_one_second_past_the_window_retires() {
    run_renewal_case(42, |clock, central| async move {
        let steps = vec![
            SignInStep::Answer,
            SignInStep::CommitThenCut,
            transient(504, Some(redial_retry_for(1)), GatewayPage::Empty),
            SignInStep::Answer,
        ];
        let mut rig = RenewalRig::start(clock, central, config(REPLAY_WINDOW, steps)).await;
        let lease = welcome_then_reach_renewal(&mut rig).await;
        lose_welcomed_rotation(&mut rig, &lease, 1).await;
        assert_eq!(
            rig.sign_in.family().await,
            FamilySnapshot {
                current: SECOND_REFRESH.to_owned(),
                rotations: 2,
                revoked: true,
            },
            "reusing the replaced token past the window revokes the family"
        );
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
        assert_eq!(rig.dials(), 1, "the retired key was dialed again");
        rig.sign_in.assert_quiet();
        rig.close().await;
    });
}
