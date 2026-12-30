use super::*;

#[tokio::test]
async fn registered_managed_creator_keeps_its_own_custody_and_registration_retries() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let child = session_ref("sidekick");
    let parent_id: CentralSessionId = PARENT_ID.parse().unwrap();
    fixture
        .record_launch(
            &registrar,
            &child,
            parent_creator(),
            StoredSessionKind::Delegate {
                parent: parent_id.clone(),
            },
        )
        .await;
    let pending = registrar
        .load_startup_snapshot()
        .await
        .unwrap()
        .into_iter()
        .filter(|row| row.target == child)
        .collect::<Vec<_>>();
    assert_eq!(pending.len(), 1);
    let link = fixture.link();

    assert!(
        registrar
            .interactive_sessions()
            .creator_secret_by_central_id(&link, &parent_id)
            .await
            .unwrap()
            .is_none()
    );
    let SessionCreator::Session {
        session_id,
        presented,
    } = registrar
        .recover_creator(&link, &parent_creator())
        .await
        .unwrap()
    else {
        panic!("expected managed creator")
    };
    assert_eq!(session_id, parent_id);
    assert_parent_secret(&presented);

    fixture.key.0.store(true, Ordering::SeqCst);
    assert!(matches!(
        registrar.recover_creator(&link, &parent_creator()).await,
        Err(RegistrationFailure::KeyUnavailable)
    ));
    let close_local = |_| async { panic!("transient creator failure closed a session") };
    let pending = fixture
        .drive(
            registrar.recover_startup_rows(&link, pending, &close_local),
            no_central_call,
        )
        .await;
    assert!(matches!(&pending[..], [entry] if matches!(entry.duty, StartupDuty::Register(_))));
    assert!(matches!(
        registrar
            .store
            .lock()
            .await
            .provider_registration_state(&child)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Launched { .. })
    ));
}
