use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use switchboard_session_store::SharedSessionStore;
use switchboard_session_store::store_fixture::StoreFixture;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderRegistrationState, ProviderSessionBinding, ProviderSessionEnding, StoredHarness,
    StoredSessionKind,
};

#[test]
fn s6_only_an_ended_registration_retires_subscribers() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let labels = [
        "missing",
        "legacy",
        "launched",
        "registered",
        "ended",
        "error",
    ];
    let mut reach = ReachTracker::new(&labels);
    let mut cases = 0;
    hegel::Hegel::new(|case| {
        let route = case.draw(gs::integers::<usize>().max_value(labels.len() - 1));
        let id = case.draw(gs::integers::<u32>());
        runtime.block_on(check_retirement(route, id));
        reach.mark(labels[route]);
        cases += 1;
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("cases={cases} {reach:?}");
    assert!(cases >= 300);
    reach.assert_all_reached();
}

async fn check_retirement(route: usize, id: u32) {
    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let store = Arc::new(SharedSessionStore::new(fixture.store.clone()));
    let mut target = fixture.record_session(&format!("legacy-{id}")).await;
    if route == 0 {
        target.session_id = format!("unknown-{id}").try_into().unwrap();
    }
    if (2..=4).contains(&route) {
        let mut guard = store.lock().await;
        let mut row = guard.session_record(&target).await.unwrap().unwrap();
        target.session_id = format!("registered-{id}").try_into().unwrap();
        row.target = target.clone();
        let attachment = ProviderRegistrationAttachment {
            machine_id: "019abcde-f001-7a23-8b45-6789abcdef20".parse().unwrap(),
            organization_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
            enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
            workspace_id: "019abcde-f001-7a23-8b45-6789abcdef23".parse().unwrap(),
        };
        let launch = ProviderRegistrationLaunch {
            central_grant_origin: false,
            agent_program: StoredHarness::Cursor,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        guard
            .record_provider_launch(&row, &attachment, &launch)
            .await
            .unwrap();
        if route == 3 {
            let binding = ProviderSessionBinding::new(
                "019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap(),
            );
            guard
                .save_provider_registration(&target, &attachment, &binding, 1)
                .await
                .unwrap();
        } else if route == 4 {
            assert!(
                guard
                    .settle_provider_registration(
                        &target,
                        &attachment,
                        &ProviderSessionEnding::Unbound,
                        1
                    )
                    .await
                    .unwrap()
            );
        }
    }
    if route == 5 {
        use sqlx::Connection as _;
        let mut writer = sqlx::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new().filename(&fixture.path),
        )
        .await
        .unwrap();
        sqlx::query("UPDATE provider_session_records SET registration_phase='invalid'")
            .execute(&mut writer)
            .await
            .unwrap();
    }
    let observed = store
        .lock()
        .await
        .provider_registration_state(&target)
        .await;
    assert!(matches!(
        (route, observed),
        (0, Ok(None))
            | (1, Ok(Some(ProviderRegistrationState::Legacy)))
            | (2, Ok(Some(ProviderRegistrationState::Launched { .. })))
            | (3, Ok(Some(ProviderRegistrationState::Registered { .. })))
            | (4, Ok(Some(ProviderRegistrationState::Ended { .. })))
            | (5, Err(_))
    ));
    let hub = Arc::new(ProviderSessionEventHub::new(
        fixture.clock.clone(),
        Arc::new(collaboration_service::StoreRegistrationScopeLookup::new(
            store.clone(),
        )),
    ));
    let door = SessionOwnerDoor::new(
        None,
        crate::session_owner_scripted_harness_test::harness_refusing_first_activation,
        fixture.clock.clone(),
        store,
        hub.clone(),
        CancellationToken::new(),
        Default::default(),
    );
    let session = collaboration_protocol::ProviderIdentity::session_to_board(&target).unwrap();
    let mut old = hub.attach_or_prepare_live(session.clone()).await.unwrap();
    door.retire_centrally_settled(&target).await;
    let new = hub.attach_loaded_live(&session).await.unwrap();
    assert_eq!(new.epoch, old.epoch + u64::from(route == 4));
    if route == 4 {
        assert!(
            matches!(old.receiver.try_recv().unwrap().event,session_event_model::SessionEvent::ResyncRequired{replay_epoch} if replay_epoch==new.epoch)
        );
    } else {
        assert!(matches!(
            old.receiver.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
    }
    door.shutdown().await;
}
