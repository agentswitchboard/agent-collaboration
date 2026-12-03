#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Submit inbox-owned wake text to an exact live ACP session run.

use std::sync::Arc;

use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind, MAX_PUSH_LINE_BYTES,
    MachineId as ProtocolMachineId, MachineLabel, OperationId, ProviderOperationEffect, PushId,
    RouterLink, SessionId, SessionRef, escape_push_line_field,
};
use provider_session_machines::{
    session_lifecycle_machine::SessionLifecycle, session_owner::RevokeReason,
    session_turn_machine::SessionTurn,
};
use switchboard_coordination_ports::message_tools::{AdmittedLocalSession, MachineId, Timestamp};
use switchboard_message_custody::{
    handover_notice::NoticeAttemptId,
    wake_handover::{
        MessageDelivery, MessageRefusal, WakeDeliveryFuture, WakeDeliveryPort, WakeDeliveryRequest,
        WakeHandoverOutcome, WakeHandoverUncertain,
    },
};
use switchboard_message_system::wake_tool_port::LocalSessionProofProvider;

use super::super::{ExternalProviderSupervisor, PromptBusyPolicy, ProviderPromptContentsRequest};
use crate::{
    session_owner_calls::InputAcceptance,
    session_owner_notice::{NoticePlacement, NoticeRun, notice_waits_for_session},
};

struct ManagedAcpWakeAdapter {
    supervisor: Arc<ExternalProviderSupervisor>,
    machine: MachineId,
    machine_label: MachineLabel,
    proof_provider: Arc<dyn LocalSessionProofProvider>,
}

impl ExternalProviderSupervisor {
    pub(crate) fn wake_delivery_port(
        self: &Arc<Self>,
        machine: MachineId,
        machine_label: MachineLabel,
        proof_provider: Arc<dyn LocalSessionProofProvider>,
    ) -> Arc<dyn WakeDeliveryPort> {
        Arc::new(ManagedAcpWakeAdapter::new(
            self.clone(),
            machine,
            machine_label,
            proof_provider,
        ))
    }
}

impl WakeDeliveryPort for ManagedAcpWakeAdapter {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        Box::pin(async move {
            let (target, run) = match self.resolve(&request).await {
                Ok(resolved) => resolved,
                Err(outcome) => return Ok(outcome),
            };
            let Ok(Some(record)) = self
                .supervisor
                .inner
                .store
                .lock()
                .await
                .session_record(&target)
                .await
            else {
                return Ok(WakeHandoverOutcome::Deferred);
            };
            let Some(rendered) = render_wake_notice(&self.machine, &self.machine_label, &request)
            else {
                return Ok(WakeHandoverOutcome::Deferred);
            };
            let Ok(content) = session_event_model::PromptContent::text(rendered) else {
                return Ok(WakeHandoverOutcome::Deferred);
            };
            // A proved non-write can be retried through a fresh provider operation on a later mark.
            let clock = &self.supervisor.inner.clock;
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
                input: acp_client_runtime::ProviderTurnInput::Prompt(
                    session_event_model::ProviderSubmission::plain(vec![content]),
                ),
                busy: PromptBusyPolicy::RefuseBusy,
            };
            // Custody has already committed its wake claim. Reuse the owner's exact-run,
            // idle-or-steer path without a board notice's separate writer-take fence.
            let accepted = self
                .supervisor
                .submit_on_observed_run(submission, run, None)
                .await;
            handover_outcome(request.delivery, accepted.as_ref(), clock.utc_now())
        })
    }
}

impl ManagedAcpWakeAdapter {
    fn new(
        supervisor: Arc<ExternalProviderSupervisor>,
        machine: MachineId,
        machine_label: MachineLabel,
        proof_provider: Arc<dyn LocalSessionProofProvider>,
    ) -> Self {
        Self {
            supervisor,
            machine,
            machine_label,
            proof_provider,
        }
    }

    async fn resolve(
        &self,
        request: &WakeDeliveryRequest,
    ) -> Result<(SessionRef, NoticeRun), WakeHandoverOutcome> {
        use WakeHandoverOutcome::{Deferred, Refused};
        check_generation(&self.machine, self.proof_provider.as_ref(), request).await?;
        let id = SessionId::try_from(request.target.session_id.as_str().to_owned())
            .map_err(|_| Refused(MessageRefusal::UnknownSession))?;
        let mut owners = self
            .supervisor
            .inner
            .bindings
            .iter()
            .filter(|(_, binding)| !binding.retirement.is_cancelled())
            .filter_map(|(endpoint, binding)| {
                let target = SessionRef {
                    endpoint: endpoint.clone(),
                    session_id: id.clone(),
                };
                let snapshot = binding
                    .owners
                    .existing(&target)?
                    .snapshots()
                    .borrow()
                    .clone();
                let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
                    return None;
                };
                Some((target, snapshot, generation))
            });
        let (target, snapshot, generation) = owners.next().ok_or(Deferred)?;
        if owners.next().is_some() {
            return Err(Refused(MessageRefusal::AmbiguousSession));
        }
        if notice_waits_for_session(&snapshot) {
            return Err(Deferred);
        }
        let placement = plan_placement(snapshot.turn, request.delivery)?;
        Ok((
            target,
            NoticeRun {
                owner: snapshot.owner,
                generation,
                placement,
            },
        ))
    }
}

const WAKE_PREVIEW_SCALARS: usize = 100;
const WAKE_EXPANSION: &str = " 📖 Load full message → ";

fn render_wake_notice(
    machine: &MachineId,
    machine_label: &MachineLabel,
    request: &WakeDeliveryRequest,
) -> Option<String> {
    let link = RouterLink::new(
        ProtocolMachineId::try_from(machine.as_str().to_owned()).ok()?,
        PushId::try_from(request.message_id.as_str().to_owned()).ok()?,
    );
    let text = request.text.as_str();
    let total = text.chars().count();
    let mut preview: String = text.chars().take(WAKE_PREVIEW_SCALARS).collect();
    let mut shown = total.min(WAKE_PREVIEW_SCALARS);
    let original_label = machine_label.as_str();
    let mut label = original_label.to_owned();
    loop {
        let mut machine = escape_notice_field(&label).replace(" @", " \\u{40}");
        if label.len() < original_label.len() {
            machine.push('…');
        }
        let escaped = escape_notice_field(&preview);
        let omitted = total - shown;
        let line = if omitted == 0 {
            format!("⏰ Router wake @{machine} · \"{escaped}\" · {link}")
        } else {
            format!("⏰ Router wake @{machine} · \"{escaped}…\" (+{omitted}){WAKE_EXPANSION}{link}")
        };
        if line.len() <= MAX_PUSH_LINE_BYTES {
            return Some(line);
        }
        if label.chars().nth(1).is_some() {
            label.pop();
        } else if preview.pop().is_some() {
            shown -= 1;
        } else {
            return None;
        }
    }
}

fn escape_notice_field(field: &str) -> String {
    // A literal expansion prompt in a label or body is part of the preview.
    escape_push_line_field(field).replace(WAKE_EXPANSION, " \\u{1f4d6} Load full message → ")
}

async fn check_generation(
    machine: &MachineId,
    provider: &dyn LocalSessionProofProvider,
    request: &WakeDeliveryRequest,
) -> Result<(), WakeHandoverOutcome> {
    use WakeHandoverOutcome::{Deferred, Refused};
    if &request.target.machine_id != machine {
        return Err(Refused(MessageRefusal::UnknownSession));
    }
    let Some(expected) = &request.generation_guard else {
        return Ok(());
    };
    let caller = AdmittedLocalSession::admitted_by_local_session_directory(request.target.clone());
    match provider.proof_for(&caller).await {
        Ok(Some(proof)) if &proof.central_session_id == expected => Ok(()),
        Ok(Some(_) | None) => Err(Refused(MessageRefusal::UnknownSession)),
        Err(_) => Err(Deferred),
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
        Ok(InputAcceptance::Unsent { .. } | InputAcceptance::QueuePlanChanged) => Ok(Deferred),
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
