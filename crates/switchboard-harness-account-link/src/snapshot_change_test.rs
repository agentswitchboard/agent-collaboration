use super::*;
use serde_json::json;

#[expect(clippy::expect_used, reason = "a malformed fixture must stop the test")]
fn sample() -> MachineHarnessSnapshotWire {
    let id = "019ac19f-aa00-7000-8000-0000000000aa";
    serde_json::from_value(json!({
        "machineId":id,"enrollmentId":id,"routerRunId":id,"harness":"codex",
        "snapshotRevision":"1","observedAtMs":100,"handoffKey":null,
        "profiles":[{"profileId":id,"principalSlotId":null,"label":"Work","harness":"codex",
            "ownerPersonId":id,"authMethod":"oauth","adminStatus":"enabled","healthState":"healthy",
            "principalState":"authenticated","runtimeState":"ready","creditPolicy":"disallow",
            "creditsSummary":{"kind":"limited","balance":"12"},"creditsBlockedByPolicy":false,
            "extensionDiscoveries":[{"workspaceId":id,"bundleRevision":1,"writtenState":"projected",
                "discoveryStatus":"matched","expectedSkillNames":["demo"],"discoveredSkillNames":["demo"],
                "missingSkillNames":[],"observedAtMs":100,"errorCode":null}],
            "weeklyQuotaFloorBps":0,"ineligibilityReason":null,
            "windows":[{"kind":"short","windowMinutes":300,"remainingBps":9000,"remainingPercent":90,
                "resetsAtMs":120000,"timeUntilResetMs":119900}],
            "load":{"activeSessions":0,"inFlightReservations":0,"fiveMinLoadUnits":0,
                "runRateBpsPerHour":null,"confidence":"unknown"}}],
        "exhaustion":{"exhaustionEpisodeStateTag":"available","earliestResetAtMs":null,"timeUntilEarliestResetMs":null,
            "usableCount":1,"blockedCount":0,"blockedWithCreditsCount":0,"reasons":[]}
    })).expect("valid snapshot fixture")
}

#[test]
fn state_usage_and_sampling_noise_are_independent() {
    let old = sample();
    for (path, value, state, usage) in [
        ("/observedAtMs", json!(500), false, false),
        ("/snapshotRevision", json!("2"), false, false),
        (
            "/profiles/0/extensionDiscoveries/0/observedAtMs",
            json!(700),
            false,
            false,
        ),
        (
            "/profiles/0/windows/0/timeUntilResetMs",
            json!(7),
            false,
            false,
        ),
        (
            "/exhaustion/timeUntilEarliestResetMs",
            json!(1234),
            false,
            false,
        ),
        (
            "/profiles/0/windows/0/resetsAtMs",
            json!(179999),
            false,
            false,
        ),
        (
            "/profiles/0/windows/0/resetsAtMs",
            json!(180000),
            false,
            true,
        ),
        ("/profiles/0/windows/0/resetsAtMs", json!(null), false, true),
        (
            "/profiles/0/windows/0/remainingBps",
            json!(9001),
            false,
            true,
        ),
        ("/profiles/0/load/activeSessions", json!(1), false, true),
        ("/profiles/0/load/confidence", json!("high"), false, true),
        (
            "/profiles/0/creditsSummary/balance",
            json!("3.1"),
            false,
            true,
        ),
        (
            "/profiles/0/creditsSummary",
            json!({"kind":"none"}),
            true,
            false,
        ),
        (
            "/profiles/0/principalState",
            json!("signedOut"),
            true,
            false,
        ),
        ("/profiles/0/creditPolicy", json!("allow"), true, false),
        ("/profiles/0/weeklyQuotaFloorBps", json!(100), true, false),
        (
            "/profiles/0/windows/0/windowMinutes",
            json!(301),
            true,
            false,
        ),
        (
            "/profiles/0/extensionDiscoveries/0/bundleRevision",
            json!(2),
            true,
            false,
        ),
        ("/profiles/0/label", json!("different"), true, false),
        ("/exhaustion/usableCount", json!(0), true, false),
        ("/profiles", json!([]), true, false),
    ] {
        let mut raw = serde_json::to_value(&old).expect("serialize");
        *raw.pointer_mut(path).expect("known field") = value;
        let new = serde_json::from_value(raw).expect("valid change");
        assert_eq!(
            (state_changed(&old, &new), usage_changed(&old, &new)),
            (state, usage),
            "{path}"
        );
    }
}

#[test]
fn reset_distances_cross_the_hour_for_both_pool_state_and_window_usage() {
    for (before, after, changed) in [
        (None, None, false),
        (None, Some(3_600_000), true),
        (Some(3_600_000), None, true),
        (Some(3_599_000), Some(3_600_000), false),
        (Some(3_599_000), Some(3_658_999), false),
        (Some(3_599_000), Some(3_659_000), true),
        (Some(3_658_999), Some(3_599_000), false),
        (Some(3_659_000), Some(3_599_000), true),
    ] {
        let mut old = sample();
        let mut new = old.clone();
        old.exhaustion.earliest_reset_at_ms = optional(before).expect("accepted reset");
        new.exhaustion.earliest_reset_at_ms = optional(after).expect("observed reset");
        assert_eq!(
            state_changed(&old, &new),
            changed,
            "pool {before:?} to {after:?}"
        );
        assert!(!usage_changed(&old, &new));

        new.exhaustion.earliest_reset_at_ms = old.exhaustion.earliest_reset_at_ms;
        for (snapshot, reset) in [(&mut old, before), (&mut new, after)] {
            snapshot
                .profiles
                .first_mut()
                .expect("profile")
                .windows
                .first_mut()
                .expect("window")
                .resets_at_ms = optional(reset).expect("valid reset");
        }
        assert!(!state_changed(&old, &new));
        assert_eq!(
            usage_changed(&old, &new),
            changed,
            "window {before:?} to {after:?}"
        );
    }
}

#[test]
fn a_full_window_has_no_meaningful_reset() {
    let mut old = sample();
    let window = old
        .profiles
        .first_mut()
        .expect("profile")
        .windows
        .first_mut()
        .expect("window");
    window.remaining_percent = 100;
    window.remaining_bps = 10000;
    let mut new = old.clone();
    new.profiles
        .first_mut()
        .expect("profile")
        .windows
        .first_mut()
        .expect("window")
        .resets_at_ms = None;
    assert!(!state_changed(&old, &new));
    assert!(!usage_changed(&old, &new));
}
