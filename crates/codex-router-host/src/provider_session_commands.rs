use super::{
    CommandFailure, CommandFuture, ConversationCloseRequest, ConversationCreateRequest,
    ConversationLoadRequest, ConversationOperationSettlement, ConversationResumeRequest,
    CreateSessionCommand, HostSessionCommandPort, InputAcceptance, InputId, OperationId,
    PromptSessionCommand, ProviderCancelActiveTurnError, ProviderConversationBackend,
    ProviderQueueCancellationError, ProviderRequestedSettings, ProviderSettingName,
    ProviderSettingsSetRequest, QueueInputCommand, QueuedSessionInput, STORE_WAIT,
    SavedSessionCommand, SessionCommandPort, SessionSteerIntent, SessionSteerOutcome,
    SessionTargetCommand, SessionTurnHandle, SetSessionSettingCommand, SteerSessionCommand,
    board_session, default_policy, map_admission_failure, map_operation_failure,
    map_prompt_failure, map_steer_failure, pre_admission_store_elapsed, protocol_endpoint,
    protocol_session, provider_actor, queued_input, queued_input_outcome, steer_target_failure,
    wait_for_settlement, wait_for_turn_start, working_directory,
};
impl SessionCommandPort for HostSessionCommandPort {
    fn create(
        &self,
        command: CreateSessionCommand,
    ) -> CommandFuture<'_, message_board::SessionRef> {
        Box::pin(async move {
            let operation_id = OperationId::generate();
            let request = ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                operation_id: operation_id.clone(),
                endpoint: protocol_endpoint(&command.endpoint)?,
                generation: None,
                working_directory: working_directory(&command.working_directory)?,
                created_by: provider_actor(&command.actor)?,
                approver: provider_actor(&command.actor)?,
                requested_policy: default_policy(),
                settings: Some(ProviderRequestedSettings {
                    mode: command.settings.mode,
                    model: command.settings.model,
                    effort: command.settings.effort,
                    // These doors carry no fast, so the default (off) applies.
                    fast: None,
                }),

                target_machine_id: None,
                full_access_approval_id: None,
            };
            #[cfg(all(debug_assertions, feature = "test-support"))]
            let operation_id = if let Some(launch) = &self.fixture_launch {
                let admitted = launch(request)?;
                let bound = admitted.operation_id().clone();
                self.supervisor.submit_face_start(admitted).await?;
                bound
            } else {
                self.supervisor
                    .create(request)
                    .await
                    .map_err(map_operation_failure)?;
                operation_id
            };
            #[cfg(not(all(debug_assertions, feature = "test-support")))]
            self.supervisor
                .create(request)
                .await
                .map_err(map_operation_failure)?;
            let settlement = wait_for_settlement(self.supervisor.as_ref(), operation_id).await?;
            match settlement {
                ConversationOperationSettlement::Created { target, .. } => {
                    let session = board_session(target)?;
                    self.wait_for_activation(session.clone(), None).await?;
                    Ok(session)
                }
                ConversationOperationSettlement::CreatedWithoutSettings {
                    target,
                    applied,
                    failed,
                    not_applied,
                } => Err(CommandFailure::CreatedWithoutSettings {
                    target: Box::new(target),
                    applied,
                    failed,
                    not_applied,
                }),
                _ => Err(CommandFailure::ProviderFailure),
            }
        })
    }

    fn load_session(&self, command: SessionTargetCommand) -> CommandFuture<'_, ()> {
        Box::pin(async move {
            let target = protocol_session(&command.target)?;
            let operation_id = OperationId::generate();
            let (stored, previous_epoch) = self
                .read_restore_baseline(&operation_id, &target, &command.target)
                .await?;
            self.supervisor
                .load(ConversationLoadRequest {
                    operation_id: operation_id.clone(),
                    target,
                    generation: None,
                    working_directory: stored.working_directory,
                    requested_by: provider_actor(&command.actor)?,
                    approver: stored.approver,
                    requested_policy: stored.requested_policy,
                })
                .await
                .map_err(map_operation_failure)?;
            match self.wait_for_restore_settlement(operation_id).await? {
                ConversationOperationSettlement::Loaded { .. } => {
                    self.wait_for_activation(command.target, Some(previous_epoch))
                        .await
                }
                _ => Err(CommandFailure::ProviderFailure),
            }
        })
    }

    fn resume_session(&self, command: SessionTargetCommand) -> CommandFuture<'_, ()> {
        Box::pin(async move {
            let target = protocol_session(&command.target)?;
            let operation_id = OperationId::generate();
            let (stored, previous_epoch) = self
                .read_restore_baseline(&operation_id, &target, &command.target)
                .await?;
            self.supervisor
                .resume(ConversationResumeRequest {
                    operation_id: operation_id.clone(),
                    target,
                    generation: None,
                    working_directory: stored.working_directory,
                    requested_by: provider_actor(&command.actor)?,
                    approver: stored.approver,
                    requested_policy: stored.requested_policy,
                })
                .await
                .map_err(map_operation_failure)?;
            match self.wait_for_restore_settlement(operation_id).await? {
                ConversationOperationSettlement::Resumed { .. } => {
                    self.wait_for_activation(command.target, Some(previous_epoch))
                        .await
                }
                _ => Err(CommandFailure::ProviderFailure),
            }
        })
    }

    fn prompt(&self, command: PromptSessionCommand) -> CommandFuture<'_, SessionTurnHandle> {
        Box::pin(async move {
            let target = self
                .work_target(&command.target, SavedSessionCommand::Prompt)
                .await?;
            let attachment = self
                .hub
                .attach(command.target.clone())
                .await
                .map_err(|_| CommandFailure::SessionNotFound)?;
            let actor = provider_actor(&command.actor)?;
            let input_id = command.input_id;
            let _submitted = self
                .delivery
                .prompt_contents(target, actor, input_id.clone(), command.submission)
                .await
                .map_err(map_prompt_failure)?;
            let turn_id = wait_for_turn_start(
                self.clock.as_ref(),
                self.hub.as_ref(),
                command.target,
                attachment,
                input_id,
            )
            .await?;
            Ok(SessionTurnHandle { turn_id })
        })
    }

    fn compact(&self, command: SessionTargetCommand) -> CommandFuture<'_, SessionTurnHandle> {
        Box::pin(async move {
            let target = self
                .work_target(&command.target, SavedSessionCommand::Compact)
                .await?;
            let attachment = self
                .hub
                .attach(command.target.clone())
                .await
                .map_err(|_| CommandFailure::SessionNotFound)?;
            let input_id = session_event_model::InputId::generate();
            self.delivery
                .compact(target, provider_actor(&command.actor)?, input_id.clone())
                .await
                .map_err(map_prompt_failure)?;
            let turn_id = wait_for_turn_start(
                self.clock.as_ref(),
                self.hub.as_ref(),
                command.target,
                attachment,
                input_id,
            )
            .await?;
            Ok(SessionTurnHandle { turn_id })
        })
    }

    fn steer(&self, command: SteerSessionCommand) -> CommandFuture<'_, SessionSteerOutcome> {
        Box::pin(async move {
            let target = self
                .work_target(&command.target, SavedSessionCommand::Steer)
                .await?;
            let attachment = self
                .hub
                .attach(command.target.clone())
                .await
                .map_err(|_| CommandFailure::SessionNotFound)?;
            // The agent works by itself. Its turn takes no steer, so the message goes as a prompt.
            if command.intent == SessionSteerIntent::Auto
                && self.is_own_turn(&target, &command.expected_turn_id)
            {
                return Ok(SessionSteerOutcome::PromptRequired);
            }
            let placement = self.sample_steer_target(&command, &target, &attachment)?;
            let actor = provider_actor(&command.actor)?;
            let operation = OperationId::generate();
            #[cfg(test)]
            if let Some(release) = crate::provider_test_support::fixture_runtime_for(
                &self.supervisor,
                &target.endpoint,
            )
            .and_then(|runtime| {
                runtime
                    .preparation_fixture
                    .hold_exact_steer_admission(operation.clone(), placement)
            }) {
                let _test_released = release.await;
            }
            let outcome = self
                .delivery
                .place_steer(
                    target.clone(),
                    actor,
                    command.input_id.clone(),
                    operation,
                    placement,
                    command.submission,
                )
                .await
                .map_err(map_steer_failure)?;
            match outcome {
                InputAcceptance::Steered { .. } => Ok(SessionSteerOutcome::Injected {
                    turn_id: command.expected_turn_id,
                }),
                InputAcceptance::Started | InputAcceptance::ProviderStarted => {
                    let turn_id = wait_for_turn_start(
                        self.clock.as_ref(),
                        self.hub.as_ref(),
                        command.target,
                        attachment,
                        command.input_id,
                    )
                    .await?;
                    Ok(SessionSteerOutcome::StartedNewTurn { turn_id })
                }
                InputAcceptance::Queued => {
                    let registry = self.supervisor.queued_operation_registry();
                    match queued_input_outcome(
                        self.hub.as_ref(),
                        registry,
                        command.target,
                        &target,
                        attachment,
                        command.input_id,
                    )
                    .await?
                    {
                        collaboration_contracts::QueuedInputOutcome::Started { turn_id } => {
                            Ok(SessionSteerOutcome::StartedNewTurn { turn_id })
                        }
                        collaboration_contracts::QueuedInputOutcome::NotSent { reason } => {
                            Ok(SessionSteerOutcome::Failed {
                                reason: format!("not sent: {reason}"),
                            })
                        }
                    }
                }
                InputAcceptance::Unsent {
                    reason: Some(provider_session_machines::session_owner::RevokeReason::TurnEnded),
                } => {
                    if command.intent == SessionSteerIntent::Auto {
                        return Err(CommandFailure::Busy);
                    }
                    let actual = self.supervisor.owner_session_snapshot(&target).and_then(|snapshot| {
                        match snapshot.turn {
                            provider_session_machines::session_turn_machine::SessionTurn::Running { turn } => Some(turn.0.to_string()),
                            _ => None,
                        }
                    });
                    Err(actual.as_deref().map_or(CommandFailure::Busy, |actual| {
                        steer_target_failure(
                            command.intent,
                            &command.expected_turn_id,
                            Some(actual),
                        )
                    }))
                }
                InputAcceptance::Unsent {
                    reason:
                        Some(provider_session_machines::session_owner::RevokeReason::NoActiveTurn),
                } => Ok(SessionSteerOutcome::PromptRequired),
                InputAcceptance::Unsent {
                    reason: Some(provider_session_machines::session_owner::RevokeReason::NamedSteerTurnChanged { actual }),
                } => Err(CommandFailure::TurnMismatch { expected: command.expected_turn_id, actual: actual.0.to_string() }),
                InputAcceptance::Unsent { reason } => Ok(SessionSteerOutcome::Failed {
                    reason: reason
                        .map_or_else(
                            || "provider steering failed".into(),
                            provider_session_machines::session_owner::RevokeReason::display_detail,
                        )
                        .into_owned(),
                }),
                InputAcceptance::QueuePlanChanged | InputAcceptance::Unknown => {
                    Err(CommandFailure::ProviderFailure)
                }
            }
        })
    }

    fn queue_add(&self, command: QueueInputCommand) -> CommandFuture<'_, QueuedSessionInput> {
        Box::pin(async move {
            let queued = self
                .delivery
                .queue_contents(
                    self.work_target(&command.target, SavedSessionCommand::Queue)
                        .await?,
                    provider_actor(&command.actor)?,
                    command.submission,
                )
                .await
                .map_err(map_admission_failure)?;
            Ok(queued_input(queued))
        })
    }

    fn queue_outcome(
        &self,
        target: message_board::SessionRef,
        input_id: session_event_model::InputId,
    ) -> CommandFuture<'_, collaboration_contracts::QueuedInputOutcome> {
        Box::pin(async move {
            let attachment = self
                .hub
                .attach(target.clone())
                .await
                .map_err(|_| CommandFailure::SessionNotFound)?;
            let protocol_target = protocol_session(&target)?;
            let registry = self.supervisor.queued_operation_registry();
            queued_input_outcome(
                self.hub.as_ref(),
                registry,
                target,
                &protocol_target,
                attachment,
                input_id,
            )
            .await
        })
    }

    fn queue_list(
        &self,
        command: SessionTargetCommand,
    ) -> CommandFuture<'_, Vec<QueuedSessionInput>> {
        Box::pin(async move {
            let target = protocol_session(&command.target)?;
            Ok(self
                .delivery
                .queue_list(&target)
                .into_iter()
                .map(queued_input)
                .collect())
        })
    }

    fn queue_cancel(
        &self,
        command: SessionTargetCommand,
        input_id: String,
    ) -> CommandFuture<'_, ()> {
        Box::pin(async move {
            let target = self
                .work_target(&command.target, SavedSessionCommand::Queue)
                .await?;
            let input_id = InputId::new(input_id).map_err(|_| CommandFailure::SessionNotFound)?;
            self.delivery
                .queue_cancel(&target, &input_id)
                .await
                .map_err(|error| match error {
                    ProviderQueueCancellationError::NotQueued => CommandFailure::SessionNotFound,
                })
        })
    }

    fn cancel(
        &self,
        command: collaboration_contracts::CancelSessionCommand,
    ) -> CommandFuture<'_, ()> {
        Box::pin(async move {
            let target = self
                .work_target(&command.target, SavedSessionCommand::Interrupt)
                .await?;
            self.delivery
                .cancel_active_turn(target, provider_actor(&command.actor)?, command.turn)
                .await
                .map_err(|error| match error {
                    ProviderCancelActiveTurnError::SessionNotFound => {
                        CommandFailure::SessionNotFound
                    }
                    ProviderCancelActiveTurnError::NoActiveTurn => CommandFailure::NoActiveTurn,
                    ProviderCancelActiveTurnError::TurnMismatch { expected, actual } => {
                        CommandFailure::TurnMismatch { expected, actual }
                    }
                    ProviderCancelActiveTurnError::Unavailable => CommandFailure::ProviderFailure,
                    ProviderCancelActiveTurnError::Operation(failure) => {
                        map_operation_failure(*failure)
                    }
                })?;
            Ok(())
        })
    }

    fn close(&self, command: SessionTargetCommand) -> CommandFuture<'_, ()> {
        Box::pin(async move {
            let target = protocol_session(&command.target)?;
            let operation_id = OperationId::generate();
            let stored = router_clock::timeout(
                self.clock.as_ref(),
                STORE_WAIT,
                self.stored_session(&target),
            )
            .await
            .unwrap_or_else(|_| Err(pre_admission_store_elapsed(&operation_id, &target)))?;
            self.supervisor
                .close(ConversationCloseRequest {
                    operation_id: operation_id.clone(),
                    target,
                    generation: None,
                    requested_by: provider_actor(&command.actor)?,
                    approver: stored.approver,
                })
                .await
                .map_err(map_operation_failure)?;
            match wait_for_settlement(self.supervisor.as_ref(), operation_id).await? {
                ConversationOperationSettlement::Closed { .. } => Ok(()),
                _ => Err(CommandFailure::ProviderFailure),
            }
        })
    }

    fn set_setting(&self, command: SetSessionSettingCommand) -> CommandFuture<'_, ()> {
        Box::pin(async move {
            let setting = match command.setting_id.as_str() {
                "mode" => ProviderSettingName::Mode,
                "model" => ProviderSettingName::Model,
                "effort" => ProviderSettingName::Effort,
                "fast" => ProviderSettingName::Fast,
                _ => {
                    return Err(CommandFailure::InvalidSetting {
                        advertised: vec![
                            "mode".into(),
                            "model".into(),
                            "effort".into(),
                            "fast".into(),
                        ],
                    });
                }
            };
            self.supervisor
                .apply_setting_command(
                    ProviderSettingsSetRequest {
                        target: protocol_session(&command.target)?,
                        actor: provider_actor(&command.actor)?,
                        setting,
                        value: command.value,
                        full_access_approval_id: None,
                    },
                    command.intent,
                    command.expected_model,
                )
                .await?;
            Ok(())
        })
    }
}
