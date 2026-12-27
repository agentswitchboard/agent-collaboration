#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Hands a claimed wake to the one harness that runs its session: a managed ACP
//! session first, then a Codex app-server thread, then a Claude Code terminal.

use std::{future::Future, pin::Pin, sync::Arc};

use switchboard_coordination_ports::message_tools::{AdmittedLocalSession, MachineId};
use switchboard_message_custody::recipient_sessions::{
    DeliveryKind, RecipientSessionDirectory, SavedDelivery,
};
use switchboard_message_custody::wake_handover::{
    MessageRefusal, WakeDeliveryFuture, WakeDeliveryPort, WakeDeliveryRequest, WakeHandoverOutcome,
    WakeHandoverUncertain,
};
use switchboard_message_system::wake_tool_port::LocalSessionProofProvider;

use crate::{
    recipient_inventory_readability::InventoryReadabilityLog,
    saved_session_program::{AwakeTierPlan, SavedProgramLookup},
};

/// What one harness did with a wake it was offered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WakeTierOutcome {
    /// This harness does not run the session, so the next harness is asked.
    NotMine,
    /// This harness runs the session and its answer is final: no later harness is asked,
    /// even when the answer is a deferral.
    Handled(Result<WakeHandoverOutcome, WakeHandoverUncertain>),
}

pub(crate) type WakeTierFuture<'call> =
    Pin<Box<dyn Future<Output = WakeTierOutcome> + Send + 'call>>;

/// One harness that can take a wake. The composite has already checked the machine
/// and the generation guard, so a tier only resolves and writes.
pub(crate) trait WakeDeliveryTier: Send + Sync {
    fn offer_wake<'call>(&'call self, request: &'call WakeDeliveryRequest)
    -> WakeTierFuture<'call>;
}

/// The harnesses that can take a wake, in the order they are asked.
pub(crate) struct WakeDeliveryTiers {
    /// Present only when the Host supervises managed providers.
    pub(crate) managed_acp: Option<Arc<dyn WakeDeliveryTier>>,
    pub(crate) codex_app_server: Arc<dyn WakeDeliveryTier>,
    pub(crate) claude_peer: Arc<dyn WakeDeliveryTier>,
}

pub(crate) struct CompositeWakeDeliveryPort {
    fallback: Option<Arc<dyn switchboard_message_custody::fallback_nudge::FallbackNudgePort>>,
    saved_program: Option<SavedProgramLookup>,
    saved_program_readability: InventoryReadabilityLog,
    machine: MachineId,
    proof_provider: Arc<dyn LocalSessionProofProvider>,
    directory: Arc<dyn RecipientSessionDirectory>,
    tiers: WakeDeliveryTiers,
}

impl CompositeWakeDeliveryPort {
    pub(crate) fn with_fallback(
        mut self,
        fallback: Option<Arc<dyn switchboard_message_custody::fallback_nudge::FallbackNudgePort>>,
    ) -> Self {
        self.fallback = fallback;
        self
    }

    pub(crate) fn with_saved_program(mut self, saved_program: SavedProgramLookup) -> Self {
        self.saved_program = Some(saved_program);
        self
    }

    pub(crate) fn new(
        machine: MachineId,
        proof_provider: Arc<dyn LocalSessionProofProvider>,
        directory: Arc<dyn RecipientSessionDirectory>,
        tiers: WakeDeliveryTiers,
    ) -> Self {
        Self {
            fallback: None,
            saved_program: None,
            saved_program_readability: InventoryReadabilityLog::new("saved_session_program"),
            machine,
            proof_provider,
            directory,
            tiers,
        }
    }
}

impl WakeDeliveryPort for CompositeWakeDeliveryPort {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        Box::pin(async move {
            if request.target.machine_id != self.machine {
                return Ok(WakeHandoverOutcome::Refused(MessageRefusal::UnknownSession));
            }
            match self
                .directory
                .saved_delivery(&request.target.session_id, DeliveryKind::Wake)
                .await
            {
                SavedDelivery::Closed => {
                    return Ok(WakeHandoverOutcome::Refused(MessageRefusal::SessionClosed));
                }
                SavedDelivery::Unavailable => return Ok(WakeHandoverOutcome::Deferred),
                SavedDelivery::Unrestricted => {}
            }
            if let Err(outcome) =
                check_generation(&self.machine, self.proof_provider.as_ref(), &request).await
            {
                return Ok(outcome);
            }
            if let Some(managed) = &self.tiers.managed_acp {
                match managed.offer_wake(&request).await {
                    WakeTierOutcome::NotMine => {}
                    WakeTierOutcome::Handled(outcome) => return outcome,
                }
            }
            let program = match &self.saved_program {
                Some(lookup) => match lookup(request.target.clone()).await {
                    Ok(program) => {
                        self.saved_program_readability.record_readable();
                        program
                    }
                    Err(()) => {
                        self.saved_program_readability
                            .record_unreadable("saved_program_unreadable");
                        None
                    }
                },
                None => None,
            };
            let awake_tiers: &[&Arc<dyn WakeDeliveryTier>] =
                match AwakeTierPlan::for_program(program) {
                    AwakeTierPlan::CodexOnly => &[&self.tiers.codex_app_server],
                    AwakeTierPlan::ClaudeOnly => &[&self.tiers.claude_peer],
                    AwakeTierPlan::Neither => &[],
                    AwakeTierPlan::CodexThenClaude => {
                        &[&self.tiers.codex_app_server, &self.tiers.claude_peer]
                    }
                };
            for tier in awake_tiers {
                match tier.offer_wake(&request).await {
                    WakeTierOutcome::NotMine => {}
                    WakeTierOutcome::Handled(outcome) => return outcome,
                }
            }
            if let Some(port) = &self.fallback {
                use switchboard_message_custody::fallback_nudge::{
                    WaitingFallbackBatch, WaitingFallbackPayload,
                };
                port.enqueue_waiting(WaitingFallbackBatch {
                    target: request.target,
                    payload: WaitingFallbackPayload::Wake {
                        message_ids: vec![request.message_id],
                    },
                });
            }
            // No harness runs the session now. The wake stays waiting for a later mark.
            Ok(WakeHandoverOutcome::Deferred)
        })
    }
}

/// A wake addressed to another machine, or guarded by a Central session this session no
/// longer holds, is refused. A proof that cannot be read now defers the wake.
pub(crate) async fn check_generation(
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

#[cfg(test)]
#[path = "composite_wake_delivery_test.rs"]
pub(crate) mod tests;
