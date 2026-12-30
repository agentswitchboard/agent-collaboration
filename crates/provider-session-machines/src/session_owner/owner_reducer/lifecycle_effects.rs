use super::{OwnerRejection, OwnerResult, OwnerTransition};
use crate::session_cell_machine::{SessionCellEffect, SessionCellEvent};
use crate::session_lifecycle_machine::{
    CloseAttempt, ClosePhase, LoadAttempt, RestoreVia, SessionLifecycle,
};
use crate::session_owner::OwnerSetting;
use crate::session_owner::{
    AcceptedRunSettings, AuthorizationStatus, CloseRequest, EffectInProgress, ObservationCause,
    ObservedSetting, OwnerEffect, PreparationStage, PreparedSetup, RestoreDisposition,
    RestoreFailure, RestoreLoadReadback, RestoreModeOutcome, RestorePhase, RestorePreparation,
    RestoreResult, RouteRetirement, SettingEvidence, TurnMembership,
};
use crate::session_owner::{
    CloseOutcome, PendingRestore, RemoteEffect, RestoreFailureStage, RestoreWait, RestoredMode,
    RunAttempt, SessionDeadline, SessionOwnerEffect, SessionOwnerRefusal, SessionOwnerReply,
    SessionPublication, SessionStoreRequest, SessionWireRequest, WireOutcome,
};
use crate::session_setting_machine::{SessionSettingEvent, SettingValueId};
use crate::session_turn_machine::{SessionTurn, SessionTurnEffect};
use crate::{ProviderSettingKind, ProviderSettingsCatalog, SessionGeneration};
use std::sync::Arc;
use switchboard_harness_contracts::ReplayCompleteness;

impl PendingRestore {
    pub(super) const fn run(self) -> RunAttempt<LoadAttempt> {
        match self {
            Self::Setup { run, .. }
            | Self::Wire { run, .. }
            | Self::Mode { run, .. }
            | Self::FastOff { run, .. }
            | Self::Preparing { run, .. }
            | Self::Activating { run, .. } => run,
        }
    }

    pub(super) const fn wait(self) -> RestoreWait {
        match self {
            Self::Setup { .. } => RestoreWait::Setup,
            Self::Wire { .. } => RestoreWait::Wire,
            Self::Mode { .. } => RestoreWait::Mode,
            Self::FastOff { .. } => RestoreWait::FastOff,
            Self::Preparing { .. } | Self::Activating { .. } => RestoreWait::Preparation,
        }
    }

    pub(super) const fn remote(self) -> RemoteEffect {
        match self {
            Self::Setup { .. } => RemoteEffect::None,
            Self::Wire { .. } => RemoteEffect::Unknown,
            Self::Mode { .. }
            | Self::FastOff { .. }
            | Self::Preparing { .. }
            | Self::Activating { .. } => RemoteEffect::Applied,
        }
    }
}

impl OwnerTransition {
    pub(super) fn start_restore(&mut self, attempt: LoadAttempt, via: RestoreVia) -> OwnerResult {
        self.start_restore_after_queue_evidence(attempt, via, None)
    }

    pub(super) fn start_restore_after_queue_evidence(
        &mut self,
        attempt: LoadAttempt,
        via: RestoreVia,
        after_queue_evidence: Option<uuid::Uuid>,
    ) -> OwnerResult {
        if !self.next.ports.connection_alive {
            return Err(SessionOwnerRefusal::EffectInProgress(
                EffectInProgress::ProviderDisconnected,
            )
            .into());
        }
        if self.next.ports.create.is_some() {
            return Err(SessionOwnerRefusal::EffectInProgress(EffectInProgress::Create).into());
        }
        self.cell_move(SessionCellEvent::LoadRequested { attempt, via })?;
        self.next.ports.observed.clear();
        // Frame positions are connection-local. Begin each new run with
        // the fresh opening catalogue, never the previous run's positions.
        self.next.ports.settings_catalogue = None;
        self.next.ports.last_confirmed_catalogue = None;
        self.next.ports.router_auto = false.into();
        self.next.ports.mode_reason = None;
        self.next.ports.admitted_inputs.clear();
        self.next.ports.replay.clear();
        self.next.ports.replay_completeness = None;
        self.next.ports.route_ready = false;
        self.next.ports.fast_reapply = None;
        let Some(generation) = self.next.cell.run_generation() else {
            return Err(OwnerRejection::IgnoredLate);
        };
        let run = RunAttempt {
            generation,
            attempt,
        };
        if after_queue_evidence.is_none() {
            self.release(SessionOwnerEffect::Store(
                SessionStoreRequest::ReadRestoreSetup(run),
            ));
        }
        self.wait_for_restore(PendingRestore::Setup {
            run,
            via,
            after_queue_evidence,
        });
        Ok(())
    }

    pub(super) fn release_cold_restore(
        &mut self,
        input: &super::super::OwnerInput,
        recorded: bool,
    ) -> OwnerResult {
        let Some(PendingRestore::Setup {
            run,
            via,
            after_queue_evidence: Some(operation),
        }) = self.next.restore
        else {
            return Ok(());
        };
        if operation != input.operation || run.generation != input.generation {
            return Ok(());
        }
        if !recorded {
            return self.fail_loading(run, RestoreFailureStage::Setup, RemoteEffect::None);
        }
        self.next.restore = Some(PendingRestore::Setup {
            run,
            via,
            after_queue_evidence: None,
        });
        self.release(SessionOwnerEffect::Store(
            SessionStoreRequest::ReadRestoreSetup(run),
        ));
        Ok(())
    }

    pub(super) fn restore_setup_read(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        outcome: Result<(), RestoreFailure>,
    ) -> OwnerResult {
        let Some(PendingRestore::Setup {
            run: pending,
            via,
            after_queue_evidence: None,
        }) = self.next.restore
        else {
            return Err(OwnerRejection::IgnoredLate);
        };
        if pending != run {
            return Err(OwnerRejection::IgnoredLate);
        }
        if let Err(failure) = outcome {
            self.retire_loading(run, RestoreFailureStage::Setup, RemoteEffect::None, failure)
        } else {
            self.release(SessionOwnerEffect::Wire(SessionWireRequest::Restore {
                run,
                via,
            }));
            self.wait_for_restore(PendingRestore::Wire { run, via });
            Ok(())
        }
    }

    pub(super) fn restore_on_wire(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        outcome: WireOutcome<RestoreLoadReadback>,
        replay: Option<ReplayCompleteness>,
    ) -> OwnerResult {
        let Some(PendingRestore::Wire { run: pending, via }) = self.next.restore else {
            return Err(OwnerRejection::IgnoredLate);
        };
        if pending != run {
            return Err(OwnerRejection::IgnoredLate);
        }
        let RestoreLoadReadback {
            catalogue,
            router_auto_requested,
            mode,
            fast_on,
        } = match outcome {
            WireOutcome::Confirmed(readback) => readback,
            WireOutcome::Refused => {
                return self.fail_loading(run, RestoreFailureStage::Wire, RemoteEffect::None);
            }
            WireOutcome::Unknown => {
                return self.fail_loading(run, RestoreFailureStage::Wire, RemoteEffect::Unknown);
            }
        };
        if (via == RestoreVia::Load) != replay.is_some() {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.next.ports.replay_completeness = replay;
        self.accept_catalogue(Arc::clone(&catalogue), None)?;
        self.next.ports.router_auto = router_auto_requested.into();
        self.next.ports.fast_reapply = fast_on.map(|application| OwnerSetting {
            change: RunAttempt {
                generation: run.generation,
                attempt: application,
            },
            kind: ProviderSettingKind::Fast,
        });
        match mode {
            RestoredMode::Observed => self.after_restore_mode(run, via, true),
            RestoredMode::NotOffered { current } => {
                self.record_restore_mode(current, Some(ObservationCause::NotOffered));
                self.after_restore_mode(run, via, false)
            }
            RestoredMode::Reapply { application, value } => {
                if self.setting_fenced(ProviderSettingKind::Mode) {
                    self.record_restore_mode(None, Some(ObservationCause::NoAnswer));
                    return self.after_restore_mode(run, via, false);
                }
                let setting = OwnerSetting {
                    change: RunAttempt {
                        generation: run.generation,
                        attempt: application,
                    },
                    kind: ProviderSettingKind::Mode,
                };
                self.next
                    .ports
                    .restore_setting_fences
                    .insert(setting.kind, (run, setting));
                self.next.ports.latest_setting.insert(setting.kind, setting);
                self.release(SessionOwnerEffect::Wire(SessionWireRequest::RestoreMode {
                    run,
                    setting,
                    value,
                    catalogue,
                }));
                self.wait_for_restore(PendingRestore::Mode { run, via });
                Ok(())
            }
        }
    }

    pub(super) fn restore_mode_on_wire(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        outcome: RestoreModeOutcome,
        catalogue: Option<Arc<ProviderSettingsCatalog>>,
    ) -> OwnerResult {
        self.release_restore_fence(run, setting, ProviderSettingKind::Mode)?;
        match self.next.restore {
            Some(PendingRestore::Mode { run: pending, via }) if pending == run => {
                let (current, cause) = match outcome {
                    RestoreModeOutcome::Confirmed(value) => (Some(value), None),
                    RestoreModeOutcome::Refused { current } => {
                        (current, Some(ObservationCause::Refused))
                    }
                    RestoreModeOutcome::ReportedOther(value) => {
                        (Some(value), Some(ObservationCause::ReportedOther))
                    }
                    RestoreModeOutcome::FellBack(value) => {
                        (Some(value), Some(ObservationCause::FellBack))
                    }
                    RestoreModeOutcome::Unconfirmed => (None, Some(ObservationCause::Unconfirmed)),
                };
                if let Some(reply) = catalogue {
                    let merged = self.merged_readback(reply);
                    if cause == Some(ObservationCause::FellBack) {
                        self.next.ports.mode_reason =
                            Some(super::super::PermissionModeReason::AgentFellBack);
                    }
                    self.accept_catalogue(merged, cause.map(|cause| (setting.kind, cause)))?;
                    self.after_restore_mode(run, via, true)
                } else {
                    let confirmed = current.is_some();
                    self.record_restore_mode(current, cause);
                    self.after_restore_mode(run, via, confirmed)
                }
            }
            _ => match outcome {
                RestoreModeOutcome::Confirmed(value)
                | RestoreModeOutcome::ReportedOther(value)
                | RestoreModeOutcome::FellBack(value) => {
                    self.observe_late_restore_setting(run, setting, value, catalogue)
                }
                RestoreModeOutcome::Refused { .. } | RestoreModeOutcome::Unconfirmed => Ok(()),
            },
        }
    }

    fn after_restore_mode(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        via: RestoreVia,
        mode_confirmed: bool,
    ) -> OwnerResult {
        if !mode_confirmed {
            self.next
                .ports
                .observed
                .entry(crate::ProviderSettingKind::Mode)
                .or_insert(SettingEvidence {
                    value: ObservedSetting::Unknown,
                    cause: Some(ObservationCause::Unconfirmed),
                });
        }
        if self.next.cell.keep_fast_off
            && let Some(setting) = self.next.ports.fast_reapply.take()
        {
            if self.setting_fenced(ProviderSettingKind::Fast) {
                return self.finish_fast_off(
                    run,
                    setting,
                    via,
                    SettingEvidence {
                        value: ObservedSetting::Unknown,
                        cause: Some(ObservationCause::Unconfirmed),
                    },
                );
            }
            self.next
                .ports
                .restore_setting_fences
                .insert(setting.kind, (run, setting));
            self.release(SessionOwnerEffect::Wire(
                SessionWireRequest::RestoreFastOff {
                    run,
                    setting,
                    catalogue: self.restore_catalogue()?,
                },
            ));
            self.wait_for_restore(PendingRestore::FastOff { run, setting, via });
            Ok(())
        } else {
            self.begin_host_prepare(run, via)
        }
    }

    fn restore_catalogue(&self) -> Result<Arc<ProviderSettingsCatalog>, OwnerRejection> {
        self.next
            .ports
            .settings_catalogue
            .clone()
            .ok_or(OwnerRejection::IgnoredLate)
    }

    fn record_restore_mode(
        &mut self,
        current: Option<SettingValueId>,
        cause: Option<ObservationCause>,
    ) {
        if cause == Some(ObservationCause::FellBack) {
            self.next.ports.mode_reason = Some(super::super::PermissionModeReason::AgentFellBack);
        }
        self.next.ports.observed.insert(
            ProviderSettingKind::Mode,
            SettingEvidence {
                value: current.map_or(ObservedSetting::Unknown, ObservedSetting::Confirmed),
                cause,
            },
        );
    }

    fn release_restore_fence(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        kind: ProviderSettingKind,
    ) -> OwnerResult {
        if self.next.ports.restore_setting_fences.get(&kind) != Some(&(run, setting)) {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.next.ports.restore_setting_fences.remove(&kind);
        Ok(())
    }

    fn finish_fast_off(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        via: RestoreVia,
        observation: SettingEvidence,
    ) -> OwnerResult {
        if matches!(observation.value, ObservedSetting::Unknown)
            && matches!(
                observation.cause,
                Some(ObservationCause::NoAnswer | ObservationCause::Unconfirmed)
            )
        {
            let application = setting.change.attempt;
            self.cell_move(SessionCellEvent::Setting {
                initial: None,
                kind: ProviderSettingKind::Fast,
                event: SessionSettingEvent::SetRequested {
                    to: SettingValueId("off".to_owned()),
                    application,
                },
            })?;
            self.cell_move(SessionCellEvent::Setting {
                initial: None,
                kind: ProviderSettingKind::Fast,
                event: SessionSettingEvent::OutcomeUnknown { application },
            })?;
            self.next
                .ports
                .latest_setting
                .insert(ProviderSettingKind::Fast, setting);
        }
        self.next
            .ports
            .observed
            .insert(ProviderSettingKind::Fast, observation);
        self.begin_host_prepare(run, via)
    }

    fn begin_host_prepare(&mut self, run: RunAttempt<LoadAttempt>, via: RestoreVia) -> OwnerResult {
        let catalogue = self.restore_catalogue()?;
        self.effects.push(OwnerEffect::PrepareRoute(run));
        self.release(SessionOwnerEffect::PrepareHost { run, catalogue });
        self.wait_for_restore(PendingRestore::Preparing { run, via });
        Ok(())
    }

    pub(super) fn restore_preparation(&mut self, progress: RestorePreparation) -> OwnerResult {
        let run = match &progress {
            RestorePreparation::RouteReady(run)
            | RestorePreparation::Activation { run, .. }
            | RestorePreparation::HostReady { run, .. }
            | RestorePreparation::FastOff { run, .. }
            | RestorePreparation::Failed { run, .. } => *run,
        };
        if let RestorePreparation::FastOff {
            setting,
            observation,
            catalogue,
            ..
        } = progress
        {
            self.release_restore_fence(run, setting, ProviderSettingKind::Fast)?;
            if let Some(PendingRestore::FastOff {
                run: pending, via, ..
            }) = self.next.restore
                && pending == run
            {
                if let Some(reply) = catalogue {
                    let merged = self.merged_readback(reply);
                    self.accept_catalogue(
                        merged,
                        observation.cause.map(|cause| (setting.kind, cause)),
                    )?;
                    return self.begin_host_prepare(run, via);
                }
                return self.finish_fast_off(run, setting, via, observation);
            }
            if let ObservedSetting::Confirmed(value) = observation.value {
                return self.observe_late_restore_setting(run, setting, value, catalogue);
            }
            return Ok(());
        }
        let pending = self
            .next
            .restore
            .filter(|pending| pending.run() == run)
            .ok_or(OwnerRejection::IgnoredLate)?;
        match (pending, progress) {
            (
                PendingRestore::Preparing { via, .. },
                RestorePreparation::HostReady { capabilities, .. },
            ) => {
                self.next.ports.setup = Some(PreparedSetup {
                    capabilities,
                    settings: self.restore_catalogue()?.to_session_settings(),
                });
                if self.next.ports.route_ready {
                    self.activate_restore(run, via)
                } else {
                    Ok(())
                }
            }
            (PendingRestore::Preparing { via, .. }, RestorePreparation::RouteReady(_)) => {
                self.next.ports.route_ready = true;
                if self.next.ports.setup.is_some() {
                    self.activate_restore(run, via)
                } else {
                    Ok(())
                }
            }
            (
                PendingRestore::Activating { via, .. },
                RestorePreparation::Activation { result, .. },
            ) => match result {
                Ok(()) => self.commit_restore(run, via),
                Err(_) => self.fail_restore(
                    run,
                    RestoreFailure::LocalPrerequisite {
                        stage: PreparationStage::Route,
                    },
                    RemoteEffect::Applied,
                ),
            },
            (
                PendingRestore::Preparing { .. }
                | PendingRestore::Mode { .. }
                | PendingRestore::FastOff { .. },
                RestorePreparation::Failed { stage, .. },
            ) => self.fail_restore(
                run,
                RestoreFailure::LocalPrerequisite { stage },
                RemoteEffect::Applied,
            ),
            _ => Err(OwnerRejection::IgnoredLate),
        }
    }

    fn activate_restore(&mut self, run: RunAttempt<LoadAttempt>, via: RestoreVia) -> OwnerResult {
        let accepted = AcceptedRunSettings {
            catalogue: self.restore_catalogue()?,
            router_auto_requested: self.next.ports.router_auto.is_requested(),
        };
        self.next.restore = Some(PendingRestore::Activating { run, via });
        self.effects
            .push(OwnerEffect::ActivateRestored { run, accepted });
        Ok(())
    }

    fn commit_restore(&mut self, run: RunAttempt<LoadAttempt>, via: RestoreVia) -> OwnerResult {
        self.cell_move(SessionCellEvent::Loaded {
            attempt: run.attempt,
        })?;
        self.next.restore = None;
        self.next.ports.unattributed_running = false;
        self.release(SessionOwnerEffect::Publish(SessionPublication::Activated {
            run,
            via,
        }));
        let replay = self.next.ports.replay_completeness.take();
        self.settle_restore(RestoreResult {
            attempt: run,
            phase: RestorePhase::Attempted,
            disposition: RestoreDisposition::Restored {
                earlier_unanswered: self.next.cell.last_unanswered_restore.is_some(),
            },
            observed: self.next.ports.observed.clone(),
            replay,
        });
        if self.next.cell.settings_held() {
            return self
                .retire_waiting_inputs(crate::session_owner::RevokeReason::SettingsUnresolved);
        }
        self.drive_prompt_line()
    }

    fn wait_for_restore(&mut self, pending: PendingRestore) {
        self.next.restore = Some(pending);
        self.release(SessionOwnerEffect::ArmDeadline(SessionDeadline::Restore {
            run: pending.run(),
            wait: pending.wait(),
        }));
    }
}

#[path = "lifecycle/run_retirement.rs"]
mod run_retirement;
