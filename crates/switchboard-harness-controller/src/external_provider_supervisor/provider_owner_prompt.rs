//! Submit CLI and MCP input to the owner after Host operation reservation.

use super::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement, ExternalProviderSupervisor,
    OperationFailureCause, OperationId, PreparedOperation, ProviderConversationFuture,
    ProviderOperationCompletion, ProviderOperationEffect, ProviderOperationKind, SessionRef,
    admitted_submission, existing_submission, failure, optional_message_text,
    provider_admission_policy::{AdmissionClass, AdmissionMode},
    provider_owner_operations::owner_failure,
    provider_prompt_contents::{PromptBusyPolicy, ProviderPromptContentsRequest},
    runtime_failure,
};
use crate::session_store_lane::STORE_WAIT;
use collaboration_protocol::{
    ConversationOperationQueueState, MessageDelivery, NonEmptyText, ProviderOperationStage,
    ProviderPromptStopReason,
};
use provider_session_machines::harness_lifecycle::TransportRun;
use provider_session_machines::{
    session_lifecycle_answers::state_answer,
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{OwnerInput, PromptAdmission, RemoteEffect, RevokeReason, SessionOwnerReply},
    session_refusal_answers::settings_hold_answer,
    session_setting_machine::UnresolvedCause,
    session_turn_machine::{SessionTurn, TurnId},
};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub enum SessionQueuePlan {
    OnRun(TransportRun),
    Restore {
        run: TransportRun,
        attempt: provider_session_machines::session_lifecycle_machine::LoadAttempt,
    },
}

impl SessionQueuePlan {
    test_visible! {
        pub(crate) fn run(self) -> TransportRun {
            match self {
                Self::OnRun(run) | Self::Restore { run, .. } => run,
            }
        }
    }
}

pub(crate) use provider_session_machines::WarmRun;

/// An owner prompt's admission answer, with what the session owner said of its input.
pub struct OwnerPromptPlacement {
    pub submission: super::ConversationOperationSubmission,
    /// `None` when the operation was already on record and nothing new reached the owner.
    pub acceptance: Option<crate::session_owner_calls::InputAcceptance>,
}

impl ExternalProviderSupervisor {
    pub(crate) fn owner_prompt(
        &self,
        request: ProviderPromptContentsRequest,
    ) -> ProviderConversationFuture<'static, super::ConversationOperationSubmission> {
        let operation = request.operation_id.clone();
        let failure_target = Some(request.target.clone());
        self.retain_operation(operation, failure_target, self.submit_owner_prompt(request))
    }

    test_visible! {
        pub(crate) fn submit_owner_prompt(
            &self,
            request: ProviderPromptContentsRequest,
        ) -> ProviderConversationFuture<'static, super::ConversationOperationSubmission> {
            let backend = self.clone();
            Box::pin(async move {
                backend
                    .place_owner_prompt(request, None)
                    .await
                    .map(|placement| placement.submission)
            })
        }
    }

    /// The command owner's prompt or steer (`session-stream/DEL-15`): the same admission,
    /// content preparation and settlement as every API prompt, on the turn the command owner
    /// named, answering what the session owner said of the input.
    pub fn owner_prompt_on_turn(
        &self,
        request: ProviderPromptContentsRequest,
        turn: TurnId,
    ) -> ProviderConversationFuture<'static, OwnerPromptPlacement> {
        let operation = request.operation_id.clone();
        let target = Some(request.target.clone());
        let backend = self.clone();
        self.retain_operation(operation, target, async move {
            backend.place_owner_prompt(request, Some(turn)).await
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    async fn place_owner_prompt(
        &self,
        request: ProviderPromptContentsRequest,
        named_turn: Option<TurnId>,
    ) -> Result<OwnerPromptPlacement, ConversationOperationFailure> {
        let backend = self;
        {
            let target = request.target.clone();
            if let Some(submission) = backend
                .replay_before_dispatch(
                    backend.admission_deadline(),
                    &request.operation_id,
                    ProviderOperationKind::ConversationPrompt,
                    &target,
                )
                .await?
            {
                return Ok(OwnerPromptPlacement {
                    submission,
                    acceptance: None,
                });
            }
            if named_turn.is_none() {
                backend.refuse_steer_without_run(&request).await?;
                if let Some(loader) = backend.loader_before_prompt(&request) {
                    return backend.place_prompt_after_load(request, loader).await;
                }
            }
            let lease = backend.fence_prompt(&target, &request.operation_id).await?;
            let deadline = backend.admission_deadline();
            let (binding, runtime) = backend.runtime_binding(
                &target.endpoint,
                &request.operation_id,
                Some(target.clone()),
            )?;
            let snapshot = backend.owner_session_snapshot(&target);
            let class = match request.busy {
                PromptBusyPolicy::RefuseBusy => snapshot
                    .as_ref()
                    .and_then(|owner| {
                        let SessionTurn::Running { turn } = owner.turn else {
                            return None;
                        };
                        owner
                            .foreground
                            .as_ref()
                            .or(owner.provider_started_turn.as_ref())
                            .filter(|input| input.turn == turn)
                            .map(|input| AdmissionClass::RefuseWhileRunning {
                                foreground: input.operation,
                            })
                    })
                    .unwrap_or(AdmissionClass::Independent),
                PromptBusyPolicy::Send(_) => AdmissionClass::OwnerPlaced,
            };
            let prepared = backend
                .admit_operation(
                    deadline,
                    request.operation_id.clone(),
                    ProviderOperationKind::ConversationPrompt,
                    binding.clone(),
                    Some(&target),
                    AdmissionMode::deferred(class),
                )
                .await?;
            #[cfg(any(test, feature = "test-support"))]
            if let AdmissionClass::RefuseWhileRunning { foreground } = class {
                backend
                    .inner
                    .uncertainty
                    .slot(&target.endpoint)
                    .fixture
                    .waiting(
                    &target,
                    crate::binding_store_fixture::BindingFixtureWait::RefuseWhileRunningAdmission(
                        foreground,
                    ),
                );
            }
            match prepared {
                PreparedOperation::Existing(operation) => Ok(OwnerPromptPlacement {
                    submission: existing_submission(operation),
                    acceptance: None,
                }),
                PreparedOperation::Admitted { mut snapshot, live } => {
                    *live
                        .lease
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = lease;
                    let operation = request.operation_id.clone();
                    let input = request.input_id.clone();
                    match backend
                        .start_admitted_prompt(request, &binding, &runtime, named_turn, None)
                        .await
                    {
                        Ok(receipt) => {
                            use crate::session_owner_calls::InputAcceptance;
                            let acceptance =
                                receipt.accepted.await.unwrap_or(InputAcceptance::Unknown);
                            match acceptance {
                                InputAcceptance::Started
                                | InputAcceptance::ProviderStarted
                                | InputAcceptance::Steered { .. } => {
                                    snapshot.stage = ProviderOperationStage::MayHaveDispatched;
                                    snapshot.effect = ProviderOperationEffect::Unknown;
                                }
                                InputAcceptance::Queued => {
                                    snapshot.queue_state =
                                        Some(ConversationOperationQueueState::RouterQueued);
                                    snapshot.input_id = Some(input);
                                }
                                InputAcceptance::Unsent { .. }
                                | InputAcceptance::Unknown
                                | InputAcceptance::QueuePlanChanged => {}
                            }
                            let owner_backend = backend.clone();
                            backend.spawn_operation(operation.clone(), live, async move {
                                owner_backend
                                    .started_prompt_end(
                                        &runtime,
                                        receipt.terminal,
                                        operation,
                                        target,
                                    )
                                    .await
                            });
                            Ok(OwnerPromptPlacement {
                                submission: admitted_submission(snapshot),
                                acceptance: Some(acceptance),
                            })
                        }
                        Err(failure) => {
                            let clock = backend.inner.clock.as_ref();
                            let deadline = clock.monotonic_now().after(STORE_WAIT);
                            backend.spawn_operation(
                                operation,
                                Arc::clone(&live),
                                std::future::ready(
                                    ProviderOperationCompletion::PromptStartFailed {
                                        failure: failure.clone(),
                                        deadline,
                                    },
                                ),
                            );
                            Err(prompt_failure_answer(clock, deadline, &live, failure).await)
                        }
                    }
                }
            }
        }
    }

    /// Waits for the end of a prompt that the owner took.
    pub(super) async fn started_prompt_end(
        &self,
        runtime: &super::RuntimeBinding,
        terminal: tokio::sync::oneshot::Receiver<crate::session_owner_calls::OwnedSettlement>,
        operation: OperationId,
        target: SessionRef,
    ) -> ProviderOperationCompletion {
        let settled = terminal.await;
        #[cfg(any(test, feature = "test-support"))]
        if settled.as_ref().is_ok_and(|settled| {
            matches!(
                settled.reply,
                SessionOwnerReply::InputFinished {
                    remote: RemoteEffect::Applied,
                    ..
                } | SessionOwnerReply::SteerStarted { .. }
            )
        }) {
            wait_at_steer_fixture(&self.inner.steer_reply_test_pause).await;
        }
        match settled {
            Ok(settled) => retained_profile_prompt(runtime, operation, target, settled),
            Err(_) => ProviderOperationCompletion::Failure(owner_failure(
                operation,
                target,
                crate::session_owner_door::OwnerDoorError::OwnerStopped,
            )),
        }
    }

    /// Starts an admitted prompt on the owner. `named_turn`, when given, is the turn the
    /// command owner minted for a start or named for a steer; the owner refuses a named steer
    /// whose turn is no longer the running one. `waiting` is the prompt while the owner does not
    /// have it; until the owner is asked, a cancel or a close can still end it.
    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    pub(super) async fn start_admitted_prompt(
        &self,
        request: ProviderPromptContentsRequest,
        binding: &collaboration_protocol::ProviderBindingIdentity,
        runtime: &super::RuntimeBinding,
        named_turn: Option<TurnId>,
        waiting: Option<&super::prompts_before_load::WaitingPrompt>,
    ) -> Result<crate::session_owner_door::OwnerDeliveryHandle, ConversationOperationFailure> {
        use provider_session_machines::session_owner::SessionOwnerCommand;
        let target = request.target;
        let operation = request.operation_id;
        #[cfg(any(test, feature = "test-support"))]
        self.pause_before_owner_prompt_for_test(&operation).await;
        let observed = self.observed_capabilities(&target);
        let content = runtime
            .connection
            .prepare_prompt(request.input, observed)
            .await
            .map_err(|error| {
                runtime_failure(
                    operation.clone(),
                    Some(target.clone()),
                    OperationFailureCause::PromptRefused(error),
                )
            })?;
        let owner = self
            .session_owner_for(&target)
            .map_err(|error| owner_failure(operation.clone(), target.clone(), error))?;
        let snapshot = owner.snapshots().borrow().clone();
        let generation = match snapshot.lifecycle {
            SessionLifecycle::Live { generation } => generation,
            SessionLifecycle::Loading { generation, .. }
                if !matches!(request.busy, PromptBusyPolicy::RefuseBusy) =>
            {
                generation
            }
            _ => {
                return Err(failure(
                    ConversationOperationFailureKind::Unavailable,
                    ConversationOperationFailureStage::Admission,
                    ProviderOperationEffect::None,
                    &state_answer(&snapshot.lifecycle),
                    operation,
                    Some(target),
                ));
            }
        };
        // Recheck the mirror only for a run that can take input. An unloaded
        // owner can already refuse without waiting for the terminal writer.
        self.require_registered_target(
            self.admission_deadline(),
            &operation,
            &target,
            ProviderOperationKind::ConversationPrompt,
        )
        .await?;
        let id = Uuid::parse_str(operation.as_str()).map_err(|_| {
            failure(
                ConversationOperationFailureKind::InvalidRequest,
                ConversationOperationFailureStage::Admission,
                ProviderOperationEffect::None,
                "invalid operation identity",
                operation.clone(),
                Some(target.clone()),
            )
        })?;
        let supports_steer = snapshot
            .projection
            .capabilities
            .as_ref()
            .is_some_and(|report| report.steer);
        let turn = match (named_turn, request.busy, snapshot.turn) {
            (Some(named), _, _) => named,
            (
                None,
                PromptBusyPolicy::Send(MessageDelivery::Steer),
                SessionTurn::Running { turn },
            ) => turn,
            _ => TurnId(Uuid::now_v7()),
        };
        let input = OwnerInput {
            generation,
            operation: id,
            input: request.input_id,
            turn,
        };
        let command = match request.busy {
            PromptBusyPolicy::RefuseBusy => SessionOwnerCommand::Prompt {
                input: input.clone(),
                admission: PromptAdmission::Direct,
            },
            PromptBusyPolicy::Send(MessageDelivery::Auto) => SessionOwnerCommand::Prompt {
                input: input.clone(),
                admission: PromptAdmission::Auto {
                    steering_supported: supports_steer,
                },
            },
            PromptBusyPolicy::Send(MessageDelivery::Queue) => SessionOwnerCommand::Prompt {
                input: input.clone(),
                admission: PromptAdmission::Queue,
            },
            PromptBusyPolicy::Send(MessageDelivery::Steer) => SessionOwnerCommand::Steer {
                input: input.clone(),
                supported: supports_steer,
                origin: provider_session_machines::session_owner::SteerOrigin::Named,
            },
        };
        let handover = match waiting.map(|prompt| prompt.hand_over()) {
            None => None,
            Some(Some(handover)) => Some(handover),
            Some(None) => {
                return Err(failure(
                    ConversationOperationFailureKind::Unavailable,
                    ConversationOperationFailureStage::Dispatch,
                    ProviderOperationEffect::None,
                    RevokeReason::Cancelled.human_phrase(),
                    operation,
                    Some(target),
                ));
            }
        };
        owner.remember_approval(
            input.input.clone(),
            crate::ExternalProviderApprovalContext {
                owner_scope: None,
                requester: request.requested_by,
                approver: request.approver,
                target: target.clone(),
                operation_id: operation.clone(),
                binding_generation: binding.generation.clone(),
                binding_retirement: runtime.retirement.clone(),
            },
        );
        #[cfg(any(test, feature = "test-support"))]
        if matches!(
            request.busy,
            PromptBusyPolicy::Send(MessageDelivery::Auto | MessageDelivery::Steer)
        ) && matches!(snapshot.turn, SessionTurn::Running { .. })
        {
            wait_at_steer_fixture(&self.inner.steer_injection_test_pause).await;
        }
        let delivery = owner.start_delivery(input, content, command).await;
        if let (Some(handover), Ok(_)) = (handover, &delivery) {
            handover.owner_took();
        }
        delivery.map_err(|error| {
            let refusal = owner_failure(operation.clone(), target.clone(), error);
            if matches!(request.busy, PromptBusyPolicy::Send(MessageDelivery::Steer))
                && refusal.kind == ConversationOperationFailureKind::CannotSteer
            {
                explicit_steer_refusal(
                    refusal,
                    ConversationOperationFailureKind::UnsupportedCapability,
                )
            } else {
                refusal
            }
        })
    }
}

pub(crate) async fn prompt_failure_answer(
    clock: &dyn router_clock::RuntimeClock,
    deadline: router_clock::ClockInstant,
    live: &super::LiveOperation,
    failure: ConversationOperationFailure,
) -> ConversationOperationFailure {
    let _publication = router_clock::timeout_at(clock, deadline, live.wait_for_result()).await;
    failure
}

pub(crate) fn explicit_steer_refusal(
    mut refusal: super::ConversationOperationFailure,
    kind: ConversationOperationFailureKind,
) -> super::ConversationOperationFailure {
    refusal.message = NonEmptyText::try_from(format!(
        "this harness can't take a steer mid-turn; {}",
        String::from(refusal.message.clone()),
    ))
    .unwrap_or(refusal.message);
    refusal.kind = kind;
    refusal
}

#[cfg(any(test, feature = "test-support"))]
#[expect(
    clippy::expect_used,
    reason = "A broken test fixture must fail the calling test"
)]
async fn wait_at_steer_fixture(pause: &std::sync::Mutex<Option<super::AdmissionTestPause>>) {
    let pause = pause.lock().expect("steer fixture lock").take();
    if let Some(pause) = pause {
        let _entered = pause.entered.send(());
        let _released = pause.release.await;
    }
}

pub(crate) fn retained_profile_prompt(
    runtime: &super::RuntimeBinding,
    operation: OperationId,
    target: SessionRef,
    settled: crate::session_owner_calls::OwnedSettlement,
) -> ProviderOperationCompletion {
    let detail = match &settled.reply {
        SessionOwnerReply::PromptFailed { failure, .. } => runtime
            .profile
            .as_ref()
            .and_then(|profile| profile.take_detail(failure.correlation_id)),
        _ => None,
    };
    let mut completion = retained_prompt(runtime.connection.as_ref(), operation, target, settled);
    if let (
        Some(message),
        ProviderOperationCompletion::Owned {
            result: Err(failure),
            ..
        },
    ) = (detail, &mut completion)
        && let Ok(message) = NonEmptyText::try_from(message)
    {
        failure.message = message;
    }
    completion
}

pub fn retained_prompt(
    connection: &dyn super::HarnessConnection,
    operation: OperationId,
    target: SessionRef,
    settled: crate::session_owner_calls::OwnedSettlement,
) -> ProviderOperationCompletion {
    let refusal = connection.take_permission_refusal(&operation);
    let result = match settled.reply {
        _ if let Some(cause) = reported_prompt_failure(&settled.reply) => {
            Err(runtime_failure(operation, Some(target.clone()), cause))
        }
        SessionOwnerReply::PromptCompleted { .. } if let Some(refusal) = refusal => Err(
            permission_rejected_failure(&refusal, operation, target.clone()),
        ),
        SessionOwnerReply::PromptCompleted { completion, .. } => {
            match optional_message_text(completion.response) {
                Ok(response) => Ok(ConversationOperationSettlement::PromptCompleted {
                    target: target.clone(),
                    stop_reason: crate::session_owner_storage::stop_reason(&completion.stop_reason),
                    response,
                }),
                Err(()) => Err(failure(
                    ConversationOperationFailureKind::ProtocolViolation,
                    ConversationOperationFailureStage::Settlement,
                    ProviderOperationEffect::Applied,
                    "provider returned invalid prompt output",
                    operation,
                    Some(target.clone()),
                )),
            }
        }
        SessionOwnerReply::SteerStarted { .. } => {
            Ok(ConversationOperationSettlement::PromptCompleted {
                target: target.clone(),
                stop_reason: ProviderPromptStopReason::Unknown("startedFromSteer".to_owned()),
                response: None,
            })
        }
        SessionOwnerReply::InputFinished {
            remote: RemoteEffect::Applied,
            ..
        } => Ok(ConversationOperationSettlement::Steered {
            target: target.clone(),
            turn_approver: settled.turn_approver,
        }),
        SessionOwnerReply::InputFinished {
            remote: RemoteEffect::None,
            ..
        } => Err(failure(
            ConversationOperationFailureKind::Unavailable,
            ConversationOperationFailureStage::Dispatch,
            ProviderOperationEffect::None,
            "provider input was not submitted",
            operation,
            Some(target.clone()),
        )),
        SessionOwnerReply::PromptCancelUnconfirmed { .. } => Err(failure(
            ConversationOperationFailureKind::OutcomeUnknown,
            ConversationOperationFailureStage::Dispatch,
            ProviderOperationEffect::Unknown,
            &format!(
                "the harness didn't stop the turn, so its outcome is unknown; close the session, then check it and run operation reconcile for {}",
                operation.as_str(),
            ),
            operation,
            Some(target.clone()),
        )),
        SessionOwnerReply::SteerInvalidReply { .. } => Err(failure(
            ConversationOperationFailureKind::ProtocolViolation,
            ConversationOperationFailureStage::Dispatch,
            ProviderOperationEffect::Unknown,
            "provider returned an invalid steering result",
            operation,
            Some(target.clone()),
        )),
        SessionOwnerReply::InputUnsent { reason, .. } => Err(failure(
            match reason {
                provider_session_machines::session_owner::RevokeReason::SkillSelectionChanged => {
                    ConversationOperationFailureKind::InvalidRequest
                }
                provider_session_machines::session_owner::RevokeReason::SettingsUnresolved => {
                    ConversationOperationFailureKind::SettingsUnresolved
                }
                RevokeReason::EarlierSendInFlight { .. } => ConversationOperationFailureKind::Busy,
                RevokeReason::BeingClosed => ConversationOperationFailureKind::SessionClosed,
                RevokeReason::NoActiveTurn => ConversationOperationFailureKind::NoActiveTurn,
                RevokeReason::NamedSteerRunReplaced => {
                    ConversationOperationFailureKind::StaleGeneration
                }
                RevokeReason::EarlierOutcomeUnknown { .. }
                | RevokeReason::RestoreDidNotActivate
                | RevokeReason::NotLoaded
                | RevokeReason::QueueCancelled
                | RevokeReason::QueueClosed
                | RevokeReason::QueueConnectionLost
                | RevokeReason::DeliveryEvidenceUnavailable
                | RevokeReason::RunReplaced
                | RevokeReason::Cancelled
                | RevokeReason::Closed
                | RevokeReason::EnqueueExpired
                | RevokeReason::RecordingBehind(_)
                | RevokeReason::ConnectionLost
                | RevokeReason::TurnEnded
                | RevokeReason::NamedSteerTurnChanged { .. }
                | RevokeReason::ProviderSteerRefused
                | RevokeReason::ProviderSteerNeedsPrompt
                | RevokeReason::ProviderWaitsForAnswer => {
                    ConversationOperationFailureKind::Unavailable
                }
            },
            ConversationOperationFailureStage::Dispatch,
            ProviderOperationEffect::None,
            &if reason == RevokeReason::SettingsUnresolved {
                settings_hold_answer(UnresolvedCause::OutcomeUnknown)
            } else {
                reason.display_detail().into_owned()
            },
            operation,
            Some(target.clone()),
        )),
        _ => Err(unsettled_prompt_failure(
            operation,
            &target,
            connection.ended_on_oversized_message(),
        )),
    };
    ProviderOperationCompletion::Owned {
        result,
        target,
        saved: settled.saved,
    }
}

/// Maps prompt settlement and permission refusals to operation failures.
#[path = "prompt_failure_mapping.rs"]
pub mod prompt_failure_mapping;
use prompt_failure_mapping::{
    permission_rejected_failure, reported_prompt_failure, unsettled_prompt_failure,
};
