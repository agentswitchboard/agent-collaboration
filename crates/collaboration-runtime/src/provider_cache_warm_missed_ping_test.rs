//! Regression coverage for dropped missed prompt-cache keep-warm pings across
//! session load (`seed_history`), changed settings, and Mac sleep wakes, contrasted
//! with on-time single-ping delivery in both managed and standalone runtimes.
use super::{
    Arc, AtomicUsize, BTreeMap, Duration, ManualClock, ProviderCacheWarmRuntime,
    RecordingSubmitter, ScriptedPolicyResolver, WarmChangeNotice, WarmChangeScope, WarmHarness,
    cadence, endpoint, fixture_run, managed_harness, mpsc, scope,
};
use provider_session_machines::session_warm_machine::WarmCadence;
use router_clock::ClockNow;

fn standalone_harness(every_minutes: u64, for_hours: u64) -> super::Harness {
    let clock = Arc::new(ManualClock::new(
        "2026-11-15T00:00:00Z"
            .parse()
            .unwrap_or_else(|error| panic!("start time: {error:?}")),
    ));
    let (sender, receiver) = mpsc::unbounded_channel();
    let submitter = Arc::new(RecordingSubmitter {
        attempts: AtomicUsize::new(0),
        refusals_left: AtomicUsize::new(0),
        sent: sender,
    });
    let warm = ProviderCacheWarmRuntime::for_standalone(
        WarmHarness::Antigravity,
        WarmCadence {
            every: Duration::from_secs(every_minutes * 60),
            max_pings: u32::try_from(((for_hours * 60 - 1) / every_minutes).max(1)).unwrap(),
        },
        endpoint(),
        clock.clone(),
        submitter.clone(),
        Arc::default(),
    );
    super::Harness {
        clock,
        submitter,
        sent: receiver,
        warm,
    }
}

#[tokio::test]
async fn missed_time_after_load_gives_no_ping_in_managed_and_standalone_modes() {
    let run = fixture_run();

    // 1. Managed seed_history: 61s past 25m (outside 30s schedule grace) -> 0 pings.
    //    30s past 25m (inside grace) -> 1 ping; 24m (before deadline) -> 1 ping after 1m.
    for (age_secs, advance_secs, expected) in [
        (25 * 60 + 61, 3600, 0),
        (25 * 60 + 31, 3600, 0),
        (25 * 60 + 30, 0, 1),
        (24 * 60, 60, 1),
    ] {
        let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(25, 3))));
        let harness = managed_harness(WarmHarness::Antigravity, None, resolver);
        harness
            .warm
            .observe_session_settings("loaded-managed", run, &BTreeMap::new());
        let end = harness.clock.utc_now().timestamp_millis() - age_secs * 1000;
        harness.warm.inner.seed_history("loaded-managed", run, end);
        harness.settle().await;
        if advance_secs > 0 {
            harness.advance(Duration::from_secs(advance_secs)).await;
        }
        assert_eq!(
            harness.attempts(),
            expected,
            "managed seed_history age_secs={age_secs}"
        );
        harness.warm.shutdown().await;
    }

    // 2. Standalone seed_history: 61s past 25m (the antigravity_cache_warm reload case) -> 0 pings,
    //    then a subsequent real turn resumes normal warming (1 ping at 25m).
    for (age_secs, advance_secs, expected) in [
        (25 * 60 + 61, 3600, 0),
        (25 * 60 + 31, 3600, 0),
        (25 * 60 + 30, 0, 1),
        (24 * 60, 60, 1),
    ] {
        let mut harness = standalone_harness(25, 3);
        harness
            .warm
            .observe_session_settings("loaded-standalone", run, &BTreeMap::new());
        let end = harness.clock.utc_now().timestamp_millis() - age_secs * 1000;
        harness
            .warm
            .inner
            .seed_history("loaded-standalone", run, end);
        harness.settle().await;
        if advance_secs > 0 {
            harness.advance(Duration::from_secs(advance_secs)).await;
        }
        assert_eq!(
            harness.attempts(),
            expected,
            "standalone seed_history age_secs={age_secs}"
        );
        if expected == 0 {
            harness.real_turn("loaded-standalone", "next-real");
            harness.advance(Duration::from_secs(25 * 60)).await;
            assert!(
                harness.next_sent().is_some(),
                "a real turn after a dropped load resumes warming on time"
            );
            assert_eq!(harness.attempts(), 1);
        }
        harness.warm.shutdown().await;
    }
}

#[tokio::test]
async fn missed_time_after_changed_setting_gives_no_ping_while_before_deadline_gives_one() {
    // 1. Re-enabled after 42m quiet on 25m cadence -> 0 pings (matches the 12:15 ET incident).
    {
        let resolver = ScriptedPolicyResolver::new(Some(None));
        resolver.register_scope("quiet-chat", scope("central-quiet", "mac-1"));
        let mut harness = managed_harness(WarmHarness::Antigravity, None, resolver.clone());
        harness.real_turn("quiet-chat", "turn-1");
        harness.settle().await;

        harness.advance(Duration::from_secs(42 * 60)).await;
        resolver.set(Some(Some(cadence(25, 3))));
        harness.warm.notify_policy_changed(&WarmChangeNotice {
            scope: WarmChangeScope::Session("central-quiet".to_owned()),
            harness: WarmHarness::Antigravity,
        });
        harness.settle().await;
        harness.advance(Duration::from_secs(60 * 60)).await;
        assert_eq!(
            harness.attempts(),
            0,
            "re-enabling after 42m quiet on 25m cadence must drop the missed ping"
        );
        assert!(harness.next_sent().is_none());
        harness.warm.shutdown().await;
    }

    // 2. Cadence shortened from 55m to 25m after 42m quiet -> 0 pings.
    {
        let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(55, 3))));
        resolver.register_scope("shortened-chat", scope("central-short", "mac-1"));
        let mut harness = managed_harness(WarmHarness::Claude, None, resolver.clone());
        harness.real_turn("shortened-chat", "turn-1");
        harness.settle().await;

        harness.advance(Duration::from_secs(42 * 60)).await;
        resolver.set(Some(Some(cadence(25, 3))));
        harness.warm.notify_policy_changed(&WarmChangeNotice {
            scope: WarmChangeScope::Session("central-short".to_owned()),
            harness: WarmHarness::Claude,
        });
        harness.settle().await;
        harness.advance(Duration::from_secs(60 * 60)).await;
        assert_eq!(
            harness.attempts(),
            0,
            "shortening cadence past an already-elapsed target must drop the missed ping"
        );
        assert!(harness.next_sent().is_none());
        harness.warm.shutdown().await;
    }

    // 3. Re-enabled BEFORE the deadline (20m quiet on 25m cadence) -> exactly 1 ping at 25m.
    {
        let resolver = ScriptedPolicyResolver::new(Some(None));
        resolver.register_scope("on-time-chat", scope("central-ontime", "mac-1"));
        let mut harness = managed_harness(WarmHarness::Antigravity, None, resolver.clone());
        harness.real_turn("on-time-chat", "turn-1");
        harness.settle().await;

        harness.advance(Duration::from_secs(20 * 60)).await;
        resolver.set(Some(Some(cadence(25, 3))));
        harness.warm.notify_policy_changed(&WarmChangeNotice {
            scope: WarmChangeScope::Session("central-ontime".to_owned()),
            harness: WarmHarness::Antigravity,
        });
        harness.settle().await;
        harness.advance(Duration::from_secs(4 * 60 + 59)).await;
        assert_eq!(harness.attempts(), 0, "still 1s before target_fire");
        harness.advance(Duration::from_secs(1)).await;
        assert!(harness.next_sent().is_some());
        assert_eq!(harness.attempts(), 1);
        harness.warm.shutdown().await;
    }
}

#[tokio::test]
async fn missed_time_after_mac_sleep_gives_no_ping_while_within_grace_gives_one() {
    // 1. Managed: 25m cadence -> missed_fire_grace is 120s.
    //    One jump of 25m + 121s (Mac sleep) drops to Cold (0 pings); 25m + 120s sends 1 ping.
    for (jump_secs, expected) in [(25 * 60 + 121, 0), (25 * 60 + 120, 1), (25 * 60, 1)] {
        let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(25, 3))));
        let mut harness = managed_harness(WarmHarness::Antigravity, None, resolver);
        harness.real_turn("sleep-managed", "turn-1");
        harness.settle().await;

        harness.advance(Duration::from_secs(jump_secs)).await;
        assert_eq!(
            harness.attempts(),
            expected,
            "managed sleep jump_secs={jump_secs}"
        );
        if expected == 0 {
            harness.advance(Duration::from_secs(60 * 60)).await;
            assert_eq!(harness.attempts(), 0, "stays cold until next real turn");
            harness.real_turn("sleep-managed", "turn-2");
            harness.settle().await;
            harness.advance(Duration::from_secs(25 * 60)).await;
            assert!(harness.next_sent().is_some());
            assert_eq!(harness.attempts(), 1);
        } else {
            assert!(harness.next_sent().is_some());
        }
        harness.warm.shutdown().await;
    }

    // 2. Standalone: 55m cadence -> missed_fire_grace is 120s.
    //    One jump of 55m + 121s drops to Cold (0 pings); 55m + 120s sends 1 ping.
    for (jump_secs, expected) in [(55 * 60 + 121, 0), (55 * 60 + 120, 1), (55 * 60, 1)] {
        let mut harness = standalone_harness(55, 8);
        harness.real_turn("sleep-standalone", "turn-1");

        harness.advance(Duration::from_secs(jump_secs)).await;
        assert_eq!(
            harness.attempts(),
            expected,
            "standalone sleep jump_secs={jump_secs}"
        );
        if expected == 0 {
            harness.advance(Duration::from_secs(60 * 60)).await;
            assert_eq!(harness.attempts(), 0, "stays cold until next real turn");
            harness.real_turn("sleep-standalone", "turn-2");
            harness.advance(Duration::from_secs(55 * 60)).await;
            assert!(harness.next_sent().is_some());
            assert_eq!(harness.attempts(), 1);
        } else {
            assert!(harness.next_sent().is_some());
        }
        harness.warm.shutdown().await;
    }
}

#[tokio::test]
async fn real_macos_sleep_where_monotonic_pauses_and_utc_jumps_drops_pings_while_ntp_rewind_warms()
{
    // 1. Managed: advance 24m, sleep 2h (UTC jumps +2h while monotonic stays at 24m),
    //    then advance 1m so timer fires at exact 25m monotonic (0s mono lateness, 2h UTC lateness).
    {
        let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(25, 3))));
        let mut harness = managed_harness(WarmHarness::Antigravity, None, resolver);
        harness.real_turn("mac-sleep-managed", "turn-1");
        harness.settle().await;

        harness.advance(Duration::from_secs(24 * 60)).await;
        harness
            .clock
            .set_utc(harness.clock.utc_now() + chrono::Duration::hours(2));
        harness.advance(Duration::from_secs(60)).await;
        assert_eq!(
            harness.attempts(),
            0,
            "managed timer waking at 0s monotonic lateness after 2h UTC sleep must send 0 pings"
        );
        assert!(harness.next_sent().is_none());
        harness.warm.shutdown().await;
    }

    // 2. Standalone: advance 24m, UTC jumps +2h while monotonic pauses, advance 1m -> 0 pings.
    {
        let mut harness = standalone_harness(25, 3);
        harness.real_turn("mac-sleep-standalone", "turn-1");

        harness.advance(Duration::from_secs(24 * 60)).await;
        harness
            .clock
            .set_utc(harness.clock.utc_now() + chrono::Duration::hours(2));
        harness.advance(Duration::from_secs(60)).await;
        assert_eq!(
            harness.attempts(),
            0,
            "standalone timer waking at 0s monotonic lateness after 2h UTC sleep must send 0 pings"
        );
        assert!(harness.next_sent().is_none());
        harness.warm.shutdown().await;
    }

    // 3. Setting change after real macOS sleep: advance 10m, UTC jumps +2h, policy refresh -> 0 pings.
    {
        let resolver = ScriptedPolicyResolver::new(Some(None));
        resolver.register_scope("sleep-refresh", scope("central-sleep-refresh", "mac-1"));
        let mut harness = managed_harness(WarmHarness::Antigravity, None, resolver.clone());
        harness.real_turn("sleep-refresh", "turn-1");
        harness.settle().await;

        harness.advance(Duration::from_secs(10 * 60)).await;
        harness
            .clock
            .set_utc(harness.clock.utc_now() + chrono::Duration::hours(2));
        resolver.set(Some(Some(cadence(25, 3))));
        harness.warm.notify_policy_changed(&WarmChangeNotice {
            scope: WarmChangeScope::Session("central-sleep-refresh".to_owned()),
            harness: WarmHarness::Antigravity,
        });
        harness.settle().await;
        harness.advance(Duration::from_secs(60 * 60)).await;
        assert_eq!(
            harness.attempts(),
            0,
            "re-enabling after 2h UTC sleep must drop the missed ping"
        );
        assert!(harness.next_sent().is_none());
        harness.warm.shutdown().await;
    }

    // 4. Backward NTP jump (-1h UTC) does NOT break an on-time ping (managed and standalone).
    {
        let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(25, 3))));
        let mut managed = managed_harness(WarmHarness::Antigravity, None, resolver);
        managed.real_turn("ntp-managed", "turn-1");
        managed.settle().await;
        managed.advance(Duration::from_secs(24 * 60)).await;
        managed
            .clock
            .set_utc(managed.clock.utc_now() - chrono::Duration::hours(1));
        managed.advance(Duration::from_secs(60)).await;
        assert!(managed.next_sent().is_some());
        assert_eq!(managed.attempts(), 1);
        managed.warm.shutdown().await;

        let mut standalone = standalone_harness(25, 3);
        standalone.real_turn("ntp-standalone", "turn-1");
        standalone.advance(Duration::from_secs(24 * 60)).await;
        standalone
            .clock
            .set_utc(standalone.clock.utc_now() - chrono::Duration::hours(1));
        standalone.advance(Duration::from_secs(60)).await;
        assert!(standalone.next_sent().is_some());
        assert_eq!(standalone.attempts(), 1);
        standalone.warm.shutdown().await;
    }
}
