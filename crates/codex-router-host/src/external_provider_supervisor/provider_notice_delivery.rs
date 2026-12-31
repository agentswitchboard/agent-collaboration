//! Resolves and submits claimed notices through the existing ACP delivery owner.

#[path = "provider_approval_notice_delivery.rs"]
pub(crate) mod provider_approval_notice_delivery;
#[path = "provider_schedule_delivery.rs"]
mod provider_schedule_delivery;
#[path = "provider_unanswered_ask_delivery.rs"]
mod provider_unanswered_ask_delivery;
#[path = "provider_wake_delivery.rs"]
mod provider_wake_delivery;

use crate::{
    ExternalProviderSupervisor, ProviderPromptContentsRequest,
    external_provider_supervisor::PromptBusyPolicy,
};
use crate::{
    session_owner_calls::InputAcceptance,
    session_owner_notice::{
        NoticePlacement, NoticeRun, NoticeTakeGate, NoticeWriterTake, notice_waits_for_session,
    },
};
use collaboration_protocol::{ConversationOperationFailureKind, ProviderOperationEffect};
use collaboration_protocol::{OperationId, SessionRef};
use provider_session_machines::{
    harness_lifecycle::HandOverRefusal, session_owner::DispatchResult,
};
use provider_session_machines::{
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{RevokeReason, SessionSnapshot},
    session_turn_machine::SessionTurn,
};
use std::sync::Arc;
use switchboard_message_custody::{
    handover::{NoticePreTakeRefusal, NoticeUncertainty, NoticeWriteOutcome},
    handover_notice::{
        ClaimedNotice, MachineId, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred,
        NoticeFuture, SessionRef as MailSessionRef,
    },
};

use switchboard_message_custody::wake_handover::MessageDelivery;
use switchboard_session_store_contracts::SavedSessionCommand;

pub(crate) struct SleepingSessionLoader {
    pub(crate) credentials: super::NoticeCredentials,
    pub(crate) ownership: Arc<dyn crate::LiveSessionOwnershipCheck>,
    pub(crate) store:
        std::sync::Weak<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
}

enum ManagedRecipient {
    Live(SessionRef),
    Other,
    Closed,
    CannotSteer,
    Missing,
    Waiting,
}

impl SleepingSessionLoader {
    async fn restore(
        &self,
        supervisor: &Arc<ExternalProviderSupervisor>,
        target: &MailSessionRef,
        wake: Option<MessageDelivery>,
    ) -> ManagedRecipient {
        use crate::provider_acp_session_loading::{
            ensure_provider_session_loaded, saved_session_desired_state,
        };
        use ManagedRecipient::{CannotSteer, Closed, Other, Waiting};
        let Some(credentials) = self.credentials.get() else {
            return Other;
        };
        let credential = match credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&target.session_id)
            .await
        {
            Ok(Some(row)) if row.machine_id == target.machine_id => row,
            Ok(None) => return Other,
            _ => return Waiting,
        };
        let Ok(local) = serde_json::from_value::<SessionRef>(serde_json::json!({
            "endpoint":{"serviceId":credential.endpoint_service_id,"endpointId":credential.endpoint_id},
            "sessionId":credential.agent_session_id,
        })) else {
            return Waiting;
        };
        if !supervisor.has_binding(&local.endpoint) {
            return Other;
        }
        let Some(store) = self.store.upgrade() else {
            return Waiting;
        };
        let saved = match store.lock().await.session_record(&local).await {
            Ok(Some(row)) => row.desired_state,
            Ok(None) => return Other,
            Err(_) => return Waiting,
        };
        let command = if wake.is_some() {
            SavedSessionCommand::Wake
        } else {
            SavedSessionCommand::Prompt
        };
        match saved_session_desired_state(supervisor, &store, target.session_id.as_str()).await {
            Ok(state) if state.unwrap_or(saved).authorize(command).is_err() => return Closed,
            Err(_) => return Waiting,
            Ok(_) => {}
        }
        if wake == Some(MessageDelivery::Steer) {
            return CannotSteer;
        }
        // The supervisor owns the load. Expiry of a visit cannot release the
        // lease, but a retiring supervisor must not wait on a stopped owner.
        let (tx, rx) = tokio::sync::oneshot::channel();
        let owner = supervisor.clone();
        let ownership = self.ownership.clone();
        supervisor.services.operation_tasks.spawn(async move {
            let load = ensure_provider_session_loaded(
                &owner,
                &store,
                ownership.as_ref(),
                &local,
                collaboration_contracts::LoadPolicy::MayLoad,
            );
            let outcome = tokio::select! {
                biased;
                () = owner.services.central_registration_stop.cancelled() => return,
                outcome = load => outcome,
            };
            let _visit_ended = tx.send(ManagedRecipient::after_load(local, outcome));
        });
        rx.await.unwrap_or(Waiting)
    }
}

impl ManagedRecipient {
    fn after_load(
        target: SessionRef,
        outcome: crate::provider_acp_session_loading::ProviderSessionLoadOutcome,
    ) -> Self {
        use crate::provider_acp_session_loading::{
            ProviderSessionLoadOutcome as Load, ProviderSessionLoadRejection as Rejection,
        };
        match outcome {
            Load::Ready | Load::AlreadyLoaded => Self::Live(target),
            Load::LiveElsewhere | Load::MissingRecord => Self::Other,
            Load::ClosedWhileLoading { .. } => Self::Closed,
            failure => {
                let missing = matches!(
                    failure,
                    Load::Rejected {
                        reason: Rejection::SessionNotFound { .. },
                        ..
                    }
                );
                if let Err(detail) = crate::prompt_session_loader::load_result(failure) {
                    tracing::warn!(reason=%detail.reason,"could not restore the managed recipient");
                }
                if missing {
                    Self::Missing
                } else {
                    Self::Waiting
                }
            }
        }
    }
}

struct ClaimedNoticeGate(ClaimedNotice, bool);

impl NoticeTakeGate for ClaimedNoticeGate {
    fn while_live(
        &self,
        take: &mut dyn FnMut() -> Result<DispatchResult, HandOverRefusal>,
    ) -> Option<Result<DispatchResult, HandOverRefusal>> {
        let result = self.0.while_live(take);
        if self.1 && matches!(result, Some(Ok(DispatchResult::Taken(_)))) {
            self.0.steer_taken();
        }
        result
    }

    fn can_take_at(
        &self,
        clock: &dyn router_clock::RuntimeClock,
        taken_at: chrono::DateTime<chrono::Utc>,
    ) -> bool {
        self.0.can_take_at(clock, taken_at)
    }
}

/// Resolves one exact managed ACP owner for a recipient already admitted by custody.
pub struct ManagedAcpNoticeAdapter {
    loader: Option<SleepingSessionLoader>,
    supervisor: Arc<ExternalProviderSupervisor>,
    machine: MachineId,
    helper_turn_notifier: Option<collaboration_runtime::helper_turn_notifier::HelperTurnNotifier>,
}

impl ManagedAcpNoticeAdapter {
    pub fn new(supervisor: Arc<ExternalProviderSupervisor>, machine: MachineId) -> Self {
        Self {
            supervisor,
            machine,
            loader: None,
            helper_turn_notifier: None,
        }
    }

    pub(crate) fn with_loader(mut self, loader: Option<SleepingSessionLoader>) -> Self {
        self.loader = loader;
        self
    }

    #[must_use]
    pub fn with_helper_turn_notifier(
        mut self,
        notifier: Option<collaboration_runtime::helper_turn_notifier::HelperTurnNotifier>,
    ) -> Self {
        self.helper_turn_notifier = notifier;
        self
    }
}

impl ManagedNoticePort for ManagedAcpNoticeAdapter {
    fn ready<'a>(
        &'a self,
        target: &'a MailSessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        Box::pin(async move {
            if target.machine_id != self.machine {
                return Err(NoticeDeferred::UnprovedRecipient);
            }
            let id =
                collaboration_protocol::SessionId::try_from(target.session_id.as_str().to_owned())
                    .map_err(|_| NoticeDeferred::UnprovedRecipient)?;
            let live = || {
                self.supervisor
                    .session_snapshots_for_id(id.clone())
                    .filter(|(_, _, s)| matches!(s.lifecycle, SessionLifecycle::Live { .. }))
            };
            let expected = if live().next().is_none()
                && let Some(loader) = &self.loader
            {
                match loader.restore(&self.supervisor, target, None).await {
                    ManagedRecipient::Live(target) => Some(target),
                    ManagedRecipient::Other | ManagedRecipient::Closed => {
                        return Err(NoticeDeferred::NotOpen);
                    }
                    _ => return Err(NoticeDeferred::WaitingForSession),
                }
            } else {
                None
            };
            let mut owners = live();
            let (local_target, snapshots, snapshot) =
                owners.next().ok_or(if expected.is_some() {
                    NoticeDeferred::WaitingForSession
                } else {
                    NoticeDeferred::NotOpen
                })?;
            if owners.next().is_some() || expected.is_some_and(|saved| saved != local_target) {
                return Err(NoticeDeferred::UnprovedRecipient);
            }
            let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
                return Err(NoticeDeferred::NotOpen);
            };
            if notice_waits_for_session(&snapshot) {
                return Err(NoticeDeferred::WaitingForApproval);
            }
            let placement = match snapshot.turn {
                SessionTurn::Idle => NoticePlacement::Direct,
                SessionTurn::Running { turn } => NoticePlacement::Steer(turn),
                SessionTurn::Cancelling { .. } => return Err(NoticeDeferred::WaitingForSession),
            };
            Ok(Box::new(OwnedManagedNotice {
                supervisor: self.supervisor.clone(),
                target: target.clone(),
                local_target,
                run: NoticeRun {
                    owner: snapshot.owner,
                    generation,
                    placement,
                },
                clock: self.supervisor.clock(),
                snapshots,
                helper_turn_notifier: self.helper_turn_notifier.clone(),
            }) as Box<dyn ManagedNoticeRun>)
        })
    }
}

struct OwnedManagedNotice {
    supervisor: Arc<ExternalProviderSupervisor>,
    target: MailSessionRef,
    local_target: SessionRef,
    run: NoticeRun,
    clock: Arc<dyn router_clock::RuntimeClock>,
    snapshots: tokio::sync::watch::Receiver<SessionSnapshot>,
    helper_turn_notifier: Option<collaboration_runtime::helper_turn_notifier::HelperTurnNotifier>,
}

impl ManagedNoticeRun for OwnedManagedNotice {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        Box::pin(async move {
            use NoticePreTakeRefusal::{CannotSteer, Expired, RejectedBeforeTake, RunChanged};
            if notice.target() != &self.target {
                return NoticeWriteOutcome::DefinitelyNotWritten(RunChanged);
            }
            if self.clock.monotonic_now() >= notice.not_after() {
                return NoticeWriteOutcome::DefinitelyNotWritten(Expired);
            }
            let record = match self
                .supervisor
                .schedule_store()
                .lock()
                .await
                .session_record(&self.local_target)
                .await
            {
                Ok(Some(record)) => record,
                Ok(None) | Err(_) => {
                    return NoticeWriteOutcome::DefinitelyNotWritten(RejectedBeforeTake);
                }
            };
            let Ok(content) = session_event_model::PromptContent::text(notice.text()) else {
                return NoticeWriteOutcome::DefinitelyNotWritten(RejectedBeforeTake);
            };
            let (Ok(operation_id), Ok(input_id)) = (
                OperationId::try_from(String::from(notice.attempt())),
                session_event_model::InputId::new(String::from(notice.attempt())),
            ) else {
                return NoticeWriteOutcome::DefinitelyNotWritten(RejectedBeforeTake);
            };
            let quiet_outcome_notice = notice.write_outcomes().is_some_and(|summary| {
                summary.accepted() > 0 && summary.entries().next().is_none()
            });
            let quiet_input_id = input_id.clone();
            let request = ProviderPromptContentsRequest {
                operation_id,
                input_id,
                target: self.local_target,
                requested_by: record.created_by,
                approver: record.approver,
                input: session_event_model::ProviderTurnInput::Prompt(
                    session_event_model::ProviderSubmission::plain(vec![content]),
                ),
                busy: PromptBusyPolicy::RefuseBusy,
            };
            let take = NoticeWriterTake::new(
                Arc::new(ClaimedNoticeGate(
                    notice,
                    matches!(self.run.placement, NoticePlacement::Steer(_))
                        && String::from(request.target.endpoint.endpoint_id.clone())
                            == "claude-local",
                )),
                self.clock,
                self.snapshots,
            );
            if quiet_outcome_notice && let Some(notifier) = &self.helper_turn_notifier {
                notifier.register_quiet_input(quiet_input_id.clone());
            }
            let accepted = self
                .supervisor
                .submit_on_observed_run(request, self.run, Some(take.clone()), None)
                .await;
            let outcome = if let Some(taken_at) = take.taken_at() {
                taken_notice_outcome(self.run.placement, &accepted, taken_at)
            } else {
                match accepted {
                    Ok(InputAcceptance::Unsent { .. }) => {
                        NoticeWriteOutcome::DefinitelyNotWritten(RejectedBeforeTake)
                    }
                    Err(error) if error.effect == ProviderOperationEffect::None => {
                        let reason = if error.kind == ConversationOperationFailureKind::CannotSteer
                        {
                            CannotSteer
                        } else {
                            RejectedBeforeTake
                        };
                        NoticeWriteOutcome::DefinitelyNotWritten(reason)
                    }
                    Ok(
                        InputAcceptance::Started
                        | InputAcceptance::Unknown
                        | InputAcceptance::QueuePlanChanged
                        | InputAcceptance::Queued
                        | InputAcceptance::ProviderStarted
                        | InputAcceptance::Steered { .. },
                    )
                    | Err(_) => NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
                }
            };
            if quiet_outcome_notice
                && matches!(
                    outcome,
                    NoticeWriteOutcome::DefinitelyNotWritten(_)
                        | NoticeWriteOutcome::SteerNotInjected
                        | NoticeWriteOutcome::SteerRefused
                )
                && let Some(notifier) = &self.helper_turn_notifier
            {
                notifier.forget_quiet_input(quiet_input_id);
            }
            outcome
        })
    }
}

/// What a notice the writer already took became. A direct prompt is written by
/// the take; a steer is written only when the provider accepted it, and a steer
/// the provider refused wrote nothing.
fn taken_notice_outcome<Failure>(
    placement: NoticePlacement,
    accepted: &Result<InputAcceptance, Failure>,
    taken_at: chrono::DateTime<chrono::Utc>,
) -> NoticeWriteOutcome {
    if matches!(placement, NoticePlacement::Direct) {
        return NoticeWriteOutcome::Written { taken_at };
    }
    match accepted {
        Ok(InputAcceptance::Steered { .. } | InputAcceptance::ProviderStarted) => {
            NoticeWriteOutcome::Written { taken_at }
        }
        // Nothing was written, and a later notice can be: the agent wants a new prompt, waits
        // for the answer to one of its own asks, or the session log is behind.
        Ok(InputAcceptance::Unsent {
            reason:
                Some(
                    RevokeReason::ProviderSteerNeedsPrompt
                    | RevokeReason::ProviderWaitsForAnswer
                    | RevokeReason::RecordingBehind(_),
                ),
        }) => NoticeWriteOutcome::SteerNotInjected,
        Ok(InputAcceptance::Unsent {
            reason: Some(RevokeReason::ProviderSteerRefused),
        }) => NoticeWriteOutcome::SteerRefused,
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
                        | RevokeReason::ConnectionLost
                        | RevokeReason::TurnEnded
                        | RevokeReason::NamedSteerTurnChanged { .. }
                        | RevokeReason::NoActiveTurn,
                    ),
            }
            | InputAcceptance::Started
            | InputAcceptance::Unknown
            | InputAcceptance::QueuePlanChanged
            | InputAcceptance::Queued,
        )
        | Err(_) => NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
    }
}

#[cfg(test)]
#[path = "ask_open_refusal_test.rs"]
mod ask_open_refusal_tests;
#[cfg(test)]
#[path = "asking_agent_fixture.rs"]
mod asking_agent_fixture;
#[cfg(test)]
#[path = "provider_notice_delivery_test.rs"]
mod tests;
