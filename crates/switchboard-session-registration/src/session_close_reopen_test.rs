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
    let link = fixture.link();
    let credentials = registrar.credentials.lock().await;
    let answered = tokio::sync::Notify::new();
    let retire = |session| {
        assert_eq!(session, target);
        std::future::ready(())
    };
    let no_reopen = |_| async { panic!("an archive cannot reopen") };
    let recovery = fixture.drive(
        registrar.catch_up_endings(&link, &retire, None, &no_reopen),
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

fn closed_page(
    call: &CentralCall,
    sessions: Vec<ClosedMachineSession>,
    next: Option<ClosedSessionsCursor>,
) -> CentralCallReply {
    let CentralCall::ListClosedMachineSessions(request) = call else {
        panic!("expected closed walk")
    };
    CentralCallReply::ListClosedMachineSessions(Envelope {
        target: request.target.clone(),
        body: ClosedMachineSessionsPage { sessions, next },
    })
}

#[tokio::test]
async fn closed_walk_keeps_interactive_session_closed_across_restart_and_incomplete_pages() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let target = parent();
    assert_eq!(
        registrar.session_desired_state(&target).await,
        Ok(Some(SessionDesiredState::Open))
    );
    let retired = std::cell::Cell::new(0);
    let capture = |session| {
        assert_eq!(session, target);
        retired.set(retired.get() + 1);
        std::future::ready(())
    };
    fixture
        .drive(
            registrar.catch_up_closed_sessions(&fixture.link(), &capture),
            |call| {
                closed_page(
                    call,
                    vec![ClosedMachineSession {
                        central_session_id: PARENT_ID.parse().unwrap(),
                        agent_session_id: "lead".parse().unwrap(),
                        closed_at: CLOSED.to_owned().try_into().unwrap(),
                    }],
                    None,
                )
            },
        )
        .await
        .unwrap();
    assert_eq!(retired.get(), 1);
    assert!(
        registrar
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap()
            .is_none()
    );
    drop(registrar);
    let registrar = fixture.open_registrar().await;
    let expected = SessionDesiredState::Closed {
        closed_at_ms: CLOSED
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap()
            .timestamp_millis(),
    };
    assert_eq!(
        registrar.session_desired_state(&target).await,
        Ok(Some(expected))
    );

    let cursor = ClosedSessionsCursor {
        closed_at: CLOSED.to_owned().try_into().unwrap(),
        central_session_id: CHILD_ID.parse().unwrap(),
    };
    let incomplete = fixture
        .drive(
            registrar.catch_up_closed_sessions(&fixture.link(), &capture),
            |call| {
                let CentralCall::ListClosedMachineSessions(request) = call else {
                    panic!("expected closed walk")
                };
                if request.body.after_closed_at.is_none() {
                    let other = ClosedMachineSession {
                        central_session_id: cursor.central_session_id.clone(),
                        agent_session_id: "other".parse().unwrap(),
                        closed_at: cursor.closed_at.clone(),
                    };
                    closed_page(call, vec![other], Some(cursor.clone()))
                } else {
                    assert_eq!(
                        request.body.after_session_id.as_ref(),
                        Some(&cursor.central_session_id)
                    );
                    closed_page(call, vec![], Some(cursor.clone()))
                }
            },
        )
        .await;
    assert!(matches!(incomplete, Err(Failure::OutcomeUnknown)));
    assert_eq!(retired.get(), 1);
    assert_eq!(
        registrar.session_desired_state(&target).await,
        Ok(Some(expected))
    );
}

#[tokio::test]
async fn confirmed_reopen_waits_for_complete_closed_and_ended_walks() {
    let fixture = RegistrationFixture::new().await;
    let registrar = seed_parent(&fixture).await;
    let target = parent();
    let closed = SessionDesiredState::Closed { closed_at_ms: 1 };
    assert!(
        registrar
            .store
            .lock()
            .await
            .set_session_desired_state(&target, closed, registrar.now_ms())
            .await
            .unwrap()
    );
    let link = fixture.link();
    let no_close = |_| async { panic!("reopened session must not be retired") };
    let pending = fixture
        .drive(
            registrar.catch_up_closed_sessions(&link, &no_close),
            |call| closed_page(call, vec![], None),
        )
        .await
        .unwrap();
    assert_eq!(
        registrar.session_desired_state(&target).await,
        Ok(Some(closed))
    );
    let published = std::cell::Cell::new(false);
    let reopen = |session| {
        assert_eq!(session, target);
        published.set(true);
        std::future::ready(())
    };
    fixture
        .drive(
            registrar.catch_up_endings(&link, &no_close, Some(pending), &reopen),
            |call| {
                let CentralCall::EndedSessionsSince(request) = call else {
                    panic!("expected ending check")
                };
                CentralCallReply::EndedSessionsSince(Envelope {
                    target: request.target.clone(),
                    body: EndedSessionsPage {
                        sessions: vec![],
                        next: None,
                    },
                })
            },
        )
        .await;
    assert!(published.get());
    assert_eq!(
        registrar.session_desired_state(&target).await,
        Ok(Some(SessionDesiredState::Open))
    );
}

#[tokio::test]
async fn explicit_close_wins_over_earlier_reconnect_snapshot() {
    let fixture = RegistrationFixture::new().await;
    let registrar = seed_parent(&fixture).await;
    let target = parent();
    assert!(
        registrar
            .store
            .lock()
            .await
            .set_session_desired_state(
                &target,
                SessionDesiredState::Closed { closed_at_ms: 1 },
                registrar.now_ms()
            )
            .await
            .unwrap()
    );
    let link = fixture.link();
    let no_close = |_| async { panic!("no sessions returned by Central") };
    let pending = fixture
        .drive(
            registrar.catch_up_closed_sessions(&link, &no_close),
            |call| closed_page(call, vec![], None),
        )
        .await
        .unwrap();
    let outcome = fixture
        .drive(
            registrar.close_registered_session(&target, SessionControlCaller::RouterOperator),
            |call| {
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
            },
        )
        .await;
    assert_eq!(outcome, Ok(SessionCloseSaved::AlreadyClosed));
    registrar
        .apply_confirmed_reopens(&link, pending, &|_| async { panic!("unexpected reopen") })
        .await
        .unwrap();
    assert_eq!(
        registrar.require_open_session(&target).await,
        Err(Failure::SessionClosed)
    );
}

#[tokio::test]
async fn closed_walk_once_per_link_even_on_same_enrollment() {
    use router_clock::RuntimeClock as _;
    use switchboard_message_system::{
        MessageSystemObservation, MessageSystemReason, MessageSystemStatus,
    };
    use tokio_util::{sync::CancellationToken, task::TaskTracker};
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let (_status, receiver) = tokio::sync::watch::channel(MessageSystemObservation {
        status: MessageSystemStatus::Connected,
        reason: MessageSystemReason::NoReason,
    });
    let stopped = CancellationToken::new();
    let tasks = TaskTracker::new();
    let mut checkpoint = fixture.clock.wait_checkpoint();
    registrar
        .start_reconciliation(
            receiver,
            stopped.clone(),
            &tasks,
            |error| panic!("{error:?}"),
            |_| async { panic!("unexpected close") },
        )
        .await
        .unwrap();
    tasks.close();
    let walks = std::cell::Cell::new(0);
    let interval = std::time::Duration::from_secs(30);
    for step in 0..3 {
        if step == 1 {
            fixture.clock.advance(interval).unwrap();
        }
        if step == 2 {
            fixture.disconnect();
            fixture.connect();
        }
        let sweep = fixture.clock.monotonic_now().after(interval);
        fixture
            .drive(
                async {
                    while fixture
                        .clock
                        .wait_registrations_since(checkpoint)
                        .iter()
                        .all(|wait| {
                            wait.deadline != sweep || wait.first_polled_at.is_none() || wait.dropped
                        })
                    {
                        tokio::task::yield_now().await;
                    }
                },
                |call| {
                    walks.set(walks.get() + 1);
                    closed_page(call, vec![], None)
                },
            )
            .await;
        assert_eq!(walks.get(), if step == 2 { 2 } else { 1 });
        checkpoint = fixture.clock.wait_checkpoint();
    }
    stopped.cancel();
    tasks.wait().await;
}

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
