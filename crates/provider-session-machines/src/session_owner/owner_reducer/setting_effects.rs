use super::{OwnerRejection, OwnerResult, OwnerTransition};
use crate::session_cell_machine::SessionCellEvent;
use crate::session_lifecycle_machine::{LoadAttempt, SessionLifecycle};
use crate::session_owner::{
    AuthorizationStatus, AuthorizedWork, EffectInProgress, FastReadback, ModelFastOutcome,
    ObservationCause, ObservedSetting, OwnerEffect, OwnerSetting, QueuedSetting, RemoteEffect,
    RevokeReason, RunAttempt, SessionDeadline, SessionOwnerEffect, SessionOwnerRefusal,
    SessionOwnerReply, SessionPublication, SessionStoreRequest, SettingEffectInProgress,
    SettingEvidence, SettingObservation, SettingOrigin, SettingReadback, SettingSave,
    SettingSavePending, SettingWait,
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
        // Compare at dequeue, after the previous change and its save have settled.
        let unchanged = context.is_some()
            && !self.next.ports.unsaved_choices.contains(&setting.kind)
            && self.next.ports.observed.get(&setting.kind).is_some_and(|evidence|
                matches!(&evidence.value, ObservedSetting::Confirmed(current) if current == &value));
        if unchanged
            && context.is_some_and(|context| context.reuse_confirmed)
            && !self.setting_fenced(setting.kind)
        {
            self.release(SessionOwnerEffect::Reply(
                SessionOwnerReply::SettingFinished {
                    setting,
                    remote: RemoteEffect::Applied,
                    save: SettingSave::NothingToSave,
                },
            ));
            return Ok(());
        }
        self.next.ports.unchanged_context = unchanged.then_some(setting);
        self.start_setting(input, setting, value, SettingOrigin::Caller)
    }

    fn start_setting(
        &mut self,
        input_id: InputId,
        setting: OwnerSetting,
        value: SettingValueId,
        origin: SettingOrigin,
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
            origin,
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
            self.reply_setting(setting, RemoteEffect::None, SettingSave::NothingToSave);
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
        self.next.ports.router_auto_requested = true;
        self.next.ports.not_restored.remove(&setting.kind);
        self.next.ports.kept_mode = Some(setting);
        self.release(SessionOwnerEffect::Store(
            SessionStoreRequest::RecordConfirmedSetting {
                setting,
                value: SettingValueId(crate::harness_lifecycle::AUTO_PERMISSION_MODE.to_owned()),
            },
        ));
        self.wait_for_setting(setting, SettingWait::Store);
        Ok(())
    }

    pub(super) fn observe_late_restore_setting(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        value: SettingValueId,
        catalogue: Option<Arc<ProviderSettingsCatalog>>,
    ) -> OwnerResult {
        if self.next.ports.latest_setting.get(&setting.kind) != Some(&setting) {
            return Ok(());
        }
        let live = self.is_live(run.generation);
        let choice = matches!(
            setting.kind,
            ProviderSettingKind::Model | ProviderSettingKind::Effort
        );
        let preparing_choice = choice
            && self
                .next
                .restore
                .is_some_and(|pending| pending.run() == run);
        if !(live || preparing_choice) {
            return Ok(());
        }
        if live {
            self.setting_on_wire(setting, SettingObservation::Applied(value.clone()), None)?;
        }
        if choice {
            if let Some(readback) = catalogue.as_deref() {
                self.compare_late_companions(setting.kind, readback);
            }
            self.next.ports.observed.insert(
                setting.kind,
                SettingEvidence {
                    value: ObservedSetting::Confirmed(value),
                    cause: None,
                },
            );
            self.next.ports.not_restored.remove(&setting.kind);
            if !live {
                if let (Some(current), Some(readback)) =
                    (&mut self.next.ports.settings_catalogue, catalogue)
                {
                    Arc::make_mut(current).apply_late_setting_readback(setting.kind, &readback);
                    if let Some(setup) = &mut self.next.ports.setup {
                        setup.settings = current.to_session_settings();
                    }
                }
                return Ok(());
            }
        }
        if let Some(catalogue) = catalogue {
            self.publish_late_setting_readback(setting, &catalogue);
        }
        Ok(())
    }

    fn publish_late_setting_readback(
        &mut self,
        setting: OwnerSetting,
        readback: &ProviderSettingsCatalog,
    ) {
        if let Some(current) = &mut self.next.ports.settings_catalogue {
            Arc::make_mut(current).apply_late_setting_readback(setting.kind, readback);
            let catalogue = Arc::clone(current);
            self.publish_accepted_catalogue(setting.change.generation, catalogue);
        }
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
                self.apply_setting(
                    setting,
                    SessionSettingEvent::Observed {
                        value: value.clone(),
                    },
                )?;
                self.next.ports.observed.insert(
                    setting.kind,
                    SettingEvidence {
                        value: ObservedSetting::LastConfirmed(value),
                        cause: None,
                    },
                );
                if confirmed {
                    self.next.ports.not_restored.remove(&setting.kind);
                }
                if confirmed && let Some(requested) = mode_request {
                    self.next.ports.router_auto_requested = requested;
                }
                if confirmed && setting.kind == ProviderSettingKind::Fast {
                    let keep_off = crate::provider_settings_catalog::is_fast_off_select_value(
                        self.next
                            .ports
                            .observed
                            .get(&ProviderSettingKind::Fast)
                            .and_then(|e| match &e.value {
                                ObservedSetting::Confirmed(v)
                                | ObservedSetting::LastConfirmed(v) => Some(v.0.as_str()),
                                ObservedSetting::Unknown => None,
                            })
                            .unwrap_or(""),
                    );
                    self.cell_move(SessionCellEvent::KeepFastOff(keep_off))?;
                }
                if let Some(catalogue) = catalogue {
                    self.publish_late_setting_readback(setting, &catalogue);
                }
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
                if self.next.ports.unchanged_context == Some(setting) {
                    self.reply_setting(setting, RemoteEffect::Applied, SettingSave::NothingToSave);
                    return self.drive_after_setting();
                }
                self.release(SessionOwnerEffect::Store(
                    SessionStoreRequest::RecordConfirmedSetting { setting, value },
                ));
                self.wait_for_setting(setting, SettingWait::Store);
            }
            SettingObservation::AppliedWithReadback(readback) => {
                self.apply_confirmed_readback(setting, *readback, mode_request)?;
            }
            SettingObservation::Refused { current, catalogue } => {
                let confirmed_current =
                    current.is_some() && setting.kind != ProviderSettingKind::Fast;
                if let Some(value) = current {
                    self.next.ports.observed.insert(
                        setting.kind,
                        SettingEvidence {
                            value: ObservedSetting::Confirmed(value.clone()),
                            cause: Some(ObservationCause::Refused),
                        },
                    );
                    self.apply_setting(
                        setting,
                        SessionSettingEvent::Observed {
                            value: value.clone(),
                        },
                    )?;
                    self.release(SessionOwnerEffect::Publish(
                        SessionPublication::SettingObserved { setting, value },
                    ));
                }
                let event = if setting.kind == ProviderSettingKind::Fast || confirmed_current {
                    SessionSettingEvent::Failed {
                        application,
                        confirmed_current,
                    }
                } else {
                    SessionSettingEvent::Refused { application }
                };
                self.apply_setting(setting, event)?;
                if let Some(catalogue) = catalogue {
                    self.publish_late_setting_readback(setting, &catalogue);
                }
                self.reply_setting(setting, RemoteEffect::None, SettingSave::NothingToSave);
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
                self.reply_setting(setting, RemoteEffect::Unknown, SettingSave::NothingToSave);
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
            value,
            catalogue,
            fast,
            mode_reason,
        } = readback;
        if setting.kind == ProviderSettingKind::Fast {
            let keep_off = crate::provider_settings_catalog::is_fast_off_select_value(&value.0);
            self.cell_move(SessionCellEvent::KeepFastOff(keep_off))?;
        }
        self.apply_setting(
            setting,
            SessionSettingEvent::Applied {
                application: setting.change.attempt,
                value: value.clone(),
            },
        )?;
        self.observe_catalogue_values(&catalogue.to_session_settings())?;
        self.next.ports.observed.insert(
            setting.kind,
            SettingEvidence {
                value: ObservedSetting::Confirmed(value.clone()),
                cause: None,
            },
        );
        self.observe_companion_fast(&fast);
        if let Some(requested) = mode_request {
            self.next.ports.router_auto_requested = requested;
        }
        self.publish_accepted_catalogue(setting.change.generation, catalogue);
        if setting.kind == ProviderSettingKind::Mode {
            self.next.ports.mode_reason = mode_reason;
        }
        let follow_fast = setting.kind == ProviderSettingKind::Model
            && self.next.cell.keep_fast_off
            && self.is_live(setting.change.generation);
        if setting.kind == ProviderSettingKind::Mode
            || (matches!(
                setting.kind,
                ProviderSettingKind::Model | ProviderSettingKind::Effort
            ) && self.next.ports.unchanged_context != Some(setting))
        {
            self.next.ports.fast_after_save = follow_fast.then_some((setting, fast));
            self.release(SessionOwnerEffect::Store(
                SessionStoreRequest::RecordConfirmedSetting { setting, value },
            ));
            self.wait_for_setting(setting, SettingWait::Store);
        } else if follow_fast {
            self.finish_model_with_fast(setting, fast, SettingSave::NothingToSave)?;
        } else {
            self.reply_setting(setting, RemoteEffect::Applied, SettingSave::NothingToSave);
        }
        Ok(())
    }

    fn observe_companion_fast(&mut self, fast: &FastReadback) {
        if self.setting_fenced(ProviderSettingKind::Fast)
            || self
                .next
                .cell
                .settings
                .get(&ProviderSettingKind::Fast)
                .is_some_and(crate::session_setting_machine::SessionSetting::outcome_unknown)
        {
            return;
        }
        let value = match fast {
            FastReadback::NotOffered => {
                self.next.ports.observed.remove(&ProviderSettingKind::Fast);
                return;
            }
            FastReadback::Off => "off",
            FastReadback::On { .. } => "on",
        };
        self.next.ports.observed.insert(
            ProviderSettingKind::Fast,
            SettingEvidence {
                value: ObservedSetting::Confirmed(SettingValueId(value.to_owned())),
                cause: None,
            },
        );
    }

    fn finish_model_with_fast(
        &mut self,
        model: OwnerSetting,
        fast: FastReadback,
        save: SettingSave,
    ) -> OwnerResult {
        match fast {
            FastReadback::NotOffered => {
                self.reply_model_fast(model, ModelFastOutcome::NotOffered, save)
            }
            FastReadback::Off => self.reply_model_fast(model, ModelFastOutcome::ConfirmedOff, save),
            FastReadback::On { application, input } => {
                if self.prompt_in_progress() || self.setting_fenced(ProviderSettingKind::Fast) {
                    self.reply_model_fast(model, ModelFastOutcome::Unconfirmed, save);
                } else {
                    let setting = OwnerSetting {
                        change: crate::session_owner::RunAttempt {
                            generation: model.change.generation,
                            attempt: application,
                        },
                        kind: ProviderSettingKind::Fast,
                    };
                    self.next.setting = None;
                    self.next.ports.model_fast_after = Some((model, setting, save));
                    self.start_setting(
                        input,
                        setting,
                        SettingValueId("off".to_owned()),
                        SettingOrigin::KeepFastOffAfterModel,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn remember_setting_save(&mut self, kind: ProviderSettingKind, save: SettingSave) {
        let unsaved = &mut self.next.ports.unsaved_choices;
        match save {
            SettingSave::Saved => {
                unsaved.remove(&kind);
            }
            SettingSave::NotSaved(_) | SettingSave::Unconfirmed(_) => {
                unsaved.insert(kind);
            }
            SettingSave::NothingToSave => return,
        }
        // An effort from the previous model is no longer a choice for this model.
        if kind == ProviderSettingKind::Model {
            unsaved.remove(&ProviderSettingKind::Effort);
        }
    }

    pub(super) fn setting_recorded(
        &mut self,
        setting: OwnerSetting,
        save: SettingSave,
    ) -> OwnerResult {
        if self.next.setting != Some((setting, SettingWait::Store)) {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.remember_setting_save(setting.kind, save);
        if let Some((_, fast)) = self
            .next
            .ports
            .fast_after_save
            .take_if(|(model, _)| *model == setting)
        {
            self.next.setting = None;
            self.finish_model_with_fast(setting, fast, save)?;
            return self.drive_after_setting();
        }
        self.reply_setting(setting, RemoteEffect::Applied, save);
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
            SettingWait::Store => self.setting_recorded(
                setting,
                SettingSave::Unconfirmed(SettingSavePending::AwaitingReceipt),
            ),
        }
    }

    pub(super) fn discontinue_setting(&mut self) -> OwnerResult {
        self.next.ports.fast_after_save = None;
        if let Some((setting, wait)) = self.next.setting {
            let (remote, save) = match wait {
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
                    (RemoteEffect::Unknown, SettingSave::NothingToSave)
                }
                SettingWait::Store => {
                    self.remember_setting_save(
                        setting.kind,
                        SettingSave::Unconfirmed(SettingSavePending::AwaitingReceipt),
                    );
                    (
                        RemoteEffect::Applied,
                        SettingSave::Unconfirmed(SettingSavePending::AwaitingReceipt),
                    )
                }
            };
            self.reply_setting(setting, remote, save);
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
                save: SettingSave::NothingToSave,
            },
        ));
    }

    fn apply_setting(&mut self, setting: OwnerSetting, event: SessionSettingEvent) -> OwnerResult {
        if let SessionSettingEvent::Applied { value, .. } = &event {
            if setting.kind == ProviderSettingKind::Effort {
                self.next
                    .ports
                    .restore_wanted
                    .insert(setting.kind, value.clone());
            }
            self.next.ports.not_restored.remove(&setting.kind);
        }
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

    fn reply_setting(&mut self, setting: OwnerSetting, remote: RemoteEffect, save: SettingSave) {
        if self
            .next
            .ports
            .kept_mode
            .take_if(|kept| *kept == setting)
            .is_some()
            && matches!(save, SettingSave::Saved | SettingSave::NothingToSave)
        {
            self.next.setting = None;
            self.release(SessionOwnerEffect::Reply(SessionOwnerReply::SettingKept {
                setting,
            }));
            return;
        }
        if let Some((model, _, model_save)) = self
            .next
            .ports
            .model_fast_after
            .take_if(|(_, fast, _)| *fast == setting)
        {
            let fast = match remote {
                RemoteEffect::Applied => ModelFastOutcome::ConfirmedOff,
                RemoteEffect::None => ModelFastOutcome::Refused,
                RemoteEffect::Unknown => ModelFastOutcome::Unconfirmed,
            };
            self.reply_model_fast(model, fast, model_save);
            return;
        }
        self.next.setting = None;
        self.release(SessionOwnerEffect::Reply(
            SessionOwnerReply::SettingFinished {
                setting,
                remote,
                save,
            },
        ));
    }

    fn reply_model_fast(
        &mut self,
        setting: OwnerSetting,
        fast: ModelFastOutcome,
        save: SettingSave,
    ) {
        self.next.setting = None;
        self.release(SessionOwnerEffect::Reply(
            SessionOwnerReply::ModelFastFinished {
                setting,
                fast,
                save,
            },
        ));
    }
}
