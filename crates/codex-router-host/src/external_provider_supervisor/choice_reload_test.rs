use super::*;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationLoadRequest, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest,
};

fn reload_script(initial: Value) -> AcpFixtureScript {
    AcpFixtureScript::new()
        .expect_request("init","initialize",json!({"protocolVersion":1}))
        .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"close":{}},"mcpCapabilities":{"http":true}}}))
        .expect_request("load","session/load",json!({"sessionId":SESSION}))
        .respond("load",initial)
}

fn reload(script: AcpFixtureScript, initial: Value) -> AcpFixtureScript {
    script
        .expect_request("close", "session/close", json!({"sessionId":SESSION}))
        .respond("close", json!({}))
        .expect_request("again", "session/load", json!({"sessionId":SESSION}))
        .respond("again", initial)
}

impl Rig {
    async fn settled_operation(
        &self,
        operation_id: OperationId,
    ) -> ConversationOperationSettlement {
        let result = self
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id,
                timeout_seconds: 5.try_into().unwrap(),
            })
            .await
            .unwrap();
        let ConversationOperationWaitOutput::Available { settlement } = result.output else {
            panic!("unavailable settlement: {result:?}")
        };
        settlement
    }

    async fn reload_settings(&self) -> collaboration_protocol::EffectiveProviderSettings {
        let generation = crate::external_provider_supervisor::tests::binding().generation;
        let close = OperationId::generate();
        self.supervisor
            .close(ConversationCloseRequest {
                operation_id: close.clone(),
                target: self.target.clone(),
                generation: Some(generation.clone()),
                requested_by: self.target.clone().into(),
                approver: self.target.clone().into(),
            })
            .await
            .unwrap();
        assert!(matches!(
            self.settled_operation(close).await,
            ConversationOperationSettlement::Closed { .. }
        ));
        let load = OperationId::generate();
        self.supervisor
            .load(ConversationLoadRequest {
                operation_id: load.clone(),
                target: self.target.clone(),
                generation: Some(generation),
                requested_by: self.target.clone().into(),
                approver: self.target.clone().into(),
                working_directory: self._root.path().display().to_string().try_into().unwrap(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
            })
            .await
            .unwrap();
        let ConversationOperationSettlement::Loaded {
            effective_settings, ..
        } = self.settled_operation(load).await
        else {
            panic!("expected load")
        };
        effective_settings
    }
}

#[tokio::test]
async fn database_error_keeps_the_applied_model_for_reload_without_a_repeat() {
    use sqlx::Connection as _;
    let script = setter(
        reload_script(catalogue(NEON, "high", "off")),
        "model",
        OTHER,
    )
    .respond("model", catalogue(OTHER, "high", "off"));
    let script = setter(
        reload(script, catalogue(NEON, "high", "off")),
        "model",
        OTHER,
    )
    .respond("model", catalogue(OTHER, "high", "off"));
    let rig = Rig::open(Default::default(), script).await;
    let mut db = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(rig._root.path().join("choices.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER fail_model BEFORE UPDATE OF requested_model ON provider_session_records BEGIN SELECT RAISE(ABORT,'model write failed'); END").execute(&mut db).await.unwrap();
    let request = rig.request(ProviderSettingName::Model, OTHER);
    let failure = set(
        &rig.supervisor,
        request.clone(),
        SettingsTransportAuthority::OwnerSocket,
    )
    .await
    .unwrap_err();
    assert_unsaved(
        failure,
        &request,
        "the agent applied the setting, but this Mac's session database did not accept the save. The Router keeps the choice and saves it before this session is used again. You do not need to repeat it. If the Router is killed before that, the earlier value returns at the next load",
    );
    assert_eq!(rig.saved().await.requested_model, None);
    sqlx::query("DROP TRIGGER fail_model")
        .execute(&mut db)
        .await
        .unwrap();
    assert_eq!(rig.reload_settings().await.model.as_deref(), Some(OTHER));
    assert_eq!(
        rig.reopen_choices().await.requested_model.as_deref(),
        Some(OTHER)
    );
}

#[tokio::test]
async fn missing_saved_model_is_reported_until_replaced_and_retried_on_the_next_load() {
    let mut missing = catalogue(NEON, "high", "off");
    missing["configOptions"][0]["options"] = json!([{"name":NEON,"value":NEON}]);
    let script = reload(reload_script(missing.clone()), missing);
    let script = setter(
        reload(script, catalogue(NEON, "high", "off")),
        "model",
        OTHER,
    )
    .respond("model", catalogue(OTHER, "high", "off"));
    let rig = Rig::open(
        ProviderSessionResumeInputs {
            requested_model: Some(OTHER.into()),
            ..Default::default()
        },
        script,
    )
    .await;
    let inspect = || {
        rig.supervisor
            .inspect_session(collaboration_protocol::ProviderSessionInspectRequest {
                target: rig.target.clone(),
            })
    };
    let expected = json!([{"setting":"model","wanted":OTHER,"reason":"notOffered"}]);
    assert_eq!(json!(inspect().await.unwrap())["notRestored"], expected);
    let loaded = rig.reload_settings().await;
    assert_eq!(loaded.model.as_deref(), Some(NEON));
    assert_eq!(json!(loaded)["notRestored"], expected);
    assert_eq!(json!(inspect().await.unwrap())["notRestored"], expected);
    assert_eq!(rig.saved().await.requested_model.as_deref(), Some(OTHER));
    let retried = rig.reload_settings().await;
    assert_eq!(retried.model.as_deref(), Some(OTHER));
    assert!(json!(retried).get("notRestored").is_none());
    assert!(json!(inspect().await.unwrap()).get("notRestored").is_none());
    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn only_a_replacement_of_the_same_kind_clears_the_inspect_warning() {
    let script =
        setter(load_script(), "fast", "off").respond("fast", catalogue(NEON, "high", "off"));
    let script = setter(script, "model", OTHER).respond("model", catalogue(OTHER, "high", "off"));
    let rig = Rig::open(
        ProviderSessionResumeInputs {
            requested_model: Some("missing".into()),
            ..Default::default()
        },
        script,
    )
    .await;
    let inspect = || {
        rig.supervisor
            .inspect_session(collaboration_protocol::ProviderSessionInspectRequest {
                target: rig.target.clone(),
            })
    };
    rig.change(ProviderSettingName::Fast, "off", ExplicitChange)
        .await;
    assert_eq!(
        json!(inspect().await.unwrap())["notRestored"],
        json!([{"setting":"model","wanted":"missing","reason":"notOffered"}])
    );
    rig.change(ProviderSettingName::Model, OTHER, ExplicitChange)
        .await;
    assert!(json!(inspect().await.unwrap()).get("notRestored").is_none());
    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn kept_auto_replaces_the_old_mode_and_reload_explains_why_the_agent_kept_its_mode() {
    let script = reload(reload_script(mode_catalogue("plan")), mode_catalogue("ask"));
    let rig = Rig::open(
        ProviderSessionResumeInputs {
            requested_mode: Some("plan".into()),
            ..Default::default()
        },
        script,
    )
    .await;
    rig.change(ProviderSettingName::Mode, "auto", ExplicitChange)
        .await;
    assert_eq!(rig.saved().await.requested_mode.as_deref(), Some("auto"));
    let loaded = rig.reload_settings().await;
    assert_eq!(loaded.mode.as_deref(), Some("ask"));
    assert_eq!(
        loaded.mode_reason,
        Some(collaboration_protocol::ProviderModeReason::AutoNotOffered)
    );
    assert!(loaded.not_restored.is_empty());
    assert_eq!(
        rig.reopen_choices().await.requested_mode.as_deref(),
        Some("auto")
    );
}
