use super::*;
#[test]
fn retains_one_latest_list_per_session_without_evicting_other_sessions() {
    let target = |n: usize| Target {
        endpoint: collaboration_protocol::EndpointRef {
            endpoint_id: "claude-local".to_owned().try_into().unwrap(),
            service_id: "019abcde-f001-7a23-8b45-6789abcdef20"
                .to_owned()
                .try_into()
                .unwrap(),
        },
        session_id: n.to_string().try_into().unwrap(),
    };
    let mut pending = Unplaced::default();
    for n in 0..64 {
        pending.retain_latest(target(n), vec!["old".into()]);
    }
    pending.retain_latest(target(0), vec!["latest".into()]);
    pending.retain_latest(target(64), vec![]);
    assert_eq!(pending.0.len(), 65);
    assert_eq!(pending.take("1"), Some((target(1), vec!["old".into()])));
    assert_eq!(pending.take("0"), Some((target(0), vec!["latest".into()])));
    assert_eq!(pending.take("0"), None);
    assert_eq!(pending.take("64"), Some((target(64), vec![])));
}

/// A real session store, and the session a create would have stored there.
async fn session_store() -> (
    tempfile::TempDir,
    Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
    crate::session_account_pin_store::ProviderSessionAccountPinStore,
    Target,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = switchboard_session_store::ProviderOperationStore::open(
        &dir.path().join("provider.sqlite"),
    )
    .await
    .unwrap();
    let store = Arc::new(tokio::sync::Mutex::new(store));
    let service = "019abcde-f001-7a23-8b45-6789abcdef20";
    let pins = crate::session_account_pin_store::ProviderSessionAccountPinStore::new(
        store.clone(),
        service.to_owned().try_into().unwrap(),
        service.parse().unwrap(),
    );
    let target = Target {
        endpoint: collaboration_protocol::EndpointRef {
            endpoint_id: "claude-local".to_owned().try_into().unwrap(),
            service_id: service.to_owned().try_into().unwrap(),
        },
        session_id: "created".to_owned().try_into().unwrap(),
    };
    (dir, store, pins, target)
}

#[tokio::test]
async fn a_create_that_left_no_session_lets_its_list_go_and_only_once_it_settled() {
    let (_dir, _store, pins, target) = session_store().await;
    for (create_settled, kept) in [(false, 1), (true, 0)] {
        let mut pending = Unplaced::default();
        let found = placement(&pins, &target).await;
        assert!(matches!(found, Placement::NotStored));
        let placed = pending.decide(found, create_settled, target.clone(), vec!["one".into()]);
        assert!(placed.is_none());
        assert_eq!(pending.0.len(), kept, "settled: {create_settled}");
    }
}

#[tokio::test]
async fn a_failed_read_keeps_the_list_after_the_create_settled() {
    let (dir, _store, pins, target) = session_store().await;
    let options =
        sqlx::sqlite::SqliteConnectOptions::new().filename(dir.path().join("provider.sqlite"));
    let mut raw = <sqlx::SqliteConnection as sqlx::Connection>::connect_with(&options)
        .await
        .unwrap();
    sqlx::query("ALTER TABLE provider_session_records RENAME TO unreadable_records")
        .execute(&mut raw)
        .await
        .unwrap();

    let mut pending = Unplaced::default();
    let found = placement(&pins, &target).await;
    assert!(matches!(found, Placement::Waiting));
    assert!(
        pending
            .decide(found, true, target, vec!["one".into()])
            .is_none()
    );
    assert_eq!(pending.0.len(), 1);
}

#[tokio::test]
async fn a_session_whose_registration_is_still_to_come_keeps_its_list_after_the_create_settled() {
    use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
    use switchboard_session_store_contracts::{
        ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
        StoredHarness, StoredSessionKind,
    };
    let (_dir, store, pins, target) = session_store().await;
    let human = ProviderIdentity::try_human("fixture".into()).unwrap();
    let profile = AccountProfileId::new_v7(6, [1; 10]);
    store
        .lock()
        .await
        .record_provider_launch(
            &switchboard_session_store_contracts::ProviderSessionRecord {
                account_profile_id: None,
                target: target.clone(),
                desired_state: Default::default(),
                antigravity_account_id: None,
                working_directory: "/fixture".to_owned().try_into().unwrap(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: human.clone(),
                approver: human,
                updated_at_ms: 10,
                resume: Default::default(),
            },
            &ProviderRegistrationAttachment {
                machine_id: pins.machine.clone(),
                organization_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
                enrollment_id: "019f0000-0000-7000-8000-000000000002".parse().unwrap(),
                workspace_id: "019f0000-0000-7000-8000-000000000003".parse().unwrap(),
            },
            &ProviderRegistrationLaunch {
                central_grant_origin: false,
                agent_program: StoredHarness::Claude,
                session_kind: StoredSessionKind::Ordinary {},
                creator: ProviderRegistrationCreator::RouterOperator,
            },
        )
        .await
        .unwrap();
    store
        .lock()
        .await
        .pin_account_profile_if_absent(&target, profile.as_uuid())
        .await
        .unwrap();

    let mut pending = Unplaced::default();
    let found = placement(&pins, &target).await;
    assert!(matches!(found, Placement::Waiting));
    assert!(
        pending
            .decide(found, true, target, vec!["one".into()])
            .is_none()
    );
    assert_eq!(pending.0.len(), 1);
}
