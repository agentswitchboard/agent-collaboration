use super::*;

#[test]
fn unknown_setting_outcome_preserves_the_complete_public_failure() {
    let target = crate::external_provider_supervisor::tests::requester();
    let failure = setting_outcome_unknown(&target, ProviderSettingKind::Mode, "ask".to_owned());

    assert_eq!(failure.kind, ProviderSettingsFailureKind::OutcomeUnknown);
    assert!(failure.stage.is_none());
    assert_eq!(failure.target, Some(target));
    assert_eq!(failure.setting, Some(ProviderSettingName::Mode));
    assert_eq!(failure.value.as_deref(), Some("ask"));
    assert!(failure.advertised.is_empty());
    assert_eq!(
        failure.message,
        "provider setting outcome is unknown; Session remains gated"
    );
}

#[tokio::test]
async fn set_waits_for_owner_hub_settings_before_returning_when_history_is_held() {
    use std::{sync::Arc, time::Duration};

    use collaboration_contracts::SessionEventHub as _;
    use collaboration_protocol::{
        ConversationBindingIdentity, OperationId, ProviderKind, ProviderOperationKind,
        ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess, SessionId,
    };
    use provider_session_machines::session_lifecycle_machine::RestoreVia;
    use router_clock::{ClockInstant, ManualClock};
    use serde_json::json;
    use session_event_model::SessionEvent;
    use switchboard_session_store::{ProviderOperationAdmission, ProviderOperationStore};
    use tokio::sync::Mutex;

    let root = tempfile::tempdir().expect("temporary root");
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let mut identity = crate::external_provider_supervisor::tests::binding();
    identity.runtime.provider = ProviderKind::ClaudeCode;
    identity.endpoint.endpoint_id = collaboration_protocol::EndpointId::try_from(
        ProviderKind::ClaudeCode.canonical_endpoint_id().to_owned(),
    )
    .expect("endpoint id");
    let target = SessionRef {
        endpoint: identity.endpoint.clone(),
        session_id: SessionId::try_from("settings-sync-session".to_owned()).expect("session id"),
    };
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("operation store");
    let record = ProviderSessionRecord {
        target: target.clone(),
        working_directory: ProviderWorkingDirectory::try_from(root.path().display().to_string())
            .expect("working directory"),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: target.clone().into(),
        approver: target.clone().into(),
        updated_at_ms: 0,
        resume: Default::default(),
    };
    let operation = OperationId::generate();
    store.record_session(&record).await.expect("record session");
    store
        .admit(ProviderOperationAdmission {
            operation_id: operation.clone(),
            operation_kind: ProviderOperationKind::ConversationLoad,
            binding: ConversationBindingIdentity::ExternalProvider {
                binding: identity.clone(),
            },
            admitted_at_ms: 0,
        })
        .await
        .expect("admit load");
    store
        .record_target(&operation, &target, 0)
        .await
        .expect("record target");
    store
        .mark_may_have_dispatched(&operation, 0)
        .await
        .expect("mark dispatched");

    let catalogue = |value: &str| {
        json!({"configOptions": [{
            "id": "model", "name": "Model", "category": "model", "type": "select",
            "currentValue": value,
            "options": [{"value": "old", "name": "Old"}, {"value": "new", "name": "New"}]
        }]})
    };
    let script = crate::provider_test_support::AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond(
            "init",
            json!({
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": true, "mcpCapabilities": {"http": true}},
                "agentInfo": {"name": "settings-sync-fixture", "version": "1"}
            }),
        )
        .expect_request(
            "load",
            "session/load",
            json!({"sessionId": "settings-sync-session"}),
        )
        .respond("load", catalogue("old"))
        .expect_terminal_request(
            "setter",
            "session/set_config_option",
            json!({"sessionId": "settings-sync-session", "configId": "model", "value": "new"}),
        )
        .respond("setter", catalogue("new"));

    let (supervisor, hub) = crate::provider_test_support::bind_scripted_provider(
        identity,
        script.launch(),
        Arc::new(Mutex::new(store)),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("bind scripted provider");
    let owner = supervisor
        .session_owner_for(&target)
        .expect("session owner");
    owner
        .restore_explicit(
            operation.as_str().parse().expect("operation uuid"),
            RestoreVia::Load,
            Box::new(record),
        )
        .await
        .expect("restore live session");

    let board_session = ProviderIdentity::session_to_board(&target).expect("board session");
    let initial_settings = owner
        .snapshots()
        .borrow()
        .projection
        .settings
        .clone()
        .expect("initial load settings");
    assert_eq!(initial_settings.model.as_deref(), Some("old"));
    assert!(
        hub.wait_for_settings(&board_session, &initial_settings, Duration::from_secs(10))
            .await,
        "initial load settings must reach owner_hub"
    );

    // Hold the session history lock so the hub inbox cannot apply the upcoming SettingsChanged
    // batch until we release it (forcing the exact race where a queued save holds publication).
    let held = hub.hold_history_for_test(board_session.clone()).await;
    let mut snapshots = owner.snapshots();
    let set_future = set(
        &supervisor,
        ProviderSettingsSetRequest {
            target: target.clone(),
            actor: target.clone().into(),
            setting: ProviderSettingName::Model,
            value: "new".to_owned(),
            full_access_approval_id: None,
        },
        SettingsTransportAuthority::OwnerSocket,
    );
    tokio::pin!(set_future);

    // 1. Owner settles the provider setting to "new", but `set` MUST stay pending while the hub
    //    cannot apply SettingsChanged yet. Removing `owner_hub.wait_for_settings(...)` at
    //    provider_settings_control.rs:288-294 makes `set_future` return immediately here and fail.
    tokio::select! {
        result = &mut set_future => {
            panic!("provider_settings_control::set returned before hub applied SettingsChanged: {result:?}");
        }
        settled = snapshots.wait_for(|snapshot| {
            !snapshot.setting_in_progress
                && snapshot
                    .projection
                    .settings
                    .as_ref()
                    .and_then(|settings| settings.model.as_deref())
                    == Some("new")
        }) => {
            settled.expect("owner settled model=new");
        }
    }
    tokio::select! {
        result = &mut set_future => {
            panic!("provider_settings_control::set bypassed owner_hub.wait_for_settings while history was held: {result:?}");
        }
        () = clock.not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(10))) => {}
    }

    // 2. Release the history lock so the hub applies SettingsChanged; `set` now returns and an
    //    immediate independent hub readback already shows model = "new".
    drop(held);
    let applied = set_future.await.expect("setting change succeeds");
    assert_eq!(applied.effective_settings.model.as_deref(), Some("new"));

    let attachment = hub
        .attach(board_session)
        .await
        .expect("independent hub attachment");
    let latest_model = attachment
        .snapshot
        .iter()
        .rev()
        .find_map(|event| match &event.event {
            SessionEvent::SettingsChanged { settings } => settings.model.as_deref(),
            _ => None,
        });
    assert_eq!(
        latest_model,
        Some("new"),
        "independent hub readback must already observe model=new the moment set() returns"
    );

    supervisor.shutdown().await.expect("supervisor shutdown");
}
