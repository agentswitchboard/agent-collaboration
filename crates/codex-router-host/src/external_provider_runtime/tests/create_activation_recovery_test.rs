//! Recover a provider-created session whose local activation was refused.

use super::*;
use crate::{
    ExternalProviderSupervisor, session_owner_door::SessionOwnerDoor,
    session_owner_scripted_harness_test::harness_refusing_first_activation,
};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationLoadRequest, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, OperationId,
    PositiveSeconds, ProviderIdentity, ProviderOperationEffect, ProviderOperationStage,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderSettingName,
    ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef,
};
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use switchboard_session_store::ProviderOperationStore;

#[tokio::test]
async fn a_refused_create_activation_keeps_the_applied_session_for_public_restore() {
    let HubRuntime {
        store,
        joined,
        runtime,
        hub,
        hub_target,
        _root: root,
        ..
    } = hub_runtime().await;
    let runtime = Arc::try_unwrap(runtime).expect("fixture runtime is exclusively owned");
    let clock = runtime.client.runtime_clock();

    let endpoint =
        serde_json::from_value(serde_json::to_value(hub_target.endpoint).expect("board endpoint"))
            .expect("provider endpoint");
    let binding = collaboration_protocol::ProviderBindingIdentity {
        endpoint,
        ..switchboard_session_store::store_fixture::mock_binding()
    };
    let target = SessionRef {
        endpoint: binding.endpoint.clone(),
        session_id: SessionId::try_from("scripted-session".to_owned())
            .expect("scripted session ID"),
    };
    let board = ProviderIdentity::session_to_board(&target).expect("board session");
    let actor = ProviderIdentity::from(target.clone());
    let directory = ProviderWorkingDirectory::try_from(root.path().display().to_string())
        .expect("working directory");
    let policy = ProviderRequestedPolicy {
        access: RouterAccess::WriteRestricted,
    };
    let door = Arc::new(SessionOwnerDoor::new(
        None,
        harness_refusing_first_activation,
        clock.clone(),
        (
            std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
                store.clone(),
            )),
            Default::default(),
        ),
        hub.clone(),
        runtime.retirement(),
        Default::default(),
    ));
    assert!(runtime.owner_door_slot.set(door.clone()).is_ok());
    let host = ExternalProviderSupervisor::with_fixture_hub(
        vec![runtime.into_binding(binding.clone())],
        store,
        hub.clone(),
        clock,
    )
    .expect("compose the production supervisor with the scripted harness");
    let wait = |operation_id| ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: PositiveSeconds::try_from(30).expect("wait budget"),
    };
    let create = OperationId::generate();
    host.create(ConversationCreateRequest {
        operation_id: create.clone(),
        endpoint: binding.endpoint,
        generation: None,
        working_directory: directory.clone(),
        created_by: actor.clone(),
        approver: actor.clone(),
        requested_policy: policy.clone(),
        settings: Some(ProviderRequestedSettings {
            mode: Some("auto".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),

        target_machine_id: None,
        full_access_approval_id: None,
    })
    .await
    .expect("the public create was admitted");
    let refused = host
        .wait(wait(create.clone()))
        .await
        .expect_err("a refused activation must not succeed as a public create");
    assert_eq!(refused.kind, ConversationOperationFailureKind::Unavailable);
    assert_eq!(refused.stage, ConversationOperationFailureStage::Settlement);
    assert_eq!(refused.effect, ProviderOperationEffect::Applied);
    assert_eq!(refused.operation_id, Some(create.clone()));
    assert_eq!(
        refused.target,
        Some(target.clone()),
        "the existing failure answer names the known created session"
    );
    assert!(String::from(refused.message).contains("could not activate it"));
    let owner = door
        .existing(&target)
        .expect("the adopted owner remains registered");
    let failed = owner.snapshots().borrow().clone();
    assert!(matches!(
        failed.lifecycle,
        SessionLifecycle::NotLoaded { .. }
    ));
    let history = joined
        .attach(board)
        .await
        .expect("the saved session is attachable");
    assert!(
        !history.snapshot.iter().any(|event| matches!(
            event.event,
            SessionEvent::StateChanged {
                state: SessionState::Idle
            }
        )),
        "a refused create activation must not publish Live"
    );

    let mut persisted = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("reopen the owning SQLite store");
    let saved = persisted
        .session_record(&target)
        .await
        .expect("read saved session")
        .expect("applied create kept its session");
    assert_eq!(saved.target, target);
    assert_eq!(saved.working_directory, directory);
    let operation = persisted
        .inspect(&create)
        .await
        .expect("read original operation")
        .expect("attempt recorded");
    assert_eq!(operation.stage, ProviderOperationStage::Terminal);
    assert_eq!(operation.effect, ProviderOperationEffect::Applied);
    drop(persisted);

    let load = OperationId::generate();
    host.load(ConversationLoadRequest {
        operation_id: load.clone(),
        target: target.clone(),
        generation: Some(binding.generation),
        working_directory: directory,
        requested_by: actor.clone(),
        approver: actor,
        requested_policy: policy,
    })
    .await
    .expect("public restore admits the saved session");
    let restored = host.wait(wait(load)).await.expect("later restore succeeds");
    assert!(
        matches!(restored.output, ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Loaded { target: restored, .. },
    } if restored == target)
    );
    assert!(Arc::ptr_eq(
        &owner,
        &door.existing(&target).expect("same owner")
    ));
    let live = owner.snapshots().borrow().clone();
    assert_eq!(live.owner, failed.owner);
    assert!(matches!(live.lifecycle, SessionLifecycle::Live { .. }));
    host.shutdown().await.expect("stop the fixture Host");
}

#[tokio::test]
async fn adopted_create_configure_failure_settles_as_created_with_configuring_failed() {
    let HubRuntime {
        store, runtime,
        hub,
        hub_target,
        receipt,
        joined: _,
        _root: root,
    } = hub_runtime_with_launch(|receipt| {
        use crate::provider_test_support::AcpFixtureScript;
        use serde_json::json;
        let session = "reactive-session-1";
        let options = |mode: &str| json!([
            {"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":mode,
                "options":[{"value":"agent","name":"Agent"},{"value":"ask","name":"Ask"}]},
            {"id":"fast","name":"Fast","category":"model_config","type":"select","currentValue":"true",
                "options":[{"value":"false","name":"Off"},{"value":"true","name":"On"}]}
        ]);
        AcpFixtureScript::new()
            .expect_request("init", "initialize", json!({"protocolVersion": 1}))
            .respond("init", json!({"protocolVersion": 1,"agentCapabilities":{"sessionCapabilities":{"close":{}}}}))
            .expect_recorded_request("create", "session/new", json!({}), receipt)
            .respond("create", json!({"sessionId": session,"configOptions":options("agent")}))
            .expect_recorded_request("mode", "session/set_config_option", json!({"sessionId":session,"configId":"mode","value":"ask"}), receipt)
            .respond("mode", json!({"configOptions":options("ask")}))
            .expect_recorded_request("fast", "session/set_config_option", json!({"sessionId":session,"configId":"fast","value":"false"}), receipt)
            .respond_error("fast", -32000)
            .launch()
    }).await;
    let runtime = Arc::try_unwrap(runtime).expect("fixture runtime is exclusively owned");
    let clock = runtime.client.runtime_clock();
    let binding = collaboration_protocol::ProviderBindingIdentity {
        endpoint: serde_json::from_value(serde_json::to_value(hub_target.endpoint).unwrap())
            .expect("provider endpoint"),
        ..switchboard_session_store::store_fixture::mock_binding()
    };
    let target = SessionRef {
        endpoint: binding.endpoint.clone(),
        session_id: SessionId::try_from("reactive-session-1".to_owned()).expect("peer session"),
    };
    let directory = ProviderWorkingDirectory::try_from(root.path().display().to_string())
        .expect("working directory");
    let actor = ProviderIdentity::from(target.clone());
    let host = ExternalProviderSupervisor::with_fixture_hub(
        vec![runtime.into_binding(binding)],
        store,
        hub.clone(),
        clock,
    )
    .expect("compose the live ACP fixture Host");
    let operation_id = OperationId::generate();
    host.create(ConversationCreateRequest {
        operation_id: operation_id.clone(),
        endpoint: target.endpoint.clone(),
        generation: None,
        working_directory: directory.clone(),
        created_by: actor.clone(),
        approver: actor,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("ask".to_owned()),
            fast: Some("false".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),
        target_machine_id: None,
        full_access_approval_id: None,
    })
    .await
    .expect("create is admitted");
    let waited = host
        .wait(ConversationOperationWaitRequest {
            operation_id: operation_id.clone(),
            timeout_seconds: PositiveSeconds::try_from(30).expect("wait budget"),
        })
        .await
        .expect("the peer-created session settles");
    let ConversationOperationWaitOutput::Available {
        settlement:
            ConversationOperationSettlement::CreatedWithoutSettings {
                target: created,
                applied,
                failed,
                not_applied,
            },
    } = waited.output
    else {
        panic!(
            "a refused setter must settle as a create with failed configuration: {:?}",
            waited.output
        );
    };
    assert_eq!(created, target);
    assert_eq!(
        applied,
        [collaboration_protocol::AppliedProviderSetting {
            setting: ProviderSettingName::Mode,
            value: "ask".to_owned(),
        }]
    );
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].setting, ProviderSettingName::Fast);
    assert_eq!(failed[0].value, "false");
    assert!(matches!(&failed[0].reason,
        session_event_model::ProviderSettingFailureReason::Other(reason)
            if reason.contains("ACP code -32000") && !reason.contains("private provider text")));
    assert!(not_applied.is_empty());
    let traffic = std::fs::read_to_string(&receipt).expect("wire requests");
    assert_eq!(
        traffic.lines().count(),
        3,
        "only create, mode and fast are sent"
    );
    let owner = host.session_owner_for(&target).expect("adopted owner");
    assert!(matches!(
        owner.snapshots().borrow().lifecycle,
        SessionLifecycle::Live { .. }
    ));
    let mut persisted = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("reopen the owning SQLite store");
    let saved = persisted
        .session_record(&target)
        .await
        .expect("read created session")
        .expect("create is retained");
    assert_eq!(saved.target, target);
    assert_eq!(saved.working_directory, directory);
    let operation = persisted
        .inspect(&operation_id)
        .await
        .expect("read create outcome")
        .expect("create received one settlement");
    assert_eq!(
        (operation.stage, operation.effect),
        (
            ProviderOperationStage::Terminal,
            ProviderOperationEffect::Applied
        )
    );
    host.shutdown().await.expect("stop fixture Host");
}
