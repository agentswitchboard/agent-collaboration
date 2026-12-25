use super::*;

#[tokio::test]
async fn failed_probe_is_local_to_one_profile_during_selection_and_observation() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let unavailable = add(&ports, &own, 1).await;
    let healthy = add(&ports, &own, 2).await;
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .insert(unavailable, Error::Unavailable);
    let ctrl = controller(&ports, 0);
    let target = session(&own, "healthy-sibling");
    let (winner, _guard) = ctrl
        .select_and_pin_new_session(&req, &target, None, true)
        .await
        .unwrap();
    assert_eq!(winner, healthy);
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), Some(healthy));
    ctrl.observe_quota(&req, healthy, quota(25), Kind::AuthoritativeFull, true)
        .await
        .unwrap();
    assert_eq!(ports.0.samples.lock().unwrap().len(), 1);
    assert!(ports.0.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_probes_report_each_profile_and_allow_a_later_retry() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let ids = [add(&ports, &own, 1).await, add(&ports, &own, 2).await];
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .extend(ids.map(|id| (id, Error::Unavailable)));
    let ctrl = controller(&ports, 0);
    let target = session(&own, "retry");
    let Err(ControllerError::Selection(SelectionError::NoneAvailable(details))) = ctrl
        .select_and_pin_new_session(&req, &target, None, true)
        .await
    else {
        panic!("expected scoped selection refusal");
    };
    assert_eq!(
        details.per_profile_reasons,
        BTreeMap::from(ids.map(|id| (id, Reason::QuotaUnavailable)))
    );
    assert_eq!(details.earliest_reset_at_ms, None);
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), None);
    assert!(ports.0.events.lock().unwrap().is_empty());
    assert_eq!(details.per_profile_breakdowns.len(), 2);
    assert!(
        details
            .per_profile_breakdowns
            .iter()
            .all(|b| b.reason == Reason::QuotaUnavailable && b.windows.is_empty())
    );
    ports.0.probe_errors.lock().unwrap().remove(&ids[1]);
    assert_eq!(
        ctrl.select_and_pin_new_session(&req, &target, None, true)
            .await
            .unwrap()
            .0,
        ids[1]
    );
}

#[tokio::test]
async fn unsupported_probe_allows_a_session_until_an_explicit_429() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    ports
        .0
        .probe_errors
        .lock()
        .unwrap()
        .insert(id, Error::NotSupported);
    let ctrl = controller(&ports, 0);
    let target = session(&own, "unmetered");
    assert_eq!(
        ctrl.select_and_pin_new_session(&req, &target, None, true)
            .await
            .unwrap()
            .0,
        id
    );
    let blocked = ProfileQuotaHealth {
        observed_at_ms: 100,
        rate_limit_reached_type: Some(
            switchboard_account_contracts::RateLimitReachedType::AccountQuota,
        ),
        ..Default::default()
    };
    ctrl.observe_quota(&req, id, blocked, Kind::SparseIncremental, true)
        .await
        .unwrap();
    assert!(matches!(
        ctrl.select_and_pin_new_session(&req, &session(&own, "after-429"), None, true)
            .await,
        Err(ControllerError::Selection(_))
    ));
}

#[tokio::test]
async fn a_busy_profile_does_not_open_an_exhaustion_episode() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let req = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    ports.0.probe_errors.lock().unwrap().insert(id, Error::Busy);
    let ctrl = controller(&ports, 0);
    let target = session(&own, "busy");
    assert!(matches!(
        ctrl.select_and_pin_new_session(&req, &target, None, true)
            .await,
        Err(ControllerError::Selection(SelectionError::Busy))
    ));
    assert!(ports.0.events.lock().unwrap().is_empty());
    assert_eq!(ports.pinned_profile(&target).await.unwrap(), None);

    let sibling = add(&ports, &own, 2).await;
    let (selected, _guard) = ctrl
        .select_and_pin_new_session(&req, &target, None, true)
        .await
        .unwrap();
    assert_eq!(selected, sibling);
    assert!(ports.0.events.lock().unwrap().is_empty());
}
