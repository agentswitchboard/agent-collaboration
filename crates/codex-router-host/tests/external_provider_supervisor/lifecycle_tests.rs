use super::*;

#[cfg(unix)]
#[tokio::test]
async fn supplied_id_is_admitted_once_and_cancelled_prompt_settles_after_detach() -> TestResult {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::tempdir()?;
    let dispatch_log = root.path().join("dispatch.log");
    let endpoint = endpoint("claude-local")?;
    let runtime = ExternalProviderRuntime::initialize(
        cancel_fixture(&dispatch_log),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let backend = supervisor(
        &root,
        vec![(binding(endpoint.clone(), "claude")?, runtime)],
        fixture_clock.clone(),
    )
    .await?;
    let requester = actor(endpoint.clone(), "requester")?;
    let operation_id = OperationId::generate();
    let create_request = ConversationCreateRequest {
        work_roots: Vec::new(),
        settings: Some(collaboration_protocol::ProviderRequestedSettings {
            mode: Some("auto".into()),
            ..collaboration_protocol::ProviderRequestedSettings::default()
        }),
        operation_id: operation_id.clone(),
        endpoint: endpoint.clone(),
        generation: Some(generation()?),
        working_directory: working_directory()?,
        created_by: (requester.clone()).into(),
        approver: (requester.clone()).into(),
        requested_policy: policy(),

        target_machine_id: None,
        full_access_approval_id: None,
    };
    let detached_create = backend.create(create_request.clone());
    drop(detached_create);
    backend.drain_fixture_operation_tasks().await;
    await_admission(&backend, &operation_id).await?;
    let created = operation(wait(&backend, operation_id).await)?;
    let duplicate = operation(backend.create(create_request).await)?;
    ensure_eq!(duplicate.admission, ConversationAdmissionState::Existing);
    let target = match created.output {
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } => target,
        output => return Err(format!("unexpected create output: {output:?}").into()),
    };
    let mut stored =
        ProviderOperationStore::open(&root.path().join("provider-operations.sqlite")).await?;
    let session_record = stored
        .session_record(&target)
        .await?
        .ok_or("created session record missing")?;
    ensure_eq!(session_record.created_by, requester.clone().into());
    ensure_eq!(session_record.approver, requester.clone().into());
    stored.close().await?;

    let prompt_operation_id = OperationId::generate();
    let prompt = operation(
        backend
            .prompt(ConversationPromptRequest {
                delivery: collaboration_protocol::MessageDelivery::Auto,
                input_id: None,
                operation_id: prompt_operation_id.clone(),
                target: target.clone(),
                generation: Some(generation()?),
                requested_by: (requester.clone()).into(),
                approver: (requester.clone()).into(),
                prompt: MessageContent::HumanUser {
                    text: MessageText::try_from("hold".to_owned())?,
                },
            })
            .await,
    )?;
    ensure_eq!(prompt.operation.effect, ProviderOperationEffect::Unknown);
    drop(prompt);

    let cancel_operation_id = OperationId::generate();
    operation(
        backend
            .cancel(ConversationCancelRequest {
                operation_id: cancel_operation_id.clone(),
                target_operation_id: prompt_operation_id.clone(),
                target: target.clone(),
                generation: Some(generation()?),
                requested_by: (requester.clone()).into(),
                approver: (requester.clone()).into(),
            })
            .await,
    )?;
    let cancel = operation(wait(&backend, cancel_operation_id.clone()).await)?;
    ensure!(matches!(
        cancel.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::CancelRequested { .. }
        }
    ));
    let prompt = operation(wait(&backend, prompt_operation_id.clone()).await)?;
    ensure!(matches!(
        prompt.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::PromptCompleted {
                stop_reason: ProviderPromptStopReason::Cancelled,
                ..
            }
        }
    ));
    ensure_eq!(
        std::fs::read_to_string(dispatch_log)?,
        "new\nprompt\ncancel\n"
    );
    let duplicate_cancel = operation(
        backend
            .cancel(ConversationCancelRequest {
                operation_id: cancel_operation_id,
                target_operation_id: prompt_operation_id,
                target,
                generation: Some(generation()?),
                requested_by: (requester.clone()).into(),
                approver: (requester.clone()).into(),
            })
            .await,
    )?;
    ensure_eq!(
        duplicate_cancel.admission,
        ConversationAdmissionState::Existing
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn supervisor_shutdown_joins_runtime_and_settles_held_work() -> TestResult {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::tempdir()?;
    let provider_endpoint = endpoint("claude-local")?;
    let runtime = ExternalProviderRuntime::initialize(
        cancel_fixture(&root.path().join("shutdown.log")),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let backend = supervisor(
        &root,
        vec![(binding(provider_endpoint.clone(), "claude")?, runtime)],
        fixture_clock.clone(),
    )
    .await?;
    let requester = actor(provider_endpoint.clone(), "requester")?;
    let create_id = OperationId::generate();
    operation(
        backend
            .create(ConversationCreateRequest {
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..Default::default()
                }),
                work_roots: Vec::new(),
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
    let target = match created.output {
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } => target,
        other => return Err(format!("unexpected create output: {other:?}").into()),
    };
    let prompt_id = OperationId::generate();
    operation(
        backend
            .prompt(ConversationPromptRequest {
                input_id: None,
                delivery: collaboration_protocol::MessageDelivery::Auto,
                operation_id: prompt_id.clone(),
                target,
                generation: Some(generation()?),
                requested_by: (requester.clone()).into(),
                approver: (requester).into(),
                prompt: MessageContent::HumanUser {
                    text: MessageText::try_from("hold".to_owned())?,
                },
            })
            .await,
    )?;
    await_admission(&backend, &prompt_id).await?;
    backend
        .shutdown()
        .await
        .map_err(|message| message.to_owned())?;
    let failure = wait(&backend, prompt_id)
        .await
        .expect_err("shutdown-held prompt cannot succeed");
    ensure_eq!(failure.effect, ProviderOperationEffect::Unknown);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn supervisor_shutdown_drains_saturated_load_completions_and_preserves_unknown_effect()
-> TestResult {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::tempdir()?;
    let admission_log = root.path().join("load-admissions.log");
    let process_id_path = root.path().join("provider.pid");
    let provider_endpoint = endpoint("claude-local")?;
    let runtime = ExternalProviderRuntime::initialize(
        saturated_load_fixture(&admission_log, &process_id_path),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let backend = supervisor(
        &root,
        vec![(binding(provider_endpoint.clone(), "claude")?, runtime)],
        fixture_clock.clone(),
    )
    .await?;
    let requester = actor(provider_endpoint.clone(), "requester")?;
    let mut operation_ids = Vec::new();
    for index in 0..40 {
        let operation_id = OperationId::generate();
        operation(
            backend
                .load(ConversationLoadRequest {
                    operation_id: operation_id.clone(),
                    target: actor(provider_endpoint.clone(), &format!("held-load-{index}"))?,
                    generation: Some(generation()?),
                    working_directory: working_directory()?,
                    requested_by: (requester.clone()).into(),
                    approver: (requester.clone()).into(),
                    requested_policy: policy(),
                })
                .await,
        )?;
        operation_ids.push(operation_id);
    }
    wait_for_fixture_loads(&admission_log, 40).await;
    backend
        .shutdown()
        .await
        .map_err(|message| message.to_owned())?;
    for operation_id in operation_ids {
        let failure = wait(&backend, operation_id)
            .await
            .expect_err("shutdown-held load cannot succeed");
        ensure_eq!(failure.effect, ProviderOperationEffect::Unknown);
    }
    assert_process_reaped(&process_id_path)?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn load_and_multiple_endpoint_bindings_are_supported() -> TestResult {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::tempdir()?;
    let claude_endpoint = endpoint("claude-local")?;
    let cursor_endpoint = endpoint("cursor-local")?;
    let claude_runtime = ExternalProviderRuntime::initialize(
        load_fixture(),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let cursor_runtime = ExternalProviderRuntime::initialize(
        load_fixture(),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let backend = supervisor(
        &root,
        vec![
            (binding(claude_endpoint.clone(), "claude")?, claude_runtime),
            (binding(cursor_endpoint.clone(), "cursor")?, cursor_runtime),
        ],
        fixture_clock.clone(),
    )
    .await?;
    ensure!(backend.binding(&claude_endpoint).is_some());
    ensure!(backend.binding(&cursor_endpoint).is_some());

    let target = actor(cursor_endpoint.clone(), "restored-session")?;
    let requester = actor(cursor_endpoint, "requester")?;
    let operation_id = OperationId::generate();
    operation(
        backend
            .load(ConversationLoadRequest {
                operation_id: operation_id.clone(),
                target: target.clone(),
                generation: Some(generation()?),
                working_directory: working_directory()?,
                requested_by: (requester.clone()).into(),
                approver: (requester.clone()).into(),
                requested_policy: policy(),
            })
            .await,
    )?;
    let loaded = operation(wait(&backend, operation_id).await)?;
    ensure!(matches!(
        loaded.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Loaded { .. }
        }
    ));
    let mut stored =
        ProviderOperationStore::open(&root.path().join("provider-operations.sqlite")).await?;
    let session_record = stored
        .session_record(&target)
        .await?
        .ok_or("loaded session record missing")?;
    ensure_eq!(session_record.created_by, requester.clone().into());
    ensure_eq!(session_record.approver, requester.into());
    stored.close().await?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn resume_and_close_are_durable_operations_and_resume_requires_advertisement() -> TestResult {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::tempdir()?;
    let provider_endpoint = endpoint("cursor-local")?;
    let requester = actor(provider_endpoint.clone(), "requester")?;
    let target = actor(provider_endpoint.clone(), "restored-session")?;
    let unsupported = supervisor(
        &root,
        vec![(
            binding(provider_endpoint.clone(), "cursor")?,
            ExternalProviderRuntime::initialize(
                load_fixture(),
                std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
                fixture_clock.clone(),
            )
            .await?,
        )],
        fixture_clock.clone(),
    )
    .await?;
    let unsupported_result = unsupported
        .resume(ConversationResumeRequest {
            operation_id: OperationId::generate(),
            target: target.clone(),
            generation: Some(generation()?),
            working_directory: working_directory()?,
            requested_by: (requester.clone()).into(),
            approver: (requester.clone()).into(),
            requested_policy: policy(),
        })
        .await;
    ensure!(
        matches!(unsupported_result, Err(failure) if failure.kind == ConversationOperationFailureKind::UnsupportedCapability)
    );
    unsupported.shutdown().await?;

    let root = tempfile::tempdir()?;
    let backend = supervisor(
        &root,
        vec![(
            binding(provider_endpoint, "cursor")?,
            ExternalProviderRuntime::initialize(
                resume_close_fixture(),
                std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
                fixture_clock.clone(),
            )
            .await?,
        )],
        fixture_clock.clone(),
    )
    .await?;
    let resume_id = OperationId::generate();
    operation(
        backend
            .resume(ConversationResumeRequest {
                operation_id: resume_id.clone(),
                target: target.clone(),
                generation: Some(generation()?),
                working_directory: working_directory()?,
                requested_by: (requester.clone()).into(),
                approver: (requester.clone()).into(),
                requested_policy: policy(),
            })
            .await,
    )?;
    let resumed = operation(wait(&backend, resume_id).await)?;
    ensure!(matches!(
        resumed.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Resumed {
                history: collaboration_protocol::ProviderHistoryAvailability::HistoryUnavailable,
                ..
            }
        }
    ));
    let close_id = OperationId::generate();
    operation(
        backend
            .close(ConversationCloseRequest {
                operation_id: close_id.clone(),
                target: target.clone(),
                generation: Some(generation()?),
                requested_by: (requester.clone()).into(),
                approver: (requester).into(),
            })
            .await,
    )?;
    let closed = operation(wait(&backend, close_id).await)?;
    ensure!(
        matches!(closed.output, ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Closed { target: closed_target, router_closed: false }
    } if closed_target == target)
    );
    backend.shutdown().await?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn response_loss_is_unknown_and_reconciliation_never_replays() -> TestResult {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::tempdir()?;
    let endpoint = endpoint("claude-local")?;
    let runtime = ExternalProviderRuntime::initialize(
        launch("supervisor-integration-agent.ts", vec!["loss".to_owned()]),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let backend = supervisor(
        &root,
        vec![(binding(endpoint.clone(), "claude")?, runtime)],
        fixture_clock.clone(),
    )
    .await?;
    let requester = actor(endpoint.clone(), "requester")?;
    let operation_id = OperationId::generate();
    operation(
        backend
            .create(ConversationCreateRequest {
                work_roots: Vec::new(),
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..collaboration_protocol::ProviderRequestedSettings::default()
                }),
                operation_id: operation_id.clone(),
                endpoint,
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
    let failure = match wait(&backend, operation_id.clone()).await {
        Ok(result) => return Err(format!("lost response unexpectedly settled: {result:?}").into()),
        Err(failure) => failure,
    };
    ensure_eq!(failure.effect, ProviderOperationEffect::Unknown);
    let reconciled = operation(
        backend
            .reconcile(ConversationOperationReconcileRequest { operation_id })
            .await,
    )?;
    ensure_eq!(
        reconciled.reconciliation,
        ProviderReconciliationState::NotReconcilable
    );
    Ok(())
}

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
