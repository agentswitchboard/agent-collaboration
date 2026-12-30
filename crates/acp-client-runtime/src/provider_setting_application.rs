//! Apply requested settings against each newly advertised ACP option set.

use agent_client_protocol::schema::v1::{
    SessionConfigOption, SessionConfigOptionValue, SessionId, SetSessionConfigOptionRequest,
    SetSessionModeRequest,
};
use agent_client_protocol::{ConnectionTo, JsonRpcMessage, UntypedMessage};
use provider_session_machines::ProviderSettingKind;

use crate::provider_acp_error_mapping::acp_operation_error;
use crate::{AppliedProviderSetting, RequestedProviderSettings};
use agent_client_protocol::Agent;
use provider_session_machines::ProviderSettingsCatalog;
use std::time::Duration;

const SETTING_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) enum SettingSetupFailure {
    Invalid {
        kind: ProviderSettingKind,
        value: String,
        advertised: Vec<String>,
    },
    Agent {
        kind: ProviderSettingKind,
        value: String,
        reason: String,
        confirmed_current: bool,
    },
    Uncertain {
        kind: ProviderSettingKind,
        value: String,
    },
}

enum SettingResponseFailure {
    Rejected {
        reason: String,
        confirmed_current: bool,
    },
    Unknown,
}

struct SettingResponseWait<'clock> {
    clock: &'clock dyn router_clock::RuntimeClock,
}

/// The outcome of applying a start's settings in order.
pub(crate) struct InitialSettingsOutcome {
    pub(crate) applied: Vec<AppliedProviderSetting>,
    pub(crate) failure: Option<SettingSetupFailure>,
    /// Finished as soon as the mode is known, so a later failure carries it.
    pub(crate) permission_mode: crate::PermissionModeReport,
}

/// The mode value to send, and how its outcome is judged and reported.
struct PlannedMode {
    value: String,
    accepted_fallback: Option<String>,
    reason: Option<crate::PermissionModeReason>,
}

#[derive(Clone, Copy)]
pub(crate) struct InitialSettingTarget<'connection> {
    pub(crate) connection: &'connection ConnectionTo<Agent>,
    pub(crate) session_id: &'connection SessionId,
}

/// Applies the requested settings in order. A request without a mode leaves
/// the agent's mode alone; a named mode that fails returns its failure under
/// the explicit-setting rules (D1 spec R1, R2).
pub(crate) async fn apply_initial_settings(
    session: InitialSettingTarget<'_>,
    requested: &RequestedProviderSettings,
    catalog: &mut ProviderSettingsCatalog,
    behavior: &dyn crate::ProviderBehavior,
    clock: &dyn router_clock::RuntimeClock,
) -> InitialSettingsOutcome {
    let requested_mode = crate::RequestedPermissionMode::from_request(requested.mode.as_deref());
    let mut outcome = InitialSettingsOutcome {
        applied: Vec::new(),
        failure: None,
        permission_mode: crate::PermissionModeReport {
            requested: requested_mode.requested_name().map(str::to_owned),
            actual: None,
            reason: None,
        },
    };
    let planned_mode = if requested_mode == crate::RequestedPermissionMode::Unspecified {
        outcome.permission_mode.actual = catalog.effective_settings().mode;
        None
    } else {
        match crate::plan_permission_mode(
            requested_mode,
            &catalog.advertised_values(ProviderSettingKind::Mode),
            behavior.auto_permission_mode(),
        ) {
            Err(refusal) => {
                outcome.failure = Some(SettingSetupFailure::Invalid {
                    kind: ProviderSettingKind::Mode,
                    value: refusal.value,
                    advertised: refusal.accepted,
                });
                return outcome;
            }
            Ok(crate::PermissionModePlan::Keep { reason, .. }) => {
                outcome.permission_mode.actual = catalog.effective_settings().mode;
                outcome.permission_mode.reason = reason;
                None
            }
            Ok(crate::PermissionModePlan::Set {
                mode,
                accepted_fallback,
                reason,
                ..
            }) => Some(PlannedMode {
                value: mode,
                accepted_fallback,
                reason,
            }),
        }
    };
    for kind in [
        ProviderSettingKind::Mode,
        ProviderSettingKind::Model,
        ProviderSettingKind::Effort,
        ProviderSettingKind::Fast,
    ] {
        if kind == ProviderSettingKind::Fast {
            let Some(requested_fast) = planned_fast_value(&requested.fast, catalog) else {
                continue;
            };
            if let Err(failure) =
                apply_fast_setting(session, catalog, behavior, &requested_fast, clock).await
            {
                outcome.failure = Some(failure);
                return outcome;
            }
            outcome.applied.push(AppliedProviderSetting {
                kind,
                value: requested_fast,
            });
            continue;
        }
        let (value, accepted_fallback) = match kind {
            ProviderSettingKind::Mode => match &planned_mode {
                Some(planned) => (&planned.value, planned.accepted_fallback.as_deref()),
                None => continue,
            },
            ProviderSettingKind::Model => match requested.model.as_ref() {
                Some(value) => (value, None),
                None => continue,
            },
            ProviderSettingKind::Effort => match requested.effort.as_ref() {
                Some(value) => (value, None),
                None => continue,
            },
            ProviderSettingKind::Fast => continue,
        };
        if let Err(failure) = apply_one_setting(
            session,
            catalog,
            behavior,
            kind,
            value,
            SettingReadback::Create { accepted_fallback },
            SettingResponseWait { clock },
        )
        .await
        {
            outcome.failure = Some(failure);
            return outcome;
        }
        outcome.applied.push(AppliedProviderSetting {
            kind,
            value: value.clone(),
        });
        if kind == ProviderSettingKind::Mode
            && let Some(planned) = &planned_mode
        {
            record_confirmed_mode(&mut outcome, planned, catalog);
        }
    }
    outcome
}

/// Default value sent when the caller omits `fast` and the agent offers one.
pub(crate) const FAST_OFF: &str = "off";

/// Resolves the fast setting value to send on create, or `None` when leaving
/// the agent's default untouched.
pub(crate) fn planned_fast_value(
    fast: &crate::FastRequest,
    catalog: &ProviderSettingsCatalog,
) -> Option<String> {
    match fast {
        crate::FastRequest::Leave => None,
        crate::FastRequest::OffIfOffered => catalog.offers_fast().then(|| FAST_OFF.to_owned()),
        crate::FastRequest::Explicit(value) => {
            if value == "auto" && !catalog.fast_is_explicit_choice("auto") {
                None
            } else {
                Some(value.clone())
            }
        }
    }
}

/// Sends a harness-advertised fast option value (boolean or select) and confirms
/// that the agent's readback matches the requested value.
async fn apply_fast_setting(
    session: InitialSettingTarget<'_>,
    catalog: &mut ProviderSettingsCatalog,
    behavior: &dyn crate::ProviderBehavior,
    requested_value: &str,
    clock: &dyn router_clock::RuntimeClock,
) -> Result<(), SettingSetupFailure> {
    let invalid = |advertised: Vec<String>| SettingSetupFailure::Invalid {
        kind: ProviderSettingKind::Fast,
        value: requested_value.to_owned(),
        advertised,
    };
    if let Some(advertised) =
        catalog.unavailable_selection(ProviderSettingKind::Fast, requested_value)
    {
        return Err(invalid(advertised));
    }
    let Some(option) = catalog.config_option(ProviderSettingKind::Fast) else {
        return Err(invalid(Vec::new()));
    };
    let value = match option.current_value {
        provider_session_machines::ProviderConfigValue::Boolean(_) => {
            if provider_session_machines::provider_settings_catalog::is_fast_off_select_value(
                requested_value,
            ) {
                SessionConfigOptionValue::boolean(false)
            } else if provider_session_machines::provider_settings_catalog::is_fast_on_boolean_value(
                requested_value,
            ) {
                SessionConfigOptionValue::boolean(true)
            } else {
                return Err(invalid(
                    catalog.advertised_values(ProviderSettingKind::Fast),
                ));
            }
        }
        provider_session_machines::ProviderConfigValue::Select(_) => {
            let wire_value = option
                .choices
                .iter()
                .find(|choice| choice.value == requested_value)
                .or_else(|| {
                    (requested_value == FAST_OFF).then(|| {
                        option.choices.iter().find(|choice| {
                            provider_session_machines::provider_settings_catalog::is_fast_off_select_value(
                                &choice.value,
                            )
                        })
                    })
                    .flatten()
                })
                .ok_or_else(|| {
                    invalid(
                        option
                            .choices
                            .iter()
                            .map(|choice| choice.value.clone())
                            .collect(),
                    )
                })?;
            SessionConfigOptionValue::value_id(wire_value.value.clone())
        }
    };
    let request =
        SetSessionConfigOptionRequest::new(session.session_id.clone(), option.id.clone(), value);
    let result = match request.to_untyped_message() {
        Ok(request) => {
            match send_setting_request(session.connection, request, SettingResponseWait { clock })
                .await
            {
                Ok(response) => apply_fast_response(catalog, response, requested_value, behavior),
                Err(failure) => Err(failure),
            }
        }
        Err(_) => Err(SettingResponseFailure::Unknown),
    };
    result.map_err(|failure| match failure {
        SettingResponseFailure::Rejected {
            reason,
            confirmed_current,
        } => SettingSetupFailure::Agent {
            kind: ProviderSettingKind::Fast,
            value: requested_value.to_owned(),
            reason,
            confirmed_current,
        },
        SettingResponseFailure::Unknown => SettingSetupFailure::Uncertain {
            kind: ProviderSettingKind::Fast,
            value: requested_value.to_owned(),
        },
    })
}

/// For fast only, a readable answer that does not match the requested value, or
/// that no longer lists a fast option, is a definite refusal (D1 R8); an
/// unreadable one is unknown.
fn apply_fast_response(
    catalog: &mut ProviderSettingsCatalog,
    response: serde_json::Value,
    requested_value: &str,
    behavior: &dyn crate::ProviderBehavior,
) -> Result<(), SettingResponseFailure> {
    let updated = catalog_from_config_response(catalog, &response, behavior)?;
    let offers_fast = updated.offers_fast();
    let matches_request = updated.fast_value_matches(requested_value);
    // The agent answered readably: its catalog is the truth from here on,
    // whether or not it confirms the requested value (D1 V14), so nothing reports a stale one.
    *catalog = updated;
    if matches_request {
        Ok(())
    } else if !offers_fast {
        Err(SettingResponseFailure::Rejected {
            reason: "the agent's answer no longer lists a fast option".to_owned(),
            confirmed_current: true,
        })
    } else {
        Err(SettingResponseFailure::Rejected {
            reason: format!(
                "the agent's fast option did not confirm requested value {requested_value}"
            ),
            confirmed_current: true,
        })
    }
}

/// Finishes the mode report right after the agent confirmed the mode.
fn record_confirmed_mode(
    outcome: &mut InitialSettingsOutcome,
    planned: &PlannedMode,
    catalog: &ProviderSettingsCatalog,
) {
    let actual = catalog.effective_settings().mode;
    outcome.permission_mode.reason =
        if planned.accepted_fallback.is_some() && actual == planned.accepted_fallback {
            Some(crate::PermissionModeReason::AgentFellBack)
        } else {
            planned.reason
        };
    outcome.permission_mode.actual = actual;
}

enum SettingReadback<'a> {
    Create { accepted_fallback: Option<&'a str> },
    Restore,
}

/// A load can reset both choices. Effort belongs to the selected model,
/// so resolve it against the latest readback before planning mode and fast.
pub(crate) async fn reapply_saved_model_and_effort(
    session: InitialSettingTarget<'_>,
    catalog: &mut ProviderSettingsCatalog,
    behavior: &dyn crate::ProviderBehavior,
    requested_model: Option<&String>,
    requested_effort: Option<&String>,
    clock: &dyn router_clock::RuntimeClock,
) -> Result<Vec<String>, provider_session_machines::harness_lifecycle::OpeningFailure> {
    let mut notices = Vec::new();
    for (kind, requested) in [
        (ProviderSettingKind::Model, requested_model),
        (ProviderSettingKind::Effort, requested_effort),
    ] {
        let Some(value) = requested else { continue };
        let current = catalog.effective_settings();
        if kind == ProviderSettingKind::Effort {
            if requested_model.is_some_and(|model| current.model.as_ref() != Some(model))
                || current.effort.as_ref() == Some(value)
            {
                continue;
            }
        } else if current.model.as_ref() == Some(value) {
            continue;
        }
        let result = apply_one_setting(
            session,
            catalog,
            behavior,
            kind,
            value,
            SettingReadback::Restore,
            SettingResponseWait { clock },
        )
        .await;
        if session.connection.is_incoming_closed() {
            return Err(provider_session_machines::harness_lifecycle::OpeningFailure::Disconnected);
        }
        if let Err(failure) = result {
            let cause = match failure {
                SettingSetupFailure::Invalid { .. } => "is no longer offered by the agent",
                SettingSetupFailure::Agent { .. } => "was rejected by the agent",
                SettingSetupFailure::Uncertain { .. } => "was not confirmed by the agent",
            };
            tracing::warn!(?kind, cause, "saved ACP setting was not restored");
            let active = catalog.effective_settings();
            let actual = if kind == ProviderSettingKind::Model {
                active.model.as_deref()
            } else {
                active.effort.as_deref()
            };
            notices.push(restore_notice(kind, value, cause, actual));
            if kind == ProviderSettingKind::Model
                && let Some(effort) = requested_effort
            {
                notices.push(restore_notice(
                    ProviderSettingKind::Effort,
                    effort,
                    &format!("was not applied because model {value:?} could not be restored"),
                    active.effort.as_deref(),
                ));
            }
        }
    }
    Ok(notices)
}

fn restore_notice(
    kind: ProviderSettingKind,
    requested: &str,
    reason: &str,
    actual: Option<&str>,
) -> String {
    let name = kind.as_str();
    let continuing = match actual {
        Some(value) => format!("{name} {value:?}"),
        None => format!("the agent's current {name}"),
    };
    format!("Saved {name} {requested:?} {reason}. Continuing with {continuing}.")
}

async fn apply_one_setting(
    session: InitialSettingTarget<'_>,
    catalog: &mut ProviderSettingsCatalog,
    behavior: &dyn crate::ProviderBehavior,
    kind: ProviderSettingKind,
    value: &String,
    readback: SettingReadback<'_>,
    wait: SettingResponseWait<'_>,
) -> Result<(), SettingSetupFailure> {
    let advertised = catalog.advertised_values(kind);
    if !advertised.iter().any(|offered| offered == value) {
        return Err(SettingSetupFailure::Invalid {
            kind,
            value: value.clone(),
            advertised,
        });
    }
    let result = if let Some(option) = catalog.config_option(kind) {
        let request = SetSessionConfigOptionRequest::new(
            session.session_id.clone(),
            option.id.clone(),
            SessionConfigOptionValue::value_id(value.clone()),
        );
        match request.to_untyped_message() {
            Ok(request) => match send_setting_request(session.connection, request, wait).await {
                Ok(response) => {
                    apply_config_response(catalog, kind, value, readback, response, behavior)
                }
                Err(failure) => Err(failure),
            },
            Err(_) => Err(SettingResponseFailure::Unknown),
        }
    } else if kind == ProviderSettingKind::Mode && !catalog.modes.is_empty() {
        let request = SetSessionModeRequest::new(session.session_id.clone(), value.clone());
        let result = match request.to_untyped_message() {
            Ok(request) => send_setting_request(session.connection, request, wait)
                .await
                .and_then(|response| {
                    response
                        .is_object()
                        .then_some(())
                        .ok_or(SettingResponseFailure::Unknown)
                }),
            Err(_) => Err(SettingResponseFailure::Unknown),
        };
        if result.is_ok() {
            catalog.current_mode = Some(value.clone());
            catalog.mode_observation =
                provider_session_machines::ProviderModeObservation::FromCatalogue;
        }
        result
    } else {
        return Err(SettingSetupFailure::Invalid {
            kind,
            value: value.clone(),
            advertised,
        });
    };
    result.map_err(|failure| match failure {
        SettingResponseFailure::Rejected {
            reason,
            confirmed_current,
        } => SettingSetupFailure::Agent {
            kind,
            value: value.clone(),
            reason,
            confirmed_current,
        },
        SettingResponseFailure::Unknown => SettingSetupFailure::Uncertain {
            kind,
            value: value.clone(),
        },
    })
}

fn apply_config_response(
    catalog: &mut ProviderSettingsCatalog,
    kind: ProviderSettingKind,
    value: &str,
    readback: SettingReadback<'_>,
    response: serde_json::Value,
    behavior: &dyn crate::ProviderBehavior,
) -> Result<(), SettingResponseFailure> {
    let updated = catalog_from_config_response(catalog, &response, behavior)?;
    let effective = updated.effective_settings();
    let selected = match kind {
        ProviderSettingKind::Mode => effective.mode.as_deref(),
        ProviderSettingKind::Model => effective.model.as_deref(),
        ProviderSettingKind::Effort => effective.effort.as_deref(),
        // Fast is applied by apply_fast_off, never through this path.
        ProviderSettingKind::Fast => return Err(SettingResponseFailure::Unknown),
    };
    if selected != Some(value) {
        match readback {
            SettingReadback::Restore => {
                *catalog = updated;
                return Err(SettingResponseFailure::Rejected {
                    reason: "agent reported a different setting".to_owned(),
                    confirmed_current: true,
                });
            }
            SettingReadback::Create { accepted_fallback }
                if selected.is_some() && selected == accepted_fallback => {}
            SettingReadback::Create { .. } => return Err(SettingResponseFailure::Unknown),
        }
    }
    *catalog = updated;
    Ok(())
}

/// The catalog a set_config_option answer describes, or Unknown when the
/// answer can't be read.
fn catalog_from_config_response(
    catalog: &ProviderSettingsCatalog,
    response: &serde_json::Value,
    behavior: &dyn crate::ProviderBehavior,
) -> Result<ProviderSettingsCatalog, SettingResponseFailure> {
    let options = response
        .get("configOptions")
        .and_then(serde_json::Value::as_array)
        .ok_or(SettingResponseFailure::Unknown)?;
    let options = options
        .iter()
        .cloned()
        .map(serde_json::from_value::<SessionConfigOption>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| SettingResponseFailure::Unknown)?;
    let mut updated = catalog.clone();
    crate::provider_settings_catalog_codec::replace_catalog_config_options(&mut updated, &options);
    crate::provider_settings_catalog_codec::apply_model_metadata(
        &mut updated,
        behavior,
        response.get("_meta").and_then(serde_json::Value::as_object),
    );
    Ok(updated)
}

async fn send_setting_request(
    connection: &ConnectionTo<Agent>,
    request: UntypedMessage,
    wait: SettingResponseWait<'_>,
) -> Result<serde_json::Value, SettingResponseFailure> {
    let (reply, result) = tokio::sync::oneshot::channel();
    let clock = wait.clock;
    connection
        .send_request(request)
        .on_receiving_result(async move |response| {
            // This callback is owned by the connection's response correlation.
            // It stays registered when the local timeout drops `result`.
            let _result = reply.send(response);
            Ok(())
        })
        .map_err(|_| SettingResponseFailure::Unknown)?;
    let response = router_clock::timeout(clock, SETTING_RESPONSE_TIMEOUT, result)
        .await
        .map_err(|_| SettingResponseFailure::Unknown)?
        .map_err(|_| SettingResponseFailure::Unknown)?;
    match response {
        Ok(response) => Ok(response),
        Err(error) if agent_client_protocol::is_incoming_transport_closed(&error) => {
            Err(SettingResponseFailure::Unknown)
        }
        Err(error) => Err(SettingResponseFailure::Rejected {
            reason: acp_operation_error(error).to_string(),
            confirmed_current: false,
        }),
    }
}
