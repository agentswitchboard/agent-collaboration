use super::{OwnerRejection, OwnerResult, OwnerTransition};
use crate::session_cell_machine::SessionCellEvent;
use crate::session_lifecycle_machine::{LoadAttempt, SessionLifecycle};
use crate::session_owner::{
    AuthorizationStatus, AuthorizedWork, EffectInProgress, EffectOutcome, FastFollowUp,
    ModelFastOutcome, ObservationCause, ObservedSetting, OwnerEffect, OwnerSetting, QueuedSetting,
    RemoteEffect, RevokeReason, RunAttempt, SessionDeadline, SessionOwnerEffect,
    SessionOwnerRefusal, SessionOwnerReply, SessionPublication, SessionStoreRequest,
    SettingEffectInProgress, SettingEvidence, SettingObservation, SettingReadback, SettingWait,
};
use crate::session_setting_machine::{
    SessionSettingEvent, SettingApplication, SettingValueId, UnresolvedCause,
};
use crate::{ProviderSettingKind, ProviderSettingsCatalog};
use session_event_model::InputId;
use std::sync::Arc;

impl OwnerTransition {
    pub(super) fn seed_setting_hold(
        &mut self,
        kind: ProviderSettingKind,
        cause: UnresolvedCause,
        observed: SettingValueId,
        attempt: SettingApplication,
        requested: Option<SettingValueId>,
    ) -> OwnerResult {
        if !matches!(self.next.lifecycle(), SessionLifecycle::NotLoaded { .. }) {
            return Err(SessionOwnerRefusal::GenerationChanged.into());
        }
        let outcome = match cause {
            UnresolvedCause::OutcomeUnknown => SessionSettingEvent::OutcomeUnknown {
                application: attempt,
            },
            UnresolvedCause::DefiniteFailure => SessionSettingEvent::Failed {
                application: attempt,
                confirmed_current: false,
            },
        };
        // Replay the setting transitions locally. Only a new request may authorize a send.
        for event in [
            SessionSettingEvent::Observed { value: observed },
            SessionSettingEvent::SetRequested {
                to: requested.unwrap_or_else(|| SettingValueId(String::new())),
                application: attempt,
            },
            outcome,
        ] {
            self.cell_move(SessionCellEvent::Setting { kind, event })?;
        }
        self.next.applied_setting_seeds.insert(attempt.0);
        Ok(())
    }

    pub(super) fn admit_setting(&mut self, request: QueuedSetting) -> OwnerResult {
        self.require_live(request.setting.change.generation)?;
        if self.next.setting.is_some() {
            self.effects.push(OwnerEffect::SettingQueued {
                input: request.input.clone(),
                setting: request.setting,
            });
            self.next.ports.queued_settings.push_back(request);
            return Ok(());
        }
        self.start_queued_setting(request)
    }

    fn start_queued_setting(&mut self, request: QueuedSetting) -> OwnerResult {
        let QueuedSetting {
            input,
            setting,
            value,
            expected_model,
            context,
        } = request;
        if self.next.cell.settings_held() && context.is_some() {
            return Err(SessionOwnerRefusal::SettingsUnresolved.into());
        }
        if expected_model.is_some_and(|expected| {
            !self
                .next
                .ports
                .observed
                .get(&ProviderSettingKind::Model)
                .is_some_and(|evidence| evidence.value == ObservedSetting::Confirmed(expected))
        }) {
            return Err(SessionOwnerRefusal::SettingContextChanged.into());
        }
        if context.is_some_and(|context| context.reuse_confirmed)
            && !self.setting_fenced(setting.kind)
            && self.next.ports.observed.get(&setting.kind).is_some_and(|evidence| {
                matches!(&evidence.value, ObservedSetting::Confirmed(current) if current == &value)
            })
        {
            self.release(SessionOwnerEffect::Reply(SessionOwnerReply::SettingFinished {
                setting, remote: RemoteEffect::Applied, saved: false,
            }));
            return Ok(());
        }
        self.start_setting(input, setting, value)
    }

    pub(super) fn start_setting(
        &mut self,
        input_id: InputId,
        setting: OwnerSetting,
        value: SettingValueId,
    ) -> OwnerResult {
        self.require_live(setting.change.generation)?;
        if setting.kind == ProviderSettingKind::Fast
            && value.0 == "auto"
            && !self
                .next
                .ports
                .settings_catalogue
                .as_deref()
                .is_some_and(|catalog| catalog.fast_is_explicit_choice("auto"))
        {
            self.cell_move(SessionCellEvent::KeepFastOff(false))?;
            self.release(SessionOwnerEffect::Reply(SessionOwnerReply::SettingKept {
                setting,
            }));
            return Ok(());
        }
        // Admission queues an incoming setting behind one already in flight.
        let blocked = if let Some((in_flight, _)) = self.next.setting {
            Some(SettingEffectInProgress::SettingInFlight(
                self.next.cell.settings.get(&in_flight.kind).cloned(),
            ))
        } else if self.prompt_in_progress() {
            Some(SettingEffectInProgress::PromptInProgress)
        } else if self.setting_fenced(setting.kind) {
            Some(SettingEffectInProgress::FencedSetting(
                self.next.cell.settings.get(&setting.kind).cloned(),
            ))
        } else {
            None
        };
        if let Some(blocked) = blocked {
            return Err(SessionOwnerRefusal::SettingEffectInProgress(blocked).into());
        }
        self.apply_setting(
            setting,
            SessionSettingEvent::SetRequested {
                to: value.clone(),
                application: setting.change.attempt,
            },
        )?;
        self.next.ports.latest_setting.insert(setting.kind, setting);
        self.next.setting = Some((setting, SettingWait::Enqueue));
        self.issue_authorization(AuthorizedWork::Setting {
            input_id,
            setting,
            value,
        })
    }

    pub(super) fn setting_fenced(&self, kind: ProviderSettingKind) -> bool {
        self.next.ports.restore_setting_fences.contains_key(&kind)
            || self.next.ports.authorizations.values().any(|pending| matches!(&pending.work,
            AuthorizedWork::Setting { setting, .. } if setting.kind == kind && pending.status == AuthorizationStatus::Taken))
    }

    pub(super) fn setting_taken(&mut self, setting: OwnerSetting) {
        if let Some(evidence) = self.next.ports.observed.get_mut(&setting.kind)
            && let ObservedSetting::Confirmed(value) = &evidence.value
        {
            evidence.value = ObservedSetting::LastConfirmed(value.clone());
        }
        self.wait_for_setting(setting, SettingWait::Wire);
    }

    pub(super) fn cancel_setting(&mut self, input: &InputId, setting: OwnerSetting) -> OwnerResult {
        if let Some(position) = self
            .next
            .ports
            .queued_settings
            .iter()
            .position(|request| request.setting == setting && &request.input == input)
        {
            self.next.ports.queued_settings.remove(position);
            self.reply_queued_setting_unsent(setting);
            return Ok(());
        }
        if self.next.setting != Some((setting, SettingWait::Enqueue))
            || !self.revoke_input(setting.change.generation, input, RevokeReason::Cancelled)
        {
            // The owner uses this guard when a setting waiter withdraws.
            return Err(SessionOwnerRefusal::EffectInProgress(
                EffectInProgress::SettingCancelTooLate,
            )
            .into());
        }
        Ok(())
    }

    pub(super) fn setting_unsent(&mut self, setting: OwnerSetting) -> OwnerResult {
        if self.next.setting == Some((setting, SettingWait::Enqueue)) {
            if self.next.cell.settings.contains_key(&setting.kind) {
                self.apply_setting(
                    setting,
                    SessionSettingEvent::Refused {
                        application: setting.change.attempt,
                    },
                )?;
            }
            self.reply_setting(setting, RemoteEffect::None, false);
        }
        self.drive_after_setting()
    }

    pub(super) fn setting_kept(
        &mut self,
        setting: OwnerSetting,
        reason: Option<super::super::PermissionModeReason>,
    ) -> OwnerResult {
        if self.next.setting != Some((setting, SettingWait::Enqueue)) {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.apply_setting(
            setting,
            SessionSettingEvent::Refused {
                application: setting.change.attempt,
            },
        )?;
        self.next.ports.mode_reason = reason;
        self.next.setting = None;
        self.release(SessionOwnerEffect::Reply(SessionOwnerReply::SettingKept {
            setting,
        }));
        self.drive_after_setting()
    }

    pub(super) fn observe_late_restore_setting(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        value: SettingValueId,
        catalogue: Option<Arc<ProviderSettingsCatalog>>,
    ) -> OwnerResult {
        if !self.is_live(run.generation)
            || self.next.ports.latest_setting.get(&setting.kind) != Some(&setting)
        {
            return Ok(());
        }
        self.observe_late_answer(setting, value, catalogue, true, None)
    }

    pub(super) fn merged_readback(
        &self,
        readback: Arc<ProviderSettingsCatalog>,
    ) -> Arc<ProviderSettingsCatalog> {
        match self.next.ports.settings_catalogue.as_ref() {
            Some(current) => Arc::new(current.merge_readback(&readback)),
            None => readback,
        }
    }

    // A delayed answer can update the evidence, but cannot release an
    // outcome-unknown hold or roll unrelated settings back to its snapshot.
    fn observe_late_answer(
        &mut self,
        setting: OwnerSetting,
        reported: SettingValueId,
        readback: Option<Arc<ProviderSettingsCatalog>>,
        confirmed: bool,
        mode_request: Option<bool>,
    ) -> OwnerResult {
        let mut catalogue = self.next.ports.settings_catalogue.clone();
        if let (Some(current), Some(reply)) = (&mut catalogue, &readback) {
            Arc::make_mut(current).apply_late_setting_readback(setting.kind, reply);
        }
        let value = catalogue
            .as_ref()
            .filter(|c| readback.is_some() || c.reported_at.contains_key(&setting.kind))
            .and_then(|c| c.setting_value(setting.kind))
            .unwrap_or(reported);
        self.apply_setting(
            setting,
            SessionSettingEvent::Observed {
                value: value.clone(),
            },
        )?;
        if confirmed && let Some(requested) = mode_request {
            self.next.ports.router_auto_requested = requested;
        }
        if confirmed && setting.kind == ProviderSettingKind::Fast {
            self.cell_move(SessionCellEvent::KeepFastOff(
                crate::provider_settings_catalog::is_fast_off_select_value(&value.0),
            ))?;
        }
        self.next.ports.observed.insert(
            setting.kind,
            SettingEvidence {
                value: ObservedSetting::LastConfirmed(value),
                cause: None,
            },
        );
        if readback.is_some()
            && let Some(catalogue) = catalogue
        {
            self.publish_accepted_catalogue(setting.change.generation, catalogue);
        }
        Ok(())
    }

    pub(super) fn setting_on_wire(
        &mut self,
        setting: OwnerSetting,
        observation: SettingObservation<ProviderSettingsCatalog>,
        mode_request: Option<bool>,
    ) -> OwnerResult {
        let current_run = matches!(self.next.lifecycle(), SessionLifecycle::Live { generation } | SessionLifecycle::Closing { generation, .. } if generation == setting.change.generation);
        if self.next.setting != Some((setting, SettingWait::Wire)) || !current_run {
            let (reported, catalogue, confirmed) = match observation {
                SettingObservation::Applied(value) => (Some(value), None, true),
                SettingObservation::Refused { current, catalogue } => (current, catalogue, false),
                SettingObservation::AppliedWithReadback(readback) => {
                    (Some(readback.value), Some(readback.catalogue), true)
                }
                SettingObservation::Unknown => (None, None, false),
            };
            if current_run
                && self.next.ports.latest_setting.get(&setting.kind) == Some(&setting)
                && let Some(value) = reported
            {
                self.observe_late_answer(setting, value, catalogue, confirmed, mode_request)?;
            }
            return Ok(());
        }
        let application = setting.change.attempt;
        match observation {
            SettingObservation::Applied(value) => {
                if setting.kind == ProviderSettingKind::Fast {
                    let keep_off =
                        crate::provider_settings_catalog::is_fast_off_select_value(&value.0);
                    self.cell_move(SessionCellEvent::KeepFastOff(keep_off))?;
                }
                self.next.ports.observed.insert(
                    setting.kind,
                    SettingEvidence {
                        value: ObservedSetting::Confirmed(value.clone()),
                        cause: None,
                    },
                );
                self.apply_setting(
                    setting,
                    SessionSettingEvent::Applied {
                        application,
                        value: value.clone(),
                    },
                )?;
                self.release(SessionOwnerEffect::Publish(
                    SessionPublication::SettingObserved {
                        setting,
                        value: value.clone(),
                    },
                ));
                self.release(SessionOwnerEffect::Store(
                    SessionStoreRequest::RecordConfirmedSetting { setting, value },
                ));
                self.wait_for_setting(setting, SettingWait::Store);
            }
            SettingObservation::AppliedWithReadback(readback) => {
                self.apply_confirmed_readback(setting, *readback, mode_request)?;
            }
            SettingObservation::Refused { current, catalogue } => {
                let catalogue = catalogue.map(|reply| self.merged_readback(reply));
                let current = catalogue
                    .as_ref()
                    .and_then(|c| c.setting_value(setting.kind))
                    .or(current);
                let fast = setting.kind == ProviderSettingKind::Fast;
                let confirmed = current.is_some() && !fast;
                if let Some(value) = current {
                    // The cell tracks the agent's current value. The separate
                    // command reply still refuses the requested change.
                    let event = if fast {
                        SessionSettingEvent::Observed {
                            value: value.clone(),
                        }
                    } else {
                        SessionSettingEvent::Applied {
                            application,
                            value: value.clone(),
                        }
                    };
                    self.apply_setting(setting, event)?;
                    self.next.ports.observed.insert(
                        setting.kind,
                        SettingEvidence {
                            value: ObservedSetting::Confirmed(value.clone()),
                            cause: Some(ObservationCause::Refused),
                        },
                    );
                    self.release(SessionOwnerEffect::Publish(
                        SessionPublication::SettingObserved { setting, value },
                    ));
                }
                if fast {
                    self.apply_setting(
                        setting,
                        SessionSettingEvent::Failed {
                            application,
                            confirmed_current: false,
                        },
                    )?;
                } else if !confirmed {
                    self.apply_setting(setting, SessionSettingEvent::Refused { application })?;
                }
                if let Some(catalogue) = catalogue {
                    // A refusal does not confirm the other fields copied from
                    // the opening catalogue. Keep independent reports.
                    self.observe_session_values(&catalogue.to_session_settings(), |kind| {
                        catalogue.reported_at.contains_key(&kind)
                    })?;
                    self.observe_fast_value(&catalogue)?;
                    if let Some(evidence) = self.next.ports.observed.get_mut(&setting.kind) {
                        evidence.cause = Some(ObservationCause::Refused);
                    }
                    self.publish_accepted_catalogue(setting.change.generation, catalogue);
                }
                self.reply_setting(setting, RemoteEffect::None, false);
            }
            SettingObservation::Unknown => {
                let evidence =
                    self.next
                        .ports
                        .observed
                        .entry(setting.kind)
                        .or_insert(SettingEvidence {
                            value: ObservedSetting::Unknown,
                            cause: Some(ObservationCause::Unconfirmed),
                        });
                if let ObservedSetting::Confirmed(value) = &evidence.value {
                    evidence.value = ObservedSetting::LastConfirmed(value.clone());
                }
                evidence.cause = Some(ObservationCause::Unconfirmed);
                self.apply_setting(setting, SessionSettingEvent::OutcomeUnknown { application })?;
                self.reply_setting(setting, RemoteEffect::Unknown, false);
            }
        }
        if self.next.cell.settings_held() {
            self.retire_waiting_inputs(RevokeReason::SettingsUnresolved)?;
        }
        self.drive_after_setting()
    }

    fn apply_confirmed_readback(
        &mut self,
        setting: OwnerSetting,
        readback: SettingReadback<ProviderSettingsCatalog>,
        mode_request: Option<bool>,
    ) -> OwnerResult {
        let SettingReadback {
            value: confirmed,
            catalogue,
            fast,
            mode_reason,
        } = readback;
        let catalogue = self.merged_readback(catalogue);
        // Notifications can supersede the live value without changing
        // which request the setter acknowledged.
        let value = catalogue
            .setting_value(setting.kind)
            .unwrap_or_else(|| confirmed.clone());
        if setting.kind == ProviderSettingKind::Fast {
            let keep_off = crate::provider_settings_catalog::is_fast_off_select_value(&value.0);
            self.cell_move(SessionCellEvent::KeepFastOff(keep_off))?;
        }
        self.apply_setting(
            setting,
            SessionSettingEvent::Applied {
                application: setting.change.attempt,
                value,
            },
        )?;
        self.observe_catalogue_values(&catalogue.to_session_settings())?;
        self.observe_fast_value(&catalogue)?;
        if let Some(requested) = mode_request {
            self.next.ports.router_auto_requested = requested;
        }
        let observed_fast = catalogue.fast_observed();
        self.publish_accepted_catalogue(setting.change.generation, catalogue);
        if setting.kind == ProviderSettingKind::Mode {
            self.next.ports.mode_reason = mode_reason;
            self.release(SessionOwnerEffect::Store(
                SessionStoreRequest::RecordConfirmedSetting {
                    setting,
                    value: confirmed,
                },
            ));
            self.wait_for_setting(setting, SettingWait::Store);
        } else if setting.kind == ProviderSettingKind::Model
            && self.next.cell.keep_fast_off
            && self.is_live(setting.change.generation)
        {
            self.finish_model_with_fast(setting, observed_fast, fast)?;
        } else {
            self.reply_setting(setting, RemoteEffect::Applied, false);
        }
        Ok(())
    }

    pub(super) fn observe_fast_value(
        &mut self,
        catalogue: &ProviderSettingsCatalog,
    ) -> OwnerResult {
        let kind = ProviderSettingKind::Fast;
        // A companion on another setter cannot replace a held observation.
        // Independent numbered updates are handled by observe_live_catalogue.
        if !self.accepts_stream_setting(kind) {
            return Ok(());
        }
        if let Some(value) = catalogue.setting_value(kind) {
            // An unchanged companion copied from the opening snapshot is
            // not an independent Fast observation for a later failed change.
            let unchanged = self.next.ports.observed.get(&kind).is_some_and(|evidence|
                matches!(&evidence.value, ObservedSetting::Confirmed(previous) if *previous == value));
            if catalogue.reported_at.contains_key(&kind) || !unchanged {
                self.cell_move(SessionCellEvent::Setting {
                    kind,
                    event: SessionSettingEvent::Observed {
                        value: value.clone(),
                    },
                })?;
            }
            self.next.ports.observed.insert(
                kind,
                SettingEvidence {
                    value: ObservedSetting::Confirmed(value),
                    cause: None,
                },
            );
        } else {
            self.next.ports.observed.remove(&kind);
        }
        Ok(())
    }

    fn finish_model_with_fast(
        &mut self,
        model: OwnerSetting,
        fast: crate::FastObserved,
        follow_up: Option<FastFollowUp>,
    ) -> OwnerResult {
        match fast {
            crate::FastObserved::NoOption => {
                self.reply_model_fast(model, ModelFastOutcome::NotOffered)
            }
            crate::FastObserved::Off => {
                self.reply_model_fast(model, ModelFastOutcome::ConfirmedOff)
            }
            crate::FastObserved::On => {
                let Some(FastFollowUp { application, input }) = follow_up else {
                    self.reply_model_fast(model, ModelFastOutcome::Unconfirmed);
                    return Ok(());
                };
                if self.setting_fenced(ProviderSettingKind::Fast) {
                    self.reply_model_fast(model, ModelFastOutcome::Unconfirmed);
                } else {
                    let setting = OwnerSetting {
                        change: crate::session_owner::RunAttempt {
                            generation: model.change.generation,
                            attempt: application,
                        },
                        kind: ProviderSettingKind::Fast,
                    };
                    self.next.setting = None;
                    self.next.ports.model_fast_after = Some((model, setting));
                    self.start_setting(input, setting, SettingValueId("off".to_owned()))?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn setting_recorded(
        &mut self,
        setting: OwnerSetting,
        outcome: EffectOutcome,
    ) -> OwnerResult {
        if self.next.setting != Some((setting, SettingWait::Store)) {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.reply_setting(
            setting,
            RemoteEffect::Applied,
            outcome == EffectOutcome::Applied,
        );
        self.drive_after_setting()
    }

    pub(super) fn setting_deadline(
        &mut self,
        setting: OwnerSetting,
        wait: SettingWait,
    ) -> OwnerResult {
        if self.next.setting != Some((setting, wait)) {
            return Err(OwnerRejection::IgnoredLate);
        }
        match wait {
            SettingWait::Enqueue => Err(OwnerRejection::IgnoredLate),
            SettingWait::Wire => self.setting_on_wire(setting, SettingObservation::Unknown, None),
            SettingWait::Store => self.setting_recorded(setting, EffectOutcome::Unknown),
        }
    }

    pub(super) fn discontinue_setting(&mut self) -> OwnerResult {
        if let Some((setting, wait)) = self.next.setting {
            let remote = match wait {
                SettingWait::Enqueue => return Ok(()),
                SettingWait::Wire => {
                    // A refused close may leave this same run usable. Resolve
                    // its in-flight write conservatively, even in Closing.
                    if self.next.cell.settings.contains_key(&setting.kind) {
                        self.apply_setting(
                            setting,
                            SessionSettingEvent::OutcomeUnknown {
                                application: setting.change.attempt,
                            },
                        )?;
                    }
                    RemoteEffect::Unknown
                }
                SettingWait::Store => RemoteEffect::Applied,
            };
            self.reply_setting(setting, remote, false);
        }
        Ok(())
    }

    pub(super) fn retire_queued_settings(&mut self, generation: crate::SessionGeneration) {
        let mut queued = std::mem::take(&mut self.next.ports.queued_settings);
        queued.retain(|request| {
            let retired = request.setting.change.generation == generation;
            if retired {
                self.reply_queued_setting_unsent(request.setting);
            }
            !retired
        });
        self.next.ports.queued_settings = queued;
    }

    pub(super) fn drive_after_setting(&mut self) -> OwnerResult {
        let SessionLifecycle::Live { generation } = self.next.lifecycle() else {
            return Ok(());
        };
        while self.next.setting.is_none()
            && let Some(request) = self.next.ports.queued_settings.pop_front()
        {
            if request.setting.change.generation != generation
                || self.setting_fenced(request.setting.kind)
                || self.prompt_in_progress()
            {
                self.reply_queued_setting_unsent(request.setting);
            } else {
                let setting = request.setting;
                match self.start_queued_setting(request) {
                    Ok(()) => {}
                    Err(OwnerRejection::Refused(refusal)) => {
                        self.release(SessionOwnerEffect::Reply(
                            SessionOwnerReply::SettingNotSent { setting, refusal },
                        ))
                    }
                    Err(error @ OwnerRejection::IgnoredLate) => return Err(error),
                }
            }
        }
        self.drive_prompt_line()
    }

    fn reply_queued_setting_unsent(&mut self, setting: OwnerSetting) {
        self.release(SessionOwnerEffect::Reply(
            SessionOwnerReply::SettingFinished {
                setting,
                remote: RemoteEffect::None,
                saved: false,
            },
        ));
    }

    fn apply_setting(&mut self, setting: OwnerSetting, event: SessionSettingEvent) -> OwnerResult {
        self.cell_move(SessionCellEvent::Setting {
            kind: setting.kind,
            event,
        })?;
        Ok(())
    }

    fn wait_for_setting(&mut self, setting: OwnerSetting, wait: SettingWait) {
        self.next.setting = Some((setting, wait));
        self.release(SessionOwnerEffect::ArmDeadline(SessionDeadline::Setting {
            setting,
            wait,
        }));
    }

    fn reply_setting(&mut self, setting: OwnerSetting, remote: RemoteEffect, saved: bool) {
        if let Some((model, _)) = self
            .next
            .ports
            .model_fast_after
            .take_if(|(_, fast)| *fast == setting)
        {
            let fast = match remote {
                RemoteEffect::Applied => ModelFastOutcome::ConfirmedOff,
                RemoteEffect::None => ModelFastOutcome::Refused,
                RemoteEffect::Unknown => ModelFastOutcome::Unconfirmed,
            };
            self.reply_model_fast(model, fast);
            return;
        }
        self.next.setting = None;
        self.release(SessionOwnerEffect::Reply(
            SessionOwnerReply::SettingFinished {
                setting,
                remote,
                saved,
            },
        ));
    }

    fn reply_model_fast(&mut self, setting: OwnerSetting, fast: ModelFastOutcome) {
        self.next.setting = None;
        self.release(SessionOwnerEffect::Reply(
            SessionOwnerReply::ModelFastFinished { setting, fast },
        ));
    }
}
