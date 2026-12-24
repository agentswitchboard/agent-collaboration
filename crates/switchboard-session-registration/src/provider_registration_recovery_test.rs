//! Registration and custody recovery after an interrupted launch or a failed credential read.

#[path = "provider_registration_read_scope_test.rs"]
mod read_scope;

use central_link_protocol::{CentralCall, CentralCallReply};
use fleet_identity_protocol::{
    RegisterFleetSessionReply, RegisterMode, SessionCreator, SessionKind, SessionSecret,
    SessionStartEligibility, StartAuthority,
};
use fleet_rpc::Envelope;
use std::{cell::Cell, sync::atomic::Ordering};
use switchboard_session_store_contracts::{
    ProviderRegistrationCreator, ProviderRegistrationState, ProviderSessionEnding,
    StoredSessionKind,
};
use workspace_ids::CentralSessionId;

use super::{RegistrationFailure, StartupDuty};

use crate::registration_fixture::{
    CHILD_ID, OTHER_ID, PARENT_ID, RegistrationFixture, WORKSPACE_ID, assert_parent_secret,
    create_request, no_central_call, parent, parent_creator, parent_secret, session_ref,
};

#[tokio::test]
async fn startup_validate_retries_after_keychain_unlock_without_ending_parent() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let startup = registrar.load_startup_snapshot().await.unwrap();
    assert_eq!(startup.len(), 1);
    let link = fixture.link();
    let close_local = |_| async { panic!("transient keychain error closed the session") };

    fixture.key.0.store(true, Ordering::SeqCst);
    let pending = fixture
        .drive(
            registrar.recover_startup_rows(&link, startup, &close_local),
            no_central_call,
        )
        .await;
    assert!(matches!(&pending[..], [entry] if matches!(entry.duty, StartupDuty::Validate(_))));
    assert!(!registrar.read_custody.allows(&parent()));
    assert!(
        registrar
            .registered_central_session_id(&parent())
            .await
            .unwrap()
            .is_some()
    );

    fixture.key.0.store(false, Ordering::SeqCst);
    let pending = fixture
        .drive(
            registrar.recover_startup_rows(&link, pending, &close_local),
            no_central_call,
        )
        .await;
    assert!(pending.is_empty());
    assert!(registrar.read_custody.allows(&parent()));
    assert!(
        registrar
            .registered_central_session_id(&parent())
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn prepare_start_preserves_parent_while_keychain_is_locked() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let admit = || {
        registrar
            .admit_session_start(create_request(), parent(), None)
            .unwrap()
    };

    fixture.key.0.store(true, Ordering::SeqCst);
    let refused = fixture
        .drive(registrar.prepare_start(admit()), no_central_call)
        .await;
    let Err(failure) = refused else {
        panic!("locked creator permitted a session start")
    };
    assert_eq!(
        failure.failure_kind(),
        collaboration_protocol::ConversationOperationFailureKind::Unavailable
    );
    assert!(failure.message().contains("Keychain"));
    assert!(
        registrar
            .registered_central_session_id(&parent())
            .await
            .unwrap()
            .is_some()
    );

    fixture.key.0.store(false, Ordering::SeqCst);
    let (_, prepared) = fixture
        .drive(registrar.prepare_start(admit()), |call| {
            let CentralCall::CheckSessionStartEligibility(call) = call else {
                panic!("expected start eligibility")
            };
            let StartAuthority::Session {
                session_id,
                presented,
            } = &call.body.authority
            else {
                panic!("expected session authority")
            };
            assert_eq!(session_id.as_str(), PARENT_ID);
            assert_parent_secret(presented);
            CentralCallReply::CheckSessionStartEligibility(Envelope {
                target: call.target.clone(),
                body: SessionStartEligibility::Eligible {
                    workspace_id: WORKSPACE_ID.parse().unwrap(),
                    binding: call.body.binding().unwrap(),
                },
            })
        })
        .await
        .unwrap();
    assert_eq!(prepared.workspace_id().as_str(), WORKSPACE_ID);
}

#[tokio::test]
async fn remote_create_proof_preserves_parent_while_keychain_is_locked() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let target = parent();

    fixture.key.0.store(true, Ordering::SeqCst);
    let refused = fixture
        .drive(registrar.session_request_proof(&target), no_central_call)
        .await;
    let Err(failure) = refused else {
        panic!("locked creator produced a remote create proof")
    };
    assert_eq!(
        failure.failure_kind(),
        collaboration_protocol::ConversationOperationFailureKind::Unavailable
    );
    assert!(failure.message().contains("Keychain"));
    assert!(
        registrar
            .registered_central_session_id(&target)
            .await
            .unwrap()
            .is_some()
    );

    fixture.key.0.store(false, Ordering::SeqCst);
    let (link, proof) = registrar.session_request_proof(&target).await.unwrap();
    assert_eq!(link, fixture.link());
    assert_eq!(proof.central_session_id.as_str(), PARENT_ID);
    assert!(proof.secret == parent_secret(), "incorrect creator secret");
}

#[tokio::test]
async fn sqlite_query_failure_retains_the_binding_for_each_caller() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let startup = registrar.load_startup_snapshot().await.unwrap();
    let link = fixture.link();
    let parent = parent();
    let close_local = |_| async { panic!("SQLite query failure closed the session") };

    // Exercise the real SQLx lookup error path while keeping the credential recoverable.
    let mut connection = fixture.credentials_connection().await;
    sqlx::query("ALTER TABLE session_credentials RENAME TO unavailable_session_credentials")
        .execute(&mut connection)
        .await
        .unwrap();
    let pending = fixture
        .drive(
            registrar.recover_startup_rows(&link, startup, &close_local),
            no_central_call,
        )
        .await;
    assert!(matches!(&pending[..], [entry] if matches!(entry.duty, StartupDuty::Validate(_))));
    assert!(!registrar.read_custody.allows(&parent));
    let start = registrar
        .admit_session_start(create_request(), parent.clone(), None)
        .unwrap();
    assert!(matches!(
        fixture
            .drive(registrar.prepare_start(start), no_central_call)
            .await,
        Err(RegistrationFailure::Store)
    ));
    assert!(matches!(
        fixture
            .drive(registrar.session_request_proof(&parent), no_central_call)
            .await,
        Err(RegistrationFailure::Store)
    ));
    assert_eq!(
        registrar
            .registered_central_session_id(&parent)
            .await
            .unwrap()
            .unwrap()
            .as_str(),
        PARENT_ID
    );

    sqlx::query("ALTER TABLE unavailable_session_credentials RENAME TO session_credentials")
        .execute(&mut connection)
        .await
        .unwrap();
    let pending = fixture
        .drive(
            registrar.recover_startup_rows(&link, pending, &close_local),
            no_central_call,
        )
        .await;
    assert!(pending.is_empty());
    assert!(registrar.read_custody.allows(&parent));
    let (_, proof) = registrar.session_request_proof(&parent).await.unwrap();
    assert!(
        proof.secret == parent_secret(),
        "credential changed during recovery"
    );
}

#[tokio::test]
async fn startup_validate_still_settles_missing_corrupt_and_mismatched_credentials() {
    for credential in [
        None,
        Some(("claude-local", true)),
        Some(("codex-local", false)),
    ] {
        let fixture = RegistrationFixture::new().await;
        let registrar = fixture.open_registrar().await;
        fixture.record_registered_parent(&registrar).await;
        if let Some((endpoint, corrupt)) = credential {
            fixture
                .save_parent_credential(&registrar, None, endpoint, corrupt)
                .await;
        }
        let startup = registrar.load_startup_snapshot().await.unwrap();
        assert_eq!(startup.len(), 1);
        let link = fixture.link();
        let closes = Cell::new(0);
        let close_local = |session| {
            assert_eq!(session, parent());
            closes.set(closes.get() + 1);
            std::future::ready(())
        };
        let calls = Cell::new(0);
        let pending = fixture
            .drive(
                registrar.recover_startup_rows(&link, startup, &close_local),
                |call| {
                    calls.set(calls.get() + 1);
                    fixture.settle_parent(call)
                },
            )
            .await;
        assert!(pending.is_empty(), "{credential:?}");
        assert_eq!(calls.get(), 1, "{credential:?}");
        assert_eq!(closes.get(), 1, "{credential:?}");
        assert!(matches!(
            registrar
                .store
                .lock()
                .await
                .provider_registration_state(&parent())
                .await
                .unwrap(),
            Some(ProviderRegistrationState::Ended { .. })
        ));
    }
}

#[tokio::test]
async fn recovers_launched_child_after_reopen_and_interactive_creator_keychain_unlock() {
    let fixture = RegistrationFixture::new().await;
    let creator_id: CentralSessionId = PARENT_ID.parse().unwrap();
    let child = session_ref("sidekick");
    {
        let before_restart = fixture.open_registrar().await;
        fixture
            .save_parent_credential(&before_restart, None, "claude-local", false)
            .await;
        fixture
            .record_launch(
                &before_restart,
                &child,
                parent_creator(),
                StoredSessionKind::Delegate {
                    parent: creator_id.clone(),
                },
            )
            .await;
    }
    let registrar = fixture.open_registrar().await;
    let startup = registrar.load_startup_snapshot().await.unwrap();
    assert_eq!(startup.len(), 1);
    let link = fixture.link();
    let close_local = |_| async { panic!("recovery closed the launched child") };

    fixture.key.0.store(true, Ordering::SeqCst);
    assert!(matches!(
        registrar.recover_creator(&link, &parent_creator()).await,
        Err(RegistrationFailure::KeyUnavailable)
    ));
    let pending = fixture
        .drive(
            registrar.recover_startup_rows(&link, startup, &close_local),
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

    fixture.key.0.store(false, Ordering::SeqCst);
    let calls = Cell::new(0);
    let pending = fixture.drive(registrar.recover_startup_rows(&link, pending, &close_local), |call| {
        let CentralCall::RegisterFleetSession(call) = call else { panic!("expected child registration") };
        calls.set(calls.get() + 1);
        assert_eq!(call.body.agent_session_id.as_str(), "sidekick");
        assert!(matches!(call.body.mode, RegisterMode::CrashRecovery {}));
        assert!(matches!(&call.body.session_kind, SessionKind::Delegate { parent } if parent == &creator_id));
        let SessionCreator::Session { session_id, presented } = &call.body.creator else { panic!("interactive creator identity was lost") };
        assert_eq!(session_id, &creator_id);
        assert_parent_secret(presented);
        CentralCallReply::RegisterFleetSession(Envelope {
            target: call.target.clone(),
            body: RegisterFleetSessionReply::Registered {
                central_session_id: CHILD_ID.parse().unwrap(),
                address: workspace_ids::SessionRef { machine_id: fixture.attachment.machine_id.clone(), session_id: "sidekick".parse().unwrap() },
                secret: SessionSecret::from_bytes(&[0x54; 32]),
            },
        })
    }).await;
    assert_eq!(calls.get(), 1);
    assert!(pending.is_empty());
    assert_eq!(
        registrar
            .registered_central_session_id(&child)
            .await
            .unwrap()
            .unwrap()
            .as_str(),
        CHILD_ID
    );
    assert!(
        registrar
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(&CHILD_ID.parse().unwrap())
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn recovery_refuses_foreign_enrollment_and_unsettled_or_ended_managed_creators() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let creator = parent_creator();
    let central_id = PARENT_ID.parse().unwrap();
    let interactive = registrar.interactive_sessions();
    let link = fixture.link();

    fixture
        .save_parent_credential(&registrar, Some(OTHER_ID), "claude-local", false)
        .await;
    assert!(
        interactive
            .creator_secret_by_central_id(&link, &central_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        registrar.recover_creator(&link, &creator).await,
        Err(RegistrationFailure::Authority)
    ));

    registrar
        .credentials
        .lock()
        .await
        .delete_session_credential(&PARENT_ID.parse().unwrap())
        .await
        .unwrap();
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    fixture
        .record_launch(
            &registrar,
            &parent(),
            ProviderRegistrationCreator::RouterOperator,
            StoredSessionKind::Ordinary {},
        )
        .await;
    assert!(
        interactive
            .creator_secret_by_central_id(&link, &central_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        registrar.recover_creator(&link, &creator).await,
        Err(RegistrationFailure::Authority)
    ));

    registrar
        .store
        .lock()
        .await
        .settle_provider_registration(
            &parent(),
            &fixture.attachment,
            &ProviderSessionEnding::Unbound,
            registrar.now_ms(),
        )
        .await
        .unwrap();
    assert!(matches!(
        registrar
            .store
            .lock()
            .await
            .provider_registration_state(&parent())
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Ended { .. })
    ));
    assert!(
        registrar
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(&PARENT_ID.parse().unwrap())
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        interactive
            .creator_secret_by_central_id(&link, &central_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        registrar.recover_creator(&link, &creator).await,
        Err(RegistrationFailure::Authority)
    ));
}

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

#[tokio::test]
async fn a_custom_address_alone_cannot_start_a_session() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let mut request = create_request();
    request.endpoint.endpoint_id = "acp-my-agent-local".to_owned().try_into().unwrap();
    let admitted = registrar
        .admit_session_start(request, parent(), None)
        .unwrap();
    let result = fixture
        .drive(registrar.prepare_start(admitted), no_central_call)
        .await;
    assert!(matches!(
        result,
        Err(RegistrationFailure::UnsupportedProgram)
    ));
}

#[tokio::test]
async fn a_custom_launch_recovers_the_name_from_before_the_restart() {
    use switchboard_session_store_contracts::StoredHarness;
    let fixture = RegistrationFixture::new().await;
    let mut target = session_ref("custom-restart");
    target.endpoint.endpoint_id = "acp-demo-local".to_owned().try_into().unwrap();
    {
        let before_restart = fixture.open_registrar().await;
        fixture
            .record_program_launch(
                &before_restart,
                &target,
                ProviderRegistrationCreator::RouterOperator,
                StoredSessionKind::Ordinary {},
                StoredHarness::Custom {
                    id: "demo".parse().unwrap(),
                    name: "Before".parse().unwrap(),
                },
            )
            .await;
    }
    let registrar = fixture.open_registrar().await;
    let snapshot = registrar.load_startup_snapshot().await.unwrap();
    let link = fixture.link();
    let called = Cell::new(0);
    let pending = fixture
        .drive(
            registrar.recover_startup_rows(&link, snapshot, &|_| async {
                panic!("recovery closed the custom session")
            }),
            |call| {
                let CentralCall::RegisterFleetSession(register) = call else {
                    panic!("expected registration")
                };
                assert!(matches!(register.body.mode, RegisterMode::CrashRecovery {}));
                assert_eq!(
                    register.body.agent_program,
                    fleet_identity_protocol::AgentProgram::Custom {
                        id: "demo".parse().unwrap(),
                        name: "Before".parse().unwrap()
                    }
                );
                called.set(called.get() + 1);
                CentralCallReply::RegisterFleetSession(Envelope {
                    target: register.target.clone(),
                    body: RegisterFleetSessionReply::Registered {
                        central_session_id: CHILD_ID.parse().unwrap(),
                        address: workspace_ids::SessionRef {
                            machine_id: fixture.attachment.machine_id.clone(),
                            session_id: "custom-restart".parse().unwrap(),
                        },
                        secret: SessionSecret::from_bytes(&[0x54; 32]),
                    },
                })
            },
        )
        .await;
    assert!(pending.is_empty());
    assert_eq!(called.get(), 1);
    let credential = registrar
        .credentials
        .lock()
        .await
        .lookup_session_credential_by_central_id(&CHILD_ID.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        credential.agent_program,
        switchboard_credentials_store::StoredCredentialHarness::Custom
    );
    assert_eq!(credential.endpoint_id, "acp-demo-local");
}

#[tokio::test]
async fn remote_custom_start_is_refused_before_contacting_central() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let mut request = create_request();
    request.endpoint.endpoint_id = "acp-demo-local".to_owned().try_into().unwrap();
    let refused = fixture
        .drive(
            registrar.submit_remote_create_from_session(
                &request,
                &parent(),
                None,
                std::time::Duration::from_secs(30),
            ),
            no_central_call,
        )
        .await
        .unwrap_err();
    assert_eq!(
        refused.kind,
        collaboration_protocol::ConversationOperationFailureKind::UnsupportedCapability
    );
    assert!(String::from(refused.message).contains("Mac where it is configured"));
}
