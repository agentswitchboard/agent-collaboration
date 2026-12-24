use super::*;
use switchboard_account_contracts::{
    AccountHealthStateTag, CreditBalance, CreditUsagePolicy, CreditsSummary,
    ExhaustionEpisodeStateTag, ProfileRuntimeStateTag, ProfileStatusReason,
};

#[tokio::test]
async fn pinned_credit_refusal_preserves_load_and_pin_until_owner_allows() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let request = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    add(&ports, &own, 2).await;
    let target = session(&own, "pinned");
    ports.pin_if_absent(&target, id).await.unwrap();
    let ctrl = controller(&ports, 0);
    let mut exhausted = quota(100);
    exhausted.credits_availability = Some(CreditsSummary::Unlimited);
    exhausted
        .windows
        .push(QuotaWindow::from_minutes(300, 10, Some(150)).unwrap());
    ctrl.observe_quota(&request, id, exhausted, Kind::AuthoritativeFull, false)
        .await
        .unwrap();

    let outcome = ctrl.acquire_pinned_session(&request, &target, true).await;
    let Err(ControllerError::Pinned(error)) = outcome else {
        panic!("expected paid credit refusal")
    };
    assert_eq!(
        (error.profile_id, error.reason),
        (id, Reason::CreditsBlockedByPolicy)
    );
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), Some(id));
    assert_eq!(ctrl.load_snapshot_for(id).unwrap(), Default::default());
    assert!(
        matches!(ports.0.events.lock().unwrap().as_slice(),[Event::SessionPinnedAccountExhausted{
        profile_id,session,reason:Reason::CreditsBlockedByPolicy,reset_at_ms:Some(1100),time_until_reset_ms:Some(1000),failover_headroom_available:true,..}] if *profile_id==id && session==&target)
    );
    ctrl.set_credit_usage_policy(id, CreditUsagePolicy::Allow)
        .await
        .unwrap();
    let (same, _guard) = ctrl
        .acquire_pinned_session(&request, &target, true)
        .await
        .unwrap();
    assert_eq!(same, id);
    assert_eq!(ctrl.load_snapshot_for(id).unwrap().active_sessions, 1);
}

#[tokio::test]
async fn cached_status_reads_are_authorized_ordered_and_leave_episodes_alone() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let (foreign, other) = scope(2);
    let id = add(&ports, &own, 1).await;
    add(&ports, &other, 2).await;
    let ctrl = controller(&ports, 0);
    assert!(matches!(
        ctrl.pool_status_snapshot(&own, &foreign, None).await,
        Err(ControllerError::OutsideScope)
    ));
    let read = || ctrl.pool_status_snapshot(&own, &person, None);
    let cold = read().await.unwrap();
    assert_eq!(cold.profiles.len(), 1);
    assert_eq!(
        cold.profiles[0].health_state_tag,
        AccountHealthStateTag::Unknown
    );
    assert_eq!(
        cold.profiles[0].runtime_state_tag,
        ProfileRuntimeStateTag::Stopped
    );
    assert_eq!(
        cold.profiles[0].ineligibility_reason,
        Some(Reason::AuthUnavailable)
    );
    assert_eq!(ports.0.probes.load(Ordering::Relaxed), 0);
    let mut exhausted = quota(100);
    exhausted.credits_availability = Some(CreditsSummary::Limited {
        balance: CreditBalance::new("58395").unwrap(),
    });
    exhausted
        .windows
        .insert(0, QuotaWindow::from_minutes(300, 10, Some(101)).unwrap());
    ctrl.observe_quota(
        &personal_pool(&person, &own),
        id,
        exhausted.clone(),
        Kind::AuthoritativeFull,
        false,
    )
    .await
    .unwrap();
    let probes = ports.0.probes.load(Ordering::Relaxed);
    let (one, two) = tokio::join!(read(), read());
    let (mut first, second) = (one.unwrap(), two.unwrap());
    assert!(first.snapshot_revision > cold.snapshot_revision);
    assert_eq!(first.snapshot_revision + 1, second.snapshot_revision);
    first.snapshot_revision = second.snapshot_revision;
    assert_eq!(first, second);
    assert_eq!(
        first.pool.reasons,
        [ProfileStatusReason {
            profile_id: id,
            reason: Reason::CreditsBlockedByPolicy
        }]
    );
    assert_eq!(first.pool.earliest_reset_at_ms, Some(1100));
    assert_eq!(first.pool.time_until_earliest_reset_ms, Some(1000));
    assert_eq!(first.pool.blocked_with_credits_count, 1);
    assert!(first.profiles[0].credits_blocked_by_policy);
    assert_eq!(
        first.profiles[0].health_state_tag,
        AccountHealthStateTag::Healthy
    );
    assert_eq!(
        first.profiles[0].runtime_state_tag,
        ProfileRuntimeStateTag::Ready
    );
    assert_eq!(first.profiles[0].load, Default::default());
    let mut golden = first.clone();
    golden.snapshot_revision = u64::MAX;
    golden.observed_at_ms = i64::MAX;
    let json = serde_json::to_value(&golden).unwrap();
    assert_eq!(json["snapshot_revision"], u64::MAX);
    assert_eq!(json["observed_at_ms"], i64::MAX);
    assert_eq!(
        json["pool"],
        serde_json::json!({"exhaustion_episode_state_tag":"exhausted","earliest_reset_at_ms":1100,"time_until_earliest_reset_ms":1000,"usable_count":0,"blocked_count":1,"blocked_with_credits_count":1,"reasons":[{"profile_id":id,"reason":"credits_blocked_by_policy"}]})
    );
    assert_eq!(
        json["profiles"][0],
        serde_json::json!({
            "principal_slot_id":null,"principal_state_tag":"authenticated",
            "profile_id":id,"label":"1","owner_person_id":person,"auth_method":"oauth","harness":"Codex","admin_status":"Enabled","health_state_tag":"healthy","runtime_state_tag":"ready",
            "credit_policy":"disallow","credits_summary":{"kind":"limited","balance":"58395"},"credits_blocked_by_policy":true,"weekly_quota_floor_bps":null,
            "ineligibility_reason":"credits_blocked_by_policy","windows":[
            {"kind":"short","window_minutes":300,"remaining_percent":90,"remaining_bps":9000,"resets_at_ms":101,"time_until_reset_ms":1},
            {"kind":"weekly","window_minutes":10080,"remaining_percent":0,"remaining_bps":0,"resets_at_ms":1100,"time_until_reset_ms":1000}],
            "load":{"active_sessions":0,"in_flight_reservations":0,"five_min_load_units":0,"run_rate_bps_per_hour":null,"confidence":"unknown"}
        })
    );
    assert_eq!(
        serde_json::from_value::<switchboard_account_contracts::AccountPoolStatusSnapshot>(json)
            .unwrap(),
        golden
    );

    ctrl.set_credit_usage_policy(id, CreditUsagePolicy::Allow)
        .await
        .unwrap();
    for (key, status) in [
        (3, Admin::Disabled),
        (4, Admin::Retired),
        (5, Admin::Draining),
    ] {
        let closed = add(&ports, &own, key).await;
        ctrl.set_admin_status(closed, status).await.unwrap();
    }
    let allowed = read().await.unwrap();
    assert_eq!(allowed.profiles.len(), 4);
    assert_eq!(
        (
            allowed.pool.usable_count,
            allowed.pool.blocked_count,
            allowed.pool.blocked_with_credits_count
        ),
        (1, 3, 0)
    );
    assert_eq!(allowed.pool.earliest_reset_at_ms, None);
    assert_eq!(
        allowed.pool.exhaustion_episode_state_tag,
        ExhaustionEpisodeStateTag::Exhausted
    );
    ctrl.set_weekly_floor(id, Some(1)).await.unwrap();
    let protected = read().await.unwrap();
    assert_eq!(protected.pool.blocked_with_credits_count, 0);
    assert_eq!(
        protected.profiles[0].ineligibility_reason,
        Some(Reason::BelowWeeklyQuotaFloor)
    );
    assert_eq!(ports.0.events.lock().unwrap().len(), 1);
    assert_eq!(ports.0.probes.load(Ordering::Relaxed), probes);
    assert_eq!(ctrl.quota_health(id).unwrap(), Some(exhausted));
    assert_eq!(ctrl.load_snapshot_for(id).unwrap(), Default::default());
}

#[tokio::test]
async fn polling_between_equal_weight_selections_does_not_spend_a_turn() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let request = personal_pool(&person, &own);
    let first = add(&ports, &own, 1).await;
    let second = add(&ports, &own, 2).await;
    let ctrl = controller(&ports, 0);
    let pending = ctrl.select_for_new_session(&request).await.unwrap();
    assert_eq!(pending.profile_id(), first);
    drop(pending);

    let snapshot = ctrl
        .pool_status_snapshot(&own, &person, None)
        .await
        .unwrap();
    assert_eq!(snapshot.pool.usable_count, 2);
    assert!(
        snapshot
            .profiles
            .iter()
            .all(|p| p.load == Default::default())
    );
    let next = ctrl.select_for_new_session(&request).await.unwrap();
    assert_eq!(next.profile_id(), second);
    assert!(ports.0.events.lock().unwrap().is_empty());
}
