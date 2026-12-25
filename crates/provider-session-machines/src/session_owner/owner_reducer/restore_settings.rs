//! Reapply the caller's choices in order, using each preceding reply's catalogue.
use super::{OwnerRejection, OwnerResult, OwnerTransition};
use crate::session_cell_machine::SessionCellEvent;
use crate::session_lifecycle_machine::{LoadAttempt, RestoreVia};
use crate::session_owner::{
    ObservationCause, ObservedSetting, OwnerEffect, OwnerSetting, PendingRestore,
    RestoreModeOutcome, RunAttempt, SessionOwnerEffect, SessionWireRequest, SettingEvidence,
};
use crate::session_setting_machine::{SessionSettingEvent, SettingValueId};
use crate::{ProviderSettingKind, ProviderSettingsCatalog};
use std::sync::Arc;

impl OwnerTransition {
    fn record_choice_failure(
        &mut self,
        kind: ProviderSettingKind,
        cause: ObservationCause,
        current: Option<SettingValueId>,
    ) {
        self.next.ports.observed.insert(
            kind,
            SettingEvidence {
                value: current.map_or(ObservedSetting::Unknown, ObservedSetting::Confirmed),
                cause: Some(cause),
            },
        );
    }

    pub(super) fn choice_timed_out(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        via: RestoreVia,
        kind: ProviderSettingKind,
    ) -> OwnerResult {
        // Keep the attempt fenced until its exact late reply or retirement.
        self.record_choice_failure(kind, ObservationCause::NoAnswer, None);
        self.next_restore_choice(run, via)
    }

    fn restore_choice_reply(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        outcome: RestoreModeOutcome,
        catalogue: Option<Arc<ProviderSettingsCatalog>>,
    ) -> OwnerResult {
        self.release_restore_fence(run, setting, setting.kind)?;
        let via = match (self.next.restore, setting.kind) {
            (Some(PendingRestore::Model { run: pending, via }), ProviderSettingKind::Model)
            | (Some(PendingRestore::Effort { run: pending, via }), ProviderSettingKind::Effort)
                if pending == run =>
            {
                via
            }
            _ => {
                if let RestoreModeOutcome::Confirmed(value) = outcome {
                    self.observe_late_restore_setting(run, setting, value, catalogue)?;
                }
                return Ok(());
            }
        };
        if let Some(catalogue) = catalogue {
            self.next.ports.settings_catalogue = Some(catalogue);
        }
        match outcome {
            RestoreModeOutcome::Confirmed(value) => {
                self.next.ports.observed.insert(
                    setting.kind,
                    SettingEvidence {
                        value: ObservedSetting::Confirmed(value),
                        cause: None,
                    },
                );
            }
            RestoreModeOutcome::Refused { current } => {
                self.record_choice_failure(setting.kind, ObservationCause::Refused, current)
            }
            RestoreModeOutcome::FellBack(value) | RestoreModeOutcome::ReportedOther(value) => self
                .record_choice_failure(setting.kind, ObservationCause::ReportedOther, Some(value)),
            RestoreModeOutcome::Unconfirmed => {
                self.record_choice_failure(setting.kind, ObservationCause::Unconfirmed, None)
            }
        }
        self.next_restore_choice(run, via)
    }
    pub(super) fn compare_late_companions(
        &mut self,
        own: ProviderSettingKind,
        readback: &ProviderSettingsCatalog,
    ) {
        let Some(current) = self.next.ports.settings_catalogue.as_ref() else {
            return;
        };
        let fast_value = |catalogue: &ProviderSettingsCatalog| match catalogue.fast_observed() {
            crate::FastObserved::On => Some("on".to_owned()),
            crate::FastObserved::Off => Some("off".to_owned()),
            crate::FastObserved::NoOption => None,
        };
        let comparisons = [
            (
                ProviderSettingKind::Effort,
                current.effective_settings().effort,
                readback.effective_settings().effort,
            ),
            (
                ProviderSettingKind::Fast,
                fast_value(current),
                fast_value(readback),
            ),
        ];
        for (kind, previous, reported) in comparisons {
            if kind == own {
                continue;
            }
            let Some(reported) = reported else { continue };
            let shown = match self.next.ports.observed.get(&kind).map(|e| &e.value) {
                Some(ObservedSetting::Confirmed(value) | ObservedSetting::LastConfirmed(value)) => {
                    Some(value.clone())
                }
                Some(ObservedSetting::Unknown) => None,
                None => previous.map(SettingValueId),
            };
            if shown.as_ref().is_some_and(|v| v.0 == reported) {
                continue;
            }
            let cause = ObservationCause::Unconfirmed;
            self.next.ports.observed.insert(
                kind,
                SettingEvidence {
                    value: shown.map_or(ObservedSetting::Unknown, ObservedSetting::LastConfirmed),
                    cause: Some(cause),
                },
            );
            let wanted = if kind == ProviderSettingKind::Fast {
                self.next
                    .cell
                    .keep_fast_off
                    .then(|| SettingValueId("off".into()))
            } else {
                self.next.ports.restore_wanted.get(&kind).cloned()
            };
            if let Some(wanted) = wanted {
                self.next.ports.restore_wanted.insert(kind, wanted.clone());
                self.next.ports.not_restored.insert(
                    kind,
                    crate::session_owner::UnrestoredChoice { wanted, cause },
                );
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
        if matches!(
            setting.kind,
            ProviderSettingKind::Model | ProviderSettingKind::Effort
        ) {
            return self.restore_choice_reply(run, setting, outcome, catalogue);
        }
        self.release_restore_fence(run, setting, ProviderSettingKind::Mode)?;
        match self.next.restore {
            Some(PendingRestore::Mode { run: pending, via }) if pending == run => {
                if let Some(catalogue) = catalogue {
                    self.next.ports.settings_catalogue = Some(catalogue);
                }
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
                let confirmed = current.is_some();
                self.record_restore_mode(current, cause);
                self.after_restore_mode(run, via, confirmed)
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

    pub(super) fn after_restore_mode(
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
        self.next_restore_choice(run, via)
    }

    fn next_restore_choice(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        via: RestoreVia,
    ) -> OwnerResult {
        let catalogue = self.restore_catalogue()?;
        for kind in [ProviderSettingKind::Model, ProviderSettingKind::Effort] {
            let choice = match kind {
                ProviderSettingKind::Model => self.next.ports.restore_choices.model.take(),
                ProviderSettingKind::Effort => self.next.ports.restore_choices.effort.take(),
                ProviderSettingKind::Mode | ProviderSettingKind::Fast => None,
            };
            let Some((attempt, value)) = choice else {
                continue;
            };
            let cause = if self.setting_fenced(kind) {
                Some(ObservationCause::NoAnswer)
            } else if catalogue.unavailable_selection(kind, &value.0).is_some() {
                Some(ObservationCause::NotOffered)
            } else {
                None
            };
            if let Some(cause) = cause {
                let current = if cause == ObservationCause::NotOffered {
                    let settings = catalogue.effective_settings();
                    match kind {
                        ProviderSettingKind::Model => settings.model,
                        ProviderSettingKind::Effort => settings.effort,
                        _ => None,
                    }
                    .map(SettingValueId)
                } else {
                    None
                };
                self.record_choice_failure(kind, cause, current);
                continue;
            }
            let setting = OwnerSetting {
                change: RunAttempt {
                    generation: run.generation,
                    attempt,
                },
                kind,
            };
            self.next
                .ports
                .restore_setting_fences
                .insert(kind, (run, setting));
            self.next.ports.latest_setting.insert(kind, setting);
            self.release(SessionOwnerEffect::Wire(
                SessionWireRequest::RestoreSelection {
                    run,
                    setting,
                    value,
                    catalogue,
                },
            ));
            self.wait_for_restore(if kind == ProviderSettingKind::Model {
                PendingRestore::Model { run, via }
            } else {
                PendingRestore::Effort { run, via }
            });
            return Ok(());
        }
        // A change of model or effort can turn Fast back on.
        if let Some(attempt) = self.next.ports.restore_choices.fast_after_change.take() {
            self.next.ports.fast_reapply = (catalogue.fast_observed() == crate::FastObserved::On)
                .then_some(OwnerSetting {
                    change: RunAttempt {
                        generation: run.generation,
                        attempt,
                    },
                    kind: ProviderSettingKind::Fast,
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

    pub(super) fn restore_catalogue(&self) -> Result<Arc<ProviderSettingsCatalog>, OwnerRejection> {
        self.next
            .ports
            .settings_catalogue
            .clone()
            .ok_or(OwnerRejection::IgnoredLate)
    }

    pub(super) fn record_restore_mode(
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

    pub(super) fn release_restore_fence(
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

    pub(super) fn finish_fast_off(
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
                kind: ProviderSettingKind::Fast,
                event: SessionSettingEvent::SetRequested {
                    to: SettingValueId("off".to_owned()),
                    application,
                },
            })?;
            self.cell_move(SessionCellEvent::Setting {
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
}
