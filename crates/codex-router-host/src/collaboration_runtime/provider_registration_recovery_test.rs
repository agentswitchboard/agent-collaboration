#![forbid(unsafe_code)]

use super::{ProofFixture, ProviderRegistrationState, provider_session};
use router_clock::RuntimeClock;
use sqlx::Connection;
use std::time::Duration;

#[tokio::test]
async fn failed_startup_scan_withholds_until_retry_validates_and_recovers_launch() {
    use switchboard_session_store::{
        ProviderRegistrationCreator, ProviderRegistrationLaunch, ProviderRegistrationRead,
        StoredHarness, StoredSessionKind,
    };

    let fixture = Box::pin(ProofFixture::new()).await;
    let ProviderRegistrationState::Registered { attachment, .. } = fixture.state().await else {
        panic!("expected a registered session");
    };
    let mut launch = fixture.target.clone();
    launch.session_id = "pending-crash-recovery".to_owned().try_into().unwrap();
    let record = provider_session(
        fixture.database.parent().unwrap(),
        launch.clone(),
        &fixture.clock,
    );
    let facts = ProviderRegistrationLaunch {
        agent_program: StoredHarness::Claude,
        creator: ProviderRegistrationCreator::RouterOperator,
        session_kind: StoredSessionKind::Ordinary {},
    };
    let mut store = fixture.store.lock().await;
    store
        .record_provider_launch(&record, &attachment, &facts)
        .await
        .unwrap();
    let mut changes = store.subscribe_commits();
    drop(store);
    let mut db = fixture.connection().await;
    sqlx::query("ALTER TABLE provider_session_records RENAME TO held_records")
        .execute(&mut db)
        .await
        .unwrap();

    let scan = fixture
        .registrar
        .start_reconciliation(
            fixture.mac.system.status(),
            fixture.stop.clone(),
            &fixture.tasks,
            |_| async {},
        )
        .await;
    assert!(
        scan.is_err(),
        "the Host must be warned about the failed first scan"
    );
    assert!(
        !fixture.tasks.is_empty(),
        "the watcher must survive the first scan"
    );
    let sweep = Duration::from_secs(30);
    fixture
        .clock
        .not_due_check_now(fixture.clock.monotonic_now().after(sweep))
        .await;
    sqlx::query("ALTER TABLE held_records RENAME TO provider_session_records")
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    let id = &fixture.address.address().session_id;
    let mut store = fixture.store.lock().await;
    assert!(matches!(
        store.lookup_provider_registration(id).await.unwrap(),
        Some(ProviderRegistrationRead::Withheld(_))
    ));
    drop(store);
    fixture.clock.advance(sweep).unwrap();
    changes.changed().await.unwrap();
    fixture.ready().await;
    let mut store = fixture.store.lock().await;
    assert!(matches!(
        store.lookup_provider_registration(id).await.unwrap(),
        Some(ProviderRegistrationRead::Readable(_))
    ));
    assert!(matches!(
        store.provider_registration_state(&launch).await.unwrap(),
        Some(ProviderRegistrationState::Registered { .. })
    ));
    drop(store);
    fixture.close().await;
}
