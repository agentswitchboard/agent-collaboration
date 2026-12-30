use super::publication_effects::WIRE_BUDGET;
use super::{OwnerRejection, OwnerResult, OwnerTransition};
use crate::session_lifecycle_machine::{LoadAttempt, SessionLifecycle, next_generation};
use crate::session_owner::owner_ports::CreateWireBudget;
use crate::session_owner::{
    CreateOutcome, CreateProgress, EffectInProgress, OwnerDeadline, OwnerEffect, PendingCreate,
    RemoteEffect, RestoreFailure, RestoreResult, RouteRetirement, RunAttempt, SessionOwnerEffect,
    SessionOwnerRefusal, SessionPublication, SessionWireRequest,
};
use crate::{SessionGeneration, session_cell_machine::SessionCellEvent};
use uuid::Uuid;

impl OwnerTransition {
    pub(super) fn start_create(&mut self, operation: Uuid) -> OwnerResult {
        if !matches!(self.next.lifecycle(), SessionLifecycle::NotLoaded { .. }) {
            // The registry opens a provisional owner for create. An active
            // session owner cannot receive this command through the Host.
            return Err(SessionOwnerRefusal::EffectInProgress(
                EffectInProgress::CreateOnActiveOwner,
            )
            .into());
        }
        if !self.next.ports.connection_alive {
            return Err(SessionOwnerRefusal::EffectInProgress(
                EffectInProgress::ProviderDisconnected,
            )
            .into());
        }
        if self.next.ports.create.is_some() {
            return Err(SessionOwnerRefusal::EffectInProgress(EffectInProgress::Create).into());
        }
        self.next.ports.create = Some(PendingCreate::Opening(operation));
        self.effects
            .push(OwnerEffect::Wire(SessionWireRequest::Create { operation }));
        self.arm(OwnerDeadline::Create(operation), WIRE_BUDGET);
        Ok(())
    }

    pub(super) fn create_progress(&mut self, progress: CreateProgress) -> OwnerResult {
        let operation = match &progress {
            CreateProgress::AwaitingRegistration { operation }
            | CreateProgress::ProviderId { operation, .. }
            | CreateProgress::Configured { operation, .. }
            | CreateProgress::Activated { operation, .. }
            | CreateProgress::AlreadyOwned { operation }
            | CreateProgress::Failed { operation, .. } => *operation,
        };
        let Some(pending) = self
            .next
            .ports
            .create
            .filter(|pending| pending.operation() == operation)
        else {
            return Err(OwnerRejection::IgnoredLate);
        };
        let outcome = match progress {
            CreateProgress::AwaitingRegistration { .. }
                if matches!(pending, PendingCreate::Opening(_)) =>
            {
                self.next.ports.create = Some(PendingCreate::AwaitingRegistration(operation));
                return Ok(());
            }
            CreateProgress::ProviderId { provider_id, .. } => {
                let wire_budget = match pending {
                    PendingCreate::Opening(_) => CreateWireBudget::Original,
                    PendingCreate::AwaitingRegistration(_) => {
                        self.arm(OwnerDeadline::CreateSetup(operation), WIRE_BUDGET);
                        CreateWireBudget::AfterRegistration
                    }
                    _ => return Err(OwnerRejection::IgnoredLate),
                };
                self.next.ports.create = Some(PendingCreate::Adopting {
                    operation,
                    wire_budget,
                });
                self.effects.push(OwnerEffect::AdoptProviderId {
                    operation,
                    provider_id,
                });
                return Ok(());
            }
            CreateProgress::Configured { facts, .. } => {
                let PendingCreate::Adopting { wire_budget, .. } = pending else {
                    return Err(OwnerRejection::IgnoredLate);
                };
                let SessionLifecycle::NotLoaded { last } = self.next.lifecycle() else {
                    return Err(OwnerRejection::IgnoredLate);
                };
                self.next.ports.create = Some(PendingCreate::Activating {
                    operation,
                    wire_budget,
                });
                self.effects.push(OwnerEffect::ActivateCreated {
                    operation,
                    generation: next_generation(last),
                    facts,
                });
                return Ok(());
            }
            CreateProgress::Activated { facts, .. }
                if matches!(pending, PendingCreate::Activating { .. }) =>
            {
                self.cell_move(SessionCellEvent::CreateAdmitted)?;
                let Some(run) = self.next.cell.run_generation() else {
                    return Err(OwnerRejection::IgnoredLate);
                };
                self.next.ports.unattributed_running = false;
                self.accept_catalogue(facts.catalogue, None)?;
                self.next.ports.router_auto_requested = facts.router_auto_requested;
                self.next.ports.mode_reason = facts.mode_reason;
                self.cell_move(SessionCellEvent::KeepFastOff(facts.keep_fast_off))?;
                if let Some(failed) = facts.failed_setting {
                    use crate::session_setting_machine::SessionSettingEvent;
                    self.cell_move(SessionCellEvent::Setting {
                        initial: None,
                        kind: failed.kind,
                        event: SessionSettingEvent::SetRequested {
                            to: failed.attempted,
                            application: failed.application,
                        },
                    })?;
                    let event = match failed.observation {
                        crate::session_owner::InitialSettingObservation::Unknown => {
                            use crate::session_owner::{
                                ObservationCause, ObservedSetting, SettingEvidence,
                            };
                            let observation =
                                self.next.ports.observed.entry(failed.kind).or_insert(
                                    SettingEvidence {
                                        value: ObservedSetting::Unknown,
                                        cause: None,
                                    },
                                );
                            if let ObservedSetting::Confirmed(value) = &observation.value {
                                observation.value = ObservedSetting::LastConfirmed(value.clone());
                            }
                            observation.cause = Some(ObservationCause::Unconfirmed);
                            SessionSettingEvent::OutcomeUnknown {
                                application: failed.application,
                            }
                        }
                        crate::session_owner::InitialSettingObservation::Known {
                            confirmed_current,
                        } => SessionSettingEvent::Failed {
                            application: failed.application,
                            confirmed_current,
                        },
                    };
                    self.cell_move(SessionCellEvent::Setting {
                        initial: None,
                        kind: failed.kind,
                        event,
                    })?;
                }
                self.next.ports.setup = Some(crate::session_owner::owner_ports::PreparedSetup {
                    capabilities: facts.capabilities,
                    settings: facts.settings,
                });
                self.release(SessionOwnerEffect::Publish(SessionPublication::Created(
                    run,
                )));
                CreateOutcome::Adopted(run)
            }
            CreateProgress::AlreadyOwned { .. }
                if matches!(pending, PendingCreate::Adopting { .. }) =>
            {
                CreateOutcome::SessionIdInUse
            }
            CreateProgress::Failed { remote, .. } => CreateOutcome::Failed(remote),
            _ => return Err(OwnerRejection::IgnoredLate),
        };
        self.next.ports.create = None;
        self.effects
            .push(OwnerEffect::CreateSettled { operation, outcome });
        Ok(())
    }

    pub(super) fn expire_create(&mut self, operation: Uuid) -> OwnerResult {
        self.create_progress(CreateProgress::Failed {
            operation,
            remote: RemoteEffect::Unknown,
        })
    }

    pub(super) fn depend_on_restore(
        &mut self,
        operation: Uuid,
        run: RunAttempt<LoadAttempt>,
    ) -> OwnerResult {
        if !self
            .next
            .restore
            .is_some_and(|pending| pending.run() == run)
        {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.next.ports.restore_dependents.insert(operation, run);
        Ok(())
    }

    pub(super) fn settle_restore(&mut self, result: RestoreResult) {
        self.record_terminal(crate::session_owner::SessionOwnerReply::RestoreFinished(
            result.clone(),
        ));
        self.next
            .ports
            .restore_dependents
            .retain(|&operation, run| {
                if *run == result.attempt {
                    self.effects.push(OwnerEffect::RestoreSettled {
                        operation,
                        result: result.clone(),
                    });
                    false
                } else {
                    true
                }
            });
        self.next.ports.last_restore = Some(result);
    }

    pub(super) fn connection_lost(&mut self) -> OwnerResult {
        if !self.next.ports.connection_alive {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.next.ports.connection_alive = false;
        self.next.ports.unattributed_running = false;
        self.lose_transport_authorizations()?;
        if let Some(pending) = self.next.ports.create {
            self.expire_create(pending.operation())?;
        }
        if let Some(pending) = self.next.restore {
            self.fail_restore(
                pending.run(),
                RestoreFailure::Disconnected,
                pending.remote(),
            )?;
        } else if let Some((run, _)) = self.closing() {
            self.close_deadline(run)?;
        } else if let SessionLifecycle::Live { generation } = self.next.lifecycle() {
            self.run_lost(generation, RouteRetirement::ConnectionLost)?;
        }
        self.next.ports.authorizations.clear();
        self.next.ports.restore_setting_fences.clear();
        Ok(())
    }

    pub(super) fn session_settled(&mut self, run: SessionGeneration) -> OwnerResult {
        match self.next.lifecycle() {
            SessionLifecycle::Live { generation } if generation == run => {
                self.run_lost(run, RouteRetirement::RunLost)
            }
            SessionLifecycle::Loading { generation, .. } if generation == run => {
                let pending = self.next.restore.ok_or(OwnerRejection::IgnoredLate)?;
                self.fail_loading(
                    pending.run(),
                    super::super::RestoreFailureStage::Closed,
                    pending.remote(),
                )
            }
            _ => Err(OwnerRejection::IgnoredLate),
        }
    }

    pub(super) fn run_lost(
        &mut self,
        generation: SessionGeneration,
        cause: RouteRetirement,
    ) -> OwnerResult {
        if self.next.lifecycle() != (SessionLifecycle::Live { generation }) {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.abandon_running_turn()?;
        let effects = self.cell_move(SessionCellEvent::ActorExited { generation })?;
        self.tag_waiting_inputs(generation, super::super::RevokeReason::QueueConnectionLost);
        self.apply_entry_effects(effects)?;
        self.retire_generation(generation, cause)?;
        self.release(SessionOwnerEffect::Publish(SessionPublication::Unloaded(
            generation,
        )));
        Ok(())
    }
}
