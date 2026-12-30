use super::*;
use switchboard_session_store_contracts::{
    ProviderSessionEnding, StoredEndCause, StoredSessionSettlement,
};

#[tokio::test]
async fn archive_keeps_the_binding_until_read_scope_withdraws_it() {
    let fixture = BindingRuntime::start(true).await;
    fixture.register_session().await;
    fixture.await_publication().await;
    fixture.write_credential(7).await;
    fixture.await_publication().await;
    let mut feed = fixture.connect(2, Some(7));

    // Settlement keeps the provider lock through credential erasure.
    let central_session_id = fixture.binding.central_session_id.clone();
    let mut store = fixture.sessions.lock().await;
    store
        .save_attachment_generation(
            &fixture.target,
            &fixture.attachment,
            &central_session_id,
            7_u64.try_into().unwrap(),
            50,
        )
        .await
        .unwrap();
    fixture.withdraw_credential().await;
    let ending = ProviderSessionEnding::Settled {
        central_session_id,
        settlement: StoredSessionSettlement::Ended {
            cause: StoredEndCause::EndedForGood {},
            time: "2026-12-24T11:20:00.000Z".to_owned().try_into().unwrap(),
        },
    };
    assert!(
        store
            .settle_provider_registration(&fixture.target, &fixture.attachment, &ending, 60)
            .await
            .unwrap()
    );
    drop(store);
    fixture.await_publication().await;
    assert_eq!(fixture.hub.builds.load(Ordering::Relaxed), 1);
    assert!(matches!(
        feed.changes.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    fixture.connect(2, Some(7));

    for (revision, visible) in [(3, false), (4, true)] {
        fixture.allowed.store(visible, Ordering::SeqCst);
        fixture.notifier.notify();
        fixture.await_publication().await;
        let mut binding = expected_binding(7);
        if !visible {
            binding.workspace_id = None;
        }
        assert_eq!(
            feed.changes.try_recv().unwrap(),
            Event::BindingChanged {
                broker_epoch: fixture.hub.epoch,
                revision,
                binding,
            }
        );
        fixture.connect(revision, visible.then_some(7));
    }
    assert_eq!(fixture.hub.builds.load(Ordering::Relaxed), 3);
    fixture.stop().await;
}

#[tokio::test]
async fn lagged_credential_changes_force_one_rebuild_then_resume_point_updates() {
    let fixture = BindingRuntime::start(true).await;
    fixture.register_session().await;
    fixture.await_publication().await;
    // Hold the writer lock until the bounded change queue has overflowed.
    let mut credentials = fixture.credentials.lock().await;
    for generation in 1..=257 {
        let write = fixture
            .credential
            .clone()
            .with_attachment_generation(generation)
            .unwrap();
        credentials
            .upsert_authorized_session_credential(&write, 40 + generation)
            .await
            .unwrap();
    }
    drop(credentials);
    fixture.await_publication().await;
    fixture.connect(2, Some(257));
    assert_eq!(fixture.hub.builds.load(Ordering::Relaxed), 2);
    fixture.write_credential(258).await;
    fixture.await_publication().await;
    fixture.connect(3, Some(258));
    assert_eq!(fixture.hub.builds.load(Ordering::Relaxed), 2);
    fixture.stop().await;
}
