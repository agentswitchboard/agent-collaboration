//! Translate owner-authorized settings to exact ACP values and readback.

use crate::owner_wire::OwnerWireRefusal;
use crate::{
    PermissionModePlan, RequestedPermissionMode, owner_session_open::OwnerOpenedSession,
    plan_permission_mode,
};
use agent_client_protocol::{
    Error, JsonRpcMessage as _, UntypedMessage,
    schema::v1::{
        SessionConfigOptionValue, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse,
        SetSessionModeRequest,
    },
};
use provider_session_machines::harness_lifecycle::{
    LifecycleReply, RestoreSettingOutcome, RestoredSetting, SettingFact,
};
use provider_session_machines::{FastObserved, ProviderConfigValue, ProviderSettingsCatalog};
use provider_session_machines::{
    ProviderSettingKind,
    session_lifecycle_machine::LoadAttempt,
    session_owner::{
        DispatchAuthorization, DispatchResult, FastFollowUp, ObservationCause, ObservedSetting,
        OwnerSetting, RestoreModeOutcome, RestoredMode, RunAttempt, SettingEvidence,
        SettingObservation, SettingReadback,
    },
    session_setting_machine::{SettingApplication, SettingValueId},
};
use switchboard_harness_contracts::{ReservedWorkReply, WorkOfferRefusal, WorkReply};
use uuid::Uuid;

#[cfg(test)]
#[path = "owner_session_setting_test.rs"]
pub(crate) mod tests;

pub struct RestoreSettingPlan {
    pub model: Option<RestoredSetting>,
    pub effort: Option<RestoredSetting>,
    pub fast_fallback_application: Option<SettingApplication>,
    pub mode: RestoredMode,
    pub accepted_mode_fallback: Option<String>,
    pub fast_off: Option<SettingApplication>,
}

impl OwnerOpenedSession {
    /// What a restore still has to set. A session in the agent's fallback mode
    /// is asked for its saved mode again: agents reopen a session in their
    /// starting mode, which can be that same fallback.
    #[must_use]
    pub fn restore_setting_plan(
        &self,
        requested_mode: Option<&str>,
        requested_model: Option<String>,
        requested_effort: Option<String>,
    ) -> RestoreSettingPlan {
        let selection = |kind, value| {
            let value = SettingValueId(value);
            if self.behavior.setting_shared_across_sessions(kind) {
                RestoredSetting::SharedAcrossSessions { value }
            } else {
                RestoredSetting::Reapply {
                    application: SettingApplication(Uuid::now_v7()),
                    value,
                }
            }
        };
        let model = requested_model.map(|value| selection(ProviderSettingKind::Model, value));
        let effort = requested_effort.map(|value| selection(ProviderSettingKind::Effort, value));
        let may_change_catalogue = matches!(model, Some(RestoredSetting::Reapply { .. }))
            || matches!(effort, Some(RestoredSetting::Reapply { .. }));
        let current = self.catalog.effective_settings().mode;
        let (mode, accepted_mode_fallback) = if let Some(requested) = requested_mode {
            match plan_permission_mode(
                RequestedPermissionMode::from_request(Some(requested)),
                &self.catalog.advertised_values(ProviderSettingKind::Mode),
                self.behavior.auto_permission_mode(),
            ) {
                Ok(PermissionModePlan::Set {
                    mode,
                    accepted_fallback,
                    ..
                }) if may_change_catalogue || current.as_deref() != Some(mode.as_str()) => (
                    RestoredMode::Reapply {
                        application: SettingApplication(Uuid::now_v7()),
                        value: SettingValueId(mode),
                    },
                    accepted_fallback,
                ),
                Ok(PermissionModePlan::Set { .. }) => (RestoredMode::Observed, None),
                Ok(PermissionModePlan::Keep { .. }) | Err(_) => (
                    RestoredMode::NotOffered {
                        current: current.map(SettingValueId),
                    },
                    None,
                ),
            }
        } else {
            (RestoredMode::Observed, None)
        };
        let fast_off = (self.catalog.fast_observed() == FastObserved::On)
            .then(|| SettingApplication(Uuid::now_v7()));
        RestoreSettingPlan {
            model,
            effort,
            mode,
            accepted_mode_fallback,
            fast_off,
            fast_fallback_application: (may_change_catalogue && fast_off.is_none())
                .then(|| SettingApplication(Uuid::now_v7())),
        }
    }

    pub fn accept_restore_catalogue(&mut self, catalogue: &ProviderSettingsCatalog) {
        self.catalog.clone_from(catalogue);
    }
}

pub struct OwnerSettingWirePlan {
    pub(crate) message: UntypedMessage,
    response: SettingResponseShape,
}

struct SettingResponseShape {
    catalog: ProviderSettingsCatalog,
    kind: ProviderSettingKind,
    sent: String,
    accepted_fallback: Option<String>,
    current: Option<SettingValueId>,
    reads_value: bool,
    mode_confirmation: Option<ModeConfirmation>,
}

#[derive(Clone, Copy)]
pub(crate) struct ModeConfirmation {
    pub(crate) reason: Option<crate::PermissionModeReason>,
}

pub(crate) enum SettingCorrelation {
    Explicit {
        authorization: DispatchAuthorization,
        completion: ReservedWorkReply,
    },
    RestoreSetting {
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        completion: LifecycleReply<SettingFact>,
    },
    RestoreMode {
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        completion: LifecycleReply<SettingFact>,
    },
    RestoreFastOff {
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        completion: LifecycleReply<SettingFact>,
    },
}

pub(crate) struct CorrelatedSetting {
    pub(crate) reports: Option<crate::provider_settings_ingress::SettingReports>,
    shape: SettingResponseShape,
    correlation: SettingCorrelation,
}

impl OwnerSettingWirePlan {
    pub fn from_catalog(
        session: String,
        catalog: &ProviderSettingsCatalog,
        kind: ProviderSettingKind,
        wanted: String,
        accepted_fallback: Option<String>,
    ) -> Result<Self, OwnerWireRefusal> {
        Self::from_work_catalog(session, catalog, kind, wanted, accepted_fallback)
            .map_err(|_| OwnerWireRefusal::Encoding)
    }

    pub(crate) fn from_work_catalog(
        session: String,
        catalog: &ProviderSettingsCatalog,
        kind: ProviderSettingKind,
        wanted: String,
        accepted_fallback: Option<String>,
    ) -> Result<Self, WorkOfferRefusal> {
        if catalog.unavailable_selection(kind, &wanted).is_some() {
            return Err(WorkOfferRefusal::SettingValueNotOffered);
        }
        let reads_value = catalog.config_option(kind).is_some();
        let message = if let Some(option) = catalog.config_option(kind) {
            let value = match option.current_value {
                ProviderConfigValue::Boolean(_) if kind == ProviderSettingKind::Fast => {
                    if provider_session_machines::provider_settings_catalog::is_fast_off_select_value(
                        &wanted,
                    ) {
                        SessionConfigOptionValue::boolean(false)
                    } else if provider_session_machines::provider_settings_catalog::is_fast_on_boolean_value(
                        &wanted,
                    ) {
                        SessionConfigOptionValue::boolean(true)
                    } else {
                        return Err(WorkOfferRefusal::SettingValueNotOffered);
                    }
                }
                ProviderConfigValue::Select(_) if kind == ProviderSettingKind::Fast => {
                    let wire_value = option
                        .choices
                        .iter()
                        .find(|choice| choice.value == wanted)
                        .or_else(|| {
                            (wanted == "off")
                                .then(|| {
                                    option.choices.iter().find(|choice| {
                                        provider_session_machines::provider_settings_catalog::is_fast_off_select_value(
                                            &choice.value,
                                        )
                                    })
                                })
                                .flatten()
                        })
                        .ok_or(WorkOfferRefusal::SettingValueNotOffered)?;
                    SessionConfigOptionValue::value_id(wire_value.value.clone())
                }
                ProviderConfigValue::Select(_) => {
                    SessionConfigOptionValue::value_id(wanted.clone())
                }
                ProviderConfigValue::Boolean(_) => {
                    return Err(WorkOfferRefusal::SettingSetterUnavailable);
                }
            };
            SetSessionConfigOptionRequest::new(session, option.id.clone(), value)
                .to_untyped_message()
        } else if kind == ProviderSettingKind::Mode && !catalog.modes.is_empty() {
            SetSessionModeRequest::new(session, wanted.clone()).to_untyped_message()
        } else {
            return Err(WorkOfferRefusal::SettingSetterUnavailable);
        }
        .map_err(|_| WorkOfferRefusal::PreparationFailed)?;
        Ok(Self {
            message,
            response: SettingResponseShape {
                catalog: catalog.clone(),
                kind,
                sent: wanted,
                accepted_fallback,
                current: current_value(catalog, kind),
                reads_value,
                mode_confirmation: None,
            },
        })
    }

    pub(crate) fn with_mode_confirmation(mut self, mode: Option<ModeConfirmation>) -> Self {
        self.response.mode_confirmation = mode;
        self
    }

    pub(crate) fn correlate(
        self,
        correlation: SettingCorrelation,
    ) -> (UntypedMessage, CorrelatedSetting) {
        (
            self.message,
            CorrelatedSetting {
                reports: None,
                shape: self.response,
                correlation,
            },
        )
    }
}

impl CorrelatedSetting {
    pub(super) fn guard_wait(&self, guard: crate::provider_settings_ingress::PendingSetting) {
        match &self.correlation {
            SettingCorrelation::Explicit { completion, .. } => {
                completion.hold_while_waiting(Box::new(guard))
            }
            SettingCorrelation::RestoreSetting { completion, .. }
            | SettingCorrelation::RestoreMode { completion, .. }
            | SettingCorrelation::RestoreFastOff { completion, .. } => {
                completion.hold_while_waiting(Box::new(guard))
            }
        }
    }

    pub(super) fn settle_unsent(self) {
        match self.correlation {
            SettingCorrelation::Explicit {
                authorization,
                completion,
            } => {
                completion.send(WorkReply::Dispatch(DispatchResult::DefinitelyUnsent(
                    authorization,
                )));
            }
            SettingCorrelation::RestoreSetting {
                run,
                setting,
                completion,
            }
            | SettingCorrelation::RestoreMode {
                run,
                setting,
                completion,
            }
            | SettingCorrelation::RestoreFastOff {
                run,
                setting,
                completion,
            } => {
                completion.send(SettingFact::NotSent {
                    restore: run,
                    setting,
                });
            }
        }
    }

    pub(crate) fn settle(
        self,
        reply: Option<Result<serde_json::Value, Error>>,
        connection_lost: bool,
        behavior: &dyn crate::ProviderBehavior,
    ) {
        let Self {
            mut shape,
            reports,
            correlation,
        } = self;
        let refused = matches!(reply.as_ref(), Some(Err(error)) if !agent_client_protocol::is_incoming_transport_closed(error));
        let confirmed_legacy_mode = !shape.reads_value
            && shape.kind == ProviderSettingKind::Mode
            && reply
                .as_ref()
                .is_some_and(|reply| reply.as_ref().is_ok_and(serde_json::Value::is_object));
        let catalogue = match &reply {
            Some(Ok(body))
                if shape.reads_value
                    && body
                        .get("configOptions")
                        .is_some_and(serde_json::Value::is_array) =>
            {
                <SetSessionConfigOptionResponse as serde::Deserialize>::deserialize(body).ok()
            }
            _ => None,
        };
        let catalogue_reported = catalogue.is_some();
        let request_catalogue = shape.catalog.clone();
        let observed = if confirmed_legacy_mode {
            shape.catalog.current_mode = Some(shape.sent.clone());
            shape.catalog.mode_observation =
                provider_session_machines::ProviderModeObservation::FromCatalogue;
            Some(SettingValueId(shape.sent.clone()))
        } else {
            catalogue.and_then(|response| {
                crate::provider_settings_catalog_codec::replace_catalog_config_options(
                    &mut shape.catalog,
                    &response.config_options,
                );
                crate::provider_settings_catalog_codec::apply_model_metadata(
                    &mut shape.catalog,
                    behavior,
                    response.meta.as_ref(),
                );
                if shape.kind == ProviderSettingKind::Mode {
                    shape.catalog.mode_observation =
                        provider_session_machines::ProviderModeObservation::FromCatalogue;
                }
                current_value(&shape.catalog, shape.kind)
            })
        };
        // Classify the command against its own answer, then carry all
        // ordered reports through both explicit and restore correlations.
        let fast_matches = shape.catalog.fast_value_matches(&shape.sent);
        let target_present = shape.catalog.config_option(shape.kind).is_some();
        shape.catalog.reported_at.remove(&shape.kind);
        if let Some(reports) = reports {
            reports.apply(&mut shape.catalog, shape.kind, behavior);
            if catalogue_reported {
                shape
                    .catalog
                    .record_companion_base(shape.kind, &request_catalogue);
            }
        }
        match correlation {
            SettingCorrelation::Explicit {
                authorization,
                completion,
            } => {
                let fast_refusal =
                    shape.kind == ProviderSettingKind::Fast && catalogue_reported && !fast_matches;
                let different_value = shape.kind != ProviderSettingKind::Fast
                    && catalogue_reported
                    && target_present
                    && observed.as_ref().is_some_and(|v| {
                        v.0 != shape.sent
                            && shape.accepted_fallback.as_deref() != Some(v.0.as_str())
                    });
                let reported_refusal = fast_refusal || different_value;
                let current = reported_refusal.then(|| observed.clone()).flatten();
                let confirmed = if shape.kind == ProviderSettingKind::Fast {
                    observed.filter(|_| catalogue_reported && fast_matches)
                } else {
                    observed.filter(|value| {
                        value.0 == shape.sent
                            || shape.accepted_fallback.as_deref() == Some(value.0.as_str())
                    })
                };

                let observation = if let Some(value) = confirmed {
                    let mode_reason = shape.mode_confirmation.and_then(|mode| {
                        if shape.accepted_fallback.as_deref() == Some(value.0.as_str()) {
                            Some(crate::PermissionModeReason::AgentFellBack)
                        } else {
                            mode.reason
                        }
                    });
                    // Allocate the follow-up identity here. The owner decides
                    // whether it is needed after merging intervening reports.
                    let fast = (shape.kind == ProviderSettingKind::Model).then(|| FastFollowUp {
                        application: SettingApplication(Uuid::now_v7()),
                        input: session_event_model::InputId::generate(),
                    });
                    SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
                        value,
                        catalogue: shape.catalog.into_record(),
                        fast,
                        mode_reason,
                    }))
                } else if refused || reported_refusal {
                    SettingObservation::Refused {
                        current,
                        catalogue: reported_refusal.then(|| shape.catalog.into_record()),
                    }
                } else {
                    SettingObservation::Unknown
                };
                completion.send(WorkReply::Dispatch(DispatchResult::SettingFinished {
                    authorization,
                    observation,
                }));
            }
            SettingCorrelation::RestoreSetting {
                run,
                setting,
                completion,
            } => {
                let (outcome, catalogue) = if connection_lost {
                    (RestoreSettingOutcome::Disconnected, None)
                } else if let Some(value) = observed {
                    let outcome = if value.0 == shape.sent {
                        RestoreSettingOutcome::Confirmed(value)
                    } else {
                        RestoreSettingOutcome::ReportedOther(value)
                    };
                    (outcome, Some(shape.catalog.into_record()))
                } else if let Some(Err(error)) = reply
                    && !agent_client_protocol::is_incoming_transport_closed(&error)
                {
                    let reason =
                        crate::provider_acp_error_mapping::acp_operation_error(error).to_string();
                    (RestoreSettingOutcome::Rejected { reason }, None)
                } else {
                    (RestoreSettingOutcome::Unconfirmed, None)
                };
                completion.send(SettingFact::Setting {
                    restore: run,
                    setting,
                    outcome,
                    catalogue,
                });
            }
            SettingCorrelation::RestoreMode {
                run,
                setting,
                completion,
            } => {
                let outcome = match observed {
                    Some(value) if value.0 == shape.sent => RestoreModeOutcome::Confirmed(value),
                    Some(value) if shape.accepted_fallback.as_deref() == Some(value.0.as_str()) => {
                        RestoreModeOutcome::FellBack(value)
                    }
                    Some(value) => RestoreModeOutcome::ReportedOther(value),
                    None if refused => RestoreModeOutcome::Refused {
                        current: shape.current,
                    },
                    None => RestoreModeOutcome::Unconfirmed,
                };
                completion.send(SettingFact::Mode {
                    restore: run,
                    setting,
                    outcome,
                    catalogue: (catalogue_reported || confirmed_legacy_mode)
                        .then(|| shape.catalog.into_record()),
                });
            }
            SettingCorrelation::RestoreFastOff {
                run,
                setting,
                completion,
            } => {
                let cause = match &observed {
                    Some(value)
                        if !provider_session_machines::provider_settings_catalog::is_fast_off_select_value(
                            &value.0,
                        ) =>
                    {
                        Some(ObservationCause::ReportedOther)
                    }
                    Some(_) => None,
                    None if refused => Some(ObservationCause::Refused),
                    None => Some(ObservationCause::Unconfirmed),
                };
                completion.send(SettingFact::FastOff {
                    restore: run,
                    setting,
                    catalogue: catalogue_reported.then(|| shape.catalog.into_record()),
                    observation: SettingEvidence {
                        value: observed
                            .map_or(ObservedSetting::Unknown, ObservedSetting::Confirmed),
                        cause,
                    },
                });
            }
        }
    }
}

fn current_value(
    catalog: &ProviderSettingsCatalog,
    kind: ProviderSettingKind,
) -> Option<SettingValueId> {
    if kind == ProviderSettingKind::Fast {
        return catalog
            .fast_setting_name()
            .map(|name| SettingValueId(name.to_owned()));
    }
    if let Some(option) = catalog.config_option(kind) {
        Some(SettingValueId(match &option.current_value {
            ProviderConfigValue::Select(value) => value.clone(),
            ProviderConfigValue::Boolean(value) => value.to_string(),
        }))
    } else if kind == ProviderSettingKind::Mode {
        catalog.effective_settings().mode.map(SettingValueId)
    } else {
        None
    }
}
