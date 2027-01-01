#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;

fn mono(secs: u64) -> MonotonicInstant {
    MonotonicInstant::from_elapsed(Duration::from_secs(secs))
}

fn instant(secs: u64) -> WarmInstant {
    WarmInstant::new(mono(secs), (secs * 1000).cast_signed())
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
    let (decision, follow_up) = cell.apply_resolved_policy(epoch1, instant(0), Some(None));
    assert_eq!(follow_up, None);
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Disabled);
    assert!(matches!(decision, WarmScheduleDecision::Disarm));

    // Next real turn ends while Central is unreachable (None) -> MUST remain Disabled!
    cell.turn_started(Some(InputId::new("real-2").expect("id")));
    let epoch2 = cell.turn_ended(instant(600)).expect("resolve epoch");
    let (decision2, _) = cell.apply_resolved_policy(epoch2, instant(600), None);
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Disabled);
    assert!(matches!(decision2, WarmScheduleDecision::Disarm));
}

#[test]
fn disabled_session_detects_remote_enable_via_invalidation() {
    let mut cell = CacheWarmPolicyCell::new(None);
    cell.turn_started(Some(InputId::new("real-1").expect("id")));
    let epoch = cell.turn_ended(instant(0)).expect("epoch");

    let (decision, _) = cell.apply_resolved_policy(epoch, instant(0), Some(None));
    assert_eq!(decision, WarmScheduleDecision::Disarm);

    let epoch = cell.request_policy_refresh().spawn_resolve_epoch.unwrap();
    let (next, _) = cell.apply_resolved_policy(epoch, instant(0), Some(Some(cadence(10, 2))));
    assert_eq!(
        next,
        WarmScheduleDecision::Arm {
            at: mono(10 * 60),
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
    let (decision, _) = cell.apply_resolved_policy(epoch, instant(0), Some(Some(cadence(4, 2))));
    assert_eq!(
        decision,
        WarmScheduleDecision::Arm {
            at: mono(4 * 60),
            kind: WarmTimerKind::FireWarm,
            epoch,
        }
    );

    let fire =
        cell.evaluate_fire_timer(epoch, instant(4 * 60), InputId::new("warm-1").expect("id"));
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
    let (decision, follow_up) = cell.apply_resolved_policy(epoch_a, instant(4 * 60), Some(None));
    assert_eq!(decision, WarmScheduleDecision::Disarm);
    let epoch_b = follow_up.expect("coalesced follow-up resolve");

    let (final_decision, none_left) =
        cell.apply_resolved_policy(epoch_b, instant(4 * 60), Some(None));
    assert_eq!(none_left, None);
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Disabled);
    assert!(matches!(final_decision, WarmScheduleDecision::Disarm));
}

#[test]
fn mid_idle_cadence_increase_rearms_instead_of_firing_early() {
    let mut cell = CacheWarmPolicyCell::new(None);
    cell.turn_started(Some(InputId::new("real-1").expect("id")));
    let epoch = cell.turn_ended(instant(0)).expect("epoch");
    let _ = cell.apply_resolved_policy(epoch, instant(0), Some(Some(cadence(4, 2))));

    let epoch = cell.request_policy_refresh().spawn_resolve_epoch.unwrap();
    let (decision, _) =
        cell.apply_resolved_policy(epoch, instant(4 * 60), Some(Some(cadence(15, 2))));
    assert_eq!(
        decision,
        WarmScheduleDecision::Arm {
            at: mono(15 * 60),
            kind: WarmTimerKind::FireWarm,
            epoch
        }
    );
}

#[test]
fn acknowledged_mutation_invalidates_cached_enabled_policy_even_if_central_drops() {
    let mut cell = CacheWarmPolicyCell::new(Some(cadence(55, 8)));
    cell.turn_started(Some(InputId::new("real-1").expect("id")));
    let epoch1 = cell.turn_ended(instant(0)).expect("epoch");
    let (armed, _) = cell.apply_resolved_policy(epoch1, instant(0), Some(Some(cadence(4, 2))));
    assert_eq!(
        armed,
        WarmScheduleDecision::Arm {
            at: mono(4 * 60),
            kind: WarmTimerKind::FireWarm,
            epoch: epoch1,
        }
    );

    // Local disable commits and invalidates cached policy immediately.
    let refresh = cell.request_policy_refresh();
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Stale);
    let epoch2 = refresh.spawn_resolve_epoch.expect("refresh epoch");

    // Central disconnects before the follow-up lookup returns (`None`).
    // Cell MUST stay Stale and MUST NOT fall back to 4m or 55m fallback and must remain disarmed.
    let (after_outage, _) = cell.apply_resolved_policy(epoch2, instant(30), None);
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Stale);
    assert_eq!(after_outage, WarmScheduleDecision::Disarm);

    let epoch = cell.request_policy_refresh().spawn_resolve_epoch.unwrap();
    let (after_reconnect, _) = cell.apply_resolved_policy(epoch, instant(30), Some(None));
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Disabled);
    assert!(matches!(after_reconnect, WarmScheduleDecision::Disarm));
}

#[test]
fn mutation_during_busy_turn_invalidates_cached_enabled_policy_before_turn_ends() {
    let mut cell = CacheWarmPolicyCell::new(Some(cadence(55, 8)));
    cell.turn_started(Some(InputId::new("real-1").expect("id")));
    let epoch1 = cell.turn_ended(instant(0)).expect("epoch");
    let _ = cell.apply_resolved_policy(epoch1, instant(0), Some(Some(cadence(4, 2))));

    // Second real turn starts; while Busy, an org disable commits.
    cell.turn_started(Some(InputId::new("real-2").expect("id")));
    let refresh = cell.request_policy_refresh();
    assert_eq!(refresh.spawn_resolve_epoch, None);
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Stale);

    // Turn ends while Central is unreachable -> must NOT warm on stale 4m or 55m fallback.
    let epoch2 = cell.turn_ended(instant(100)).expect("epoch");
    let (decision, _) = cell.apply_resolved_policy(epoch2, instant(100), None);
    assert_eq!(cell.policy(), ResolvedWarmPolicy::Stale);
    assert!(matches!(decision, WarmScheduleDecision::Disarm));
}

#[test]
fn admitted_warm_prompt_after_refresh_does_not_extend_keep_warm_window() {
    let mut cell = CacheWarmPolicyCell::new(Some(cadence(58, 1)));
    cell.turn_started(Some(InputId::new("real-1").expect("id")));
    let epoch1 = cell.turn_ended(instant(0)).expect("epoch");
    let (armed, _) = cell.apply_resolved_policy(epoch1, instant(0), Some(Some(cadence(58, 1))));
    assert!(matches!(
        armed,
        WarmScheduleDecision::Arm {
            kind: WarmTimerKind::FireWarm,
            ..
        }
    ));

    // At 58m (on time and inside the 1h window), a warm prompt is submitted and admitted.
    let warm_input = InputId::new("warm-admitted").expect("id");
    let fire = cell.evaluate_fire_timer(epoch1, instant(58 * 60), warm_input.clone());
    assert!(matches!(fire, WarmFireDecision::SubmitWarm { .. }));

    // Before TurnStarted is published, a policy refresh moves Warming -> Cold.
    let refresh = cell.request_policy_refresh();
    assert!(refresh.cancel_submit_fence);
    assert!(matches!(cell.phase(), ManagedWarmPhase::Cold { .. }));

    // The already-admitted warm prompt starts and finishes past the 1h window!
    // It must STILL be classified as warm (`real == false`) so it never extends `last_real_end`.
    cell.turn_started(Some(warm_input));
    let epoch2 = cell.turn_ended(instant(61 * 60)).expect("epoch");
    let (decision, _) =
        cell.apply_resolved_policy(epoch2, instant(61 * 60), Some(Some(cadence(58, 1))));
    assert!(
        !matches!(
            decision,
            WarmScheduleDecision::Arm {
                kind: WarmTimerKind::FireWarm,
                ..
            }
        ),
        "already-admitted warm prompt after refresh must not extend keep-warm window past 1h"
    );
    assert_eq!(
        cell.phase(),
        &ManagedWarmPhase::Cold {
            last_real_end: Some(instant(0))
        }
    );
}

#[test]
fn missed_fire_grace_caps_at_two_minutes_and_quarter_cadence() {
    assert_eq!(SCHEDULE_MISSED_WARM_GRACE, Duration::from_secs(30));
    assert_eq!(
        missed_fire_grace(Duration::from_secs(55 * 60)),
        Duration::from_secs(120)
    );
    assert_eq!(
        missed_fire_grace(Duration::from_secs(25 * 60)),
        Duration::from_secs(120)
    );
    assert_eq!(
        missed_fire_grace(Duration::from_secs(4 * 60)),
        Duration::from_secs(60)
    );
}

#[test]
fn schedule_after_changed_setting_drops_missed_ping_past_grace_and_arms_within_grace() {
    // 1. Re-enabled after quiet period well past target_fire + 30s (e.g. quiet 42m on 25m cadence).
    let mut cell = CacheWarmPolicyCell::new(None);
    cell.turn_started(Some(InputId::new("real-1").expect("id")));
    let epoch1 = cell.turn_ended(instant(0)).expect("epoch");
    let (disabled, _) = cell.apply_resolved_policy(epoch1, instant(0), Some(None));
    assert_eq!(disabled, WarmScheduleDecision::Disarm);

    let epoch2 = cell.request_policy_refresh().spawn_resolve_epoch.unwrap();
    let (after_quiet, _) =
        cell.apply_resolved_policy(epoch2, instant(42 * 60), Some(Some(cadence(25, 3))));
    assert_eq!(after_quiet, WarmScheduleDecision::Disarm);
    assert_eq!(
        cell.phase(),
        &ManagedWarmPhase::Cold {
            last_real_end: Some(instant(0))
        }
    );

    // 2. Cadence shortened after quiet period past new target_fire + 30s (quiet 10m, 55m -> 4m).
    let mut shortened = CacheWarmPolicyCell::new(None);
    shortened.turn_started(Some(InputId::new("real-2").expect("id")));
    let ep1 = shortened.turn_ended(instant(0)).expect("epoch");
    let _ = shortened.apply_resolved_policy(ep1, instant(0), Some(Some(cadence(55, 3))));
    let ep2 = shortened
        .request_policy_refresh()
        .spawn_resolve_epoch
        .unwrap();
    let (after_shorten, _) =
        shortened.apply_resolved_policy(ep2, instant(10 * 60), Some(Some(cadence(4, 3))));
    assert_eq!(after_shorten, WarmScheduleDecision::Disarm);
    assert_eq!(
        shortened.phase(),
        &ManagedWarmPhase::Cold {
            last_real_end: Some(instant(0))
        }
    );

    // 3. Exact boundary: 30s late arms at `now`, 31s late drops to Cold/Disarm.
    for (late_secs, should_arm) in [(0, true), (30, true), (31, false)] {
        let mut boundary = CacheWarmPolicyCell::new(None);
        boundary.turn_started(Some(InputId::new("real-b").expect("id")));
        let ep = boundary.turn_ended(instant(0)).expect("epoch");
        let now = instant(25 * 60 + late_secs);
        let (decision, _) = boundary.apply_resolved_policy(ep, now, Some(Some(cadence(25, 3))));
        if should_arm {
            assert_eq!(
                decision,
                WarmScheduleDecision::Arm {
                    at: now.mono,
                    kind: WarmTimerKind::FireWarm,
                    epoch: ep,
                },
                "late_secs={late_secs} must arm within SCHEDULE_MISSED_WARM_GRACE"
            );
        } else {
            assert_eq!(
                decision,
                WarmScheduleDecision::Disarm,
                "late_secs={late_secs} must drop past SCHEDULE_MISSED_WARM_GRACE"
            );
            assert_eq!(
                boundary.phase(),
                &ManagedWarmPhase::Cold {
                    last_real_end: Some(instant(0))
                }
            );
        }
    }
}

#[test]
fn fire_timer_after_host_sleep_drops_past_missed_fire_grace_and_submits_within_grace() {
    for (every_mins, grace_secs) in [(4, 60), (25, 120), (55, 120)] {
        let target = every_mins * 60;
        // At exact grace boundary: submits one warm prompt.
        let mut within = CacheWarmPolicyCell::new(None);
        within.turn_started(Some(InputId::new("real-1").expect("id")));
        let ep = within.turn_ended(instant(0)).expect("epoch");
        let _ = within.apply_resolved_policy(ep, instant(0), Some(Some(cadence(every_mins, 3))));
        let warm_id = InputId::new("warm-within").expect("id");
        let decision =
            within.evaluate_fire_timer(ep, instant(target + grace_secs), warm_id.clone());
        assert_eq!(
            decision,
            WarmFireDecision::SubmitWarm { input: warm_id },
            "every={every_mins}m at exact grace={grace_secs}s must submit"
        );

        // 1s past grace (e.g. Mac sleep): suppresses and drops to Cold.
        let mut missed = CacheWarmPolicyCell::new(None);
        missed.turn_started(Some(InputId::new("real-2").expect("id")));
        let ep = missed.turn_ended(instant(0)).expect("epoch");
        let _ = missed.apply_resolved_policy(ep, instant(0), Some(Some(cadence(every_mins, 3))));
        let decision = missed.evaluate_fire_timer(
            ep,
            instant(target + grace_secs + 1),
            InputId::new("warm-missed").expect("id"),
        );
        assert_eq!(
            decision,
            WarmFireDecision::Suppressed,
            "every={every_mins}m at grace+1s must suppress"
        );
        assert_eq!(
            missed.phase(),
            &ManagedWarmPhase::Cold {
                last_real_end: Some(instant(0))
            }
        );
    }
}

#[test]
fn utc_sleep_drops_pings_even_when_monotonic_clock_pauses_and_ntp_rewind_stays_on_time() {
    // 1. Real macOS sleep: CLOCK_UPTIME_RAW pauses during a 2h sleep so monotonic hits 25m
    //    with 0s monotonic lateness, while UTC jumped +2h -> must suppress and drop to Cold.
    let mut cell = CacheWarmPolicyCell::new(None);
    cell.turn_started(Some(InputId::new("real-sleep").expect("id")));
    let ep = cell.turn_ended(instant(0)).expect("epoch");
    let _ = cell.apply_resolved_policy(ep, instant(0), Some(Some(cadence(25, 3))));
    let after_mac_sleep = WarmInstant::new(mono(25 * 60), (25 * 60 + 2 * 3600) * 1000);
    let fire =
        cell.evaluate_fire_timer(ep, after_mac_sleep, InputId::new("warm-sleep").expect("id"));
    assert_eq!(fire, WarmFireDecision::Suppressed);
    assert_eq!(
        cell.phase(),
        &ManagedWarmPhase::Cold {
            last_real_end: Some(instant(0))
        }
    );

    // 2. Setting change after real macOS sleep (mono = 10m, UTC = +2h10m) -> must Disarm/Cold.
    let mut refreshed = CacheWarmPolicyCell::new(None);
    refreshed.turn_started(Some(InputId::new("real-refresh").expect("id")));
    let ep1 = refreshed.turn_ended(instant(0)).expect("epoch");
    let _ = refreshed.apply_resolved_policy(ep1, instant(0), Some(None));
    let ep2 = refreshed
        .request_policy_refresh()
        .spawn_resolve_epoch
        .unwrap();
    let wake_utc_jump = WarmInstant::new(mono(10 * 60), (10 * 60 + 2 * 3600) * 1000);
    let (decision, _) =
        refreshed.apply_resolved_policy(ep2, wake_utc_jump, Some(Some(cadence(25, 3))));
    assert_eq!(decision, WarmScheduleDecision::Disarm);
    assert_eq!(
        refreshed.phase(),
        &ManagedWarmPhase::Cold {
            last_real_end: Some(instant(0))
        }
    );

    // 3. Backward NTP jump (-1h UTC) while monotonic advances normally -> still fires on time!
    let mut ntp = CacheWarmPolicyCell::new(None);
    ntp.turn_started(Some(InputId::new("real-ntp").expect("id")));
    let ep_ntp = ntp.turn_ended(instant(3600)).expect("epoch");
    let _ = ntp.apply_resolved_policy(ep_ntp, instant(3600), Some(Some(cadence(25, 3))));
    let after_ntp_rewind = WarmInstant::new(mono(3600 + 25 * 60), 0);
    let warm_id = InputId::new("warm-ntp").expect("id");
    assert_eq!(
        ntp.evaluate_fire_timer(ep_ntp, after_ntp_rewind, warm_id.clone()),
        WarmFireDecision::SubmitWarm { input: warm_id }
    );
}
