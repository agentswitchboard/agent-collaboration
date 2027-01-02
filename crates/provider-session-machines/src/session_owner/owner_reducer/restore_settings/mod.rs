//! Restore the saved selection against each new catalogue before mode and fast.
use super::{OwnerRejection, OwnerResult, OwnerTransition};
use crate::session_lifecycle_machine::{LoadAttempt, RestoreVia};
use crate::session_owner::{
    ObservationCause, ObservedSetting, OwnerSetting, PendingRestore, RemoteEffect, RestoreFailure,
    RestoreSettingOutcome, RestoredMode, RestoredSetting, RunAttempt, SessionOwnerEffect,
    SessionWireRequest, SettingEvidence,
};
use crate::session_setting_machine::SettingValueId;
use crate::{FastObserved, ProviderSettingKind, ProviderSettingsCatalog};
use std::sync::Arc;

type RestoreRun = RunAttempt<LoadAttempt>;

enum SelectionFailure {
    SharedAcrossSessions,
    NotOffered,
    NoAnswer,
    Unconfirmed,
    ReportedOther(SettingValueId),
    Rejected(String),
}

impl OwnerTransition {
    pub(super) fn clear_restore_settings(&mut self) {
        let ports = &mut self.next.ports;
        ports.restore_model = None;
        ports.restore_effort = None;
        ports.restore_mode = None;
        ports.restore_active_model = None;
        ports.restore_active_effort = None;
        ports.restore_fast_fallback = None;
        ports.fast_reapply = None;
        ports.restore_notices.clear();
    }

    pub(super) fn begin_restore_model(&mut self, run: RestoreRun, via: RestoreVia) -> OwnerResult {
        match self.next.ports.restore_model.take() {
            Some(saved) => self.begin_selection(run, via, ProviderSettingKind::Model, saved),
            None => self.begin_restore_effort(run, via),
        }
    }

    fn begin_restore_effort(&mut self, run: RestoreRun, via: RestoreVia) -> OwnerResult {
        match self.next.ports.restore_effort.take() {
            Some(saved) => self.begin_selection(run, via, ProviderSettingKind::Effort, saved),
            None => self.begin_restore_mode(run, via),
        }
    }

    fn begin_selection(
        &mut self,
        run: RestoreRun,
        via: RestoreVia,
        kind: ProviderSettingKind,
        saved: RestoredSetting,
    ) -> OwnerResult {
        let (value, application) = match saved {
            RestoredSetting::Reapply { value, application } => (value, Some(application)),
            RestoredSetting::SharedAcrossSessions { value } => (value, None),
        };
        let catalogue = self.restore_catalogue()?;
        if selection(&catalogue, kind).as_ref() == Some(&value.0) {
            return self.after_selection(run, via, kind);
        }
        let Some(application) = application else {
            return self.selection_failed(
                run,
                via,
                kind,
                value,
                SelectionFailure::SharedAcrossSessions,
            );
        };
        if catalogue.unavailable_selection(kind, &value.0).is_some()
            || catalogue.config_option(kind).is_none()
        {
            return self.selection_failed(run, via, kind, value, SelectionFailure::NotOffered);
        }
        if self.setting_fenced(kind) {
            return self.selection_failed(run, via, kind, value, SelectionFailure::NoAnswer);
        }
        let setting = OwnerSetting {
            change: RunAttempt {
                generation: run.generation,
                attempt: application,
            },
            kind,
        };
        let ports = &mut self.next.ports;
        ports.restore_setting_fences.insert(kind, (run, setting));
        ports.latest_setting.insert(kind, setting);
        let (request, pending) = if kind == ProviderSettingKind::Model {
            ports.restore_active_model = Some(value.clone());
            (
                SessionWireRequest::RestoreModel {
                    run,
                    setting,
                    value,
                    catalogue,
                },
                PendingRestore::Model { run, via },
            )
        } else {
            ports.restore_active_effort = Some(value.clone());
            (
                SessionWireRequest::RestoreEffort {
                    run,
                    setting,
                    value,
                    catalogue,
                },
                PendingRestore::Effort { run, via },
            )
        };
        self.release(SessionOwnerEffect::Wire(request));
        self.wait_for_restore(pending);
        Ok(())
    }

    fn after_selection(
        &mut self,
        run: RestoreRun,
        via: RestoreVia,
        kind: ProviderSettingKind,
    ) -> OwnerResult {
        if kind == ProviderSettingKind::Model {
            self.begin_restore_effort(run, via)
        } else {
            self.begin_restore_mode(run, via)
        }
    }

    fn take_selection(
        &mut self,
        kind: ProviderSettingKind,
    ) -> Result<SettingValueId, OwnerRejection> {
        let ports = &mut self.next.ports;
        match kind {
            ProviderSettingKind::Model => ports.restore_active_model.take(),
            ProviderSettingKind::Effort => ports.restore_active_effort.take(),
            ProviderSettingKind::Mode | ProviderSettingKind::Fast => None,
        }
        .ok_or(OwnerRejection::IgnoredLate)
    }

    pub(super) fn restore_setting_on_wire(
        &mut self,
        run: RestoreRun,
        setting: OwnerSetting,
        outcome: RestoreSettingOutcome,
        catalogue: Option<Arc<ProviderSettingsCatalog>>,
    ) -> OwnerResult {
        let kind = setting.kind;
        if !matches!(
            kind,
            ProviderSettingKind::Model | ProviderSettingKind::Effort
        ) {
            return Err(OwnerRejection::IgnoredLate);
        }
        let via = match (self.next.restore, kind) {
            (Some(PendingRestore::Model { run: pending, via }), ProviderSettingKind::Model)
            | (Some(PendingRestore::Effort { run: pending, via }), ProviderSettingKind::Effort)
                if pending == run =>
            {
                via
            }
            _ => {
                // Keep the timed-out selection fenced while publishing its
                // last known value. It did not confirm the opening in time.
                if let RestoreSettingOutcome::Confirmed(value)
                | RestoreSettingOutcome::ReportedOther(value) = outcome
                {
                    self.observe_late_restore_setting(run, setting, value, catalogue)?;
                }
                return self.release_restore_fence(run, setting, kind);
            }
        };
        self.release_restore_fence(run, setting, kind)?;
        let requested = self.take_selection(kind)?;
        let has_catalogue = catalogue.is_some();
        if let Some(reply) = catalogue {
            self.install_restore_readback(run, reply, None)?;
        }
        match outcome {
            RestoreSettingOutcome::Disconnected => {
                self.fail_restore(run, RestoreFailure::Disconnected, RemoteEffect::Applied)
            }
            RestoreSettingOutcome::Confirmed(_) if has_catalogue => {
                // The setter can confirm its request while a newer report
                // changes the active model. Effort belongs to that model.
                match self.restore_catalogue()?.setting_value(kind) {
                    Some(value) if value == requested => self.after_selection(run, via, kind),
                    Some(value) => self.selection_failed(
                        run,
                        via,
                        kind,
                        requested,
                        SelectionFailure::ReportedOther(value),
                    ),
                    None => self.selection_failed(
                        run,
                        via,
                        kind,
                        requested,
                        SelectionFailure::Unconfirmed,
                    ),
                }
            }
            RestoreSettingOutcome::Confirmed(value) => {
                self.next.ports.observed.insert(
                    kind,
                    SettingEvidence {
                        value: ObservedSetting::Confirmed(value),
                        cause: None,
                    },
                );
                self.after_selection(run, via, kind)
            }
            RestoreSettingOutcome::ReportedOther(value) => self.selection_failed(
                run,
                via,
                kind,
                requested,
                SelectionFailure::ReportedOther(value),
            ),
            RestoreSettingOutcome::Rejected { reason } => self.selection_failed(
                run,
                via,
                kind,
                requested,
                SelectionFailure::Rejected(reason),
            ),
            RestoreSettingOutcome::Unconfirmed => {
                self.selection_failed(run, via, kind, requested, SelectionFailure::Unconfirmed)
            }
        }
    }

    pub(super) fn install_restore_readback(
        &mut self,
        run: RestoreRun,
        reply: Arc<ProviderSettingsCatalog>,
        reason: Option<(ProviderSettingKind, ObservationCause)>,
    ) -> OwnerResult {
        let catalogue = self.merged_readback(reply);
        let ports = &mut self.next.ports;
        if let Some(application) = ports.restore_fast_fallback {
            ports.fast_reapply =
                (catalogue.fast_observed() == FastObserved::On).then_some(OwnerSetting {
                    change: RunAttempt {
                        generation: run.generation,
                        attempt: application,
                    },
                    kind: ProviderSettingKind::Fast,
                });
        }
        if let Some(RestoredMode::NotOffered { current }) = &mut ports.restore_mode {
            *current = catalogue.effective_settings().mode.map(SettingValueId);
        }
        self.accept_catalogue(catalogue, reason)
    }

    pub(super) fn restore_selection_timeout(
        &mut self,
        run: RestoreRun,
        via: RestoreVia,
        kind: ProviderSettingKind,
    ) -> OwnerResult {
        // The writer still owns the reply. Only that exact reply clears the fence.
        let requested = self.take_selection(kind)?;
        self.selection_failed(run, via, kind, requested, SelectionFailure::NoAnswer)
    }

    fn selection_failed(
        &mut self,
        run: RestoreRun,
        via: RestoreVia,
        kind: ProviderSettingKind,
        requested: SettingValueId,
        failure: SelectionFailure,
    ) -> OwnerResult {
        let catalogue = self.restore_catalogue()?;
        let mut actual = selection(&catalogue, kind);
        let (cause, reason) = match failure {
            SelectionFailure::SharedAcrossSessions => (
                None,
                format!(
                    "was not restored because this agent shares {} across sessions",
                    kind.as_str()
                ),
            ),
            SelectionFailure::NotOffered => (
                Some(ObservationCause::NotOffered),
                "is no longer offered by the agent".to_owned(),
            ),
            SelectionFailure::ReportedOther(value) => {
                actual = Some(value.0);
                (
                    Some(ObservationCause::ReportedOther),
                    "was not applied (agent reported a different setting)".to_owned(),
                )
            }
            SelectionFailure::Rejected(raw) => {
                let detail = sanitize_agent_reason(&raw);
                let reason = if detail.is_empty() {
                    "was rejected by the agent".to_owned()
                } else {
                    format!("was rejected by the agent ({detail})")
                };
                (Some(ObservationCause::Refused), reason)
            }
            SelectionFailure::NoAnswer => (
                Some(ObservationCause::NoAnswer),
                "was not confirmed by the agent".to_owned(),
            ),
            SelectionFailure::Unconfirmed => (
                Some(ObservationCause::Unconfirmed),
                "was not confirmed by the agent".to_owned(),
            ),
        };
        let uncertain = matches!(
            cause,
            Some(ObservationCause::NoAnswer | ObservationCause::Unconfirmed)
        );
        let evidence = if uncertain {
            ObservedSetting::Unknown
        } else {
            actual.clone().map_or(ObservedSetting::Unknown, |value| {
                ObservedSetting::Confirmed(SettingValueId(value))
            })
        };
        self.next.ports.observed.insert(
            kind,
            SettingEvidence {
                value: evidence,
                cause,
            },
        );
        let notices = &mut self.next.ports.restore_notices;
        notices.push(notice(
            kind,
            &requested.0,
            &reason,
            actual.as_deref(),
            uncertain,
        ));
        if kind == ProviderSettingKind::Model
            && let Some(
                RestoredSetting::Reapply { value, .. }
                | RestoredSetting::SharedAcrossSessions { value },
            ) = self.next.ports.restore_effort.take()
        {
            notices.push(notice(
                ProviderSettingKind::Effort,
                &value.0,
                &format!(
                    "was not applied because model {:?} could not be restored",
                    requested.0
                ),
                catalogue.effective_settings().effort.as_deref(),
                uncertain,
            ));
        }
        self.begin_restore_mode(run, via)
    }

    fn begin_restore_mode(&mut self, run: RestoreRun, via: RestoreVia) -> OwnerResult {
        let catalogue = self.restore_catalogue()?;
        let mode = self
            .next
            .ports
            .restore_mode
            .take()
            .ok_or(OwnerRejection::IgnoredLate)?;
        match mode {
            RestoredMode::Observed => self.after_restore_mode(run, via, true),
            RestoredMode::NotOffered { current } => {
                self.record_restore_mode(current, Some(ObservationCause::NotOffered));
                self.after_restore_mode(run, via, false)
            }
            RestoredMode::Reapply { application, value } => {
                let kind = ProviderSettingKind::Mode;
                let current = catalogue.effective_settings().mode;
                if current.as_ref() == Some(&value.0) {
                    return self.after_restore_mode(run, via, true);
                }
                if !catalogue.advertised_values(kind).contains(&value.0) {
                    self.record_restore_mode(
                        current.map(SettingValueId),
                        Some(ObservationCause::NotOffered),
                    );
                    return self.after_restore_mode(run, via, false);
                }
                if self.setting_fenced(kind) {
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
}

fn selection(catalogue: &ProviderSettingsCatalog, kind: ProviderSettingKind) -> Option<String> {
    let active = catalogue.effective_settings();
    if kind == ProviderSettingKind::Model {
        active.model
    } else {
        active.effort
    }
}

fn notice(
    kind: ProviderSettingKind,
    requested: &str,
    reason: &str,
    actual: Option<&str>,
    uncertain: bool,
) -> String {
    let name = kind.as_str();
    let detail = match (uncertain, actual) {
        (true, Some(value)) => format!("; last observed {name} was {value:?}"),
        (true, None) => format!("; no {name} was observed"),
        (false, Some(value)) => format!(". Continuing with {name} {value:?}"),
        (false, None) => format!(". Continuing with the agent's current {name}"),
    };
    format!("Saved {name} {requested:?} {reason}{detail}.")
}

fn sanitize_agent_reason(reason: &str) -> String {
    reason
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect()
}

#[cfg(test)]
#[path = "restore_settings_test.rs"]
mod tests;
