//! Drive the real Mac stores and registered work lane, supplying Central's replies.
use super::*;
use crate::registration_fixture::{
    CHILD_ID, PARENT_ID, RegistrationFixture, assert_parent_secret, no_central_call, parent,
    parent_creator, session_ref,
};
use central_link_protocol::{CentralCall, CentralCallReply};
use fleet_identity_protocol::{
    ClosedMachineSession, ClosedMachineSessionsPage, ClosedSessionsCursor, EndedSessionCause,
    EndedSessionsPage,
};
use fleet_rpc::Envelope;
use switchboard_session_store_contracts::{ProviderSessionBinding, StoredSessionKind};

const CLOSED: &str = "2030-03-17T17:46:40.000Z";

async fn seed_parent(fixture: &RegistrationFixture) -> ProviderSessionRegistration {
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    registrar
}

fn address(fixture: &RegistrationFixture, session: &str) -> workspace_ids::SessionRef {
    workspace_ids::SessionRef {
        machine_id: fixture.attachment.machine_id.clone(),
        session_id: session.parse().unwrap(),
    }
}

#[tokio::test]
async fn central_refusal_or_offline_close_keeps_the_mirror_open() {
    let fixture = RegistrationFixture::new().await;
    let registrar = seed_parent(&fixture).await;
    let target = parent();
    let close =
        || registrar.close_registered_session(&target, SessionControlCaller::RouterOperator);
    let refused = fixture
        .drive(close(), |call| {
            let CentralCall::CloseSession(call) = call else {
                panic!("expected close")
            };
            assert_eq!(call.body.caller, SessionCloseCaller::RouterOperator {});
            CentralCallReply::CloseSession(Envelope {
                target: call.target.clone(),
                body: CloseFleetSessionReply::NotAuthorized {},
            })
        })
        .await;
    assert_eq!(refused, Err(SessionCloseReopenError::NotAuthorized));
    fixture.disconnect();
    assert_eq!(
        fixture.drive(close(), no_central_call).await,
        Err(SessionCloseReopenError::Unavailable)
    );
    assert_eq!(
        registrar.session_desired_state(&target).await,
        Ok(Some(SessionDesiredState::Open))
    );
}

#[tokio::test]
async fn verified_parent_closes_then_owner_reopens_after_restart() {
    let fixture = RegistrationFixture::new().await;
    let registrar = seed_parent(&fixture).await;
    let target = session_ref("worker");
    fixture
        .record_launch(
            &registrar,
            &target,
            parent_creator(),
            StoredSessionKind::Delegate {
                parent: PARENT_ID.parse().unwrap(),
            },
        )
        .await;
    registrar
        .store
        .lock()
        .await
        .save_provider_registration(
            &target,
            &fixture.attachment,
            &ProviderSessionBinding::new(CHILD_ID.parse().unwrap()),
            registrar.now_ms(),
        )
        .await
        .unwrap();
    fixture
        .save_fixture_credential(
            &registrar,
            ("worker", CHILD_ID),
            None,
            "claude-local",
            false,
        )
        .await;
    let saved = fixture
        .drive(
            registrar.close_registered_session(&target, SessionControlCaller::Session(&parent())),
            |call| {
                let CentralCall::CloseSession(call) = call else {
                    panic!("expected close")
                };
                let SessionCloseCaller::Session {
                    session_id,
                    presented,
                } = &call.body.caller
                else {
                    panic!("expected parent proof")
                };
                assert_eq!(session_id.as_str(), PARENT_ID);
                assert_parent_secret(presented);
                assert_eq!(
                    call.body.target,
                    CloseSessionTarget::CentralId {
                        session_id: CHILD_ID.parse().unwrap(),
                        attachment_generation: AttachmentGeneration::INITIAL
                    }
                );
                CentralCallReply::CloseSession(Envelope {
                    target: call.target.clone(),
                    body: CloseFleetSessionReply::Closed {
                        central_session_id: CHILD_ID.parse().unwrap(),
                        address: address(&fixture, "worker"),
                        closed_at: CLOSED.to_owned().try_into().unwrap(),
                    },
                })
            },
        )
        .await;
    assert_eq!(saved, Ok(SessionCloseSaved::Closed));
    drop(registrar);
    let registrar = fixture.open_registrar().await;
    assert_eq!(
        registrar.require_open_session(&target).await,
        Err(SessionCloseReopenError::SessionClosed)
    );
    let reopened = fixture
        .drive(
            registrar.reopen_registered_session(&target, SessionControlCaller::RouterOperator),
            |call| {
                let CentralCall::ReopenSession(call) = call else {
                    panic!("expected reopen")
                };
                CentralCallReply::ReopenSession(Envelope {
                    target: call.target.clone(),
                    body: ReopenFleetSessionReply::Reopened {
                        central_session_id: CHILD_ID.parse().unwrap(),
                        address: address(&fixture, "worker"),
                    },
                })
            },
        )
        .await;
    assert_eq!(reopened, Ok(SessionReopenSaved::Reopened));
    drop(registrar);
    let registrar = fixture.open_registrar().await;
    assert_eq!(
        registrar.session_desired_state(&target).await,
        Ok(Some(SessionDesiredState::Open))
    );
}

#[tokio::test]
async fn managed_archive_recovery_fences_reopen_until_the_ending_is_saved() {
    let fixture = RegistrationFixture::new().await;
    let registrar = seed_parent(&fixture).await;
    let target = parent();
    let permit = registrar
        .calls
        .subscribe_registered_link()
        .next_reconnect()
        .await
        .unwrap();
    let credentials = registrar.credentials.lock().await;
    let answered = tokio::sync::Notify::new();
    let retire = |session| {
        assert_eq!(session, target);
        std::future::ready(())
    };
    let no_reopen = |_| async { panic!("an archive cannot reopen") };
    let recovery = fixture.drive(
        registrar.catch_up_endings(&permit, &retire, &no_reopen),
        |call| {
            let CentralCall::EndedSessionsSince(request) = call else {
                panic!("expected ending check")
            };
            answered.notify_one();
            CentralCallReply::EndedSessionsSince(Envelope {
                target: request.target.clone(),
                body: EndedSessionsPage {
                    sessions: vec![fleet_identity_protocol::EndedSession {
                        central_session_id: PARENT_ID.parse().unwrap(),
                        agent_session_id: "lead".parse().unwrap(),
                        settlement: SessionSettlement::Ended {
                            cause: EndedSessionCause::EndedForGood {},
                            time: CLOSED.to_owned().try_into().unwrap(),
                        },
                    }],
                    next: None,
                },
            })
        },
    );
    tokio::pin!(recovery);
    tokio::select! {
        biased;
        () = &mut recovery => panic!("credential retirement is blocked"),
        () = answered.notified() => {}
    }
    // Poll the delivered page up to the held credential store. A competing
    // control must not see the old registration without its credential.
    tokio::select! {
        biased;
        () = &mut recovery => panic!("credential retirement is blocked"),
        _ = registrar.session_controls.explicit(&target) => panic!("archive lost its target lane"),
        () = std::future::ready(()) => {}
    }
    drop(credentials);
    let reopen = fixture.drive(
        registrar.reopen_registered_session(&target, SessionControlCaller::RouterOperator),
        no_central_call,
    );
    let ((), result) = tokio::join!(recovery, reopen);
    assert_eq!(result, Err(Failure::SessionArchived));
    assert_eq!(
        registrar.session_desired_state(&target).await,
        Ok(Some(SessionDesiredState::Archived))
    );
}

#[tokio::test]
async fn permanent_end_is_saved_and_repeat_reopen_never_calls_central() {
    use switchboard_session_read_service::ReadSessionDirectory as _;
    let fixture = RegistrationFixture::new().await;
    let registrar = seed_parent(&fixture).await;
    let target = parent();
    let result = fixture
        .drive(
            registrar.reopen_registered_session(&target, SessionControlCaller::RouterOperator),
            |call| {
                let CentralCall::ReopenSession(call) = call else {
                    panic!("expected reopen")
                };
                CentralCallReply::ReopenSession(Envelope {
                    target: call.target.clone(),
                    body: ReopenFleetSessionReply::SessionEnded {
                        central_session_id: PARENT_ID.parse().unwrap(),
                        address: address(&fixture, "lead"),
                        settlement: SessionSettlement::Ended {
                            cause: EndedSessionCause::EndedForGood {},
                            time: CLOSED.to_owned().try_into().unwrap(),
                        },
                    },
                })
            },
        )
        .await;
    assert_eq!(result, Err(SessionCloseReopenError::SessionArchived));
    drop(registrar);
    let registrar = fixture.open_registrar().await;
    assert_eq!(
        registrar.session_desired_state(&target).await,
        Ok(Some(SessionDesiredState::Archived))
    );
    let directory = registrar.saved_read_directory_for_test();
    let session_id = "lead".parse().unwrap();
    assert!(directory.locate(&session_id).await.is_none());
    let history = directory
        .history(&session_id)
        .await
        .expect("archived history");
    assert_eq!(
        history.workspace_id,
        Some(fixture.attachment.workspace_id.clone())
    );
    assert_eq!(
        directory
            .saved_session(&session_id)
            .await
            .unwrap()
            .desired_state,
        SessionDesiredState::Archived
    );
    let repeated = fixture
        .drive(
            registrar.reopen_registered_session(&target, SessionControlCaller::RouterOperator),
            no_central_call,
        )
        .await;
    assert_eq!(repeated, result);
}

#[path = "session_reconnect_walk_test.rs"]
mod reconnect_walk;

#[tokio::test]
async fn a_link_lost_during_close_requires_retry_without_optimistic_writes() {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = seed_parent(&fixture).await;
    let target = parent();
    let change =
        || registrar.close_registered_session(&target, SessionControlCaller::RouterOperator);
    let lost = fixture
        .drive(change(), |call| {
            let CentralCall::CloseSession(request) = call else {
                panic!("expected close")
            };
            fixture.disconnect();
            CentralCallReply::CloseSession(Envelope {
                target: request.target.clone(),
                body: CloseFleetSessionReply::Closed {
                    central_session_id: PARENT_ID.parse().unwrap(),
                    address: address(&fixture, "lead"),
                    closed_at: CLOSED.to_owned().try_into().unwrap(),
                },
            })
        })
        .await;
    assert_eq!(lost, Err(Failure::OutcomeUnknown));
    assert_eq!(
        registrar.session_desired_state(&target).await,
        Ok(Some(SessionDesiredState::Open))
    );

    fixture.connect();
    let retry = fixture
        .drive(change(), |call| {
            let CentralCall::CloseSession(request) = call else {
                panic!("expected close")
            };
            CentralCallReply::CloseSession(Envelope {
                target: request.target.clone(),
                body: CloseFleetSessionReply::AlreadyClosed {
                    central_session_id: PARENT_ID.parse().unwrap(),
                    address: address(&fixture, "lead"),
                    closed_at: CLOSED.to_owned().try_into().unwrap(),
                },
            })
        })
        .await;
    assert_eq!(retry, Ok(SessionCloseSaved::AlreadyClosed));
    assert_eq!(
        registrar.require_open_session(&target).await,
        Err(Failure::SessionClosed)
    );
}

#[tokio::test]
async fn a_wrong_interactive_endpoint_cannot_close_a_different_session() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let mut target = parent();
    target.endpoint.endpoint_id = "codex-local".to_owned().try_into().unwrap();
    let result = fixture
        .drive(
            registrar.close_registered_session(&target, SessionControlCaller::RouterOperator),
            no_central_call,
        )
        .await;
    assert_eq!(result, Err(Failure::NoSuchSession));
    assert_eq!(
        registrar.session_desired_state(&parent()).await,
        Ok(Some(SessionDesiredState::Open))
    );
}

#[tokio::test]
async fn session_control_failure_keeps_the_target_operation_and_effect() {
    use collaboration_protocol::{
        ConversationOperationFailureKind as Kind, ConversationOperationFailureStage as Stage,
        OperationId, ProviderIdentity, ProviderOperationEffect as Effect, ProviderOperationKind,
    };

    let fixture = RegistrationFixture::new().await;
    let registrar = seed_parent(&fixture).await;
    let target = parent();
    let operation = OperationId::try_from(CHILD_ID.to_owned()).unwrap();
    let actor = ProviderIdentity::try_human("fixture-owner".to_owned()).unwrap();
    let failure = fixture
        .drive(
            registrar.save_session_control(
                operation.clone(),
                &target,
                &actor,
                ProviderOperationKind::ConversationReopen,
            ),
            |call| {
                let CentralCall::ReopenSession(request) = call else {
                    panic!("expected reopen")
                };
                assert_eq!(request.body.caller, SessionCloseCaller::RouterOperator {});
                CentralCallReply::ReopenSession(Envelope {
                    target: request.target.clone(),
                    body: ReopenFleetSessionReply::NotAuthorized {},
                })
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        (failure.kind, failure.stage, failure.effect),
        (Kind::NotAuthorized, Stage::Admission, Effect::None)
    );
    assert_eq!(failure.operation_id, Some(operation));
    assert_eq!(failure.target, Some(target));
}
