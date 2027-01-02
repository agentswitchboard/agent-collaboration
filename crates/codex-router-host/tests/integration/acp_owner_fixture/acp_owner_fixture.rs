//! Scripted ACP fixtures addressed through the session owner and ordered wire ports.

#[path = "acp_owner_fixture_operations.rs"]
mod operations;
#[path = "acp_fixture_steering.rs"]
mod steering;

use acp_client_runtime::{
    AcpRequestPayloads, AgentSessionClient, ExternalProviderCreatedSession,
    ExternalProviderRuntimeError, ProviderCapabilityReport, ProviderPromptDispatchObservation,
    ProviderSettingRequest, ProviderTurnInput, RequestedProviderSettings, SessionEventSink,
    SessionRestoreSetup, SessionWorkRoots,
    owner_session_open::{OwnerOpenedSession, OwnerSessionOpenSetup},
};
use provider_session_machines::{
    EffectiveProviderSettings,
    session_lifecycle_machine::{CloseAttempt, LoadAttempt, RestoreVia, SessionLifecycle},
    session_owner::{
        CancelDrainReport, CloseOutcome, CloseRequest, ConnectionEpoch, CreatedSessionFacts,
        OwnerAddress, OwnerIncarnation, OwnerInput, OwnerSetting, PromptAdmission, RemoteEffect,
        RestoreDisposition, RestoreFailure, RestoreResult, RevokeReason, RunAttempt,
        SessionOwnerCommand, SessionOwnerReply,
    },
    session_setting_machine::{SettingApplication, SettingValueId},
    session_turn_machine::TurnId,
};
use session_event_model::{InputId, PreparedPrompt};
use std::{
    collections::HashMap,
    ops::Deref,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use switchboard_harness_controller::session_owner_task::{SessionOwnerHandle, SessionOwnerTask};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[path = "acp_owner_fixture_ports.rs"]
mod ports;

type FixtureResult<T> = Result<T, ExternalProviderRuntimeError>;

pub struct PolicyFixtureClient<P: AcpRequestPayloads> {
    connection: AgentSessionClient<P>,
    sink: Arc<dyn SessionEventSink>,
    epoch: ConnectionEpoch,
    sessions: Mutex<HashMap<String, Arc<FixtureSession<P>>>>,
}

struct FixtureSession<P: AcpRequestPayloads> {
    address: OwnerAddress,
    owner: SessionOwnerHandle,
    state: Arc<Mutex<FixtureState<P>>>,
    stop: CancellationToken,
}

struct FixtureState<P: AcpRequestPayloads> {
    capabilities: ProviderCapabilityReport,
    replies: HashMap<Uuid, oneshot::Sender<SessionOwnerReply>>,
    inputs: HashMap<InputId, FixtureInput<P>>,
    restores: HashMap<LoadAttempt, (PathBuf, SessionRestoreSetup)>,
    active_context: Option<(TurnId, P::Context)>,
    cancel_report: tokio::sync::watch::Sender<Option<Result<CancelDrainReport, RevokeReason>>>,
}

struct FixtureInput<P: AcpRequestPayloads> {
    content: PreparedPrompt,
    context: Option<P::Context>,
    dispatch: Option<oneshot::Sender<ProviderPromptDispatchObservation>>,
}

impl<P: AcpRequestPayloads> Default for FixtureState<P> {
    fn default() -> Self {
        Self {
            capabilities: ProviderCapabilityReport::default(),
            replies: HashMap::new(),
            inputs: HashMap::new(),
            restores: HashMap::new(),
            active_context: None,
            cancel_report: tokio::sync::watch::channel(None).0,
        }
    }
}

impl<P: AcpRequestPayloads> Deref for PolicyFixtureClient<P> {
    type Target = AgentSessionClient<P>;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

impl<P: AcpRequestPayloads> std::fmt::Debug for PolicyFixtureClient<P> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PolicyFixtureClient")
            .field("connection", &self.connection)
            .finish_non_exhaustive()
    }
}

impl<P: AcpRequestPayloads> PolicyFixtureClient<P> {
    fn from_connection(connection: AgentSessionClient<P>, sink: Arc<dyn SessionEventSink>) -> Self {
        Self {
            connection,
            sink,
            epoch: ConnectionEpoch(Uuid::now_v7()),
            sessions: Mutex::default(),
        }
    }

    fn session(&self, id: &str) -> FixtureResult<Arc<FixtureSession<P>>> {
        lock(&self.sessions)
            .get(id)
            .cloned()
            .ok_or(ExternalProviderRuntimeError::LocalNotFound)
    }

    fn open_owner(
        &self,
        id: String,
        address: OwnerAddress,
        created: Option<(OwnerOpenedSession, CreatedSessionFacts)>,
    ) -> FixtureResult<Arc<FixtureSession<P>>> {
        use std::collections::hash_map::Entry;
        let mut sessions = lock(&self.sessions);
        match sessions.entry(id.clone()) {
            Entry::Occupied(_) if created.is_some() => Err(
                ExternalProviderRuntimeError::Operation("duplicate provider session ID".into()),
            ),
            Entry::Occupied(entry) => Ok(entry.get().clone()),
            Entry::Vacant(entry) => {
                let (task, owner) = SessionOwnerTask::new(address, self.connection.runtime_clock());
                let stop = CancellationToken::new();
                let session = Arc::new(FixtureSession {
                    address,
                    owner,
                    state: Arc::default(),
                    stop: stop.clone(),
                });
                let ports = ports::FixturePorts::new(
                    id,
                    session.state.clone(),
                    self.connection.owner_wire(),
                    self.connection.owner_approval_bindings(),
                    self.sink.clone(),
                    stop.clone(),
                    created,
                );
                let connection_retired = self.connection.retirement();
                let completion = session.owner.completion_port();
                let stop_watcher = stop.clone();
                tokio::spawn(async move {
                    tokio::select! {
                        () = stop_watcher.cancelled() => {}
                        () = connection_retired.cancelled() => {
                            let _stopped = completion.send_stream(
                                address,
                                provider_session_machines::session_owner::OwnerEvent::ConnectionLost,
                                &stop_watcher,
                            ).await;
                        }
                    }
                });
                tokio::spawn(task.run(ports, stop));
                entry.insert(session.clone());
                Ok(session)
            }
        }
    }

    fn fresh_address(&self) -> OwnerAddress {
        OwnerAddress {
            incarnation: OwnerIncarnation(Uuid::now_v7()),
            connection_epoch: self.epoch,
        }
    }

    pub async fn create_session_with_work_roots(
        &self,
        cwd: PathBuf,
        scratch_folder: Option<PathBuf>,
        requested: RequestedProviderSettings,
        work_roots: SessionWorkRoots,
    ) -> FixtureResult<ExternalProviderCreatedSession> {
        let address = self.fresh_address();
        let mut opened = self
            .owner_wire()
            .create(
                address.incarnation,
                OwnerSessionOpenSetup {
                    requested_access: None,
                    cwd,
                    scratch_folder,
                    work_roots,
                    mcp_session_auth: None,
                },
            )
            .map_err(fixture_error)?
            .await
            .map_err(fixture_error)??;
        let setup = opened
            .configure_create(&requested, self.runtime_clock().as_ref())
            .await?;
        let facts = setup.owner_facts(&opened);
        let session = self.open_owner(opened.provider_id(), address, Some((opened, facts)))?;
        session
            .admit(SessionOwnerCommand::Create {
                operation: Uuid::now_v7(),
            })
            .await?;
        session
            .owner
            .snapshots()
            .wait_for(|snapshot| matches!(snapshot.lifecycle, SessionLifecycle::Live { .. }))
            .await
            .map_err(fixture_error)?;
        if let Some(failure) = setup.settings_failure {
            return Err(failure);
        }
        Ok(setup.created)
    }

    pub async fn load_session(&self, id: String, cwd: PathBuf) -> FixtureResult<()> {
        self.restore(id, cwd, SessionRestoreSetup::default(), RestoreVia::Load)
            .await
            .map(|_| ())
    }

    pub async fn resume_session(&self, id: String, cwd: PathBuf) -> FixtureResult<()> {
        self.restore(id, cwd, SessionRestoreSetup::default(), RestoreVia::Resume)
            .await
            .map(|_| ())
    }

    pub async fn restore(
        &self,
        id: String,
        cwd: PathBuf,
        setup: SessionRestoreSetup,
        via: RestoreVia,
    ) -> FixtureResult<RestoreResult> {
        let capabilities = self.connection.connection_capability_report().await;
        let unsupported = match via {
            RestoreVia::Load if !capabilities.supports_load => Some("session/load"),
            RestoreVia::Resume if !capabilities.supports_resume => Some("session/resume"),
            _ => None,
        };
        if let Some(capability) = unsupported {
            return Err(ExternalProviderRuntimeError::UnsupportedCapability { capability });
        }
        let session = self.open_owner(id, self.fresh_address(), None)?;
        let operation = Uuid::now_v7();
        let attempt = LoadAttempt(operation);
        lock(&session.state).restores.insert(attempt, (cwd, setup));
        match session
            .settle(operation, SessionOwnerCommand::Restore { attempt, via })
            .await?
        {
            SessionOwnerReply::RestoreFinished(result) => match &result.disposition {
                RestoreDisposition::Restored { .. } => Ok(result),
                RestoreDisposition::Retired {
                    failure: RestoreFailure::Closed,
                    ..
                } => Err(ExternalProviderRuntimeError::SessionReleased),
                RestoreDisposition::Retired {
                    failure: RestoreFailure::SilentRetryExhausted(message),
                    ..
                } => Err(ExternalProviderRuntimeError::SilentRetryExhausted(message)),
                RestoreDisposition::Retired {
                    failure: RestoreFailure::NoAnswer,
                    ..
                } => Err(ExternalProviderRuntimeError::RestoreNoAnswer),
                RestoreDisposition::Retired { failure, .. }
                    if let Some(coded) = failure.coded_evidence() =>
                {
                    Err(coded.into())
                }
                RestoreDisposition::Retired { failure, .. } => {
                    Err(fixture_error(failure.next_step()))
                }
            },
            _ => Err(ExternalProviderRuntimeError::TransportFailure),
        }
    }

    pub async fn close_session(&self, id: String) -> FixtureResult<()> {
        if !self.capability_report(&id).await.supports_close {
            return Err(ExternalProviderRuntimeError::UnsupportedCapability {
                capability: "session/close",
            });
        }
        let session = self.session(&id)?;
        let generation = session.generation()?;
        let operation = Uuid::now_v7();
        let provider_supports_close = lock(&session.state).capabilities.supports_close;
        let command = SessionOwnerCommand::CloseWithCapability(CloseRequest {
            run: RunAttempt {
                generation,
                attempt: CloseAttempt(operation),
            },
            provider_supports_close,
        });
        match session.settle(operation, command).await? {
            SessionOwnerReply::CloseFinished {
                outcome: CloseOutcome::Confirmed | CloseOutcome::RouterOnly,
                ..
            } => Ok(()),
            SessionOwnerReply::CloseFinished { outcome, .. } => {
                Err(fixture_error(outcome.human_phrase()))
            }
            _ => Err(ExternalProviderRuntimeError::TransportFailure),
        }
    }

    pub async fn set_setting(
        &self,
        id: String,
        request: ProviderSettingRequest,
    ) -> FixtureResult<EffectiveProviderSettings> {
        let session = self.session(&id)?;
        if request.intent == session_event_model::SettingApplicationIntent::ExplicitChange
            && !(request.kind == provider_session_machines::ProviderSettingKind::Mode
                && request.value == acp_client_runtime::AUTO_PERMISSION_MODE)
            && let Some(advertised) = self
                .settings_catalog(&id)
                .and_then(|catalog| catalog.unavailable_selection(request.kind, &request.value))
        {
            return Err(ExternalProviderRuntimeError::InvalidSetting {
                setting: request.kind,
                value: request.value,
                advertised,
                provider_session_id: id,
                disposition: acp_client_runtime::InvalidSettingSessionDisposition::RemainsCreated,
            });
        }
        let operation = Uuid::now_v7();
        let setting = OwnerSetting {
            change: RunAttempt {
                generation: session.generation()?,
                attempt: SettingApplication(operation),
            },
            kind: request.kind,
        };
        let input = InputId::generate();
        let value = SettingValueId(request.value.clone());
        let command = match request.intent {
            session_event_model::SettingApplicationIntent::ExplicitChange => {
                SessionOwnerCommand::Set {
                    input,
                    setting,
                    value,
                    expected_model: request.expected_model.map(SettingValueId),
                }
            }
            session_event_model::SettingApplicationIntent::TurnContext => {
                SessionOwnerCommand::SetInContext {
                    input,
                    setting,
                    value,
                    expected_model: request.expected_model.map(SettingValueId),
                    reuse_confirmed: self.connection.can_reuse_setting_confirmation(request.kind),
                }
            }
        };
        match session.settle(operation, command).await? {
            SessionOwnerReply::SettingKept { .. } => Ok(session.effective_settings()),
            SessionOwnerReply::SettingFinished {
                remote: RemoteEffect::Applied,
                ..
            } => Ok(session.effective_settings()),
            SessionOwnerReply::SettingFinished {
                remote: RemoteEffect::None,
                ..
            } if request.kind == provider_session_machines::ProviderSettingKind::Fast
                && request.value == "auto" =>
            {
                Ok(session.effective_settings())
            }
            SessionOwnerReply::SettingFinished {
                remote: RemoteEffect::Unknown,
                ..
            } => Err(ExternalProviderRuntimeError::SettingOutcomeUnknown {
                provider_session_id: id,
                setting: request.kind,
                value: request.value,
            }),
            SessionOwnerReply::SettingFinished { .. } => {
                Err(ExternalProviderRuntimeError::SettingFailed {
                    setting: request.kind,
                    value: request.value,
                    reason: "setting was not applied".into(),
                })
            }
            SessionOwnerReply::ModelFastFinished { fast, .. } => {
                use provider_session_machines::{
                    ProviderSettingKind, session_owner::ModelFastOutcome,
                };
                match fast {
                    ModelFastOutcome::ConfirmedOff => Ok(session.effective_settings()),
                    ModelFastOutcome::NotOffered => {
                        Err(ExternalProviderRuntimeError::FastNotOffered)
                    }
                    ModelFastOutcome::Refused => Err(ExternalProviderRuntimeError::SettingFailed {
                        setting: ProviderSettingKind::Fast,
                        value: "off".to_owned(),
                        reason: "the provider refused fast off".to_owned(),
                    }),
                    ModelFastOutcome::Unconfirmed => {
                        Err(ExternalProviderRuntimeError::SettingOutcomeUnknown {
                            provider_session_id: id,
                            setting: ProviderSettingKind::Fast,
                            value: "off".to_owned(),
                        })
                    }
                }
            }
            SessionOwnerReply::SettingNotSent { refusal, .. } => {
                use provider_session_machines::session_owner::SessionOwnerRefusal;
                Err(match refusal {
                    SessionOwnerRefusal::SettingContextChanged => {
                        ExternalProviderRuntimeError::SettingsContextChanged
                    }
                    SessionOwnerRefusal::SettingsUnresolved => {
                        ExternalProviderRuntimeError::SettingsUnresolved {
                            answer: RevokeReason::SettingsUnresolved.human_phrase().to_owned(),
                        }
                    }
                    other => ExternalProviderRuntimeError::LocalBusy {
                        answer: format!("{other:?}"),
                    },
                })
            }
            _ => Err(ExternalProviderRuntimeError::TransportFailure),
        }
    }

    pub async fn submit_with_approval_dispatch_for_input(
        &self,
        id: String,
        input_id: InputId,
        request: ProviderTurnInput,
        approval: P::Context,
        dispatch: Option<oneshot::Sender<ProviderPromptDispatchObservation>>,
    ) -> FixtureResult<acp_client_runtime::ExternalProviderPromptOutcome> {
        let approval_operation = self.connection.policy_operation_id(&approval);
        let session = self.session(&id)?;
        let capabilities = lock(&session.state).capabilities.clone();
        let content = match self.prepare_owner_prompt(request, &capabilities) {
            Ok(content) => content,
            Err(error) => {
                report_prompt_refusal(dispatch, &error);
                return Err(error);
            }
        };
        let operation = Uuid::now_v7();
        let input = OwnerInput {
            generation: session.generation()?,
            operation,
            input: input_id.clone(),
            turn: TurnId(Uuid::now_v7()),
        };
        let admission = if matches!(
            session.owner.snapshots().borrow().lifecycle,
            SessionLifecycle::Loading { .. }
        ) {
            PromptAdmission::Auto {
                steering_supported: false,
            }
        } else {
            PromptAdmission::Direct
        };
        let command = if content.selected_skills().is_empty() {
            SessionOwnerCommand::Prompt {
                input: input.clone(),
                admission,
            }
        } else {
            SessionOwnerCommand::PromptWithSkills {
                input: input.clone(),
                admission,
                selected: content.selected_skills().to_vec(),
            }
        };
        lock(&session.state).inputs.insert(
            input.input.clone(),
            FixtureInput {
                content,
                context: Some(approval),
                dispatch,
            },
        );
        let reply = match session.settle(operation, command).await {
            Ok(reply) => reply,
            Err(error) => {
                let dispatch = lock(&session.state)
                    .inputs
                    .remove(&input_id)
                    .and_then(|payload| payload.dispatch);
                report_prompt_refusal(dispatch, &error);
                return Err(error);
            }
        };
        match reply {
            SessionOwnerReply::PromptCompleted { ref completion, .. }
                if completion.local_cause
                    == Some(session_event_model::LocalCause::OutputOverflow) =>
            {
                Err(ExternalProviderRuntimeError::PromptOutputLimitExceeded)
            }
            SessionOwnerReply::PromptCompleted { ref completion, .. }
                if matches!(completion.local_cause.as_ref(),
                    Some(session_event_model::LocalCause::Other(cause)) if cause == "compactionUnconfirmed") =>
            {
                Err(ExternalProviderRuntimeError::CompactionUnconfirmed)
            }
            SessionOwnerReply::PromptFailed { failure, .. } => Err(failure.into()),
            SessionOwnerReply::PromptCompleted { completion, .. } => {
                Ok(acp_client_runtime::ExternalProviderPromptOutcome {
                    output: completion.response,
                    stop_reason: completion.stop_reason,
                    permission_refusal_reason: self
                        .connection
                        .take_permission_refusal(&approval_operation),
                })
            }
            SessionOwnerReply::InputUnsent { reason, .. } => {
                if reason == RevokeReason::SkillSelectionChanged {
                    Err(ExternalProviderRuntimeError::Behavior(
                        acp_client_runtime::ProviderError::InvalidSelection,
                    ))
                } else if reason == RevokeReason::SettingsUnresolved {
                    Err(ExternalProviderRuntimeError::SettingsUnresolved {
                        answer: reason.human_phrase().to_owned(),
                    })
                } else {
                    Err(fixture_error(reason.human_phrase()))
                }
            }
            _ if self.connection.frame_limit_exceeded() => {
                Err(ExternalProviderRuntimeError::FrameLimitExceeded)
            }
            _ => Err(ExternalProviderRuntimeError::TransportFailure),
        }
    }
}

fn report_prompt_refusal(
    dispatch: Option<oneshot::Sender<ProviderPromptDispatchObservation>>,
    error: &ExternalProviderRuntimeError,
) {
    use acp_client_runtime::ProviderDispatchRefusal;
    if let Some(dispatch) = dispatch {
        let refusal = match error {
            ExternalProviderRuntimeError::Behavior(reason) => {
                Some(ProviderDispatchRefusal::Behavior(*reason))
            }
            ExternalProviderRuntimeError::UnsupportedContent { content_type } => {
                Some(ProviderDispatchRefusal::UnsupportedContent(content_type))
            }
            ExternalProviderRuntimeError::SettingsUnresolved { answer } => {
                Some(ProviderDispatchRefusal::SettingsUnresolved {
                    answer: answer.clone(),
                })
            }
            ExternalProviderRuntimeError::LocalBusy { answer } => {
                Some(ProviderDispatchRefusal::Busy {
                    answer: answer.clone(),
                })
            }
            _ => None,
        };
        let _caller_gone = dispatch.send(refusal.map_or(
            ProviderPromptDispatchObservation::NotSubmitted,
            ProviderPromptDispatchObservation::Refused,
        ));
    }
}

fn fixture_error(error: impl std::fmt::Display) -> ExternalProviderRuntimeError {
    ExternalProviderRuntimeError::Operation(error.to_string())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
