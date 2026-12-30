//! A warm prompt authorized for one model is admitted by the session owner only
//! while the owner itself confirms that model, checked when the owner takes the
//! prompt from its mailbox. The owner here has committed its model without
//! publishing its snapshot, so nothing outside the owner has seen that model:
//! the decision can only come from the owner's own state.
use super::*;
use provider_session_machines::{
    ProviderConfigOption, ProviderConfigValue, ProviderSettingKind, ProviderSettingsCatalog,
    session_owner::OwnerInput, session_setting_machine::SettingValueId,
    session_turn_machine::TurnId,
};
use session_event_model::InputId;

/// A live owner that confirms `model`, committed without publishing.
fn owner_confirming(model: &str) -> (SessionOwnerTask, SessionOwnerHandle, OwnerAddress) {
    let facts = CreatedSessionFacts {
        catalogue: {
            let mut catalogue = ProviderSettingsCatalog::default();
            catalogue.config_options.push(ProviderConfigOption {
                id: "model".into(),
                name: "Model".into(),
                category: Some(ProviderSettingKind::Model),
                current_value: ProviderConfigValue::Select(model.into()),
                choices: Vec::new(),
            });
            std::sync::Arc::new(catalogue)
        },
        ..CreatedSessionFacts::default()
    };
    unpublished_live_owner_created_with(&facts)
}

/// Queues a warm prompt authorized for `authorized`, then lets the owner run
/// and returns its admission decision and the effects it handed to its ports.
async fn queue_warm_prompt_authorized_for(
    (task, handle, owner): (SessionOwnerTask, SessionOwnerHandle, OwnerAddress),
    authorized: &str,
) -> (Result<(), OwnerCommandRefusal>, Vec<OwnerEffect>) {
    let SessionLifecycle::Live { generation } = task.machine.snapshot().lifecycle else {
        panic!("prepared owner must be live");
    };
    assert!(
        handle.snapshots().borrow().confirmed_model().is_none(),
        "the owner's model is not published: only the owner itself knows it"
    );
    let decision = handle
        .try_submit_fenced(
            owner,
            SessionOwnerCommand::WarmPrompt(OwnerInput {
                generation,
                operation: Uuid::now_v7(),
                input: InputId::new("warm-for-a-model").expect("id"),
                turn: TurnId(Uuid::now_v7()),
            }),
            SubmissionFence {
                cancelled: CancellationToken::new(),
                model: ModelAuthorization::Authorized(Some(SettingValueId(authorized.to_owned()))),
            },
        )
        .expect("enqueue the warm prompt");
    let (observed, mut effects) = mpsc::unbounded_channel();
    let ports = RecordingPorts {
        observed,
        refuse_first_batch: false,
    };
    let shutdown = CancellationToken::new();
    let runner_shutdown = shutdown.clone();
    let runner = tokio::spawn(async move { task.run(ports, runner_shutdown).await });
    let decision = decision.await.expect("owner reply");
    shutdown.cancel();
    runner.await.expect("join").expect("clean shutdown");
    let mut seen = Vec::new();
    while let Ok(effect) = effects.try_recv() {
        seen.push(effect);
    }
    (decision, seen)
}

#[tokio::test]
async fn a_warm_prompt_authorized_for_another_model_is_refused_by_the_owner() {
    // Arrange: the owner confirms model-b; the prompt was authorized for model-a.
    let owner = owner_confirming("model-b");

    // Act
    let (decision, effects) = queue_warm_prompt_authorized_for(owner, "model-a").await;

    // Assert: refused as a changed setting context, before any effect ran.
    let refusal = decision.expect_err("a prompt for another model is refused");
    assert!(
        matches!(
            refusal.rejection,
            SessionOwnerRejection::Refused(SessionOwnerRefusal::SettingContextChanged)
        ),
        "{:?}",
        refusal.rejection
    );
    assert!(!refusal.fenced, "the fence itself never tripped");
    assert_eq!(
        refusal.snapshot.confirmed_model(),
        Some(&SettingValueId("model-b".to_owned()))
    );
    assert!(
        effects.is_empty(),
        "nothing reached the owner's ports: {effects:?}"
    );
}

#[tokio::test]
async fn a_warm_prompt_authorized_for_the_confirmed_model_is_admitted() {
    // Arrange: the owner confirms the very model the prompt was authorized for.
    let owner = owner_confirming("model-a");

    // Act
    let (decision, effects) = queue_warm_prompt_authorized_for(owner, "model-a").await;

    // Assert: admitted, and the owner went on to act on it.
    assert!(
        decision.is_ok(),
        "{:?}",
        decision.err().map(|refusal| refusal.rejection)
    );
    assert!(
        !effects.is_empty(),
        "the admitted prompt reached the owner's ports"
    );
}
