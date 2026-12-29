use super::*;
#[cfg(unix)]
#[tokio::test]
async fn authentication_required_is_no_effect_and_does_not_poison_fresh_create() -> TestResult {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::tempdir()?;
    let provider_endpoint = endpoint("cursor-local")?;
    let requester = actor(provider_endpoint.clone(), "requester")?;
    let classification_runtime = ExternalProviderRuntime::initialize(
        authentication_then_create_fixture(),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let classification_supervisor = supervisor(
        &root,
        vec![(
            binding(provider_endpoint.clone(), "cursor")?,
            classification_runtime,
        )],
        fixture_clock.clone(),
    )
    .await?;
    let classification = classification_supervisor
        .open_provider_fixture(&provider_endpoint, PathBuf::from("/tmp"))
        .await;
    if !matches!(
        classification,
        Err(
            codex_router_host::ExternalProviderRuntimeError::AuthenticationRequired {
                code: -32000,
                ..
            }
        )
    ) {
        return Err(format!("unexpected authentication classification: {classification:?}").into());
    }
    classification_supervisor.shutdown().await?;
    let runtime = ExternalProviderRuntime::initialize(
        authentication_then_create_fixture(),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let backend = supervisor(
        &root,
        vec![(binding(provider_endpoint.clone(), "cursor")?, runtime)],
        fixture_clock.clone(),
    )
    .await?;
    let first_id = OperationId::generate();
    operation(
        backend
            .create(ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..collaboration_protocol::ProviderRequestedSettings::default()
                }),
                operation_id: first_id.clone(),
                endpoint: provider_endpoint.clone(),
                generation: Some(generation()?),
                working_directory: working_directory()?,
                created_by: (requester.clone()).into(),
                approver: (requester.clone()).into(),
                requested_policy: policy(),

                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await,
    )?;
    let failure = wait(&backend, first_id.clone())
        .await
        .expect_err("authentication required");
    ensure_eq!(
        failure.kind,
        ConversationOperationFailureKind::AuthenticationRequired
    );
    ensure_eq!(failure.effect, ProviderOperationEffect::None);
    let duplicate = operation(
        backend
            .create(ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..collaboration_protocol::ProviderRequestedSettings::default()
                }),
                operation_id: first_id,
                endpoint: provider_endpoint.clone(),
                generation: Some(generation()?),
                working_directory: working_directory()?,
                created_by: (requester.clone()).into(),
                approver: (requester.clone()).into(),
                requested_policy: policy(),

                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await,
    )?;
    ensure_eq!(duplicate.admission, ConversationAdmissionState::Existing);
    let second_id = OperationId::generate();
    operation(
        backend
            .create(ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..collaboration_protocol::ProviderRequestedSettings::default()
                }),
                operation_id: second_id.clone(),
                endpoint: provider_endpoint,
                generation: Some(generation()?),
                working_directory: working_directory()?,
                created_by: (requester.clone()).into(),
                approver: (requester).into(),
                requested_policy: policy(),

                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await,
    )?;
    let created = operation(wait(&backend, second_id).await)?;
    ensure!(matches!(
        created.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { .. }
        }
    ));
    backend
        .shutdown()
        .await
        .map_err(|message| message.to_owned())?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn prompt_authentication_required_is_no_effect_and_fresh_prompt_retains_final_text()
-> TestResult {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::tempdir()?;
    let provider_endpoint = endpoint("cursor-local")?;
    let requester = actor(provider_endpoint.clone(), "requester")?;
    let runtime = ExternalProviderRuntime::initialize(
        authentication_then_prompt_fixture(),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let backend = supervisor(
        &root,
        vec![(binding(provider_endpoint.clone(), "cursor")?, runtime)],
        fixture_clock.clone(),
    )
    .await?;
    let create_id = OperationId::generate();
    operation(
        backend
            .create(ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..collaboration_protocol::ProviderRequestedSettings::default()
                }),
                operation_id: create_id.clone(),
                endpoint: provider_endpoint,
                generation: Some(generation()?),
                working_directory: working_directory()?,
                created_by: (requester.clone()).into(),
                approver: (requester.clone()).into(),
                requested_policy: policy(),

                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await,
    )?;
    let created = operation(wait(&backend, create_id).await)?;
    let ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target, .. },
    } = created.output
    else {
        return Err("provider session was not created".into());
    };

    let first_id = OperationId::generate();
    let prompt_request = |operation_id: OperationId| ConversationPromptRequest {
        delivery: collaboration_protocol::MessageDelivery::Auto,
        input_id: None,
        operation_id,
        target: target.clone(),
        generation: Some(generation().expect("generation")),
        requested_by: (requester.clone()).into(),
        approver: (requester.clone()).into(),
        prompt: MessageContent::HumanUser {
            text: MessageText::try_from("continue".to_owned()).expect("prompt"),
        },
    };
    operation(backend.prompt(prompt_request(first_id.clone())).await)?;
    let failure = wait(&backend, first_id.clone())
        .await
        .expect_err("prompt authentication required");
    ensure_eq!(
        failure.kind,
        ConversationOperationFailureKind::AuthenticationRequired
    );
    ensure_eq!(failure.effect, ProviderOperationEffect::None);
    let duplicate = operation(backend.prompt(prompt_request(first_id)).await)?;
    ensure_eq!(duplicate.admission, ConversationAdmissionState::Existing);

    let second_id = OperationId::generate();
    operation(backend.prompt(prompt_request(second_id.clone())).await)?;
    let completed = operation(wait(&backend, second_id).await)?;
    ensure!(matches!(
        completed.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::PromptCompleted {
                response: Some(response),
                stop_reason: ProviderPromptStopReason::EndTurn,
                ..
            }
        } if String::from(response.clone()) == "final text retained"
    ));
    backend
        .shutdown()
        .await
        .map_err(|message| message.to_owned())?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn provider_prompt_error_text_cannot_become_a_local_no_effect_rejection() -> TestResult {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::tempdir()?;
    let provider_endpoint = endpoint("cursor-local")?;
    let requester = actor(provider_endpoint.clone(), "requester")?;
    let runtime = ExternalProviderRuntime::initialize(
        provider_prompt_rejection_fixture(),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let backend = supervisor(
        &root,
        vec![(binding(provider_endpoint.clone(), "cursor")?, runtime)],
        fixture_clock.clone(),
    )
    .await?;
    let create_id = OperationId::generate();
    operation(
        backend
            .create(ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..collaboration_protocol::ProviderRequestedSettings::default()
                }),
                operation_id: create_id.clone(),
                endpoint: provider_endpoint,
                generation: Some(generation()?),
                working_directory: working_directory()?,
                created_by: (requester.clone()).into(),
                approver: (requester.clone()).into(),
                requested_policy: policy(),

                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await,
    )?;
    let created = operation(wait(&backend, create_id).await)?;
    let ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target, .. },
    } = created.output
    else {
        return Err("provider session was not created".into());
    };
    let prompt_id = OperationId::generate();
    operation(
        backend
            .prompt(ConversationPromptRequest {
                delivery: collaboration_protocol::MessageDelivery::Auto,
                input_id: None,
                operation_id: prompt_id.clone(),
                target,
                generation: Some(generation()?),
                requested_by: (requester.clone()).into(),
                approver: (requester).into(),
                prompt: MessageContent::HumanUser {
                    text: MessageText::try_from("continue".to_owned())?,
                },
            })
            .await,
    )?;
    let failure = wait(&backend, prompt_id)
        .await
        .expect_err("provider rejection");
    ensure_eq!(
        failure.kind,
        ConversationOperationFailureKind::ProviderRejected
    );
    ensure_eq!(failure.effect, ProviderOperationEffect::Unknown);
    backend
        .shutdown()
        .await
        .map_err(|message| message.to_owned())?;
    Ok(())
}
