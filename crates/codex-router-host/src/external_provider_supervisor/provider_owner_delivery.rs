//! Owns delivery submission through owner acknowledgement and settlement.

use super::{
    ConversationOperationFailureKind, ConversationOperationFailureStage,
    ExternalProviderSupervisor, OperationFailureCause, PreparedOperation,
    ProviderOperationCompletion, ProviderOperationEffect, ProviderOperationKind, failure,
    provider_admission_policy::{AdmissionClass, AdmissionMode, NoticeAdmissionPlacement},
    provider_owner_operations::owner_failure,
    provider_owner_prompt::{SessionQueuePlan, WarmRun, explicit_steer_refusal, retained_prompt},
    provider_prompt_contents::ProviderPromptContentsRequest,
    runtime_failure,
};
use crate::{
    session_owner_delivery_evidence::{
        OwnerDeliveryEvidence, ProviderDeliveryEvidence, placement_evidence,
    },
    session_owner_notice::{
        NoticePlacement, NoticeRun, NoticeWriterTake, notice_waits_for_session,
    },
};
use collaboration_contracts::AttemptEvidenceSink;
use collaboration_protocol::MessageDelivery;
use provider_session_machines::harness_lifecycle::TransportRun;
use provider_session_machines::{
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{OwnerInput, PromptAdmission, RevokeReason, SessionOwnerReply, SteerOrigin},
    session_turn_machine::{SessionTurn, TurnId},
};
use uuid::Uuid;

#[derive(Clone, Copy)]
enum DeliveryAdmission {
    #[cfg(test)]
    Direct,
    Requested(MessageDelivery),
    SteerExisting(ExactTurnSteer),
    QueueOnRun(SessionQueuePlan),
    Warm(WarmRun),
    Notice(NoticeRun),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExactTurnSteer {
    Named { run: TransportRun, turn: TurnId },
    Auto { turn: TurnId },
}

impl ExternalProviderSupervisor {
    #[expect(
        clippy::result_large_err,
        reason = "Preserves the existing steer refusal."
    )]
    pub(crate) async fn submit_on_observed_run(
        &self,
        request: ProviderPromptContentsRequest,
        run: NoticeRun,
        take: Option<NoticeWriterTake>,
        on_handoff: Option<&(dyn Fn() + Send + Sync)>,
    ) -> Result<crate::session_owner_calls::InputAcceptance, super::ConversationOperationFailure>
    {
        self.submit_owner_delivery_with_notice(
            request,
            DeliveryAdmission::Notice(run),
            None,
            take,
            on_handoff,
            None,
        )
        .await
    }

    #[expect(
        clippy::result_large_err,
        reason = "Retains a typed conversation failure for delivery."
    )]
    #[cfg(test)]
    pub(crate) async fn submit_owned_delivery(
        &self,
        request: ProviderPromptContentsRequest,
        mode: MessageDelivery,
    ) -> Result<crate::session_owner_calls::InputAcceptance, super::ConversationOperationFailure>
    {
        self.submit_owner_delivery_request(request, DeliveryAdmission::Requested(mode), None)
            .await
    }

    #[expect(clippy::result_large_err, reason = "Retains the typed steer refusal.")]
    pub(crate) async fn submit_existing_turn_steer(
        &self,
        request: ProviderPromptContentsRequest,
        target: ExactTurnSteer,
    ) -> Result<crate::session_owner_calls::InputAcceptance, super::ConversationOperationFailure>
    {
        self.submit_owner_delivery_request(request, DeliveryAdmission::SteerExisting(target), None)
            .await
    }

    #[expect(
        clippy::result_large_err,
        reason = "Retains a typed conversation failure for delivery."
    )]
    pub(crate) async fn submit_queued_on_run(
        &self,
        request: ProviderPromptContentsRequest,
        run: SessionQueuePlan,
    ) -> Result<crate::session_owner_calls::InputAcceptance, super::ConversationOperationFailure>
    {
        self.submit_owner_delivery_request(request, DeliveryAdmission::QueueOnRun(run), None)
            .await
    }

    #[expect(
        clippy::result_large_err,
        reason = "Retains a typed conversation failure for delivery."
    )]
    #[cfg(test)]
    pub(super) async fn submit_owned_direct_delivery(
        &self,
        request: ProviderPromptContentsRequest,
    ) -> Result<crate::session_owner_calls::InputAcceptance, super::ConversationOperationFailure>
    {
        self.submit_owner_delivery_request(request, DeliveryAdmission::Direct, None)
            .await
    }

    pub(crate) async fn submit_warm_owner_prompt(
        &self,
        request: ProviderPromptContentsRequest,
        run: WarmRun,
        fence: tokio_util::sync::CancellationToken,
    ) -> Result<crate::session_owner_calls::InputAcceptance, Box<super::ConversationOperationFailure>>
    {
        self.submit_owner_delivery_with_notice(
            request,
            DeliveryAdmission::Warm(run),
            None,
            None,
            None,
            Some(fence),
        )
        .await
        .map_err(Box::new)
    }

    #[expect(
        clippy::result_large_err,
        reason = "Retains the existing typed delivery refusal."
    )]
    pub(crate) async fn submit_evidenced_delivery(
        &self,
        request: ProviderPromptContentsRequest,
        mode: MessageDelivery,
        queued_run: Option<SessionQueuePlan>,
        sink: &dyn AttemptEvidenceSink,
        effect: ProviderDeliveryEvidence,
    ) -> Result<crate::session_owner_calls::InputAcceptance, super::ConversationOperationFailure>
    {
        let admission = queued_run.map_or(
            DeliveryAdmission::Requested(mode),
            DeliveryAdmission::QueueOnRun,
        );
        self.submit_owner_delivery_request(request, admission, Some((sink, effect)))
            .await
    }

    #[expect(
        clippy::result_large_err,
        reason = "Retains a typed conversation failure for delivery."
    )]
    async fn submit_owner_delivery_request(
        &self,
        request: ProviderPromptContentsRequest,
        admission: DeliveryAdmission,
        evidence: Option<(&dyn AttemptEvidenceSink, ProviderDeliveryEvidence)>,
    ) -> Result<crate::session_owner_calls::InputAcceptance, super::ConversationOperationFailure>
    {
        self.submit_owner_delivery_with_notice(request, admission, evidence, None, None, None)
            .await
    }

    #[expect(
        clippy::result_large_err,
        reason = "Retains a typed conversation failure for delivery."
    )]
    async fn submit_owner_delivery_with_notice(
        &self,
        request: ProviderPromptContentsRequest,
        admission: DeliveryAdmission,
        evidence: Option<(&dyn AttemptEvidenceSink, ProviderDeliveryEvidence)>,
        notice: Option<NoticeWriterTake>,
        on_handoff: Option<&(dyn Fn() + Send + Sync)>,
        warm_fence: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::session_owner_calls::InputAcceptance, super::ConversationOperationFailure>
    {
        use crate::session_owner_calls::InputAcceptance;
        use provider_session_machines::session_owner::SessionOwnerCommand;

        let deadline = self.admission_deadline();
        let target = request.target.clone();
        let operation = request.operation_id.clone();
        let (binding, runtime) =
            self.runtime_binding(&target.endpoint, &operation, Some(target.clone()))?;
        let owner = if matches!(admission, DeliveryAdmission::Notice(_)) {
            let Some(owner) = self
                .owner_door(&target.endpoint)
                .and_then(|door| door.existing(&target))
            else {
                return Ok(InputAcceptance::Unsent {
                    reason: Some(provider_session_machines::session_owner::RevokeReason::NotLoaded),
                });
            };
            owner
        } else {
            self.session_owner_for(&target)
                .map_err(|error| owner_failure(operation.clone(), target.clone(), error))?
        };
        let snapshot = owner.snapshots().borrow().clone();
        let stale_named_run = matches!(admission,
            DeliveryAdmission::SteerExisting(ExactTurnSteer::Named { run, .. })
                if run.incarnation != snapshot.owner.incarnation
                    || snapshot.lifecycle != (SessionLifecycle::Live { generation: run.generation })
        );
        let (generation, cold_restore) = match (admission, snapshot.lifecycle) {
            (DeliveryAdmission::SteerExisting(ExactTurnSteer::Named { run, .. }), _) => {
                (run.generation, None)
            }
            (_, SessionLifecycle::Live { generation })
            | (DeliveryAdmission::QueueOnRun(_), SessionLifecycle::Loading { generation, .. }) => {
                (generation, None)
            }
            (
                DeliveryAdmission::QueueOnRun(SessionQueuePlan::Restore { run, attempt }),
                SessionLifecycle::NotLoaded { last },
            ) if last.number().checked_add(1) == Some(run.generation.number()) => {
                (run.generation, Some(attempt))
            }
            (
                DeliveryAdmission::QueueOnRun(expected),
                SessionLifecycle::Closing { generation, .. },
            ) if expected.run().incarnation == snapshot.owner.incarnation
                && expected.run().generation == generation =>
            {
                return Ok(InputAcceptance::Unsent {
                    reason: Some(provider_session_machines::session_owner::RevokeReason::NotLoaded),
                });
            }
            (DeliveryAdmission::QueueOnRun(_), _) => return Ok(InputAcceptance::QueuePlanChanged),
            _ => {
                return Ok(InputAcceptance::Unsent {
                    reason: Some(provider_session_machines::session_owner::RevokeReason::NotLoaded),
                });
            }
        };
        if let DeliveryAdmission::QueueOnRun(expected) = admission
            && (expected.run().incarnation != snapshot.owner.incarnation
                || expected.run().generation != generation)
        {
            return Ok(InputAcceptance::QueuePlanChanged);
        }
        if let DeliveryAdmission::Warm(run) = admission
            && (snapshot.owner != run.owner
                || generation != run.generation
                || warm_fence
                    .as_ref()
                    .is_some_and(tokio_util::sync::CancellationToken::is_cancelled))
        {
            return Ok(InputAcceptance::Unsent { reason: None });
        }
        if let DeliveryAdmission::Notice(run) = admission
            && (snapshot.owner != run.owner
                || generation != run.generation
                || notice_waits_for_session(&snapshot))
        {
            return Ok(InputAcceptance::Unsent { reason: None });
        }
        let preview = match &request.input {
            session_event_model::ProviderTurnInput::Prompt(prompt) => {
                crate::provider_queue_operation_registry::queued_content_preview(&prompt.content)
            }
            session_event_model::ProviderTurnInput::Compact => String::new(),
        };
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
        let observed = self.observed_capabilities(&target);
        let content = self
            .within_admission(
                deadline,
                &operation,
                Some(&target),
                runtime.connection.prepare_prompt(request.input, observed),
            )
            .await?
            .map_err(|error| {
                runtime_failure(
                    operation.clone(),
                    Some(target.clone()),
                    OperationFailureCause::PromptRefused(error),
                )
            })?;
        let can_queue = matches!(
            admission,
            DeliveryAdmission::Requested(MessageDelivery::Auto | MessageDelivery::Queue)
                | DeliveryAdmission::QueueOnRun(_)
        );
        let class = match admission {
            DeliveryAdmission::Requested(_)
            | DeliveryAdmission::QueueOnRun(_)
            | DeliveryAdmission::SteerExisting(_) => AdmissionClass::OwnerPlaced,
            DeliveryAdmission::Warm(_) => AdmissionClass::Independent,
            DeliveryAdmission::Notice(run) => AdmissionClass::Notice {
                placement: match run.placement {
                    NoticePlacement::Direct => NoticeAdmissionPlacement::StartTurn,
                    NoticePlacement::Steer(_) => NoticeAdmissionPlacement::SteerExactTurn,
                },
            },
            #[cfg(test)]
            DeliveryAdmission::Direct => AdmissionClass::Independent,
        };
        let mode = AdmissionMode::deferred(class);
        let live = if can_queue {
            let Some(live) = self
                .reserve_queued_delivery(deadline, &operation, &target, &binding, mode)
                .await?
            else {
                return Ok(InputAcceptance::Unknown);
            };
            live
        } else {
            let PreparedOperation::Admitted { live, .. } = self
                .admit_operation(
                    deadline,
                    operation.clone(),
                    ProviderOperationKind::ConversationPrompt,
                    binding.clone(),
                    Some(&target),
                    mode,
                )
                .await?
            else {
                return Ok(InputAcceptance::Unknown);
            };
            live
        };
        let steering_supported = snapshot
            .projection
            .capabilities
            .as_ref()
            .is_some_and(|report| report.steer);
        let turn = match (admission, snapshot.turn) {
            (
                DeliveryAdmission::SteerExisting(
                    ExactTurnSteer::Named { turn, .. } | ExactTurnSteer::Auto { turn },
                )
                | DeliveryAdmission::Notice(NoticeRun {
                    placement: NoticePlacement::Steer(turn),
                    ..
                }),
                _,
            ) => turn,
            (
                DeliveryAdmission::Requested(MessageDelivery::Steer),
                SessionTurn::Running { turn },
            ) => turn,
            (DeliveryAdmission::Notice(_), _) if notice.is_none() => TurnId(id),
            _ => TurnId(Uuid::now_v7()),
        };
        let input_id = request.input_id.clone();
        let input = OwnerInput {
            generation,
            operation: id,
            input: request.input_id,
            turn,
        };
        let command = match admission {
            DeliveryAdmission::Requested(MessageDelivery::Auto) => SessionOwnerCommand::Prompt {
                input: input.clone(),
                admission: PromptAdmission::DeliveryAuto { steering_supported },
            },
            DeliveryAdmission::Requested(MessageDelivery::Queue)
            | DeliveryAdmission::QueueOnRun(_) => SessionOwnerCommand::Prompt {
                input: input.clone(),
                admission: PromptAdmission::Queue,
            },
            DeliveryAdmission::Requested(MessageDelivery::Steer) => SessionOwnerCommand::Steer {
                input: input.clone(),
                supported: steering_supported,
                origin: SteerOrigin::Named,
            },
            DeliveryAdmission::SteerExisting(target) => SessionOwnerCommand::SteerExisting {
                input: input.clone(),
                supported: steering_supported,
                origin: match target {
                    ExactTurnSteer::Named { .. } => SteerOrigin::Named,
                    ExactTurnSteer::Auto { .. } => SteerOrigin::Auto,
                },
            },
            #[cfg(test)]
            DeliveryAdmission::Direct => SessionOwnerCommand::Prompt {
                input: input.clone(),
                admission: PromptAdmission::Direct,
            },
            DeliveryAdmission::Warm(_) => SessionOwnerCommand::WarmPrompt(input.clone()),
            DeliveryAdmission::Notice(run) => match run.placement {
                NoticePlacement::Direct => SessionOwnerCommand::Prompt {
                    input: input.clone(),
                    admission: PromptAdmission::DirectWhenIdle,
                },
                NoticePlacement::Steer(_) => SessionOwnerCommand::SteerExisting {
                    input: input.clone(),
                    supported: steering_supported,
                    origin: SteerOrigin::Notice,
                },
            },
        };
        let (writer, intake) = if let Some((sink, effect)) = &evidence {
            let (offer, intake) = tokio::sync::oneshot::channel();
            let writer = OwnerDeliveryEvidence::new(
                offer,
                sink.retain_queued_dispatch(),
                effect.clone(),
                self.inner.clock.clone(),
            );
            (Some(writer), Some(intake))
        } else {
            (None, None)
        };
        let backend = self.clone();
        let (acknowledged, owner_acknowledgement) = tokio::sync::oneshot::channel();
        // The Host owns settlement before the caller can suspend on placement.
        // Only the borrowed evidence reply stays with the caller.
        if let Some(on_handoff) = on_handoff {
            on_handoff();
        }
        let acceptance = self.retain_operation(operation.clone(), Some(target.clone()), async move {
            #[cfg(test)]
            backend.pause_before_owner_prompt_for_test(&operation).await;
            let receipt = if stale_named_run {
                // Keep the operation's terminal refusal and use only the owner
                // handle whose address was checked above for any submission.
                Err(crate::session_owner_door::OwnerDoorError::Refused {
                    rejection: provider_session_machines::session_owner::SessionOwnerRejection::Refused(
                        provider_session_machines::session_owner::SessionOwnerRefusal::GenerationChanged,
                    ),
                    snapshot: None,
                })
            } else if warm_fence
                .as_ref()
                .is_some_and(tokio_util::sync::CancellationToken::is_cancelled)
                || (can_queue
                    && owner
                        .defer_queued_admission(
                            switchboard_session_store::ProviderOperationAdmission {
                                operation_id: operation.clone(),
                                operation_kind: ProviderOperationKind::ConversationPrompt,
                                binding:
                                    collaboration_protocol::ConversationBindingIdentity::ExternalProvider {
                                        binding: binding.clone(),
                                    },
                                admitted_at_ms: backend.inner.now_ms(),
                            },
                        )
                        .is_err())
            {
                Err(crate::session_owner_door::OwnerDoorError::Unavailable)
            } else {
                if let Some(notice) = notice {
                    owner.remember_notice(input.input.clone(), notice);
                }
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
                owner
                    .start_delivery_with_evidence(
                        input,
                        content,
                        command,
                        writer,
                        cold_restore,
                        warm_fence,
                    )
                    .await
            };
            match receipt {
                Ok(receipt) => {
                    let completion_backend = backend.clone();
                    let (report_acceptance, received) = tokio::sync::oneshot::channel();
                    backend.spawn_operation(operation.clone(), live, async move {
                        let acceptance = receipt.accepted.await.unwrap_or(InputAcceptance::Unknown);
                        if acceptance == InputAcceptance::Queued {
                            completion_backend.queued_operation_registry().record_queued_with_preview(
                                operation.clone(),
                                target.clone(),
                                binding,
                                input_id,
                                preview,
                            );
                        }
                        let _caller_gone = report_acceptance.send(acceptance);
                        match receipt.terminal.await {
                            Ok(settled) => {
                                if let SessionOwnerReply::InputUnsent { reason, .. } = &settled.reply {
                                    let detail = match reason.queue_not_sent_reason() {
                                        Some(provider_session_machines::queued_entry_machine::NotSentReason::CancelledFromQueue) => "queueCancelled".into(),
                                        Some(reason) => reason.human_phrase().into(),
                                        None => reason.display_detail(),
                                    };
                                    completion_backend
                                        .queued_operation_registry()
                                        .mark_not_submitted(&operation, detail.as_ref());
                                } else {
                                    completion_backend.queued_operation_registry().clear(&operation);
                                }
                                retained_prompt(runtime.connection.as_ref(), operation, target, settled)
                            }
                            Err(_) => ProviderOperationCompletion::Failure(failure(
                                ConversationOperationFailureKind::OutcomeUnknown,
                                ConversationOperationFailureStage::Dispatch,
                                ProviderOperationEffect::Unknown,
                                "provider dispatch outcome is unknown",
                                operation,
                                Some(target),
                            )),
                        }
                    });
                    let _caller_gone = acknowledged.send(());
                    Ok(received.await.unwrap_or(InputAcceptance::Unknown))
                }
                Err(error) => {
                    if can_queue {
                        owner.release_queued_admission(&operation);
                    }
                    use provider_session_machines::session_owner::{
                        SessionOwnerRefusal, SessionOwnerRejection,
                    };
                    if matches!(admission, DeliveryAdmission::QueueOnRun(_))
                        && matches!(
                            error,
                            crate::session_owner_door::OwnerDoorError::Refused {
                                rejection: SessionOwnerRejection::Refused(
                                    SessionOwnerRefusal::GenerationChanged
                                ),
                                ..
                            }
                        )
                    {
                        backend.drop_reservation(&operation, &live, false);
                        return Ok(InputAcceptance::QueuePlanChanged);
                    }
                    let named_mismatch = match (&error, admission) {
                        (crate::session_owner_door::OwnerDoorError::Refused {
                            rejection: SessionOwnerRejection::Refused(SessionOwnerRefusal::NamedSteerTurnChanged { actual }), ..
                        }, DeliveryAdmission::SteerExisting(ExactTurnSteer::Named { .. })) => Some(*actual),
                        _ => None,
                    };
                    let refusal = owner_failure(operation.clone(), target.clone(), error);
                    let refusal = if refusal.kind == ConversationOperationFailureKind::CannotSteer
                        && matches!(
                            admission,
                            DeliveryAdmission::SteerExisting(_)
                                | DeliveryAdmission::Requested(MessageDelivery::Steer)
                                | DeliveryAdmission::Notice(NoticeRun { placement: NoticePlacement::Steer(_), .. })
                        ) {
                        explicit_steer_refusal(refusal, ConversationOperationFailureKind::CannotSteer)
                    } else {
                        refusal
                    };
                    if refusal.effect == ProviderOperationEffect::None {
                        backend.queued_operation_registry()
                            .mark_not_submitted(&operation, String::from(refusal.message.clone()));
                    }
                    let final_failure = refusal.clone();
                    backend.spawn_operation(operation, live, async move {
                        if can_queue {
                            ProviderOperationCompletion::Owned {
                                result: Err(final_failure),
                                target,
                                saved: true,
                            }
                        } else {
                            ProviderOperationCompletion::Failure(final_failure)
                        }
                    });
                    match named_mismatch {
                        Some(actual) => Ok(InputAcceptance::Unsent { reason: Some(RevokeReason::NamedSteerTurnChanged { actual }) }),
                        None => Err(refusal),
                    }
                }
            }
        });
        if let (Some((sink, effect)), Some(intake)) = (evidence, intake)
            && owner_acknowledgement.await.is_ok()
            && let Ok(offer) = intake.await
        {
            use provider_session_machines::session_owner::EffectOutcome;
            let mut recorded = offer.recorded;
            let outcome = tokio::select! {
                biased;
                () = recorded.closed() => EffectOutcome::Unknown,
                result = sink.record(placement_evidence(effect, offer.placement.kind)) => {
                    if result.is_ok() { EffectOutcome::Applied } else { EffectOutcome::Failed }
                }
            };
            let _owner_stopped = recorded.send(outcome);
        }
        acceptance.await
    }
}
