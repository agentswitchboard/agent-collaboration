//! Settle failed-owner callers and start the registry's successor.

use super::{SessionOwnerAddress, SessionOwnerDoor};
#[cfg(test)]
use crate::session_owner_preparation_fixture::ControllerPanic;
use crate::{
    session_owner_calls::{PendingReplyKind, SessionOwnerCalls, SettingHolds, SettingSeed},
    session_owner_execution::SessionOwnerExecution,
    session_owner_registry::{FailedOwnerSettlement, owner_proved_unsent},
    session_store_lane::SessionStoreSettlement,
};
use acp_client_runtime::session_owner_task::{
    OwnerCommandRefusal, SessionOwnerPorts, SessionOwnerTask,
};
use collaboration_protocol::SessionRef;
use provider_session_machines::session_owner::{
    CloseOutcome, EffectInProgress, OwnerEvidence, RemoteEffect, RestoreDisposition,
    RestoreFailure, RestorePhase, RestoreResult, RevokeReason, RunAttempt, SessionOwnerCommand,
    SessionOwnerRefusal, SessionOwnerReply, UnresolvedSettingSnapshot,
};
use provider_session_machines::{
    session_lifecycle_machine::LoadAttempt,
    session_setting_machine::{SettingApplication, SettingValueId, UnresolvedCause},
};
use session_event_model::InputId;
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::oneshot;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

pub(super) struct CallsStopGuard(Option<Arc<SessionOwnerCalls>>);

impl CallsStopGuard {
    pub(super) fn new(calls: &Arc<SessionOwnerCalls>) -> Self {
        Self(Some(calls.clone()))
    }

    pub(super) fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for CallsStopGuard {
    fn drop(&mut self) {
        if let Some(calls) = self.0.take() {
            calls.stop();
        }
    }
}

/// Join before replacing the owner. Unpublished wakes have returned their senders by then.
pub(super) async fn run_supervised_attempt(
    tasks: &TaskTracker,
    task: SessionOwnerTask,
    ports: impl SessionOwnerPorts + Send + 'static,
    stop: CancellationToken,
) -> Result<(), ()> {
    match tasks.spawn(task.run(ports, stop)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            tracing::debug!(%error, "provider session owner failed");
            Err(())
        }
        Err(error) => {
            tracing::error!(
                panicked = error.is_panic(),
                cancelled = error.is_cancelled(),
                "provider session owner task stopped"
            );
            Err(())
        }
    }
}

impl SessionOwnerDoor {
    pub(crate) fn install_approval_binding_hook(
        &self,
        hook: switchboard_approval_custody::SessionOwnerApprovalBindings<
            SessionRef,
            crate::session_owner_registry::ApprovalRunKey,
        >,
    ) {
        self.registry.install_approval_binding_hook(hook);
    }

    pub(crate) fn retire_approval_binding(&self, target: &SessionRef) {
        self.registry.retire_approval_binding(target);
    }

    #[cfg(test)]
    pub(crate) fn simulate_stale_run_close_for_test(
        &self,
        target: &SessionRef,
        incarnation: provider_session_machines::session_owner::OwnerIncarnation,
        generation: provider_session_machines::SessionGeneration,
    ) -> bool {
        self.registry
            .close_approval_run_for_test(target, incarnation, generation)
    }

    pub(super) fn run_registered(
        self: &Arc<Self>,
        target: SessionRef,
        mut task: SessionOwnerTask,
        mut ports: SessionOwnerExecution,
        mut owner: Arc<SessionOwnerAddress>,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    ) {
        let weak = Arc::downgrade(self);
        let stop = self.shutdown.clone();
        let tasks = self.tasks.clone();
        self.tasks.spawn(async move {
            loop {
                let mut guard = CallsStopGuard::new(&owner.calls);
                if run_supervised_attempt(&tasks, task, ports, stop.clone())
                    .await
                    .is_ok()
                {
                    return;
                }
                debug_assert!(
                    owner.snapshots().has_changed().is_err(),
                    "recovery requires a stopped publisher"
                );
                #[cfg(test)]
                owner.preparation_fixture.wait_before_recovery().await;
                let Some((next_task, next_ports, next_owner)) = weak
                    .upgrade()
                    .and_then(|door| door.recover_session(&target, &owner, work_roots.clone()))
                else {
                    return;
                };
                guard.disarm();
                task = next_task;
                ports = next_ports;
                owner = next_owner;
            }
        });
    }

    pub(super) fn recover_session(
        &self,
        target: &SessionRef,
        previous: &Arc<SessionOwnerAddress>,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    ) -> Option<(
        SessionOwnerTask,
        SessionOwnerExecution,
        Arc<SessionOwnerAddress>,
    )> {
        if self.shutdown.is_cancelled() {
            return None;
        }
        #[cfg(test)]
        if self.preparation_fixture.take_replacement_refusal() {
            return None;
        }
        #[cfg(test)]
        self.preparation_fixture.panic_at(ControllerPanic::Recovery);
        let failed = previous.owner.address.incarnation;
        let asked_inputs = previous
            .calls
            .outstanding_inputs()
            .into_iter()
            .map(|input| input.input)
            .chain(previous.calls.outstanding_setting_inputs())
            .collect();
        let FailedOwnerSettlement {
            replacement,
            handover,
            slot_evidence,
            ..
        } = self
            .registry
            .replace_failed_with(
                target,
                failed,
                self.connection,
                asked_inputs,
                |incarnation, inputs| self.provider.give_up_owner(incarnation, inputs),
            )
            .ok()?;
        let registered = self
            .registry
            .session(target)
            .filter(|session| session.owner.address == replacement.owner.address)?;
        let (successor, ports) = self
            .prepare_adopted(target.clone(), registered, None, Some(failed), work_roots)
            .ok()?;
        let seeds = recovery_seeds(previous, &slot_evidence);
        let seed_acks = enqueue_seeds(&successor, seeds)?;
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(target.clone(), successor.clone());
        #[cfg(test)]
        self.preparation_fixture.observe_installed_replacement();

        let callers = previous.calls.clone();
        #[cfg(test)]
        let pause = self.preparation_fixture.clone();
        let settlement_guard = CallsStopGuard::new(&callers);
        self.tasks.spawn(async move {
            let mut guard = settlement_guard;
            for ack in seed_acks {
                match ack.await {
                    Ok(Ok(())) => {}
                    Err(_) => tracing::debug!("replacement stopped before acknowledging its seed"),
                    Ok(Err(refusal)) => {
                        tracing::error!(?refusal, "new session owner refused a recovery seed");
                        debug_assert!(false, "unexpected seed refusal: {refusal:?}");
                    }
                }
            }
            let mut results = BTreeMap::new();
            for (marked, ticket) in handover.cleanups {
                let saved = matches!(
                    ticket.wait().await,
                    Ok(SessionStoreSettlement::Operation(_)
                        | SessionStoreSettlement::MarkNeverWritten)
                );
                results.insert(marked.input, saved);
            }
            #[cfg(test)]
            if let Some(release) = pause.hold_recovery() {
                let _test_withdrew_pause = release.await;
            }
            #[cfg(test)]
            pause.panic_at(ControllerPanic::Settlement);
            settle_recovered_callers(&callers, &slot_evidence, results);
            guard.disarm();
        });
        Some((replacement.task, ports, successor))
    }

    #[cfg(test)]
    pub(crate) fn settle_recovered_callers_for_test(
        callers: &Arc<SessionOwnerCalls>,
        evidence: &OwnerEvidence,
        saved: BTreeMap<InputId, bool>,
    ) {
        settle_recovered_callers(callers, evidence, saved);
    }
}

fn settle_recovered_callers(
    callers: &Arc<SessionOwnerCalls>,
    evidence: &OwnerEvidence,
    mut saved_by_input: BTreeMap<InputId, bool>,
) {
    for input in callers.outstanding_inputs() {
        let saved = saved_by_input.remove(&input.input).unwrap_or(false);
        let reply = if owner_proved_unsent(evidence.get(&input.input)) {
            SessionOwnerReply::InputUnsent {
                input,
                reason: RevokeReason::ConnectionLost,
            }
        } else {
            SessionOwnerReply::InputFinished {
                input,
                remote: RemoteEffect::Unknown,
            }
        };
        callers.settle(reply, saved, None);
    }
    settle_non_inputs(callers, evidence);
    // Any remaining cancellation lacks a definite receipt. Closing it reports unknown.
    callers.stop();
}

fn settle_non_inputs(callers: &Arc<SessionOwnerCalls>, evidence: &OwnerEvidence) {
    let pending_replies = callers.pending_non_inputs();
    for pending in pending_replies.iter().cloned() {
        let reply = match pending {
            PendingReplyKind::Setting { input, setting, .. } => {
                if owner_proved_unsent(evidence.get(&input)) {
                    SessionOwnerReply::SettingNotSent {
                        setting,
                        refusal: SessionOwnerRefusal::EffectInProgress(
                            EffectInProgress::ProviderDisconnected,
                        ),
                    }
                } else {
                    SessionOwnerReply::SettingFinished {
                        setting,
                        remote: RemoteEffect::Unknown,
                        saved: false,
                    }
                }
            }
            PendingReplyKind::Close { run } => SessionOwnerReply::CloseFinished {
                run,
                outcome: CloseOutcome::OutcomeUnknown,
            },
            PendingReplyKind::Restore { attempt } => {
                SessionOwnerReply::RestoreFinished(retired_restore(attempt))
            }
            PendingReplyKind::Untyped | PendingReplyKind::Input => continue,
        };
        callers.settle(reply, false, None);
    }
    debug_assert!(
        callers
            .pending_non_inputs()
            .iter()
            .all(|pending| !pending_replies.contains(pending)),
        "a typed waiter survived failed-owner settlement"
    );
    for (run, sender) in callers.take_dependent_restores() {
        let _caller_gone = sender.send(retired_restore(run));
    }
}

fn retired_restore(attempt: RunAttempt<LoadAttempt>) -> RestoreResult {
    RestoreResult {
        attempt,
        phase: RestorePhase::Attempted,
        disposition: RestoreDisposition::Retired {
            failure: RestoreFailure::OutcomeUnknown,
            remote: RemoteEffect::Unknown,
        },
        observed: BTreeMap::new(),
        replay: None,
    }
}

fn next_attempt() -> SettingApplication {
    SettingApplication(Uuid::now_v7())
}

fn recovery_seeds(previous: &SessionOwnerAddress, evidence: &OwnerEvidence) -> SettingHolds {
    let snapshots = previous.snapshots();
    let snapshot = snapshots.borrow();
    let mut seeds = previous.calls.seeded_setting_holds();
    // A published seed has handed authority to the cell, even after a later Set or Accept.
    seeds
        .settings
        .retain(|_, seed| !snapshot.applied_setting_seeds.contains(&seed.attempt.0));
    seeds.keep_fast_off = seeds
        .keep_fast_off
        .filter(|id| !snapshot.applied_setting_seeds.contains(&id.0));
    if snapshot.keep_fast_off {
        seeds.keep_fast_off = Some(next_attempt());
    }
    for (&kind, hold) in &snapshot.unresolved_settings {
        seeds.settings.insert(
            kind,
            SettingSeed {
                attempt: next_attempt(),
                hold: hold.clone(),
                requested: None,
            },
        );
    }

    let mut pending = BTreeMap::new();
    for entry in previous.calls.pending_non_inputs() {
        if let PendingReplyKind::Setting {
            input,
            setting,
            requested,
        } = entry
        {
            // A queued, unsent change must never mask a take of the same kind.
            let request = pending.entry(setting.kind).or_insert(None);
            if !owner_proved_unsent(evidence.get(&input)) {
                *request = Some(requested);
            }
        }
    }
    for (&kind, observed) in &snapshot.in_flight_settings {
        // An internal companion change may have no caller of its own.
        if !matches!(pending.get(&kind), Some(None)) {
            seeds
                .settings
                .insert(kind, unknown_seed(observed.clone(), None));
        }
    }
    for (kind, requested) in pending {
        if let Some(value) = requested {
            let observed = seeds
                .settings
                .get(&kind)
                .map(|seed| seed.hold.observed.clone())
                .or_else(|| match &snapshot.settings.get(&kind)?.value {
                    provider_session_machines::session_owner::ObservedSetting::Confirmed(value)
                    | provider_session_machines::session_owner::ObservedSetting::LastConfirmed(
                        value,
                    ) => Some(value.clone()),
                    provider_session_machines::session_owner::ObservedSetting::Unknown => None,
                })
                .unwrap_or_else(|| SettingValueId(String::new()));
            seeds
                .settings
                .insert(kind, unknown_seed(observed, Some(value)));
        }
    }
    seeds
}

fn unknown_seed(observed: SettingValueId, requested: Option<SettingValueId>) -> SettingSeed {
    SettingSeed {
        attempt: next_attempt(),
        hold: UnresolvedSettingSnapshot {
            cause: UnresolvedCause::OutcomeUnknown,
            observed,
        },
        requested,
    }
}

type SeedAck = oneshot::Receiver<Result<(), OwnerCommandRefusal>>;

fn enqueue_seeds(successor: &SessionOwnerAddress, seeds: SettingHolds) -> Option<Vec<SeedAck>> {
    let mut acks = Vec::new();
    let owner = &successor.owner;
    successor.calls.record_seeded_setting_holds(seeds.clone());
    for (kind, seed) in seeds.settings {
        let command = SessionOwnerCommand::SeedSettingHold {
            kind,
            cause: seed.hold.cause,
            observed: seed.hold.observed,
            attempt: seed.attempt,
            requested: seed.requested,
        };
        acks.push(owner.handle.try_submit(owner.address, command).ok()?);
    }
    if let Some(attempt) = seeds.keep_fast_off {
        acks.push(
            owner
                .handle
                .try_submit(
                    owner.address,
                    SessionOwnerCommand::SeedKeepFastOff { attempt },
                )
                .ok()?,
        );
    }
    Some(acks)
}

impl Drop for SessionOwnerDoor {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}
