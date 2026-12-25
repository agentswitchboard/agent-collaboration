//! A fresh Claude process starts on default even for a previously configured session.
use super::{
    ConversationCloseRequest, ConversationCreateRequest, ConversationLoadRequest,
    ConversationOperationSettlement as Settlement, ConversationOperationWaitOutput,
    ConversationPromptRequest, ExternalProviderRuntime, ExternalProviderSupervisor, MessageContent,
    MessageText, OperationId, ProviderConversationBackend, ProviderRequestedSettings,
    ProviderSettingName, ProviderSettingsSetRequest, SessionRef, TestResult, actor, binding,
    endpoint, launch, operation, policy, supervisor, wait, working_directory,
};
use acp_provider_adapters::{ClaudeAcpBehavior, ClaudeSkillSource};
use collaboration_protocol::MessageDelivery;
use provider_session_machines::{ProviderSettingKind, session_owner::ObservedSetting};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

#[derive(Clone, Copy, Debug)]
enum Selection {
    AtCreate,
    LiveChange,
}

async fn start_claude(
    root: &tempfile::TempDir,
    clock: Arc<router_clock::ManualClock>,
    receipt: &Path,
) -> TestResult<ExternalProviderSupervisor> {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/support/claude-model-reload-agent.mts"
    );
    let runtime = ExternalProviderRuntime::initialize(
        launch(script, vec![receipt.display().to_string()]),
        Arc::new(ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated)),
        clock.clone(),
    )
    .await?;
    supervisor(
        root,
        vec![(binding(endpoint("claude-local")?, "claude")?, runtime)],
        clock,
    )
    .await
}

async fn settled(host: &ExternalProviderSupervisor, id: OperationId) -> TestResult<Settlement> {
    match operation(wait(host, id).await)?.output {
        ConversationOperationWaitOutput::Available { settlement } => Ok(settlement),
        output => Err(format!("expected settlement, got {output:?}").into()),
    }
}

async fn select_and_close(
    host: &ExternalProviderSupervisor,
    creator: &SessionRef,
    selection: Selection,
) -> TestResult<SessionRef> {
    let create = OperationId::generate();
    operation(
        host.create(ConversationCreateRequest {
            operation_id: create.clone(),
            endpoint: creator.endpoint.clone(),
            generation: None,
            working_directory: working_directory()?,
            created_by: creator.clone().into(),
            approver: creator.clone().into(),
            requested_policy: policy(),
            settings: Some(ProviderRequestedSettings {
                mode: Some("default".into()),
                model: match selection {
                    Selection::AtCreate => Some("haiku".into()),
                    Selection::LiveChange => None,
                },
                ..Default::default()
            }),
            work_roots: vec![],
            target_machine_id: None,
            full_access_approval_id: None,
        })
        .await,
    )?;
    let Settlement::Created {
        target,
        effective_settings,
    } = settled(host, create).await?
    else {
        return Err("Claude did not finish creating the session with its settings".into());
    };
    match selection {
        Selection::AtCreate => ensure_eq!(effective_settings.model.as_deref(), Some("haiku")),
        Selection::LiveChange => {
            let changed = host
                .settings_set(ProviderSettingsSetRequest {
                    target: target.clone(),
                    actor: creator.clone().into(),
                    setting: ProviderSettingName::Model,
                    value: "haiku".into(),
                    full_access_approval_id: None,
                })
                .await
                .map_err(|error| format!("live change failed: {error:?}"))?;
            ensure_eq!(changed.effective_settings.model.as_deref(), Some("haiku"));
        }
    }
    let close = OperationId::generate();
    operation(
        host.close(ConversationCloseRequest {
            operation_id: close.clone(),
            target: target.clone(),
            generation: None,
            requested_by: creator.clone().into(),
            approver: creator.clone().into(),
        })
        .await,
    )?;
    ensure!(
        matches!(settled(host, close).await?, Settlement::Closed {target: closed, router_closed: false} if closed == target)
    );
    Ok(target)
}

async fn load_and_prompt(
    host: &ExternalProviderSupervisor,
    creator: &SessionRef,
    target: SessionRef,
    receipt: &Path,
) -> TestResult {
    let load = OperationId::generate();
    operation(
        host.load(ConversationLoadRequest {
            operation_id: load.clone(),
            target: target.clone(),
            generation: None,
            working_directory: working_directory()?,
            requested_by: creator.clone().into(),
            approver: creator.clone().into(),
            requested_policy: policy(),
        })
        .await,
    )?;
    let Settlement::Loaded {
        target: loaded,
        effective_settings,
    } = settled(host, load).await?
    else {
        return Err("Claude did not load the closed session".into());
    };
    ensure_eq!(loaded, target);
    let prompt = OperationId::generate();
    operation(
        host.prompt(ConversationPromptRequest {
            operation_id: prompt.clone(),
            input_id: None,
            target: target.clone(),
            generation: None,
            requested_by: creator.clone().into(),
            approver: creator.clone().into(),
            prompt: MessageContent::HumanUser {
                text: MessageText::try_from("Which model?".to_owned())?,
            },
            delivery: MessageDelivery::Auto,
        })
        .await,
    )?;
    let answer = settled(host, prompt).await?;
    let wire = std::fs::read_to_string(receipt)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<Value>, _>>()?;
    ensure_eq!(
        wire,
        [
            json!(["session/load"]),
            json!(["session/set_config_option", "model", "haiku"]),
            json!(["session/prompt"]),
        ]
    );
    ensure!(
        matches!(answer, Settlement::PromptCompleted {response: Some(text), ..} if text.as_str() == "haiku")
    );
    ensure_eq!(effective_settings.model.as_deref(), Some("haiku"));
    let owner = host.session_owner_for(&target)?;
    let snapshots = owner.snapshots();
    let status = snapshots.borrow();
    let model = status
        .settings
        .get(&ProviderSettingKind::Model)
        .ok_or("missing model status")?;
    ensure!(matches!(&model.value, ObservedSetting::Confirmed(value) if value.0 == "haiku"));
    Ok(())
}

#[tokio::test]
async fn claude_restores_haiku_before_the_first_prompt_after_reload() -> TestResult {
    for selection in [Selection::AtCreate, Selection::LiveChange] {
        let root = tempfile::tempdir()?;
        let clock = crate::provider_test_clock();
        let creator = actor(endpoint("claude-local")?, "creator")?;
        let initial = root.path().join("initial.jsonl");
        let reload = root.path().join("reload.jsonl");
        let first = start_claude(&root, clock.clone(), &initial).await?;
        let created = select_and_close(&first, &creator, selection).await;
        let shutdown = first.shutdown().await;
        drop(first);
        let target = created.map_err(|error| {
            format!(
                "{selection:?}: {error}, initial wire {:?}",
                std::fs::read_to_string(&initial)
            )
        })?;
        shutdown.map_err(str::to_owned)?;
        let second = start_claude(&root, clock, &reload).await?;
        let result = load_and_prompt(&second, &creator, target, &reload).await;
        let shutdown = second.shutdown().await;
        result.map_err(|error| {
            format!(
                "{selection:?}: {error}, reload wire {:?}",
                std::fs::read_to_string(&reload)
            )
        })?;
        shutdown.map_err(str::to_owned)?;
    }
    Ok(())
}
