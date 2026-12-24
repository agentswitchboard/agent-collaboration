use std::sync::Arc;

use message_board::SessionRef;
use session_event_model::{SessionEvent, SessionItem, SessionItemKind};

use super::ProviderSessionEventHub;
use collaboration_contracts::HubEvent;

// Rejects a reset that omits the old subscriber's gap or carries an old frontier into a new epoch.
#[tokio::test]
async fn closed_and_unloaded_sessions_admit_fresh_history_replay() {
    // Arrange: both states are inactive and retain the provider identity for loading.
    for state in [
        session_event_model::SessionState::Closed,
        session_event_model::SessionState::Unloaded,
    ] {
        let hub = ProviderSessionEventHub::new(
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
        );
        let session: SessionRef = serde_json::from_value(serde_json::json!({"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"cursor-local"},"sessionId":"restorable"})).expect("session");
        hub.publish(
            session.clone(),
            SessionEvent::StateChanged {
                state: state.clone(),
            },
        )
        .await
        .expect("inactive state");
        let mut before = hub.attach_loaded_live(&session).await.expect("attach");
        // Act: the hub itself owns replay admission and epoch reset.
        let epoch = hub
            .begin_history_replay(session.clone())
            .await
            .expect("inactive Session must admit replay");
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
    use session_event_model::{
        ApprovalChoice, ApprovalEffect, ApprovalRequest, ApprovalScope, OfferedOption,
        OfferedOptionId, OfferedOptions, OptionsOrigin, PendingInteraction, PendingInteractions,
        SessionState,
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
    let pending = PendingInteractions::new(vec![PendingInteraction::Approval {
        approver: message_board::Identity::Human {
            human_id: message_board::HumanId::try_from("approver".to_owned()).expect("human"),
        },
        request: Box::new(request),
    }])
    .expect("pending");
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
