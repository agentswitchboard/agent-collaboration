//! The executing Mac owns prompt deduplication. Only Codex needs a local operation writer here.
use crate::{
    CALL_BUDGET, ProviderSessionRegistration,
    remote_prompt_state::RetainedAnswer as Answer,
    remote_session_runtime::{NativeAnswer, RemoteSessionRuntime},
};
use central_link_protocol::session_remote_ops_rpc::{
    ExecutePromptSessionReply as Reply, PromptRemoteSessionRefusal as Refusal, PromptSession,
    RemoteOutputUnavailable, RemotePromptDelivery, RemotePromptOutcome, RemoteSessionStanding,
    ReportRemotePromptOutcome, ReportRemotePromptOutcomeReply, ReportRemotePromptOutcomeRpc,
};
use collaboration_protocol::{
    ConversationAdmissionState, ConversationOperationFailure,
    ConversationOperationSettlement as Settlement, ConversationOperationWaitOutput as Output,
    ConversationOutputUnavailableReason as Unavailable, ConversationPromptRequest, MessageContent,
    MessageDelivery, MessageText, OperationId, ProviderIdentity, ProviderOperationEffect as Effect,
    ProviderOperationKind, ProviderOperationStage, ProviderPromptStopReason,
    ProviderReconciliationState as Reconciliation, SessionRef,
};
use switchboard_message_system::{CentralWorkOutcome, RegisteredWorkLink};
use switchboard_session_store_contracts::{
    ProviderOperationAdmission, ProviderOperationAdmissionResult,
};

enum Execution {
    Native {
        target: SessionRef,
        text: MessageText,
        operation: OperationId,
    },
    Provider(Box<ConversationPromptRequest>),
}

impl RemoteSessionRuntime {
    pub(super) async fn admit_prompt(
        &self,
        registrar: &ProviderSessionRegistration,
        link: &RegisteredWorkLink,
        request: PromptSession,
    ) -> Result<Reply, Refusal> {
        let operation = OperationId::try_from(request.operation_id.as_str().to_owned())
            .map_err(|_| Refusal::InvalidPayload {})?;
        let mut prompts = self.prompts.lock().await;
        prompts.check_link(link);
        if let Some(reply) = prompts.repeat(&request, registrar.clock.monotonic_now())? {
            return Ok(reply);
        }
        let mut store = registrar.store.lock().await;
        if let Some(record) = store
            .inspect(&operation)
            .await
            .map_err(|_| Refusal::Unavailable {})?
        {
            if record.operation_kind != ProviderOperationKind::ConversationPrompt
                || record.target.as_ref().is_none_or(|target| {
                    String::from(target.session_id.clone()) != request.target_session_id.as_str()
                })
            {
                return Err(Refusal::OperationConflict {});
            }
            // No surviving caller proof means no authority to release a retained local answer.
            let outcome = if record.stage == ProviderOperationStage::Terminal
                && record.effect == Effect::Applied
            {
                RemotePromptOutcome::OutputUnavailable {
                    reason: RemoteOutputUnavailable::NotRetained,
                }
            } else {
                RemotePromptOutcome::OutcomeUnknown {}
            };
            return Ok(Reply::Settled { outcome });
        }
        match request.target_standing {
            RemoteSessionStanding::Active => {}
            RemoteSessionStanding::Ended => return Err(Refusal::SessionEnded {}),
            RemoteSessionStanding::Closed => return Err(Refusal::SessionClosed {}),
            RemoteSessionStanding::Detached => return Err(Refusal::NotManagedSession {}),
        }
        let target = store
            .session_target(&request.target_session_id)
            .await
            .map_err(|_| Refusal::Unavailable {})?
            .ok_or(Refusal::NotManagedSession {})?;
        let saved = store
            .session_record(&target)
            .await
            .map_err(|_| Refusal::Unavailable {})?
            .ok_or(Refusal::NotManagedSession {})?;
        drop(store);
        registrar
            .require_open_session(&target)
            .await
            .map_err(|error| match error {
                crate::SessionCloseReopenError::SessionClosed => Refusal::SessionClosed {},
                crate::SessionCloseReopenError::SessionEnded
                | crate::SessionCloseReopenError::SessionArchived => Refusal::SessionEnded {},
                _ => Refusal::Unavailable {},
            })?;
        let text = prompts.validated_text(&request)?;
        if registrar.registered_link().as_ref().ok() != Some(link) || self.shutdown.is_cancelled() {
            return Err(Refusal::Unavailable {});
        }
        let native = String::from(target.endpoint.endpoint_id.clone()) == "codex-local";
        let execution = if native {
            if request.delivery != RemotePromptDelivery::Auto
                || request
                    .effort
                    .as_deref()
                    .is_some_and(|s| s.is_empty() || s.chars().any(char::is_whitespace))
            {
                return Err(Refusal::InvalidSetting {});
            }
            let binding = self
                .harness
                .native_binding(&target)
                .ok_or(Refusal::Unavailable {})?;
            let now = registrar.now_ms();
            let admission = ProviderOperationAdmission {
                operation_id: operation.clone(),
                operation_kind: ProviderOperationKind::ConversationPrompt,
                binding,
                admitted_at_ms: now,
            };
            match registrar
                .store
                .lock()
                .await
                .admit_with_target(admission, Some(&target), Some(now), None, || {
                    !self.shutdown.is_cancelled()
                })
                .await
                .map_err(|_| Refusal::Unavailable {})?
            {
                Some(ProviderOperationAdmissionResult::Admitted(_)) => {}
                Some(ProviderOperationAdmissionResult::Existing(_)) => {
                    return Err(Refusal::OperationConflict {});
                }
                None => return Err(Refusal::Unavailable {}),
            }
            Execution::Native {
                target,
                text,
                operation,
            }
        } else {
            if request.effort.is_some() {
                return Err(Refusal::InvalidSetting {});
            }
            Execution::Provider(Box::new(ConversationPromptRequest {
                operation_id: operation,
                target,
                input_id: None,
                generation: None,
                requested_by: ProviderIdentity::try_human(format!(
                    "central-session:{}",
                    request.caller_central_session_id.as_str()
                ))
                .map_err(|_| Refusal::InvalidPayload {})?,
                approver: saved.approver,
                prompt: MessageContent::HumanUser { text },
                delivery: match request.delivery {
                    RemotePromptDelivery::Auto => MessageDelivery::Auto,
                    RemotePromptDelivery::Queue => MessageDelivery::Queue,
                    RemotePromptDelivery::Steer => MessageDelivery::Steer,
                },
            }))
        };
        prompts.start(&request, native);
        let operation_id = request.operation_id.clone();
        let runtime = self.clone();
        let registrar = registrar.clone();
        let enrollment = link.enrollment().clone();
        self.tasks.spawn(async move {
            let work = async {
                let answer = match execution {
                    Execution::Native {
                        target,
                        text,
                        operation,
                    } => {
                        runtime
                            .run_codex(&registrar, target, text, request.effort, operation)
                            .await
                    }
                    Execution::Provider(input) => {
                        runtime.run_provider(*input, &request.operation_id).await
                    }
                };
                let Some(outcome) = runtime
                    .prompts
                    .lock()
                    .await
                    .settle(&request.operation_id, answer)
                else {
                    return;
                };
                let complete = !matches!(
                    outcome,
                    RemotePromptOutcome::Completed {
                        next_offset: Some(_),
                        ..
                    }
                );
                let report = ReportRemotePromptOutcome {
                    operation_id: request.operation_id.clone(),
                    target_session_id: request.target_session_id,
                    caller_central_session_id: request.caller_central_session_id,
                    outcome,
                };
                for _ in 0..=3 {
                    let Ok(current) = registrar.registered_link() else {
                        break;
                    };
                    if current.enrollment() != &enrollment {
                        break;
                    }
                    match registrar
                        .calls
                        .call_on::<ReportRemotePromptOutcomeRpc>(
                            &current,
                            enrollment.organization_id.clone(),
                            report.clone(),
                            registrar.clock.monotonic_now().after(CALL_BUDGET),
                        )
                        .await
                    {
                        CentralWorkOutcome::Answered(
                            ReportRemotePromptOutcomeReply::Delivered {},
                        ) => {
                            if complete {
                                runtime
                                    .prompts
                                    .lock()
                                    .await
                                    .delivered(&request.operation_id);
                            }
                            break;
                        }
                        CentralWorkOutcome::AnswerLost(_) | CentralWorkOutcome::NotReached(_) => {
                            continue;
                        }
                        _ => break,
                    }
                }
            };
            tokio::select! {()=runtime.shutdown.cancelled()=>{},()=work=>{}}
        });
        Ok(Reply::Accepted { operation_id })
    }

    async fn run_codex(
        &self,
        registrar: &ProviderSessionRegistration,
        target: SessionRef,
        text: MessageText,
        effort: Option<String>,
        operation: OperationId,
    ) -> Answer {
        let result = self.harness.native_prompt(target, text, effort).await;
        let (answer, effect, stop) = match result {
            NativeAnswer::Completed(text) => (
                Answer::Completed {
                    stop_reason: "completed".into(),
                    text: text.map(String::from).unwrap_or_default(),
                },
                Effect::Applied,
                Some(ProviderPromptStopReason::EndTurn),
            ),
            NativeAnswer::LimitExceeded => (
                Answer::LimitExceeded,
                Effect::Applied,
                Some(ProviderPromptStopReason::EndTurn),
            ),
            NativeAnswer::Failed(message) => (Answer::Failed(message), Effect::Unknown, None),
            NativeAnswer::Unknown => (Answer::Unknown, Effect::Unknown, None),
        };
        let reconciliation = if effect == Effect::Applied {
            Reconciliation::Confirmed
        } else {
            Reconciliation::NotReconcilable
        };
        if registrar
            .store
            .lock()
            .await
            .record_terminal(&operation, effect, reconciliation, stop, registrar.now_ms())
            .await
            .is_err()
        {
            tracing::error!(?operation, "failed to persist native prompt settlement");
            return Answer::Unknown;
        }
        answer
    }

    async fn run_provider(
        &self,
        input: ConversationPromptRequest,
        id: &workspace_ids::SessionOperationId,
    ) -> Answer {
        if !self.harness.load(input.target.clone()).await {
            return Answer::Failed("Could not load the target session".into());
        }
        let operation = input.operation_id.clone();
        let target = input.target.clone();
        let requested = input.requested_by.clone();
        let approver = input.approver.clone();
        match self.harness.submit(input).await {
            Err(failure) => return provider_failure(failure),
            Ok(submission) if submission.admission == ConversationAdmissionState::Existing => {
                return Answer::Unknown;
            }
            Ok(_) => self.prompts.lock().await.dispatched(id),
        }
        match self.harness.wait(operation).await {
            Ok(Output::Available {
                settlement:
                    Settlement::PromptCompleted {
                        target: actual,
                        stop_reason,
                        response,
                    },
            }) if actual == target => {
                let stop_reason = match stop_reason {
                    ProviderPromptStopReason::EndTurn => "endTurn".into(),
                    ProviderPromptStopReason::MaxTokens => "maxTokens".into(),
                    ProviderPromptStopReason::MaxTurnRequests => "maxTurnRequests".into(),
                    ProviderPromptStopReason::Cancelled => "cancelled".into(),
                    ProviderPromptStopReason::Refusal => "refusal".into(),
                    ProviderPromptStopReason::Unknown(value) => value,
                };
                Answer::Completed {
                    stop_reason,
                    text: response.map(String::from).unwrap_or_default(),
                }
            }
            Ok(Output::Available {
                settlement:
                    Settlement::Steered {
                        target: actual,
                        turn_approver,
                    },
            }) if actual == target => {
                let actor = turn_approver.unwrap_or(approver);
                if actor == requested {
                    return Answer::Steered(None);
                }
                let name = match actor {
                    ProviderIdentity::Human { human_id } => human_id.as_str().to_owned(),
                    ProviderIdentity::Session(session) => match serde_json::to_string(&session) {
                        Ok(value) => value,
                        Err(_) => return Answer::Unknown,
                    },
                };
                Answer::Steered(Some(name))
            }
            Ok(Output::OutputUnavailable { reason }) => match reason {
                Unavailable::OutputLimitExceeded => Answer::LimitExceeded,
                Unavailable::HostRestarted => {
                    Answer::Unavailable(RemoteOutputUnavailable::HostRestarted)
                }
                Unavailable::NotRetained => {
                    Answer::Unavailable(RemoteOutputUnavailable::NotRetained)
                }
                Unavailable::OutputInvalid => Answer::Failed("Invalid provider output".into()),
            },
            Err(error) => provider_failure(error),
            _ => Answer::Unknown,
        }
    }
}

fn provider_failure(failure: ConversationOperationFailure) -> Answer {
    let message = String::from(failure.message);
    if message.starts_with("provider prompt output exceeded the retained output limit") {
        Answer::LimitExceeded
    } else {
        Answer::Failed(message)
    }
}
