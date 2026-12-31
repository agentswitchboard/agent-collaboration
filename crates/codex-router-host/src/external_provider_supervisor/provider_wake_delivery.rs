#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Submit inbox-owned wake text to an exact live ACP session run.

use std::sync::Arc;

use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind, MachineLabel, OperationId,
    ProviderOperationEffect, SessionId, SessionRef,
};
use provider_session_machines::{
    session_lifecycle_machine::SessionLifecycle, session_owner::RevokeReason,
    session_turn_machine::SessionTurn,
};
use switchboard_coordination_ports::message_tools::{MachineId, Timestamp};
use switchboard_message_custody::{
    handover_notice::NoticeAttemptId,
    wake_handover::{
        MessageDelivery, MessageRefusal, WakeDeliveryRequest, WakeHandoverOutcome,
        WakeHandoverUncertain,
    },
};

use super::super::{ExternalProviderSupervisor, PromptBusyPolicy, ProviderPromptContentsRequest};
use crate::{
    composite_wake_delivery::{WakeDeliveryTier, WakeTierFuture, WakeTierOutcome},
    session_owner_calls::InputAcceptance,
    session_owner_notice::{NoticePlacement, NoticeRun, notice_waits_for_session},
    wake_notice::render_wake_notice,
};

/// The managed ACP tier of wake delivery. It answers for every session a live managed
/// owner runs, busy or not, so such a wake never reaches another harness.
struct ManagedAcpWakeAdapter {
    loader: Option<Arc<dyn super::SleepingRecipientPort>>,
    supervisor: Arc<ExternalProviderSupervisor>,
    machine: MachineId,
    machine_label: MachineLabel,
}

impl crate::external_provider_supervisor::HostSupervisor {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn wake_delivery_tier(
        self: &Arc<Self>,
        machine: MachineId,
        machine_label: MachineLabel,
    ) -> Arc<dyn WakeDeliveryTier> {
        self.wake_tier_with_loader(machine, machine_label, None)
    }
    pub(crate) fn wake_tier_with_loader(
        self: &Arc<Self>,
        machine: MachineId,
        machine_label: MachineLabel,
        loader: Option<Arc<dyn super::SleepingRecipientPort>>,
    ) -> Arc<dyn WakeDeliveryTier> {
        Arc::new(ManagedAcpWakeAdapter {
            loader,
            supervisor: self.clone(),
            machine,
            machine_label,
        })
    }
}

impl WakeDeliveryTier for ManagedAcpWakeAdapter {
    fn offer_wake<'call>(
        &'call self,
        request: &'call WakeDeliveryRequest,
    ) -> WakeTierFuture<'call> {
        Box::pin(async move {
            if request.target.machine_id != self.machine {
                return WakeTierOutcome::NotMine;
            }
            let mut resolved = self.resolve(request);
            if matches!(resolved, Ok(None))
                && let Some(loader) = &self.loader
            {
                use switchboard_harness_controller::external_provider_supervisor::sleeping_recipient::{SleepingDelivery, WakeReplies};
                use WakeHandoverOutcome::{Deferred, Refused};
                let delivery = match request.delivery {
                    MessageDelivery::Steer => SleepingDelivery::Steer,
                    MessageDelivery::Auto | MessageDelivery::Queue => SleepingDelivery::Wake,
                };
                resolved = self
                    .supervisor
                    .sleeping_recipient(loader.clone(), &request.target, delivery)
                    .await
                    .for_wake(
                        || self.resolve(request),
                        WakeReplies {
                            closed: Refused(MessageRefusal::SessionClosed),
                            missing: Refused(MessageRefusal::UnknownSession),
                            cannot_steer: Refused(MessageRefusal::CannotSteer),
                            waiting: Deferred,
                        },
                    );
            }
            match resolved {
                Ok(Some((target, run))) => {
                    WakeTierOutcome::Handled(self.submit(request, target, run).await)
                }
                Ok(None) => WakeTierOutcome::NotMine,
                Err(outcome) => WakeTierOutcome::Handled(Ok(outcome)),
            }
        })
    }
}

impl ManagedAcpWakeAdapter {
    async fn submit(
        &self,
        request: &WakeDeliveryRequest,
        target: SessionRef,
        run: NoticeRun,
    ) -> Result<WakeHandoverOutcome, WakeHandoverUncertain> {
        let Ok(Some(record)) = self
            .supervisor
            .schedule_store()
            .lock()
            .await
            .session_record(&target)
            .await
        else {
            return Ok(WakeHandoverOutcome::Deferred);
        };
        let Some(rendered) = render_wake_notice(&self.machine, &self.machine_label, request) else {
            return Ok(WakeHandoverOutcome::Deferred);
        };
        let Ok(content) = session_event_model::PromptContent::text(rendered) else {
            return Ok(WakeHandoverOutcome::Deferred);
        };
        // A proved non-write can be retried through a fresh provider operation on a later mark.
        let clock = &self.supervisor.clock();
        let attempt = String::from(NoticeAttemptId::mint(clock.utc_now()));
        let (Ok(operation_id), Ok(input_id)) = (
            OperationId::try_from(attempt.clone()),
            session_event_model::InputId::new(attempt),
        ) else {
            return Ok(WakeHandoverOutcome::Deferred);
        };
        let submission = ProviderPromptContentsRequest {
            operation_id,
            input_id,
            target,
            requested_by: record.created_by,
            approver: record.approver,
            input: session_event_model::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![content]),
            ),
            busy: PromptBusyPolicy::RefuseBusy,
        };
        // Custody has already committed its wake claim. Reuse the owner's exact-run,
        // idle-or-steer path without a board notice's separate writer-take fence.
        let accepted = self
            .supervisor
            .submit_on_observed_run(submission, run, None, None)
            .await;
        handover_outcome(request.delivery, accepted.as_ref(), clock.utc_now())
    }

    /// `Ok(None)` when no live managed owner runs the session, so another harness may.
    /// Every live owner yields its run or a final answer, even while it is busy.
    fn resolve(
        &self,
        request: &WakeDeliveryRequest,
    ) -> Result<Option<(SessionRef, NoticeRun)>, WakeHandoverOutcome> {
        use WakeHandoverOutcome::{Deferred, Refused};
        let id = SessionId::try_from(request.target.session_id.as_str().to_owned())
            .map_err(|_| Refused(MessageRefusal::UnknownSession))?;
        let mut owners =
            self.supervisor
                .session_snapshots_for_id(id)
                .filter_map(|(target, _, snapshot)| {
                    let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
                        return None;
                    };
                    Some((target, snapshot, generation))
                });
        let Some((target, snapshot, generation)) = owners.next() else {
            return Ok(None);
        };
        if owners.next().is_some() {
            return Err(Refused(MessageRefusal::AmbiguousSession));
        }
        if notice_waits_for_session(&snapshot) {
            return Err(Deferred);
        }
        let placement = plan_placement(snapshot.turn, request.delivery)?;
        Ok(Some((
            target,
            NoticeRun {
                owner: snapshot.owner,
                generation,
                placement,
            },
        )))
    }
}

fn plan_placement(
    turn: SessionTurn,
    mode: MessageDelivery,
) -> Result<NoticePlacement, WakeHandoverOutcome> {
    match (turn, mode) {
        (SessionTurn::Idle, MessageDelivery::Steer) => {
            Err(WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer))
        }
        (SessionTurn::Idle, MessageDelivery::Auto | MessageDelivery::Queue) => {
            Ok(NoticePlacement::Direct)
        }
        (SessionTurn::Running { turn }, MessageDelivery::Auto | MessageDelivery::Steer) => {
            Ok(NoticePlacement::Steer(turn))
        }
        (SessionTurn::Running { .. }, MessageDelivery::Queue)
        | (
            SessionTurn::Cancelling { .. },
            MessageDelivery::Auto | MessageDelivery::Queue | MessageDelivery::Steer,
        ) => Err(WakeHandoverOutcome::Deferred),
    }
}

fn handover_outcome(
    mode: MessageDelivery,
    result: Result<&InputAcceptance, &ConversationOperationFailure>,
    accepted_at: Timestamp,
) -> Result<WakeHandoverOutcome, WakeHandoverUncertain> {
    use WakeHandoverOutcome::{Accepted, Deferred, Refused};
    let cannot_steer = match mode {
        MessageDelivery::Steer => Refused(MessageRefusal::CannotSteer),
        MessageDelivery::Auto | MessageDelivery::Queue => Deferred,
    };
    match result {
        Ok(
            InputAcceptance::Started
            | InputAcceptance::ProviderStarted
            | InputAcceptance::Steered { .. },
        ) => Ok(Accepted { accepted_at }),
        Ok(InputAcceptance::Unsent {
            reason:
                Some(RevokeReason::ProviderSteerRefused | RevokeReason::ProviderSteerNeedsPrompt),
        }) => Ok(cannot_steer),
        // The agent only waits for an answer (`ProviderWaitsForAnswer`), or the owner sent
        // nothing: a later mark can hand the wake over, whatever its mode.
        Ok(
            InputAcceptance::Unsent {
                reason:
                    None
                    | Some(
                        RevokeReason::EarlierOutcomeUnknown { .. }
                        | RevokeReason::EarlierSendInFlight { .. }
                        | RevokeReason::BeingClosed
                        | RevokeReason::RestoreDidNotActivate
                        | RevokeReason::NotLoaded
                        | RevokeReason::QueueCancelled
                        | RevokeReason::QueueClosed
                        | RevokeReason::QueueConnectionLost
                        | RevokeReason::DeliveryEvidenceUnavailable
                        | RevokeReason::SkillSelectionChanged
                        | RevokeReason::SettingsUnresolved
                        | RevokeReason::RunReplaced
                        | RevokeReason::NamedSteerRunReplaced
                        | RevokeReason::Cancelled
                        | RevokeReason::Closed
                        | RevokeReason::EnqueueExpired
                        | RevokeReason::RecordingBehind(_)
                        | RevokeReason::ConnectionLost
                        | RevokeReason::TurnEnded
                        | RevokeReason::NamedSteerTurnChanged { .. }
                        | RevokeReason::NoActiveTurn
                        | RevokeReason::ProviderWaitsForAnswer,
                    ),
            }
            | InputAcceptance::QueuePlanChanged,
        ) => Ok(Deferred),
        Err(error) if error.effect == ProviderOperationEffect::None => {
            if error.kind == ConversationOperationFailureKind::CannotSteer {
                Ok(cannot_steer)
            } else {
                Ok(Deferred)
            }
        }
        // This admission never queues. An unexpected queue receipt may still take effect.
        Ok(InputAcceptance::Unknown | InputAcceptance::Queued) | Err(_) => {
            Err(WakeHandoverUncertain)
        }
    }
}

#[cfg(test)]
#[path = "provider_wake_delivery_test.rs"]
mod tests;
