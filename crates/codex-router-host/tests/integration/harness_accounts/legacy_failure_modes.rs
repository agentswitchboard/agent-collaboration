//! Switchboard regression coverage. The Codex payloads use the checked-in wire schema.
use super::*;
use AccountRouterHookEvent as Event;
use ProfileIneligibilityReason as Reason;
use codex_account_adapter::wire::{map_rate_limits_read, map_rate_limits_updated};
use serde_json::{Value, json};
use switchboard_account_machines::{CapacityTier, assess_burn_down};

const WEEKLY_RESET: i64 = 432_000_000;
const BALANCE: &str = "58395.0000000000000000";

pub(super) fn codex_limits(credits: Value, kind: QuotaUpdateKind) -> ProfileQuotaHealth {
    let limits = json!({
        "primary":{"usedPercent":10,"windowDurationMins":300,"resetsAt":3600},
        "secondary":{"usedPercent":100,"windowDurationMins":10080,"resetsAt":432000},
        "rateLimitReachedType":"rate_limit_reached","spendControlReached":false,"credits":credits
    });
    match kind {
        QuotaUpdateKind::AuthoritativeFull => {
            let raw = json!({"ordinaryUsageAllowed":false,"rateLimits":limits}).to_string();
            map_rate_limits_read(serde_json::from_str(&raw).unwrap(), 100).unwrap()
        }
        QuotaUpdateKind::SparseIncremental => {
            let raw = json!({"rateLimits":limits}).to_string();
            map_rate_limits_updated(serde_json::from_str(&raw).unwrap(), 100).unwrap()
        }
    }
}

#[tokio::test]
async fn fm1_exhaustion_keeps_the_pin_and_only_fails_over_inside_the_harness() {
    let f = Fixture::new().await;
    let hooks = Arc::new(Events::default());
    let runtime = f.runtime(hooks.clone()).await;
    let ctrl = runtime.controller();
    let req = f.request(&[]);
    let current = f.record("current", None).await;
    let other = f.record("sibling", None).await;
    let third = f.record("no-headroom", None).await;
    ctrl.store().save_profile(&f.profile(3)).await.unwrap();
    let (id, _active) = ctrl
        .select_and_pin_new_session(&req, &current, None, true)
        .await
        .unwrap();
    ctrl.store().save_profile(&f.profile(4)).await.unwrap();
    let mut foreign = f.profile(5);
    foreign.harness = AccountHarnessKind::Claude;
    ctrl.store().save_profile(&foreign).await.unwrap();
    let mut exhausted = codex_limits(Value::Null, QuotaUpdateKind::SparseIncremental);
    ctrl.observe_quota(
        &req,
        id,
        exhausted.clone(),
        QuotaUpdateKind::SparseIncremental,
        true,
    )
    .await
    .unwrap();
    let (sticky, turn) = ctrl
        .acquire_pinned_session(&req, &current, true)
        .await
        .unwrap();
    assert_eq!(sticky, id);
    drop(turn);
    let before = ctrl.load_snapshot_for(id).unwrap();
    exhausted.credits_availability = Some(CreditsSummary::Unlimited);
    ctrl.observe_quota(
        &req,
        id,
        exhausted,
        QuotaUpdateKind::SparseIncremental,
        false,
    )
    .await
    .unwrap();
    let Err(ControllerError::Pinned(refusal)) =
        ctrl.acquire_pinned_session(&req, &current, true).await
    else {
        panic!("paid turn admitted")
    };
    assert_eq!(
        (refusal.profile_id, refusal.reason),
        (id, Reason::CreditsBlockedByPolicy)
    );
    assert_eq!(ctrl.load_snapshot_for(id).unwrap(), before);
    assert_eq!(f.pins.pinned_profile(&current).await.unwrap(), Some(id));
    let (winner, _guard) = ctrl
        .select_and_pin_new_session(&req, &other, Some(id), true)
        .await
        .unwrap();
    assert_eq!(winner, key(4));
    {
        let events = hooks.0.lock().unwrap();
        let [
            ordinary,
            paid,
            Event::AccountFailoverTriggered {
                harness,
                from_profile_id,
                to_profile_id,
                reason,
                ..
            },
        ] = events.as_slice()
        else {
            panic!("missing Switchboard failover")
        };
        assert_eq!(
            (*harness, *from_profile_id, *to_profile_id, *reason),
            (
                AccountHarnessKind::Codex,
                id,
                winner,
                Reason::CreditsBlockedByPolicy
            )
        );
        for (event, expected) in [
            (ordinary, Reason::RateLimitReached),
            (paid, Reason::CreditsBlockedByPolicy),
        ] {
            let Event::SessionPinnedAccountExhausted {
                session,
                profile_id,
                reason,
                reset_at_ms,
                time_until_reset_ms,
                failover_headroom_available,
                ..
            } = event
            else {
                panic!("missing pinned event")
            };
            assert_eq!((session, *profile_id, *reason), (&current, id, expected));
            assert_eq!(
                (*reset_at_ms, *time_until_reset_ms),
                (Some(WEEKLY_RESET), Some(WEEKLY_RESET - 100))
            );
            assert!(*failover_headroom_available);
        }
    }
    ctrl.observe_quota(
        &req,
        winner,
        quota(100),
        QuotaUpdateKind::AuthoritativeFull,
        false,
    )
    .await
    .unwrap();
    let Err(ControllerError::Selection(SelectionError::Exhausted(pool))) = ctrl
        .select_and_pin_new_session(&req, &third, Some(winner), true)
        .await
    else {
        panic!("escaped Codex scope")
    };
    assert_eq!(
        pool.details().per_profile_reasons,
        std::collections::BTreeMap::from([
            (id, Reason::CreditsBlockedByPolicy),
            (winner, Reason::RateLimitReached)
        ])
    );
    assert_eq!(f.pins.pinned_profile(&third).await.unwrap(), None);
    assert!(!f.registry.0.lock().unwrap().contains(&foreign.profile_id));
}

#[tokio::test]
async fn fm1_weekly_floor_keeps_the_codex_pin_but_cannot_authorize_paid_turns() {
    use CreditUsagePolicy::{Allow, Disallow};
    use QuotaUpdateKind::AuthoritativeFull;

    let f = Fixture::new().await;
    let runtime = f.runtime(Events::default()).await;
    let ctrl = runtime.controller();
    let req = f.request(&[]);
    let current = f.record("pinned", None).await;
    ctrl.store().save_profile(&f.profile(3)).await.unwrap();
    let (id, _active) = ctrl
        .select_and_pin_new_session(&req, &current, None, true)
        .await
        .unwrap();
    ctrl.set_weekly_floor(id, Some(500)).await.unwrap();
    let credits = json!({"hasCredits":true,"unlimited":false,"balance":"58395"});
    let exhausted = codex_limits(credits.clone(), AuthoritativeFull);
    ctrl.observe_quota(&req, id, exhausted, AuthoritativeFull, false)
        .await
        .unwrap();
    let acquire = || ctrl.acquire_pinned_session(&req, &current, true);
    assert!(
        matches!(acquire().await, Err(ControllerError::Pinned(error))
        if error.profile_id == id && error.reason == Reason::CreditsBlockedByPolicy)
    );
    assert_eq!(f.pins.pinned_profile(&current).await.unwrap(), Some(id));

    runtime.set_credit_usage_policy(id, Allow).await.unwrap();
    assert_eq!(acquire().await.unwrap().0, id);
    runtime.set_credit_usage_policy(id, Disallow).await.unwrap();
    let raw = json!({"ordinaryUsageAllowed":true,"rateLimits":{
        "primary":{"usedPercent":10,"windowDurationMins":300,"resetsAt":3600},
        "secondary":{"usedPercent":97,"windowDurationMins":10080,"resetsAt":432000},
        "spendControlReached":false,"credits":credits
    }});
    let remaining = map_rate_limits_read(serde_json::from_value(raw).unwrap(), 100).unwrap();
    ctrl.observe_quota(&req, id, remaining, AuthoritativeFull, false)
        .await
        .unwrap();
    assert_eq!(acquire().await.unwrap().0, id);
    assert_eq!(f.pins.pinned_profile(&current).await.unwrap(), Some(id));
}

#[tokio::test]
async fn fm3_included_quota_and_credits_reach_both_audiences() {
    for kind in [
        QuotaUpdateKind::AuthoritativeFull,
        QuotaUpdateKind::SparseIncremental,
    ] {
        for (credits, phrase) in [
            (
                json!({"hasCredits":true,"unlimited":false,"balance":BALANCE}),
                Some("58395.0000000000000000 credits available"),
            ),
            (
                json!({"hasCredits":true,"unlimited":false,"balance":null}),
                Some("credits available (balance hidden)"),
            ),
            (
                json!({"hasCredits":true,"unlimited":true}),
                Some("unlimited credits available"),
            ),
            (
                json!({"hasCredits":true,"unlimited":false,"balance":"0"}),
                None,
            ),
        ] {
            let f = Fixture::new().await;
            let hooks = Arc::new(Events::default());
            let runtime = f.runtime(hooks.clone()).await;
            let ctrl = runtime.controller();
            let req = f.request(&[]);
            let id = key(3);
            ctrl.store().save_profile(&f.profile(3)).await.unwrap();
            let reading = codex_limits(credits, kind);
            ctrl.observe_quota(&req, id, reading, kind, false)
                .await
                .unwrap();
            let snapshot = runtime
                .pool_status_snapshot(&f.scope, &f.owner, None)
                .await
                .unwrap();
            let expected = match (phrase, kind) {
                (Some(_), _) => Reason::CreditsBlockedByPolicy,
                (None, QuotaUpdateKind::AuthoritativeFull) => Reason::OrdinaryUsageDisallowed,
                (None, QuotaUpdateKind::SparseIncremental) => Reason::RateLimitReached,
            };
            assert_eq!(
                snapshot.pool.reasons,
                [ProfileStatusReason {
                    profile_id: id,
                    reason: expected
                }]
            );
            assert_eq!(
                snapshot.pool.blocked_with_credits_count,
                u32::from(phrase.is_some())
            );
            assert_eq!(snapshot.pool.earliest_reset_at_ms, Some(WEEKLY_RESET));
            assert_eq!(
                snapshot.pool.time_until_earliest_reset_ms,
                Some(WEEKLY_RESET - 100)
            );
            let Err(ControllerError::Selection(error)) = ctrl.select_for_new_session(&req).await
            else {
                panic!("expected scoped refusal")
            };
            let human = format_human_exhaustion_refusal(&f.scope, &error);
            let notice = {
                let events = hooks.0.lock().unwrap();
                let [event] = events.as_slice() else {
                    panic!("expected one episode")
                };
                format_exhaustion_notice(event).unwrap()
            };
            assert_eq!(notice.earliest_reset_at_ms, Some(WEEKLY_RESET));
            assert!(!notice.summary_text.contains("credit-policy"));
            for text in [&notice.summary_text, &human] {
                assert!(text.contains("time_until_earliest_reset_ms=431999900"));
                if let Some(expected) = phrase {
                    assert!(text.contains(expected));
                    assert!(text.contains("credit_policy=disallow"));
                } else {
                    assert!(!text.contains("credits available") && !text.contains("credit-policy"));
                }
            }
            runtime
                .set_credit_usage_policy(id, CreditUsagePolicy::Allow)
                .await
                .unwrap();
            let allowed = runtime
                .pool_status_snapshot(&f.scope, &f.owner, None)
                .await
                .unwrap();
            assert_eq!(allowed.pool.blocked_with_credits_count, 0);
            if phrase.is_none() {
                assert_eq!(allowed.pool.reasons, snapshot.pool.reasons);
                continue;
            }
            assert!(
                human.contains("Ask the owner to allow credits")
                    && !human.contains("credit-policy")
            );
            assert!(!human.contains(&String::from(id)));
            assert!(
                notice
                    .summary_text
                    .contains("Ask the owner to allow credits")
            );
            assert_eq!(allowed.pool.usable_count, 1);
            let [row] = allowed.profiles.as_slice() else {
                panic!("missing profile")
            };
            let tier = assess_burn_down(
                ctrl.quota_health(id).unwrap().as_ref(),
                row.weekly_quota_floor_bps,
                row.credit_policy,
                row.load,
                &Default::default(),
                None,
                allowed.observed_at_ms,
            )
            .unwrap()
            .tier;
            assert_eq!(tier, CapacityTier::CreditReserve);
            assert_eq!(
                ctrl.select_for_new_session(&req)
                    .await
                    .unwrap()
                    .profile_id(),
                id
            );
            ctrl.set_weekly_floor(id, Some(100)).await.unwrap();
            let protected = runtime
                .pool_status_snapshot(&f.scope, &f.owner, None)
                .await
                .unwrap();
            assert_eq!(
                protected.pool.reasons,
                [ProfileStatusReason {
                    profile_id: id,
                    reason: Reason::BelowWeeklyQuotaFloor
                }]
            );
            assert_eq!(protected.pool.blocked_with_credits_count, 0);
        }
    }
}

#[tokio::test]
async fn fm3_window_reset_cannot_clear_a_standing_codex_refusal() {
    use CreditUsagePolicy::{Allow, Disallow};
    use QuotaUpdateKind::{AuthoritativeFull, SparseIncremental};

    let f = Fixture::new().await;
    let runtime = f.runtime(Events::default()).await;
    let ctrl = runtime.controller();
    let req = f.request(&[]);
    let id = key(3);
    ctrl.store().save_profile(&f.profile(3)).await.unwrap();
    let full = r#"{"ordinaryUsageAllowed":false,"rateLimits":{
        "primary":{"usedPercent":10,"windowDurationMins":300,"resetsAt":1000},
        "credits":{"hasCredits":true,"unlimited":false,"balance":"58395"}}}"#;
    let sparse = r#"{"rateLimits":{"rateLimitReachedType":"rate_limit_reached",
        "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":1000}}}"#;
    let standing = map_rate_limits_read(serde_json::from_str(full).unwrap(), 100).unwrap();
    assert_eq!(standing.ordinary_usage_allowed, Some(false));
    assert_eq!(standing.rate_limit_reached_type, None);
    ctrl.observe_quota(&req, id, standing, AuthoritativeFull, false)
        .await
        .unwrap();
    f.clock.advance(Duration::from_millis(1)).unwrap();
    let dated = map_rate_limits_updated(serde_json::from_str(sparse).unwrap(), 101).unwrap();
    assert_eq!(
        dated.rate_limit_reached_type,
        Some(RateLimitReachedType::OrdinaryQuotaReached)
    );
    ctrl.observe_quota(&req, id, dated, SparseIncremental, false)
        .await
        .unwrap();
    let merged = ctrl.quota_health(id).unwrap().unwrap();
    assert_eq!(merged.ordinary_usage_allowed, Some(false));
    assert_eq!(
        merged.windows,
        [QuotaWindow::from_minutes(300, 100, Some(1_000_000)).unwrap()]
    );

    for (step, now) in [(999_898, 999_999), (1, 1_000_000), (1_000, 1_001_000)] {
        f.clock.advance(Duration::from_millis(step)).unwrap();
        let refused = ctrl.select_for_new_session(&req).await;
        assert!(
            matches!(refused,
                Err(ControllerError::Selection(SelectionError::Exhausted(pool))) if pool.details().per_profile_reasons.get(&id) == Some(&Reason::CreditsBlockedByPolicy)
            ),
            "expected a credit policy refusal at {now}"
        );

        runtime.set_credit_usage_policy(id, Allow).await.unwrap();
        let snapshot = runtime
            .pool_status_snapshot(&f.scope, &f.owner, None)
            .await
            .unwrap();
        assert_eq!(snapshot.observed_at_ms, now);
        let row = snapshot.profiles.first().unwrap();
        assert_eq!(
            row.credits_summary,
            CreditsSummary::Limited {
                balance: CreditBalance::new("58395").unwrap(),
            }
        );
        let capacity = assess_burn_down(
            ctrl.quota_health(id).unwrap().as_ref(),
            row.weekly_quota_floor_bps,
            row.credit_policy,
            row.load,
            &Default::default(),
            None,
            now,
        )
        .unwrap();
        assert_eq!(capacity.tier, CapacityTier::CreditReserve);
        assert_eq!(
            ctrl.select_for_new_session(&req)
                .await
                .unwrap()
                .profile_id(),
            id
        );
        runtime.set_credit_usage_policy(id, Disallow).await.unwrap();
    }

    let healthy = r#"{"ordinaryUsageAllowed":true,"rateLimits":{"spendControlReached":false,
        "primary":{"usedPercent":0,"windowDurationMins":300,"resetsAt":19000}}}"#;
    let read = map_rate_limits_read(serde_json::from_str(healthy).unwrap(), 1_001_000).unwrap();
    ctrl.observe_quota(&req, id, read.clone(), AuthoritativeFull, false)
        .await
        .unwrap();
    assert_eq!(ctrl.quota_health(id).unwrap(), Some(read));
    assert_eq!(
        ctrl.select_for_new_session(&req)
            .await
            .unwrap()
            .profile_id(),
        id
    );
}

const CHILD_SOCKET: &str = "SWITCHBOARD_FM2_SOCKET";

async fn serve_managed_canaries(socket: std::ffi::OsString) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{accept_async, tungstenite::Message};
    let managed = PathBuf::from(std::env::var_os("CODEX_HOME").unwrap());
    let root = PathBuf::from(std::env::var_os("SWITCHBOARD_FM2_ROOT").unwrap());
    assert_eq!(
        std::env::var_os("HOME"),
        std::env::var_os("SWITCHBOARD_FM2_USER_HOME")
    );
    assert_eq!(
        managed,
        root.join("harness-profiles").join(String::from(key(3)))
    );
    assert_eq!(
        std::fs::read(managed.join("auth.json")).unwrap(),
        b"managed-canary"
    );
    let listener = tokio::net::UnixListener::bind(PathBuf::from(socket)).unwrap();
    println!("SWITCHBOARD_FM2_READY");
    for (method, result) in [
        (
            "account/read",
            json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":null,"planType":"plus"},"workspaceRouting":{"chatgptAccountId":"managed-canary","backendOrigin":"https://example.invalid","accountRoutingOverride":"NO_CONSTRAINT"}}),
        ),
        (
            "account/rateLimits/read",
            json!({"ordinaryUsageAllowed":true,"rateLimits":{"primary":{"usedPercent":7,"windowDurationMins":300}}}),
        ),
    ] {
        let mut peer = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        for name in ["initialize", "initialized", method] {
            let frame = peer.next().await.unwrap().unwrap();
            let input: Value = serde_json::from_slice(&frame.into_data()).unwrap();
            assert_eq!(input.get("method").and_then(Value::as_str), Some(name));
            if name != "initialized" {
                let id = input.get("id").unwrap();
                let reply = if name == "initialize" {
                    json!({})
                } else {
                    result.clone()
                };
                peer.send(Message::text(json!({"id":id,"result":reply}).to_string()))
                    .await
                    .unwrap();
            }
        }
    }
    println!("SWITCHBOARD_FM2_MANAGED_ONLY");
}

#[tokio::test]
async fn fm2_managed_child_and_native_probes_ignore_depleted_default_auth() {
    use codex_account_adapter::{
        CodexAccountAdapter, CodexHomeManager, UnixSocketCodexConnector, read_auth_file_fingerprint,
    };
    use std::fs;
    use tokio::io::{AsyncBufReadExt, BufReader};
    if let Some(socket) = std::env::var_os(CHILD_SOCKET) {
        serve_managed_canaries(socket).await;
        return;
    }
    let dir = tempfile::tempdir_in(".").unwrap();
    let root = PathBuf::from(dir.path().file_name().unwrap());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let default = root.join(".codex");
    fs::create_dir(&default).unwrap();
    let ambient = default.join("auth.json");
    fs::write(&ambient,br#"{"auth_mode":"chatgpt","tokens":{"account_id":"depleted-canary","access_token":"ambient-canary"}}"#).unwrap();
    fs::set_permissions(&ambient, fs::Permissions::from_mode(0o600)).unwrap();
    let before = read_auth_file_fingerprint(&ambient).unwrap();
    fs::set_permissions(&ambient, fs::Permissions::from_mode(0o0)).unwrap();
    assert_eq!(
        fs::File::open(&ambient).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    let f = Fixture::new().await;
    let mut p = f.profile(3);
    let slot = PrincipalSlotId::new_v7(1, [4; 10]);
    p.principal_slot_id = Some(slot);
    let homes = CodexHomeManager::new(root.clone(), default);
    let adapter = CodexAccountAdapter::new(
        homes,
        UnixSocketCodexConnector::new(f.clock.clone(), Duration::from_secs(3)),
        f.clock.clone(),
        std::env::current_exe().unwrap(),
        false,
        Duration::from_secs(60),
    );
    let spec = adapter
        .launch_spec(
            &p,
            &f.owner,
            DoorEpoch::initial().next().unwrap(),
            LaunchMode::Create,
        )
        .await
        .unwrap();
    assert_eq!(
        fs::metadata(&spec.codex_home).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let auth = spec.codex_home.join("auth.json");
    fs::write(&auth, b"managed-canary").unwrap();
    fs::set_permissions(auth, fs::Permissions::from_mode(0o600)).unwrap();
    let selector = format!(
        "{}::fm2_managed_child_and_native_probes_ignore_depleted_default_auth",
        module_path!().split_once("::").unwrap().1
    );
    let mut child = tokio::process::Command::new(&spec.executable)
        .args(["--exact", &selector, "--nocapture"])
        .env_clear()
        .env("HOME", "/wrong-home")
        .env("CODEX_HOME", root.join(".codex"))
        .envs(spec.environment)
        .env("SWITCHBOARD_FM2_ROOT", &root)
        .env(
            "SWITCHBOARD_FM2_USER_HOME",
            std::env::var_os("HOME").unwrap(),
        )
        .env(CHILD_SOCKET, &spec.socket_path)
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    loop {
        let line = lines
            .next_line()
            .await
            .unwrap()
            .expect("Switchboard child missed its test selector");
        if line.contains("SWITCHBOARD_FM2_READY") {
            break;
        }
    }
    assert!(
        matches!(adapter.probe_auth(&p).await.unwrap(),AuthProbeResult::Authenticated{principal_slot_id,..} if principal_slot_id==slot)
    );
    let observed = adapter.probe_quota(&p).await.unwrap();
    assert_eq!(observed.ordinary_usage_allowed, Some(true));
    assert_eq!(
        observed.windows,
        [QuotaWindow::from_minutes(300, 7, None).unwrap()]
    );
    let mut confirmed = false;
    while let Some(line) = lines.next_line().await.unwrap() {
        confirmed |= line.contains("SWITCHBOARD_FM2_MANAGED_ONLY");
    }
    assert!(child.wait().await.unwrap().success() && confirmed);
    fs::set_permissions(&ambient, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(before.same_revision(&read_auth_file_fingerprint(&ambient).unwrap()));
}
