use crate::{
    RegistrationFailure,
    registration_fixture::{PARENT_ID, RegistrationFixture, parent},
};
use switchboard_session_store_contracts::{
    ProviderRegistrationState, ProviderSessionEnding, StoredEndCause, StoredSessionSettlement,
};

#[tokio::test]
async fn failed_credential_lookup_preserves_the_secret_until_the_generation_can_be_saved() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let id = PARENT_ID.parse().unwrap();
    let ending = ProviderSessionEnding::Settled {
        central_session_id: id,
        settlement: StoredSessionSettlement::Ended {
            cause: StoredEndCause::EndedForGood {},
            time: "2026-12-24T11:20:00.000Z".to_owned().try_into().unwrap(),
        },
    };
    let mut connection = fixture.credentials_connection().await;
    sqlx::query("UPDATE session_credentials SET attachment_generation=7")
        .execute(&mut connection)
        .await
        .unwrap();
    // Break the SELECT only. Both deletion keys remain usable, so an erroneous
    // fall-through would permanently erase the credential.
    sqlx::query("ALTER TABLE session_credentials RENAME COLUMN secret_sealed TO held_secret")
        .execute(&mut connection)
        .await
        .unwrap();
    let target = parent();
    assert!(matches!(
        registrar
            .settle_central_ending(&target, &fixture.attachment, &ending)
            .await,
        Err(RegistrationFailure::Store)
    ));
    assert!(matches!(
        registrar
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Registered { .. })
    ));
    sqlx::query("ALTER TABLE session_credentials RENAME COLUMN held_secret TO secret_sealed")
        .execute(&mut connection)
        .await
        .unwrap();
    let id = PARENT_ID.parse().unwrap();
    let credential = registrar
        .credentials
        .lock()
        .await
        .lookup_session_credential_by_central_id(&id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(credential.attachment_generation, 7);
    assert!(
        registrar
            .settle_central_ending(&target, &fixture.attachment, &ending)
            .await
            .unwrap()
    );
    assert!(
        registrar
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(&id)
            .await
            .unwrap()
            .is_none()
    );
    let archived = registrar
        .store
        .lock()
        .await
        .archived_session(&"lead".parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(archived.generation.get(), 7);
    assert_eq!(archived.target, target);
    let mut store = registrar.store.lock().await;
    let parent = store.session_record(&target).await.unwrap().unwrap();
    assert_eq!(
        parent.desired_state,
        switchboard_session_store_contracts::SessionDesiredState::Archived
    );
    assert_eq!(parent.target, target);
    drop(store);
    let directory = registrar.saved_read_directory_for_test();
    use switchboard_session_read_service::ReadSessionDirectory;
    let id = "lead".parse().unwrap();
    assert!(directory.locate(&id).await.is_none());
    let machine = &fixture.attachment.machine_id;
    let organization = fixture.attachment.organization_id.as_str();
    let snapshot = directory
        .registered_workspaces(machine, organization)
        .await
        .unwrap();
    assert_eq!(snapshot.len(), 1);
    let point = directory
        .registered_workspace_for_session(machine, organization, &id)
        .await
        .unwrap()
        .unwrap();
    for row in [&snapshot[0], &point] {
        assert_eq!(row.session_id, "lead");
        assert_eq!(row.workspace_id, fixture.attachment.workspace_id);
        assert_eq!(row.attachment_generation, 7);
    }
    let entry = directory.history(&id).await.unwrap();
    assert_eq!(entry.attachment_generation.get(), 7);
    assert_eq!(
        entry.workspace_id,
        Some(fixture.attachment.workspace_id.clone())
    );
}

#[tokio::test]
async fn only_an_ended_for_good_parent_can_fork_after_settlement() {
    for cause in [
        StoredEndCause::GivenUp {},
        StoredEndCause::Revoked {},
        StoredEndCause::MachineRevoked {},
    ] {
        let fixture = RegistrationFixture::new().await;
        let registrar = fixture.open_registrar().await;
        fixture.record_registered_parent(&registrar).await;
        let target = parent();
        let record = registrar
            .store
            .lock()
            .await
            .session_record(&target)
            .await
            .unwrap()
            .unwrap();
        let ending = ProviderSessionEnding::Settled {
            central_session_id: PARENT_ID.parse().unwrap(),
            settlement: StoredSessionSettlement::Ended {
                cause,
                time: "2026-12-24T11:20:00.000Z".to_owned().try_into().unwrap(),
            },
        };
        assert!(
            registrar
                .store
                .lock()
                .await
                .settle_provider_registration(
                    &target,
                    &fixture.attachment,
                    &ending,
                    registrar.now_ms()
                )
                .await
                .unwrap()
        );
        assert!(
            matches!(
                registrar.prepare_owner_fork(&record).await,
                Err(RegistrationFailure::Authority)
            ),
            "{ending:?}"
        );
    }
}
