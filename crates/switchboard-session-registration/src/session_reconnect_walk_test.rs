use super::*;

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
            registrar.catch_up_closed_sessions(
                &registrar
                    .calls
                    .subscribe_registered_link()
                    .next_reconnect()
                    .await
                    .unwrap(),
                &capture,
            ),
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
            registrar.catch_up_closed_sessions(
                &registrar
                    .calls
                    .subscribe_registered_link()
                    .next_reconnect()
                    .await
                    .unwrap(),
                &capture,
            ),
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
    let permit = registrar
        .calls
        .subscribe_registered_link()
        .next_reconnect()
        .await
        .unwrap();
    let no_close = |_| async { panic!("reopened session must not be retired") };
    let pending = fixture
        .drive(
            registrar.catch_up_closed_sessions(&permit, &no_close),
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
            registrar.reconcile_endings(&permit, &no_close, Some(pending), &no_close, &reopen),
            |call| {
                if matches!(call, CentralCall::ReadMachineSessionControlState(_)) {
                    return crate::session_control_sync::tests::confirmation(call, false);
                }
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
        .await
        .unwrap();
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
    let permit = registrar
        .calls
        .subscribe_registered_link()
        .next_reconnect()
        .await
        .unwrap();
    let no_close = |_| async { panic!("no sessions returned by Central") };
    let pending = fixture
        .drive(
            registrar.catch_up_closed_sessions(&permit, &no_close),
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
    let no_change = |_| async { panic!("unexpected session change") };
    fixture
        .drive(
            registrar
                .confirm_session_controls(&permit, pending, &no_change, &no_change, &no_change),
            |call| crate::session_control_sync::tests::confirmation(call, false),
        )
        .await
        .unwrap();
    assert_eq!(
        registrar.require_open_session(&target).await,
        Err(Failure::SessionClosed)
    );
}

#[tokio::test]
async fn closed_walk_once_per_link_even_on_same_enrollment() {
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
    for step in 0..2 {
        if step == 1 {
            fixture
                .clock
                .advance(std::time::Duration::from_secs(600))
                .unwrap();
            fixture
                .drive(tokio::task::yield_now(), |_| panic!("idle recovery read"))
                .await;
            fixture.disconnect();
            fixture.connect();
        }
        fixture
            .drive(fixture.wait_for_walk(&registrar), |call| {
                walks.set(walks.get() + 1);
                closed_page(call, vec![], None)
            })
            .await;
        assert_eq!(walks.get(), step + 1);
    }
    stopped.cancel();
    tasks.wait().await;
}

#[tokio::test]
async fn failed_control_walk_retries_on_the_same_link_and_parks_after_three_attempts() {
    check_recovery_retries(1, false, false).await;
    check_recovery_retries(3, false, false).await;
    check_recovery_retries(3, false, true).await;
}

#[tokio::test]
async fn startup_validation_retries_after_key_unlock_on_the_same_link() {
    check_recovery_retries(0, true, false).await;
    check_recovery_retries(0, true, true).await;
}

async fn check_recovery_retries(failures: usize, locked: bool, healthy: bool) {
    use router_clock::ClockNow as _;
    use std::{sync::atomic::Ordering, time::Duration};
    use switchboard_message_system::{
        MessageSystemObservation, MessageSystemReason, MessageSystemStatus,
    };
    use tokio_util::{sync::CancellationToken, task::TaskTracker};
    let (fixture, mut socket) = RegistrationFixture::with_heartbeats(healthy).await;
    let registrar = if locked {
        seed_parent(&fixture).await
    } else {
        fixture.open_registrar().await
    };
    fixture.key.0.store(locked, Ordering::SeqCst);
    let (_status, receiver) = tokio::sync::watch::channel(MessageSystemObservation {
        status: MessageSystemStatus::Connected,
        reason: MessageSystemReason::NoReason,
    });
    let stopped = CancellationToken::new();
    let tasks = TaskTracker::new();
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
    let mut walks = 0;
    let expected = if healthy {
        4
    } else if failures == 3 {
        3
    } else {
        2
    };
    for step in 0..expected {
        if healthy && step == 3 {
            for seconds in [5, 20, 20, 20] {
                fixture.clock.advance(Duration::from_secs(seconds)).unwrap();
                socket.as_mut().unwrap().heartbeat().await.unwrap();
            }
        } else if step > 0 {
            let delay = Duration::from_secs(if step == 1 { 5 } else { 30 });
            let at = fixture.clock.monotonic_now().after(delay);
            assert!(fixture.clock.has_not_due_check_now(at));
            if step == 2 && healthy {
                fixture.clock.advance(Duration::from_secs(15)).unwrap();
                socket.as_mut().unwrap().heartbeat().await.unwrap();
                fixture.clock.advance(Duration::from_secs(15)).unwrap();
            } else {
                fixture.clock.advance(delay).unwrap();
            }
        }
        fixture
            .drive(fixture.wait_for_walk(&registrar), |call| match call {
                CentralCall::ListClosedMachineSessions(_) => {
                    walks += 1;
                    // An empty page cannot validly name a continuation.
                    let invalid = (walks <= failures).then(|| ClosedSessionsCursor {
                        closed_at: CLOSED.to_owned().try_into().unwrap(),
                        central_session_id: CHILD_ID.parse().unwrap(),
                    });
                    closed_page(call, vec![], invalid)
                }
                CentralCall::EndedSessionsSince(request) if locked => {
                    CentralCallReply::EndedSessionsSince(Envelope {
                        target: request.target.clone(),
                        body: EndedSessionsPage {
                            sessions: vec![],
                            next: None,
                        },
                    })
                }
                _ => no_central_call(call),
            })
            .await;
        assert_eq!(walks, step + 1);
        if locked {
            assert_eq!(
                registrar.read_custody.allows(&parent()),
                step == expected - 1
            );
            if step + 2 == expected {
                fixture.key.0.store(false, Ordering::SeqCst);
            }
        }
    }
    if let Some(mut socket) = socket {
        assert_eq!(socket.calls().owed_slots_for_test(), 0);
        fixture.clock.advance(Duration::from_secs(20)).unwrap();
        socket.heartbeat().await.unwrap();
    } else {
        assert!(fixture.clock.active_waits().is_empty());
        fixture.clock.advance(Duration::from_secs(600)).unwrap();
    }
    fixture
        .drive(tokio::task::yield_now(), no_central_call)
        .await;
    assert!(fixture.expire_unanswered_call().is_none());
    stopped.cancel();
    tasks.wait().await;
}
