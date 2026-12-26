use super::*;
use switchboard_account_contracts::{
    CreditBalance,
    CreditUsagePolicy::{Allow, Disallow},
    CreditsSummary, RateLimitReachedType,
};

fn exhausted(active_week: bool) -> ProfileQuotaHealth {
    let mut reading = quota(20);
    if !active_week {
        reading.windows.clear();
    }
    reading
        .windows
        .push(QuotaWindow::from_minutes(300, 100, Some(400)).unwrap());
    reading.credits_availability = Some(CreditsSummary::Limited {
        balance: CreditBalance::new("12").unwrap(),
    });
    reading
}

#[tokio::test]
async fn live_credit_refusal_reports_once_without_moving_pin_or_reserving_load() {
    for floor in [None, Some(500)] {
        for active_week in [true, false] {
            for sibling in [true, false] {
                let ports = Ports::default();
                let (person, own) = scope(1);
                let req = personal_pool(&person, &own);
                let target = session(&own, "live");
                let id = add(&ports, &own, 1).await;
                let ctrl = controller(&ports, 0);
                let (pin, _guard) = ctrl
                    .select_and_pin_new_session(&req, &target, None, true)
                    .await
                    .unwrap();
                assert_eq!(pin, id);
                if sibling {
                    add(&ports, &own, 2).await;
                }
                ctrl.set_weekly_floor(id, floor).await.unwrap();
                ctrl.observe_quota(
                    &req,
                    id,
                    exhausted(active_week),
                    Kind::AuthoritativeFull,
                    false,
                )
                .await
                .unwrap();
                let before = ctrl.load_snapshot_for(id).unwrap();
                assert_eq!(before.active_sessions, 1);

                let result = ctrl
                    .check_live_session_turn_policy(
                        &req,
                        &target,
                        switchboard_account_contracts::PinnedModelLimit::WindowsOnly,
                    )
                    .await;
                let Err(ControllerError::Pinned(error)) = result else {
                    panic!("expected a pinned credit refusal: {result:?}");
                };
                assert_eq!(error.reason, Reason::CreditsBlockedByPolicy);
                assert_eq!(error.profile_id, id);
                assert_eq!(ports.pinned_profile(&target).await.unwrap(), Some(id));
                assert_eq!(ctrl.load_snapshot_for(id).unwrap(), before);
                let events = ports.0.events.lock().unwrap();
                let pinned = if sibling {
                    &events[..]
                } else {
                    assert!(matches!(
                        events.first(),
                        Some(Event::AllAccountsExhausted { .. })
                    ));
                    &events[1..]
                };
                let [
                    Event::SessionPinnedAccountExhausted {
                        reason: Reason::CreditsBlockedByPolicy,
                        session,
                        profile_id,
                        failover_headroom_available,
                        load_snapshot,
                        ..
                    },
                ] = pinned
                else {
                    panic!("expected a single pinned refusal: {events:?}")
                };
                assert_eq!((session, *profile_id), (&target, id));
                assert_eq!(*failover_headroom_available, sibling);
                assert_eq!(load_snapshot.active_sessions, 1);
            }
        }
    }
}

#[tokio::test]
async fn live_policy_is_sticky_unless_included_usage_would_spill_into_disallowed_credits() {
    let zero = CreditsSummary::Limited {
        balance: CreditBalance::new("0").unwrap(),
    };
    for (policy, reading) in [
        (Allow, exhausted(true)),
        (
            Disallow,
            ProfileQuotaHealth {
                credits_availability: Some(zero),
                ..exhausted(true)
            },
        ),
        (
            Disallow,
            ProfileQuotaHealth {
                credits_availability: None,
                ..exhausted(true)
            },
        ),
        (
            Disallow,
            ProfileQuotaHealth {
                credits_unlimited: Some(true),
                ..quota(97)
            },
        ),
        (
            Disallow,
            ProfileQuotaHealth {
                rate_limit_reached_type: Some(RateLimitReachedType::SpendLimit),
                ..exhausted(true)
            },
        ),
        (Disallow, quota(10)),
    ] {
        let ports = Ports::default();
        let (person, own) = scope(1);
        let req = personal_pool(&person, &own);
        let target = session(&own, "live");
        let id = add(&ports, &own, 1).await;
        let ctrl = controller(&ports, 0);
        let (_, _guard) = ctrl
            .select_and_pin_new_session(&req, &target, None, true)
            .await
            .unwrap();
        ctrl.set_weekly_floor(id, Some(500)).await.unwrap();
        ctrl.set_credit_usage_policy(id, policy).await.unwrap();
        ctrl.observe_quota(&req, id, reading, Kind::AuthoritativeFull, false)
            .await
            .unwrap();
        let before = ctrl.load_snapshot_for(id).unwrap();
        let count = ports.0.events.lock().unwrap().len();
        assert_eq!(
            ctrl.check_live_session_turn_policy(
                &req,
                &target,
                switchboard_account_contracts::PinnedModelLimit::WindowsOnly
            )
            .await
            .unwrap(),
            id
        );
        assert_eq!(ports.pinned_profile(&target).await.unwrap(), Some(id));
        assert_eq!(ctrl.load_snapshot_for(id).unwrap(), before);
        assert_eq!(ports.0.events.lock().unwrap().len(), count);
    }
}

struct PinProbes(Arc<Mutex<Vec<(Id, &'static str)>>>, bool);
impl AccountAdapterRegistry for PinProbes {
    async fn runtime_status(&self, profile: &AccountProfile) -> Result<RuntimeStatus, Error> {
        self.0.lock().unwrap().push((profile.profile_id, "runtime"));
        Ok(RuntimeStatus {
            principal: PrincipalHealth::Authenticated,
            runtime_alive: true,
            cooldown_until_ms: None,
        })
    }
    async fn initial_quota(&self, profile: &AccountProfile) -> Result<ProfileQuotaHealth, Error> {
        self.0.lock().unwrap().push((profile.profile_id, "quota"));
        if self.1 {
            Ok(quota(20))
        } else {
            Err(Error::NotSupported)
        }
    }
}

#[tokio::test]
async fn live_prompt_only_probes_the_pin_even_without_telemetry() {
    for supported in [true, false] {
        let ports = Ports::default();
        let (person, own) = scope(1);
        let req = personal_pool(&person, &own);
        let target = session(&own, "live");
        add(&ports, &own, 1).await;
        let id = add(&ports, &own, 2).await;
        add(&ports, &own, 3).await;
        ports.pin_if_absent(&target, id).await.unwrap();
        let probes = Arc::new(Mutex::new(Vec::new()));
        let ctrl = AccountController::new(
            clock(),
            || Err(Error::Unavailable),
            ports.clone(),
            ports.clone(),
            ports.clone(),
            PinProbes(probes.clone(), supported),
            10000,
        );
        assert_eq!(
            ctrl.check_live_session_turn_policy(
                &req,
                &target,
                switchboard_account_contracts::PinnedModelLimit::WindowsOnly
            )
            .await
            .unwrap(),
            id
        );
        assert_eq!(*probes.lock().unwrap(), [(id, "runtime"), (id, "quota")]);
        if supported {
            probes.lock().unwrap().clear();
            assert_eq!(
                ctrl.check_live_session_turn_policy(
                    &req,
                    &target,
                    switchboard_account_contracts::PinnedModelLimit::WindowsOnly
                )
                .await
                .unwrap(),
                id
            );
            assert!(probes.lock().unwrap().is_empty());
        } else {
            assert_eq!(ctrl.quota_health(id).unwrap(), None);
        }
        assert_eq!(ctrl.load_snapshot_for(id).unwrap(), Default::default());
        assert!(ports.0.events.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn live_policy_refuses_outside_scope_before_probing() {
    let ports = Ports::default();
    let (owner, own) = scope(1);
    let (other, foreign) = scope(2);
    let req = personal_pool(&owner, &own);
    let target = session(&own, "live");
    let id = add(&ports, &own, 1).await;
    let ctrl = controller(&ports, 0);
    assert!(matches!(
        ctrl.check_live_session_turn_policy(
            &req,
            &target,
            switchboard_account_contracts::PinnedModelLimit::WindowsOnly
        )
        .await,
        Err(ControllerError::OutsideScope)
    ));
    ports.pin_if_absent(&target, id).await.unwrap();
    let mut wrong = target.clone();
    wrong.machine_id = String::from(Id::new_v7(8, [9; 10])).parse().unwrap();
    ports.pin_if_absent(&wrong, id).await.unwrap();
    for (request, session) in [
        (&req, &wrong),
        (&personal_pool(&other, &own), &target),
        (&personal_pool(&other, &foreign), &target),
    ] {
        assert!(matches!(
            ctrl.check_live_session_turn_policy(
                request,
                session,
                switchboard_account_contracts::PinnedModelLimit::WindowsOnly
            )
            .await,
            Err(ControllerError::OutsideScope)
        ));
    }
    ports
        .0
        .session_harnesses
        .lock()
        .unwrap()
        .insert(target.clone(), Harness::Claude);
    assert!(matches!(
        ctrl.check_live_session_turn_policy(
            &req,
            &target,
            switchboard_account_contracts::PinnedModelLimit::WindowsOnly
        )
        .await,
        Err(ControllerError::Port(Error::NotSupported))
    ));
    assert_eq!(ports.0.probes.load(Ordering::SeqCst), 0);
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), Some(id));
    assert!(ports.0.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_fresh_negative_reprobes_and_a_healthy_sample_lasts_five_minutes() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let target = session(&own, "live");
    let id = add(&ports, &own, 1).await;
    ports.pin_if_absent(&target, id).await.unwrap();
    let time = clock();
    let ctrl = controller_at(&ports, 0, time.clone());
    ports
        .0
        .runtime_override
        .lock()
        .unwrap()
        .insert(id, (PrincipalHealth::SignedOut, false, None));
    ctrl.refresh_pool(&req).await.unwrap();
    ports.0.runtime_override.lock().unwrap().clear();
    assert_eq!(
        ctrl.check_live_session_turn_policy(
            &req,
            &target,
            switchboard_account_contracts::PinnedModelLimit::WindowsOnly
        )
        .await
        .unwrap(),
        id
    );
    let count = ports.0.probes.load(Ordering::SeqCst);
    time.advance(std::time::Duration::from_secs(300)).unwrap();
    assert_eq!(
        ctrl.check_live_session_turn_policy(
            &req,
            &target,
            switchboard_account_contracts::PinnedModelLimit::WindowsOnly
        )
        .await
        .unwrap(),
        id
    );
    assert_eq!(ports.0.probes.load(Ordering::SeqCst), count);
    time.advance(std::time::Duration::from_millis(1)).unwrap();
    assert_eq!(
        ctrl.check_live_session_turn_policy(
            &req,
            &target,
            switchboard_account_contracts::PinnedModelLimit::WindowsOnly
        )
        .await
        .unwrap(),
        id
    );
    assert_eq!(ports.0.probes.load(Ordering::SeqCst), count + 1);
}

#[tokio::test]
async fn each_paid_model_refusal_reports_the_pin_without_reopening_the_episode() {
    use switchboard_account_contracts::{BucketQuotaHealth, PinnedModelLimit};
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = PoolRequest {
        limit_id: Some("seven_day_opus"),
        ..personal_pool(&person, &own)
    };
    let target = session(&own, "live");
    let id = add(&ports, &own, 1).await;
    ports.pin_if_absent(&target, id).await.unwrap();
    let ctrl = controller(&ports, 0);
    let mut observed = quota(0);
    observed.credits_in_use = Some(true);
    observed.buckets.insert(
        "seven_day_opus".into(),
        BucketQuotaHealth::new("seven_day_opus".into(), Some(100), Some(0), Some(300)).unwrap(),
    );
    ctrl.observe_quota(&req, id, observed, Kind::SparseIncremental, false)
        .await
        .unwrap();
    for limit in [
        PinnedModelLimit::WindowsOnly,
        PinnedModelLimit::Bucket("seven_day_sonnet"),
    ] {
        assert_eq!(
            ctrl.check_live_session_turn_policy(&req, &target, limit)
                .await
                .unwrap(),
            id
        );
    }
    for limit in [
        PinnedModelLimit::Bucket("seven_day_opus"),
        PinnedModelLimit::AnyBucket,
    ] {
        assert!(
            matches!(ctrl.check_live_session_turn_policy(&req,&target,limit).await,Err(ControllerError::Pinned(error)) if error.reason==Reason::CreditsBlockedByPolicy)
        );
    }
    let events = ports.0.events.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::SessionPinnedAccountExhausted { .. }))
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::AllAccountsExhausted { .. }))
            .count(),
        1
    );
}
