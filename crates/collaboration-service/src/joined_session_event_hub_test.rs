use std::sync::Arc;

use message_board::SessionRef;
use session_event_model::{SessionEvent, SessionItem, SessionItemKind};
use tokio::sync::Mutex;

use collaboration_contracts::SessionEventHub;
use switchboard_session_events::ProviderSessionEventHub;
use switchboard_session_store::ProviderOperationStore;

#[tokio::test]
async fn cached_history_requires_the_current_managed_enrollment() {
    use collaboration_contracts::SessionEventHubError;
    use std::sync::RwLock;
    use switchboard_session_store_contracts::{
        ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderSessionBinding,
        ProviderSessionRecord,
    };

    let root = tempfile::tempdir().expect("root");
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("store");
    let board_session = |session_id| -> SessionRef {
        serde_json::from_value(serde_json::json!({
            "endpoint":{"serviceId":"019abcde-f001-7a23-8b45-6789abcdef24","endpointId":"claude-local"},
            "sessionId":session_id
        })).expect("session")
    };
    let managed = board_session("cache-managed");
    let transient = board_session("cache-transient");
    let owner: collaboration_protocol::ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"owner"})).expect("owner");
    let attachment: ProviderRegistrationAttachment = serde_json::from_value(serde_json::json!({
        "machine_id":"019abcde-f001-7a23-8b45-6789abcdef25",
        "organization_id":"019abcde-f001-7a23-8b45-6789abcdef26",
        "enrollment_id":"019abcde-f001-7a23-8b45-6789abcdef27",
        "workspace_id":"019abcde-f001-7a23-8b45-6789abcdef28"
    }))
    .expect("attachment");
    let launch: ProviderRegistrationLaunch = serde_json::from_value(serde_json::json!({
        "agent_program":"claude", "session_kind":{"kind":"ordinary"}, "creator":{"kind":"router_operator"}
    })).expect("launch");
    let record = ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
        antigravity_account_id: None,
        target: super::to_stored_session(&managed).expect("stored target"),
        working_directory: root.path().display().to_string().try_into().expect("cwd"),
        requested_policy: collaboration_protocol::ProviderRequestedPolicy {
            access: collaboration_protocol::RouterAccess::WriteRestricted,
        },
        created_by: owner.clone(),
        approver: owner,
        updated_at_ms: 10,
        resume: Default::default(),
    };
    store
        .record_provider_launch(&record, &attachment, &launch)
        .await
        .expect("launch");
    let binding = ProviderSessionBinding::new(
        "019abcde-f001-7a23-8b45-6789abcdef29"
            .parse()
            .expect("Central id"),
    );
    store
        .save_provider_registration(&record.target, &attachment, &binding, 11)
        .await
        .expect("registered row");
    let current = Arc::new(RwLock::new(attachment.enrollment_id));
    let observed = current.clone();
    store.restrict_registered_reads(move |_, attachment| {
        *observed.read().expect("enrollment") == attachment.enrollment_id
    });
    let hub = joined(
        Arc::new(Mutex::new(store)),
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
    );
    for session in [&managed, &transient] {
        hub.hub
            .publish(session.clone(), started_item("retained event"))
            .await
            .expect("publish");
        assert!(hub.attach(session.clone()).await.is_ok());
        assert!(hub.state(session.clone()).await.is_ok());
    }

    *current.write().expect("replace enrollment") = "019abcde-f001-7a23-8b45-6789abcdef30"
        .to_owned()
        .try_into()
        .expect("replacement");

    assert!(matches!(
        hub.attach(managed.clone()).await,
        Err(SessionEventHubError::SessionNotFound)
    ));
    assert!(matches!(
        hub.state(managed).await,
        Err(SessionEventHubError::SessionNotFound)
    ));
    assert!(hub.attach(transient.clone()).await.is_ok());
    assert!(hub.state(transient).await.is_ok());
}

#[tokio::test]
async fn publish_uses_injected_clock_for_inventory_activity() {
    let root = tempfile::tempdir().expect("root");
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("store");
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {
            "serviceId": "019abcde-f001-7a23-8b45-6789abcdef24",
            "endpointId": "claude-local"
        },
        "sessionId": "clock-observation"
    }))
    .expect("session");
    let owner: collaboration_protocol::ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId": "owner"})).expect("owner");
    store
        .record_session(
            &switchboard_session_store_contracts::ProviderSessionRecord {
                account_profile_id: None,
                desired_state: Default::default(),
                antigravity_account_id: None,
                target: serde_json::from_value(serde_json::to_value(&session).expect("target"))
                    .expect("target"),
                working_directory: root.path().display().to_string().try_into().expect("cwd"),
                requested_policy: collaboration_protocol::ProviderRequestedPolicy {
                    access: collaboration_protocol::RouterAccess::WriteRestricted,
                },
                created_by: owner.clone(),
                approver: owner,
                updated_at_ms: 10,
                resume: Default::default(),
            },
        )
        .await
        .expect("record session");
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let hub = joined(Arc::new(Mutex::new(store)), clock.clone());

    let observed_at_seconds = 1_700_012_345;
    clock.set_utc(chrono::DateTime::from_timestamp(observed_at_seconds, 0).expect("fixture time"));
    hub.hub
        .publish(session.clone(), started_item("clock observation"))
        .await
        .expect("publish activity");
    let sessions = hub
        .sessions(session.endpoint.clone())
        .await
        .expect("sessions");

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session, session);
    assert_eq!(sessions[0].updated_at_seconds, observed_at_seconds);
}

#[tokio::test]
async fn inventory_uses_first_user_message_and_existing_session_title() {
    // Arrange: durable inventory plus the same retained events used by attachments.
    let root = tempfile::tempdir().expect("root");
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("store");
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":uuid::Uuid::now_v7(),"endpointId":"claude-local"},
        "sessionId":uuid::Uuid::now_v7()
    }))
    .expect("session");
    let owner: collaboration_protocol::ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"owner"})).expect("owner");
    store
        .record_session(
            &switchboard_session_store_contracts::ProviderSessionRecord {
                account_profile_id: None,
                desired_state: Default::default(),
                antigravity_account_id: None,
                target: serde_json::from_value(serde_json::to_value(&session).expect("target"))
                    .expect("target"),
                working_directory: root.path().display().to_string().try_into().expect("cwd"),
                requested_policy: collaboration_protocol::ProviderRequestedPolicy {
                    access: collaboration_protocol::RouterAccess::WriteRestricted,
                },
                created_by: owner.clone(),
                approver: owner,
                updated_at_ms: 1,
                resume: Default::default(),
            },
        )
        .await
        .expect("inventory");
    let hub = joined(
        Arc::new(Mutex::new(store)),
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
    );
    let first_id = uuid::Uuid::now_v7().to_string();
    for (item_id, kind, text) in [
        (
            uuid::Uuid::now_v7().to_string(),
            SessionItemKind::AgentMessage,
            "agent greeting",
        ),
        (first_id.clone(), SessionItemKind::UserMessage, "first "),
        (
            uuid::Uuid::now_v7().to_string(),
            SessionItemKind::UserMessage,
            "later message",
        ),
    ] {
        hub.hub
            .publish(
                session.clone(),
                SessionEvent::ItemStarted {
                    item: SessionItem {
                        item_id,
                        kind,
                        text: Some(text.into()),
                    },
                },
            )
            .await
            .expect("item");
    }
    // Act: the first message's final text arrives after another item.
    hub.hub
        .publish(
            session.clone(),
            SessionEvent::ItemUpdated {
                item: SessionItem {
                    item_id: first_id,
                    kind: SessionItemKind::UserMessage,
                    text: Some("first message".into()),
                },
            },
        )
        .await
        .expect("final first text");
    let summary = hub
        .sessions(session.endpoint.clone())
        .await
        .expect("sessions")
        .remove(0);
    // Assert: order is original user-item order, not lexical ID or last-update order.
    assert_eq!(summary.preview, "first message");
    assert_eq!(summary.name, None, "a preview never invents a title");

    // Act / Assert: only a title the provider actually reported becomes the name.
    hub.hub
        .publish(
            session.clone(),
            SessionEvent::ItemStarted {
                item: SessionItem {
                    item_id: uuid::Uuid::now_v7().to_string(),
                    kind: SessionItemKind::SessionInfo,
                    text: Some(r#"{"title":"Existing provider title"}"#.into()),
                },
            },
        )
        .await
        .expect("session info");
    let summary = hub
        .sessions(session.endpoint.clone())
        .await
        .expect("sessions")
        .remove(0);
    assert_eq!(summary.name.as_deref(), Some("Existing provider title"));

    // Inactivity clears replay items, but must not erase inventory labels.
    hub.hub
        .publish(
            session.clone(),
            SessionEvent::StateChanged {
                state: session_event_model::SessionState::Unloaded,
            },
        )
        .await
        .expect("unload");
    let summary = hub
        .sessions(session.endpoint)
        .await
        .expect("sessions")
        .remove(0);
    assert_eq!(summary.preview, "first message");
    assert_eq!(summary.name.as_deref(), Some("Existing provider title"));
}

fn joined(
    store: Arc<Mutex<ProviderOperationStore>>,
    clock: Arc<dyn router_clock::RuntimeClock>,
) -> super::JoinedSessionEventHub {
    let shared = Arc::new(switchboard_session_store::SharedSessionStore::new(store));
    let live = Arc::new(ProviderSessionEventHub::new(
        clock,
        Arc::new(super::StoreRegistrationScopeLookup::new(shared.clone())),
    ));
    super::JoinedSessionEventHub::new(live, shared)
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
