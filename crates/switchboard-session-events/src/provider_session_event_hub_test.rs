use std::sync::Arc;

use message_board::SessionRef;
use session_event_model::{SessionEvent, SessionItem, SessionItemKind};

use super::ProviderSessionEventHub;
use collaboration_contracts::HubEvent;

#[tokio::test]
async fn router_placement_retries_at_the_cap_until_its_history_is_gone() {
    use std::time::Duration;

    use collaboration_contracts::SessionEventHubError;
    use router_clock::{ManualClock, RuntimeClock};
    use switchboard_session_payloads::{BoundedText, FirstSeenAtMs};

    let root = tempfile::tempdir().expect("log directory");
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    // Until startup recovery, the writer's real place read returns Recovering.
    let (writer, _writer_task) = crate::SessionLogWriter::open(
        &root
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        clock.clone(),
        crate::RecordingBudget::default(),
    )
    .await
    .expect("session log");
    let hub = ProviderSessionEventHub::new(
        clock.clone(),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    )
    .with_session_log(writer);
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": "019f0000-0000-7000-8000-00000000b511", "endpointId": "claude-local"},
        "sessionId": "019f0000-0000-7000-8000-00000000b512"
    })).expect("session");

    for replace in [false, true] {
        hub.attach_or_prepare_live(session.clone())
            .await
            .expect("history");
        let message = super::RouterUserMessage {
            item_id: "019f0000-0000-7000-8000-00000000b513"
                .parse()
                .expect("item id"),
            turn: "turn-1".parse().expect("turn"),
            text: BoundedText::whole("hello"),
            sender: "owner".to_owned(),
            display_alias: None,
            body_ref: None,
            first_seen_at_ms: FirstSeenAtMs::try_from(123).expect("first seen"),
            echo_match_text: "hello".to_owned(),
        };
        let mut placement = std::pin::pin!(tokio::task::unconstrained(
            hub.place_router_user_message_live(&session, message)
        ));
        for millis in [50, 100, 200, 400, 800, 1600, 3200, 5000, 5000] {
            let pause = Duration::from_millis(millis);
            let deadline = clock.monotonic_now().after(pause);
            assert!(futures_util::poll!(&mut placement).is_pending());
            assert!(
                clock.has_not_due_check_now(deadline),
                "next pause {millis}ms"
            );
            let history = hub.loaded_history(&session).await.expect("history present");
            let guard = history.try_lock().expect("retry released the history");
            assert!(guard.typed.needs_place_floor());
            drop(guard);
            if millis == 100 {
                hub.retire_attachment_history(&session)
                    .await
                    .expect("reset the projection in the same history");
            }
            clock.advance(pause).expect("advance to retry");
        }
        // Model removal while asleep, including reuse of the same session key.
        let old = hub
            .histories
            .lock()
            .await
            .remove(&session)
            .expect("old history");
        if replace {
            hub.attach_or_prepare_live(session.clone())
                .await
                .expect("fresh history");
        }
        assert!(matches!(
            futures_util::poll!(&mut placement),
            std::task::Poll::Ready(Err(SessionEventHubError::SessionNotFound))
        ));
        assert!(old.lock().await.typed.needs_place_floor());
    }
}

// Rejects a reset that omits the old subscriber's gap or carries an old frontier into a new epoch.
#[tokio::test]
async fn only_an_unloaded_open_session_admits_fresh_history_replay() {
    for state in [
        session_event_model::SessionState::Closed,
        session_event_model::SessionState::Archived,
        session_event_model::SessionState::Unloaded,
    ] {
        let hub = ProviderSessionEventHub::new(
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
        );
        let session: SessionRef = serde_json::from_value(serde_json::json!({"endpoint":{"serviceId":"019abcde-f001-7a23-8b45-6789abcdef24","endpointId":"cursor-local"},"sessionId":"restorable"})).expect("session");
        let target = serde_json::from_value(serde_json::to_value(&session).unwrap()).unwrap();
        hub.publish(
            session.clone(),
            SessionEvent::StateChanged {
                state: session_event_model::SessionState::Running,
            },
        )
        .await
        .unwrap();
        hub.publish_skill_view(
            session.clone(),
            session_event_model::SkillView::Available {
                skills: vec![],
                errors: vec![],
            },
        )
        .await
        .unwrap();
        hub.publish_saved_state(&target, state.clone())
            .await
            .unwrap();
        let history = hub.loaded_history(&session).await.unwrap();
        {
            let projected = history.lock().await;
            assert!(!projected.turn_running);
            assert_eq!(
                *projected.skill_view.borrow(),
                session_event_model::SkillView::Unknown
            );
        }
        if state != session_event_model::SessionState::Unloaded {
            assert!(matches!(
                hub.begin_history_replay(session.clone()).await,
                Err(collaboration_contracts::SessionEventHubError::Unavailable)
            ));
            assert_eq!(hub.live_state(&session).await, Some(state.clone()));
            if state == session_event_model::SessionState::Archived {
                continue;
            }
            hub.publish_saved_state(&target, session_event_model::SessionState::Unloaded)
                .await
                .unwrap();
        }
        let mut before = hub.attach_loaded_live(&session).await.expect("attach");
        // Act: the hub itself owns replay admission and epoch reset.
        let epoch = hub
            .begin_history_replay(session.clone())
            .await
            .expect("open, unloaded session admits replay");
        // Assert: existing reset semantics remain; old subscribers must resynchronize.
        assert!(epoch > before.epoch);
        assert!(
            matches!(before.receiver.recv().await.expect("resync"), collaboration_contracts::HubEvent { event: SessionEvent::ResyncRequired { replay_epoch }, .. } if replay_epoch == epoch)
        );
        let after = hub.attach_loaded_live(&session).await.expect("new attach");
        assert_eq!(after.epoch, epoch);
        assert!(after.snapshot.is_empty());
        assert_eq!(after.latest_issued_sequence, 0);
        assert_eq!(
            hub.live_state(&session).await.expect("state"),
            session_event_model::SessionState::Unloaded
        );
    }
}

// Rejects an attach that captures the issued sequence on the wrong side of a concurrent publication.
#[tokio::test]
async fn concurrent_publication_lands_on_exactly_one_side_of_the_attachment() {
    let hub = ProviderSessionEventHub::new(
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    );

    for publication_first in [true, false] {
        let session: SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint":{"serviceId":"00000000-0000-7000-8000-000000000001","endpointId":"claude-local"},
            "sessionId": if publication_first { "publish-first" } else { "attach-first" }
        }))
        .expect("session");
        let first = hub
            .publish(session.clone(), started_item("first"))
            .await
            .expect("seed history");
        let held = hub.hold_history_for_test(session.clone()).await;
        let mut publish = std::pin::pin!(hub.publish(session.clone(), started_item("second")));
        let mut attach = std::pin::pin!(hub.attach_loaded_live(&session));
        // Both operations contend on the held history lock. Tokio's FIFO mutex gives the
        // first polled operation the lock first after we release it.
        if publication_first {
            assert!(futures_util::poll!(&mut publish).is_pending());
            assert!(futures_util::poll!(&mut attach).is_pending());
        } else {
            assert!(futures_util::poll!(&mut attach).is_pending());
            assert!(futures_util::poll!(&mut publish).is_pending());
        }
        drop(held);

        let (published, attached) = tokio::join!(publish, attach);
        let published = published.expect("publish second item");
        let mut attached = attached.expect("attach history");

        if publication_first {
            assert_eq!(attached.latest_issued_sequence, published.sequence);
            assert_eq!(attached.snapshot, vec![first, published]);
        } else {
            assert_eq!(attached.latest_issued_sequence, first.sequence);
            assert_eq!(attached.snapshot, vec![first]);
            assert!(published.sequence > attached.latest_issued_sequence);
            assert_eq!(attached.receiver.try_recv().expect("live item"), published);
        }
        assert!(matches!(
            attached.receiver.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
    }
}

fn started_item(item_id: &str) -> SessionEvent {
    SessionEvent::ItemStarted {
        item: SessionItem {
            item_id: item_id.into(),
            kind: SessionItemKind::UserMessage,
            text: Some(item_id.into()),
        },
    }
}

#[tokio::test]
async fn rejected_active_history_replay_preserves_current_skill_view_and_subscription() {
    use session_event_model::SessionState;
    let pending = pending_approval();
    for state in [
        SessionState::Idle,
        SessionState::Running,
        SessionState::AuthenticationRequired,
        SessionState::RequiresAction { pending },
    ] {
        assert_active_replay_preserves_state(state).await;
    }
}

async fn assert_active_replay_preserves_state(state: session_event_model::SessionState) {
    let hub = ProviderSessionEventHub::new(
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    );
    let session: SessionRef = serde_json::from_value(serde_json::json!({"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"claude-local"},"sessionId":"active"})).expect("session");
    hub.publish(
        session.clone(),
        SessionEvent::StateChanged {
            state: state.clone(),
        },
    )
    .await
    .expect("active state");
    let view = session_event_model::SkillView::Available {
        skills: vec![session_event_model::ProviderSkill {
            invocation_name: session_event_model::SkillInvocationName::new("review").expect("name"),
            description: "Review".into(),
            scope: session_event_model::ProviderSkillScope::System,
        }],
        errors: vec![],
    };
    hub.publish_skill_view(session.clone(), view.clone())
        .await
        .expect("source view");
    let history = hub
        .histories
        .lock()
        .await
        .get(&session)
        .cloned()
        .expect("history");
    let receiver = history.lock().await.skill_view.subscribe();
    let mut before = hub
        .attach_loaded_live(&session)
        .await
        .expect("attached current history");
    assert!(matches!(
        hub.begin_history_replay(session.clone()).await,
        Err(collaboration_contracts::SessionEventHubError::Unavailable)
    ));
    assert_eq!(*receiver.borrow(), view);
    assert!(!receiver.has_changed().expect("subscription remains open"));
    let after = hub
        .attach_loaded_live(&session)
        .await
        .expect("history unchanged");
    assert_eq!(after.epoch, before.epoch);
    assert_eq!(after.snapshot, before.snapshot);
    assert_eq!(
        hub.live_state(&session).await.expect("state unchanged"),
        state
    );
    assert!(matches!(
        before.receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
}

#[tokio::test]
async fn locked_attach_on_one_session_does_not_stall_another_publish() {
    let hub = Arc::new(ProviderSessionEventHub::new(
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    ));
    let first: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"claude-local"},
        "sessionId":"first"
    }))
    .expect("first session");
    let second: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"claude-local"},
        "sessionId":"second"
    }))
    .expect("second session");
    for target in [&first, &second] {
        hub.publish(
            target.clone(),
            SessionEvent::ItemStarted {
                item: SessionItem {
                    item_id: "one".into(),
                    kind: SessionItemKind::UserMessage,
                    text: Some("hello".into()),
                },
            },
        )
        .await
        .expect("seed item");
    }
    let mut attachment = hub
        .attach_loaded_live(&second)
        .await
        .expect("attach to second session");
    let expected = HubEvent {
        sequence: 2,
        event: started_item("two"),
    };

    let held = hub.hold_history_for_test(first).await;
    let published = {
        let mut publication = std::pin::pin!(tokio::task::unconstrained(
            hub.publish(second, expected.event.clone())
        ));
        // B's history is seeded and uncontended, so it can complete in one
        // poll even while A's history lock is held.
        futures_util::poll!(&mut publication)
    };
    let delivered = attachment.receiver.try_recv();
    drop(held);

    let std::task::Poll::Ready(result) = published else {
        panic!("publishing to the second session waited on the first session's history");
    };
    assert_eq!(result.expect("publish to the second session"), expected);
    assert_eq!(
        delivered.expect("the second session's subscriber received the item while A was held"),
        expected
    );
}

fn pending_approval() -> session_event_model::PendingInteractions {
    use session_event_model::{
        ApprovalChoice, ApprovalEffect, ApprovalRequest, ApprovalScope, OfferedOption,
        OfferedOptionId, OfferedOptions, OptionsOrigin, PendingInteraction, PendingInteractions,
    };
    let request = ApprovalRequest {
        request_id: "pending".into(),
        title: "pending approval".into(),
        description: None,
        subject: None,
        options_origin: OptionsOrigin::AgentOffered,
        options: OfferedOptions::new(vec![OfferedOption {
            option_id: OfferedOptionId::new("allow").expect("option"),
            label: "Allow".into(),
            choice: ApprovalChoice::new(ApprovalEffect::Allow, ApprovalScope::Once),
        }])
        .expect("options"),
    };
    PendingInteractions::new(vec![PendingInteraction::Approval {
        approver: message_board::Identity::Human {
            human_id: message_board::HumanId::try_from("approver".to_owned()).expect("human"),
        },
        request: Box::new(request),
    }])
    .expect("pending")
}

#[tokio::test]
async fn saved_close_from_authentication_required_publishes_closed() {
    assert_closed_from(session_event_model::SessionState::AuthenticationRequired).await;
}

#[tokio::test]
async fn saved_close_from_requires_action_clears_pending_and_publishes_closed() {
    assert_closed_from(session_event_model::SessionState::RequiresAction {
        pending: pending_approval(),
    })
    .await;
}

async fn assert_closed_from(initial: session_event_model::SessionState) {
    use session_event_model::SessionState;

    let hub = ProviderSessionEventHub::new(
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    );
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":uuid::Uuid::now_v7(),"endpointId":"claude-local"},
        "sessionId":uuid::Uuid::now_v7()
    }))
    .unwrap();
    let target = serde_json::from_value(serde_json::to_value(&session).unwrap()).unwrap();
    hub.publish(
        session.clone(),
        SessionEvent::StateChanged {
            state: initial.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(hub.live_state(&session).await, Some(initial));
    let mut live = hub.attach_loaded_live(&session).await.unwrap();

    hub.publish_saved_state(&target, SessionState::Closed)
        .await
        .unwrap();

    assert_eq!(
        live.receiver.try_recv().unwrap().event,
        SessionEvent::StateChanged {
            state: SessionState::Closed
        }
    );
    assert_eq!(hub.live_state(&session).await, Some(SessionState::Closed));
    let history = hub.loaded_history(&session).await.unwrap();
    let history = history.lock().await;
    assert!(history.pending.is_empty());
    assert!(!history.turn_running);
}

#[tokio::test]
async fn approval_waits_do_not_block_turn_end_or_create_interaction_events() {
    use session_event_model::{SessionState, StopReason, TurnOutcome};
    let hub = ProviderSessionEventHub::new(
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    );
    let session:SessionRef=serde_json::from_value(serde_json::json!({"endpoint":{"serviceId":"019abcde-f001-7a23-8b45-6789abcdef24","endpointId":"claude-local"},"sessionId":"parent"})).unwrap();
    let started = hub
        .publish(
            session.clone(),
            SessionEvent::TurnStarted {
                turn_id: "turn-1".into(),
                input_id: session_event_model::InputId::generate(),
            },
        )
        .await
        .unwrap();
    for id in ["one", "two"] {
        hub.mark_approval_wait_opened(&session, id.into()).await;
    }
    hub.mark_approval_wait_closed(&session, "one").await;
    let view = hub.live_session_overlay(&session).await.unwrap();
    assert_eq!(view.state, SessionState::Running);
    assert!(view.waiting_approval);
    hub.mark_approval_wait_closed(&session, "two").await;
    assert!(!hub.is_waiting_approval(&session).await);
    assert_eq!(hub.live_state(&session).await, Some(SessionState::Running));
    hub.mark_approval_wait_opened(&session, "three".into())
        .await;
    let end = hub
        .publish(
            session.clone(),
            SessionEvent::TurnEnded {
                turn_id: "turn-1".into(),
                outcome: TurnOutcome::Ended {
                    stop_reason: StopReason::EndTurn,
                    local_cause: None,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(end.sequence, started.sequence + 1);
    assert!(matches!(end.event, SessionEvent::TurnEnded { .. }));
    assert!(!hub.is_waiting_approval(&session).await);
    hub.mark_approval_wait_closed(&session, "three").await;
    assert_eq!(hub.live_state(&session).await, Some(SessionState::Idle));
}
