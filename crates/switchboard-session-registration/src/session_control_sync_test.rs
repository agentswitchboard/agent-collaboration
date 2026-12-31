//! Closed sessions stay closed until the ending walk excludes a permanent retirement.
use crate::{
    ProviderSessionRegistration, SessionCloseReopenError as Failure, SessionControlCaller,
    registration_fixture::{CHILD_ID, PARENT_ID, RegistrationFixture, parent},
};
use central_link_protocol::{CentralCall, CentralCallReply};
use fleet_identity_protocol::{
    CloseFleetSessionReply, ClosedMachineSessionsPage, EndedSession, EndedSessionCause,
    EndedSessionsCursor, EndedSessionsPage, SessionSettlement,
};
use fleet_rpc::Envelope;
use std::{cell::Cell, future::ready};
use switchboard_session_store_contracts::SessionDesiredState;

const WHEN: &str = "2030-03-17T17:46:40.000Z";

async fn closed_parent(fixture: &RegistrationFixture) -> ProviderSessionRegistration {
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    assert!(
        registrar
            .store
            .lock()
            .await
            .set_session_desired_state(
                &parent(),
                SessionDesiredState::Closed { closed_at_ms: 1 },
                registrar.now_ms(),
            )
            .await
            .unwrap()
    );
    registrar
}

fn empty_closed(call: &CentralCall) -> CentralCallReply {
    let CentralCall::ListClosedMachineSessions(request) = call else {
        panic!("expected closed walk")
    };
    CentralCallReply::ListClosedMachineSessions(Envelope {
        target: request.target.clone(),
        body: ClosedMachineSessionsPage {
            sessions: vec![],
            next: None,
        },
    })
}

#[tokio::test]
async fn full_sync_retires_a_locally_closed_session_revoked_on_the_second_page() {
    let fixture = RegistrationFixture::new().await;
    let registrar = closed_parent(&fixture).await;
    let retired = Cell::new(false);
    let result = fixture
        .drive(
            registrar.sync_session_controls(
                &registrar
                    .calls
                    .subscribe_registered_link()
                    .next_reconnect()
                    .await
                    .unwrap(),
                &|target| {
                    assert_eq!(target, parent());
                    assert!(!retired.replace(true));
                    ready(())
                },
                &|_| async { panic!("unexpected close") },
                &|_| async { panic!("revoked session reopened") },
            ),
            |call| {
                let CentralCall::EndedSessionsSince(request) = call else {
                    return empty_closed(call);
                };
                let first = request.body.after.is_none();
                let (id, agent, time) = if first {
                    (CHILD_ID, "other", "2030-03-16T17:46:40.000Z")
                } else {
                    assert_eq!(request.body.after.as_ref().unwrap().as_str(), CHILD_ID);
                    (PARENT_ID, "lead", WHEN)
                };
                CentralCallReply::EndedSessionsSince(Envelope {
                    target: request.target.clone(),
                    body: EndedSessionsPage {
                        sessions: vec![EndedSession {
                            central_session_id: id.parse().unwrap(),
                            agent_session_id: agent.parse().unwrap(),
                            settlement: SessionSettlement::Ended {
                                cause: EndedSessionCause::Revoked {},
                                time: time.to_owned().try_into().unwrap(),
                            },
                        }],
                        next: first.then(|| EndedSessionsCursor {
                            since: time.to_owned().try_into().unwrap(),
                            after: CHILD_ID.parse().unwrap(),
                        }),
                    },
                })
            },
        )
        .await;
    assert_eq!(result, Ok(()));
    assert!(retired.get());
    assert_eq!(
        registrar.require_open_session(&parent()).await,
        Err(Failure::SessionEnded)
    );
}

#[tokio::test]
async fn full_sync_rejects_an_incomplete_ending_walk_without_reopening() {
    let fixture = RegistrationFixture::new().await;
    let registrar = closed_parent(&fixture).await;
    let no_change = |_| async { panic!("incomplete sync changed the session") };
    let result = fixture
        .drive(
            registrar.sync_session_controls(
                &registrar
                    .calls
                    .subscribe_registered_link()
                    .next_reconnect()
                    .await
                    .unwrap(),
                &no_change,
                &no_change,
                &no_change,
            ),
            |call| {
                let CentralCall::EndedSessionsSince(request) = call else {
                    return empty_closed(call);
                };
                CentralCallReply::EndedSessionsSince(Envelope {
                    target: request.target.clone(),
                    body: EndedSessionsPage {
                        sessions: vec![],
                        next: Some(EndedSessionsCursor {
                            since: WHEN.to_owned().try_into().unwrap(),
                            after: CHILD_ID.parse().unwrap(),
                        }),
                    },
                })
            },
        )
        .await;
    assert!(matches!(
        result,
        Err(Failure::OutcomeUnknown | Failure::Unavailable)
    ));
    assert_eq!(
        registrar.require_open_session(&parent()).await,
        Err(Failure::SessionClosed)
    );
}

#[tokio::test]
async fn full_sync_respects_explicit_close_while_reading_endings() {
    let fixture = RegistrationFixture::new().await;
    let registrar = closed_parent(&fixture).await;
    let permit = registrar
        .calls
        .subscribe_registered_link()
        .next_reconnect()
        .await
        .unwrap();
    let no_change = |_| async { panic!("stale walk changed explicit closure") };
    let ending_reply = tokio::sync::Notify::new();
    let sync = fixture.drive(
        registrar.sync_session_controls(&permit, &no_change, &no_change, &no_change),
        |call| {
            if matches!(call, CentralCall::ReadMachineSessionControlState(_)) {
                return confirmation(call, false);
            }
            let CentralCall::EndedSessionsSince(request) = call else {
                return empty_closed(call);
            };
            ending_reply.notify_one();
            CentralCallReply::EndedSessionsSince(Envelope {
                target: request.target.clone(),
                body: EndedSessionsPage {
                    sessions: vec![],
                    next: None,
                },
            })
        },
    );
    tokio::pin!(sync);
    tokio::select! {
        biased;
        () = ending_reply.notified() => {},
        result = &mut sync => panic!("walk finished too early: {result:?}"),
    }
    assert!(registrar.sync_walk_lock.try_lock().is_err());
    let close = fixture
        .drive(
            registrar.close_registered_session(&parent(), SessionControlCaller::RouterOperator),
            |call| {
                let CentralCall::CloseSession(request) = call else {
                    panic!("expected explicit close")
                };
                CentralCallReply::CloseSession(Envelope {
                    target: request.target.clone(),
                    body: CloseFleetSessionReply::Closed {
                        central_session_id: PARENT_ID.parse().unwrap(),
                        address: workspace_ids::SessionRef {
                            machine_id: fixture.attachment.machine_id.clone(),
                            session_id: "lead".parse().unwrap(),
                        },
                        closed_at: WHEN.to_owned().try_into().unwrap(),
                    },
                })
            },
        )
        .await;
    assert_eq!(close, Ok(crate::SessionCloseSaved::Closed));
    assert_eq!(sync.await, Ok(()));
    assert_eq!(
        registrar.require_open_session(&parent()).await,
        Err(Failure::SessionClosed)
    );
}

pub(crate) fn confirmation(call: &CentralCall, unreadable_parent: bool) -> CentralCallReply {
    use central_link_protocol::session_remote_ops_rpc::{
        MachineSessionControlState as State, ReadMachineSessionControlStateReply,
        SessionControlObservation,
    };
    let CentralCall::ReadMachineSessionControlState(request) = call else {
        panic!("expected authoritative confirmation");
    };
    let states = request
        .body
        .central_session_ids()
        .iter()
        .map(|id| {
            let state = if unreadable_parent && id.as_str() == PARENT_ID {
                State::Unreadable {}
            } else {
                State::Open {
                    agent_session_id: if id.as_str() == CHILD_ID {
                        "sibling"
                    } else {
                        "lead"
                    }
                    .parse()
                    .unwrap(),
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                }
            };
            SessionControlObservation {
                central_session_id: id.clone(),
                state,
            }
        })
        .collect();
    CentralCallReply::ReadMachineSessionControlState(Envelope {
        target: request.target.clone(),
        body: ReadMachineSessionControlStateReply { states },
    })
}

async fn closed_parent_and_sibling(fixture: &RegistrationFixture) -> ProviderSessionRegistration {
    use switchboard_credentials_store::StoredCredentialState;
    let registrar = closed_parent(fixture).await;
    fixture
        .save_fixture_credential(
            &registrar,
            ("sibling", CHILD_ID),
            None,
            "claude-local",
            false,
        )
        .await;
    assert!(
        registrar
            .credentials
            .lock()
            .await
            .set_session_desired_state(
                &CHILD_ID.parse().unwrap(),
                1,
                StoredCredentialState::Closed { closed_at_ms: 1 },
                registrar.now_ms(),
            )
            .await
            .unwrap()
    );
    registrar
}

#[tokio::test]
async fn full_sync_keeps_unreadable_ending_closed_and_reopens_confirmed_sibling() {
    let fixture = RegistrationFixture::new().await;
    let registrar = closed_parent_and_sibling(&fixture).await;
    let sibling = crate::registration_fixture::session_ref("sibling");
    let reopened = Cell::new(false);
    let confirmations = Cell::new(0);
    let result = fixture
        .drive(
            registrar.sync_session_controls(
                &registrar
                    .calls
                    .subscribe_registered_link()
                    .next_reconnect()
                    .await
                    .unwrap(),
                &|_| async { panic!("unexpected retirement") },
                &|_| async { panic!("unexpected close") },
                &|target| {
                    assert_eq!(target, sibling);
                    assert!(!reopened.replace(true));
                    ready(())
                },
            ),
            |call| match call {
                CentralCall::ListClosedMachineSessions(_) => empty_closed(call),
                CentralCall::EndedSessionsSince(request) => {
                    CentralCallReply::EndedSessionsSince(Envelope {
                        target: request.target.clone(),
                        body: EndedSessionsPage {
                            sessions: vec![],
                            next: None,
                        },
                    })
                }
                CentralCall::ReadMachineSessionControlState(request) => {
                    assert_eq!(request.body.central_session_ids().len(), 2);
                    confirmations.set(confirmations.get() + 1);
                    confirmation(call, true)
                }
                _ => panic!("unexpected recovery call"),
            },
        )
        .await;
    assert_eq!(result, Err(Failure::OutcomeUnknown));
    assert_eq!(confirmations.get(), 1);
    assert!(reopened.get());
    assert_eq!(
        registrar.require_open_session(&parent()).await,
        Err(Failure::SessionClosed)
    );
    assert_eq!(
        registrar.session_desired_state(&sibling).await,
        Ok(Some(SessionDesiredState::Open))
    );
}

#[tokio::test]
async fn single_control_requires_an_authoritative_matching_row_before_reopening() {
    use central_link_protocol::session_remote_ops_rpc::ControlSessionScope;
    let fixture = RegistrationFixture::new().await;
    let registrar = closed_parent(&fixture).await;
    let scope = ControlSessionScope::Single {
        target_session_id: "lead".parse().unwrap(),
        central_session_id: PARENT_ID.parse().unwrap(),
    };
    let reopened = Cell::new(false);
    let unexpected = |_| async { panic!("unexpected retirement or close") };
    for unreadable in [true, false] {
        let result = fixture
            .drive(
                registrar.apply_remote_control(
                    &registrar
                        .calls
                        .subscribe_registered_link()
                        .next_reconnect()
                        .await
                        .unwrap(),
                    scope.clone(),
                    &unexpected,
                    &unexpected,
                    &|session| {
                        assert_eq!(session, parent());
                        assert!(!reopened.replace(true));
                        ready(())
                    },
                ),
                |call| confirmation(call, unreadable),
            )
            .await;
        if unreadable {
            assert_eq!(result, Err(Failure::OutcomeUnknown));
            assert!(!reopened.get());
            assert_eq!(
                registrar.require_open_session(&parent()).await,
                Err(Failure::SessionClosed)
            );
        } else {
            result.unwrap();
            assert!(reopened.get());
            registrar.require_open_session(&parent()).await.unwrap();
        }
    }
}

#[tokio::test]
async fn skipped_ending_still_walks_the_next_page_and_confirms_remaining_reopens() {
    let fixture = RegistrationFixture::new().await;
    let registrar = closed_parent_and_sibling(&fixture).await;
    let sibling = crate::registration_fixture::session_ref("sibling");
    let pages = Cell::new(0);
    let reopened = Cell::new(false);
    let result = fixture
        .drive(
            registrar.sync_session_controls(
                &registrar
                    .calls
                    .subscribe_registered_link()
                    .next_reconnect()
                    .await
                    .unwrap(),
                &|_| async { panic!("unexpected retirement") },
                &|_| async { panic!("unexpected close") },
                &|target| {
                    assert_eq!(target, sibling);
                    assert!(!reopened.replace(true));
                    ready(())
                },
            ),
            |call| match call {
                CentralCall::ListClosedMachineSessions(_) => empty_closed(call),
                CentralCall::EndedSessionsSince(request) => {
                    pages.set(pages.get() + 1);
                    let mut page = EndedSessionsPage {
                        sessions: vec![],
                        next: None,
                    };
                    if let Some(after) = &request.body.after {
                        assert_eq!(after.as_str(), PARENT_ID);
                        assert_eq!(request.body.since.as_str(), WHEN);
                    } else {
                        page.sessions.push(EndedSession {
                            central_session_id: PARENT_ID.parse().unwrap(),
                            agent_session_id: "wrong".parse().unwrap(),
                            settlement: SessionSettlement::Ended {
                                cause: EndedSessionCause::Revoked {},
                                time: WHEN.to_owned().try_into().unwrap(),
                            },
                        });
                        page.next = Some(EndedSessionsCursor {
                            since: WHEN.to_owned().try_into().unwrap(),
                            after: PARENT_ID.parse().unwrap(),
                        });
                    }
                    CentralCallReply::EndedSessionsSince(Envelope {
                        target: request.target.clone(),
                        body: page,
                    })
                }
                CentralCall::ReadMachineSessionControlState(request) => {
                    assert_eq!(pages.get(), 2);
                    let [id] = request.body.central_session_ids() else {
                        panic!("only the healthy sibling needs confirmation")
                    };
                    assert_eq!(id.as_str(), CHILD_ID);
                    confirmation(call, false)
                }
                _ => panic!("unexpected recovery call"),
            },
        )
        .await;
    assert_eq!(result, Err(Failure::Unavailable));
    assert!(reopened.get());
    assert_eq!(
        registrar.require_open_session(&parent()).await,
        Err(Failure::SessionClosed)
    );
    assert_eq!(
        registrar.session_desired_state(&sibling).await,
        Ok(Some(SessionDesiredState::Open))
    );
}

#[tokio::test]
async fn mismatched_ending_keeps_its_target_closed_and_does_not_hide_a_valid_sibling() {
    use crate::registration_fixture::{parent_creator, session_ref};
    use switchboard_session_store_contracts::{ProviderSessionBinding, StoredSessionKind};
    let fixture = RegistrationFixture::new().await;
    let registrar = closed_parent(&fixture).await;
    let sibling = session_ref("sibling");
    fixture
        .record_launch(
            &registrar,
            &sibling,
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
            &sibling,
            &fixture.attachment,
            &ProviderSessionBinding::new(CHILD_ID.parse().unwrap()),
            registrar.now_ms(),
        )
        .await
        .unwrap();
    let retired = Cell::new(false);
    let result = fixture
        .drive(
            registrar.sync_session_controls(
                &registrar
                    .calls
                    .subscribe_registered_link()
                    .next_reconnect()
                    .await
                    .unwrap(),
                &|target| {
                    assert_eq!(target, sibling);
                    assert!(!retired.replace(true));
                    ready(())
                },
                &|_| async { panic!("unexpected close") },
                &|_| async { panic!("invalid ending reopened") },
            ),
            |call| {
                let CentralCall::EndedSessionsSince(request) = call else {
                    return empty_closed(call);
                };
                let sessions =
                    [(PARENT_ID, "wrong"), (CHILD_ID, "sibling")].map(|(id, agent)| EndedSession {
                        central_session_id: id.parse().unwrap(),
                        agent_session_id: agent.parse().unwrap(),
                        settlement: SessionSettlement::Ended {
                            cause: EndedSessionCause::Revoked {},
                            time: WHEN.to_owned().try_into().unwrap(),
                        },
                    });
                CentralCallReply::EndedSessionsSince(Envelope {
                    target: request.target.clone(),
                    body: EndedSessionsPage {
                        sessions: sessions.into(),
                        next: None,
                    },
                })
            },
        )
        .await;
    assert_eq!(result, Err(Failure::Unavailable));
    assert!(retired.get());
    assert_eq!(
        registrar.require_open_session(&parent()).await,
        Err(Failure::SessionClosed)
    );
    assert_eq!(
        registrar.require_open_session(&sibling).await,
        Err(Failure::SessionEnded)
    );
}
