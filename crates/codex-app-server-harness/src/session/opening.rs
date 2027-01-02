//! Capture the live catalog and history before transferring a socket to the reader.
use crate::{
    projection::{item_projection, thread_history::History},
    provider::HeldThread,
    server_lookup::{CodexServerRequest, ConnectionInputs},
    session::connection::{Connection, Failure, open_parameters},
};
use provider_session_machines::harness_lifecycle::{SessionLifecyclePort, SessionObservation};
use serde_json::{Value, json};
use session_event_model::HarnessRequestPayloads;
use std::{num::NonZeroUsize, sync::Arc};
use switchboard_harness_contracts::{
    CreationEffect, HarnessSessionId, LifecycleFact, OpenAttempt, OpenSetup, OpeningFact,
    OpeningFailure, ProviderSettingKind, ProviderWireFailure, ProviderWireFailureKind,
    ReplayCompleteness, RequestedProviderSettings, RestoreLoadReadback, RestoreVia, RestoredMode,
    RestoredOpening, RestoredSetting, SettingApplication, SettingValueId,
};
use vendor_protocol::codex::ThreadStartParams;
pub(super) async fn prepare(
    inputs: Arc<ConnectionInputs>,
    attempt: OpenAttempt,
    session: Option<HarnessSessionId>,
    setup: OpenSetup,
    requested: &RequestedProviderSettings,
    load_events: Option<SessionLifecyclePort>,
) -> Result<HeldThread, Failure> {
    let mut params = open_parameters(&setup, &inputs)
        .await
        .map_err(|_| Failure::Refused(-32602, "Codex launch setup was refused".into()))?;
    let request = session
        .clone()
        .map_or_else(|| inputs.new_request(), CodexServerRequest::Existing);
    let mut connection = Connection::open(inputs, request).await?;
    let mut settings = match connection.catalogue().await {
        Ok(settings) => settings,
        Err(Failure::Refused(..))
            if session.is_some()
                || (requested.model.is_none()
                    && requested.effort.is_none()
                    && requested.mode.is_none()) =>
        {
            Default::default()
        }
        Err(error) => return Err(error),
    };
    if session.is_none() && !settings.validate(requested) {
        return Err(Failure::Refused(
            -32602,
            "setting value is not offered for this session".into(),
        ));
    }
    let offered_model = requested.model.as_ref().filter(|id| {
        settings
            .catalog
            .unavailable_selection(ProviderSettingKind::Model, id)
            .is_none()
    });
    if let Some(model) = offered_model {
        params
            .as_object_mut()
            .ok_or(Failure::Invalid)?
            .insert("model".into(), json!(model));
    }
    let (session, history) = if let Some(id) = session {
        let result = match connection.resume(&id, params).await {
            Ok(result) => result,
            Err(error) => {
                if let (Failure::LiveElsewhere, OpenAttempt::Restore(run), Some(events)) =
                    (&error, attempt, load_events)
                    && let Ok(mut snapshot) = connection.history(&id.0).await
                {
                    let (mut history, completeness) = project_history(&mut snapshot);
                    // Only a complete walk may establish the first durable history.
                    if completeness == ReplayCompleteness::Complete {
                        history.extend(
                            item_projection::read_only_notice()
                                .into_iter()
                                .map(SessionObservation::Item),
                        );
                        events
                            .send(LifecycleFact::Replay { run, history })
                            .await
                            .map_err(|_| Failure::Lost)?;
                    }
                }
                return Err(error);
            }
        };
        // The owner compares saved choices with this readback, model first.
        // In particular the effort choices belong to the resumed thread's model.
        settings.read_opening(
            &result,
            RequestedProviderSettings {
                model: offered_model.cloned(),
                ..Default::default()
            },
        );
        let history = connection.history(&id.0).await?;
        (id, history)
    } else {
        let mut start = params;
        start
            .as_object_mut()
            .ok_or(Failure::Invalid)?
            .insert("ephemeral".into(), json!(false));
        let result = connection.request::<ThreadStartParams>(start).await?;
        settings.read_opening(&result, requested.clone());
        let id = result
            .pointer("/thread/id")
            .unwrap_or(&Value::Null)
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(Failure::Invalid)?;
        (HarnessSessionId(id.into()), History::default())
    };
    Ok(HeldThread {
        settings,
        skills: Arc::default(),
        attempt,
        session,
        connection,
        history,
        setup,
    })
}
fn opening_failure(error: Failure, inputs: &ConnectionInputs) -> OpeningFailure {
    let coded = |kind, code| ProviderWireFailure {
        kind,
        code,
        correlation_id: (inputs.next_id)(),
    };
    match error {
        Failure::LiveElsewhere => OpeningFailure::Refused(coded(
            ProviderWireFailureKind::Recognized {
                explanation: "live elsewhere",
            },
            -32600,
        )),
        Failure::NotFound => {
            OpeningFailure::ProviderError(coded(ProviderWireFailureKind::SessionNotFound, -32600))
        }
        Failure::Refused(-32602, _) => {
            OpeningFailure::Refused(coded(ProviderWireFailureKind::InvalidParams, -32602))
        }
        Failure::Refused(code, _) => {
            OpeningFailure::Refused(coded(ProviderWireFailureKind::Rejected, code))
        }
        Failure::Migrated | Failure::Invalid | Failure::Lost => OpeningFailure::OutcomeUnknown,
    }
}
pub(super) fn failure_fact(
    attempt: OpenAttempt,
    error: Failure,
    inputs: &ConnectionInputs,
) -> OpeningFact {
    let failure = opening_failure(error, inputs);
    match attempt {
        OpenAttempt::Create(attempt) => OpeningFact::CreateFailed {
            attempt,
            remote: if matches!(failure, OpeningFailure::Refused(_)) {
                CreationEffect::None
            } else {
                CreationEffect::Unknown
            },
            failure,
        },
        OpenAttempt::Restore(run) => OpeningFact::RestoreFailed { run, failure },
    }
}
fn project_history(source: &mut History) -> (Vec<SessionObservation>, ReplayCompleteness) {
    let mut history = Vec::new();
    if let Some(turn) = source.truncated_active_turn.take() {
        history.extend(
            item_projection::truncated_turn_notice(&turn)
                .into_iter()
                .map(SessionObservation::Item),
        );
    }
    for row in &source.items {
        let done = source.is_complete(row);
        let facts = item_projection::project(&row["item"], done);
        if facts.is_empty() {
            source.skipped += 1;
        }
        history.extend(facts.into_iter().map(SessionObservation::Item));
    }
    let completeness = NonZeroUsize::new(source.skipped)
        .map_or(ReplayCompleteness::Complete, |skipped_updates| {
            ReplayCompleteness::Incomplete { skipped_updates }
        });
    (history, completeness)
}

impl<P: HarnessRequestPayloads> crate::provider::CodexAppServerHarnessProvider<P> {
    /// Read a thread held by another writer without taking its writer lock.
    pub async fn read_only_history(
        &self,
        session: HarnessSessionId,
    ) -> Result<(Vec<SessionObservation>, ReplayCompleteness), OpeningFailure> {
        let inputs = &self.inputs;
        router_clock::timeout(
            inputs.clock.as_ref(),
            std::time::Duration::from_secs(60),
            async {
                let mut link = Connection::open(
                    inputs.clone(),
                    CodexServerRequest::Existing(session.clone()),
                )
                .await?;
                let mut history = link.history(&session.0).await?;
                Ok(project_history(&mut history))
            },
        )
        .await
        .map_err(|_| OpeningFailure::OutcomeUnknown)?
        .map_err(|error| opening_failure(error, inputs))
    }
}

pub(super) async fn publish_opening(
    mut held: HeldThread,
    via: RestoreVia,
    events: SessionLifecyclePort,
    requested: RequestedProviderSettings,
) -> Result<(HeldThread, OpeningFact), Failure> {
    let fact = match held.attempt {
        OpenAttempt::Create(attempt) => OpeningFact::Created {
            attempt,
            session: held.session.clone(),
        },
        OpenAttempt::Restore(run) => {
            let application = || SettingApplication((held.connection.inputs.next_id)());
            let reapply = |value| RestoredSetting::Reapply {
                application: application(),
                value: SettingValueId(value),
            };
            let catalog = &held.settings.catalog;
            let mode = match requested.mode {
                Some(value) if !catalog.modes.iter().any(|choice| choice.value == value) => {
                    RestoredMode::NotOffered {
                        current: catalog.current_mode.clone().map(SettingValueId),
                    }
                }
                Some(value) if catalog.current_mode.as_ref() != Some(&value) => {
                    RestoredMode::Reapply {
                        application: application(),
                        value: SettingValueId(value),
                    }
                }
                _ if catalog.current_mode.is_some() => RestoredMode::Observed,
                _ => RestoredMode::NotOffered { current: None },
            };
            let readback = RestoreLoadReadback {
                model: requested.model.map(reapply),
                effort: requested.effort.map(reapply),
                fast_fallback_application: None,
                catalogue: held.settings.record(),
                router_auto_requested: held.setup.work_roots.router_auto,
                mode,
                fast_on: None,
            };
            let opening = match via {
                RestoreVia::Resume => RestoredOpening::Resumed {
                    readback,
                    accepted_mode_fallback: None,
                },
                RestoreVia::Load => {
                    let (history, replay) = project_history(&mut held.history);
                    events
                        .send(LifecycleFact::Replay { run, history })
                        .await
                        .map_err(|_| Failure::Lost)?;
                    RestoredOpening::Loaded {
                        readback,
                        accepted_mode_fallback: None,
                        replay,
                    }
                }
            };
            OpeningFact::Restored { run, opening }
        }
    };
    Ok((held, fact))
}
