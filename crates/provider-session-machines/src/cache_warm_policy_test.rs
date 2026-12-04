#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;

fn instant(secs: u64) -> MonotonicInstant {
    MonotonicInstant::from_elapsed(Duration::from_secs(secs))
}

fn cadence(every_minutes: u64, for_hours: u64) -> PolicyWarmCadence {
    PolicyWarmCadence {
        every: Duration::from_secs(every_minutes * 60),
        keep_warm_for: Duration::from_secs(for_hours * 3600),
    }
}

#[test]
fn confirmed_disable_survives_subsequent_central_outage() {
    let mut cell = CacheWarmPolicyCell::new(Some(cadence(55, 8)));
    cell.turn_started(Some(InputId::new("real-1").expect("id")));
    let epoch1 = cell.turn_ended(instant(0)).expect("resolve epoch");

    // Central confirms Disabled.
    let (decision, follow_up) = cell.apply_resolved_policy(epoch1, instant(0), Some(None), true);
    assert_eq!(follow_up, None);
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Disabled);
    assert!(matches!(
        decision,
        WarmScheduleDecision::Arm {
            kind: WarmTimerKind::PollPolicy,
            ..
        }
    ));

    // Next real turn ends while Central is unreachable (None) -> MUST remain Disabled!
    cell.turn_started(Some(InputId::new("real-2").expect("id")));
    let epoch2 = cell.turn_ended(instant(600)).expect("resolve epoch");
    let (decision2, _) = cell.apply_resolved_policy(epoch2, instant(600), None, true);
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Disabled);
    assert!(matches!(
        decision2,
        WarmScheduleDecision::Arm {
            kind: WarmTimerKind::PollPolicy,
            ..
        }
    ));
}

#[test]
fn disabled_session_detects_remote_enable_via_bounded_poll_timer() {
    let mut cell = CacheWarmPolicyCell::new(None);
    cell.turn_started(Some(InputId::new("real-1").expect("id")));
    let epoch = cell.turn_ended(instant(0)).expect("epoch");

    // Cursor starts disabled -> schedules a 5m remote policy poll.
    let (decision, _) = cell.apply_resolved_policy(epoch, instant(0), Some(None), true);
    assert_eq!(
        decision,
        WarmScheduleDecision::Arm {
            at: instant(5 * 60),
            kind: WarmTimerKind::PollPolicy,
            epoch,
        }
    );

    // At +5m another Mac has enabled Cursor at 10m/2h -> poll picks it up and arms FireWarm at 10m!
    let next = cell.evaluate_poll_timer(epoch, instant(5 * 60), Some(Some(cadence(10, 2))), true);
    assert_eq!(
        next,
        WarmScheduleDecision::Arm {
            at: instant(10 * 60),
            kind: WarmTimerKind::FireWarm,
            epoch,
        }
    );
}

#[test]
fn refresh_while_warming_cancels_submit_fence_and_coalesces_rapid_mutations() {
    let mut cell = CacheWarmPolicyCell::new(Some(cadence(4, 2)));
    cell.turn_started(Some(InputId::new("real-1").expect("id")));
    let epoch = cell.turn_ended(instant(0)).expect("epoch");
    let (decision, _) =
        cell.apply_resolved_policy(epoch, instant(0), Some(Some(cadence(4, 2))), true);
    assert_eq!(
        decision,
        WarmScheduleDecision::Arm {
            at: instant(4 * 60),
            kind: WarmTimerKind::FireWarm,
            epoch,
        }
    );

    let fire = cell.evaluate_fire_timer(
        epoch,
        instant(4 * 60),
        Some(Some(cadence(4, 2))),
        InputId::new("warm-1").expect("id"),
        true,
    );
    assert!(matches!(fire, WarmFireDecision::SubmitWarm { .. }));

    // Local disable arrives while Warming (before provider accepted prompt) -> fences submit!
    let first = cell.request_policy_refresh();
    assert!(first.cancel_submit_fence);
    let epoch_a = first.spawn_resolve_epoch.expect("spawns first resolve");

    // Second mutation arrives before first resolve finishes -> coalesced (does not spawn).
    let second = cell.request_policy_refresh();
    assert!(!second.cancel_submit_fence);
    assert_eq!(second.spawn_resolve_epoch, None);

    // When first resolve finishes, cell requests ONE coalesced follow-up resolve!
    let (decision, follow_up) =
        cell.apply_resolved_policy(epoch_a, instant(4 * 60), Some(None), true);
    assert_eq!(decision, WarmScheduleDecision::Disarm);
    let epoch_b = follow_up.expect("coalesced follow-up resolve");

    let (final_decision, none_left) =
        cell.apply_resolved_policy(epoch_b, instant(4 * 60), Some(None), true);
    assert_eq!(none_left, None);
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Disabled);
    assert!(matches!(
        final_decision,
        WarmScheduleDecision::Arm {
            kind: WarmTimerKind::PollPolicy,
            ..
        }
    ));
}

#[test]
fn mid_idle_cadence_increase_rearms_instead_of_firing_early() {
    let mut cell = CacheWarmPolicyCell::new(None);
    cell.turn_started(Some(InputId::new("real-1").expect("id")));
    let epoch = cell.turn_ended(instant(0)).expect("epoch");
    let _ = cell.apply_resolved_policy(epoch, instant(0), Some(Some(cadence(4, 2))), true);

    let fire = cell.evaluate_fire_timer(
        epoch,
        instant(4 * 60),
        Some(Some(cadence(15, 2))),
        InputId::new("warm-1").expect("id"),
        true,
    );
    assert_eq!(
        fire,
        WarmFireDecision::Rearm {
            at: instant(9 * 60),
            kind: WarmTimerKind::PollPolicy,
            epoch,
        }
    );
}
