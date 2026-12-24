//! Exercise the provider with the same owner and wire ports as the Host.

#[path = "owner_fixture_helpers.rs"]
mod helpers;

use super::*;
use crate::session_owner_calls::InputAcceptance;
use crate::session_owner_door::SessionOwnerDoor;
use collaboration_protocol::{ProviderBindingIdentity, ProviderOperationKind};
use provider_session_machines::{
    harness_lifecycle::{OpenSetup, RequestedProviderSettings},
    session_lifecycle_machine::{CloseAttempt, SessionLifecycle},
    session_owner::{
        CloseOutcome, CloseRequest, OwnerInput, PromptAdmission, RestoreDisposition, RunAttempt,
        SessionOwnerCommand, SessionOwnerReply,
    },
    session_turn_machine::{SessionTurn, TurnId},
};
use session_event_model::{InputId, ProviderSubmission};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use uuid::Uuid;

pub(super) struct RuntimeFixture {
    _directory: Option<tempfile::TempDir>,
    store: Arc<Mutex<ProviderOperationStore>>,
    binding: ProviderBindingIdentity,
    door: Arc<SessionOwnerDoor>,
}

#[cfg(debug_assertions)]
impl ExternalProviderRuntime {
    pub(crate) fn try_recovered_handover_for_test(
        &self,
        authorization: &provider_session_machines::session_owner::DispatchAuthorization,
    ) -> Result<
        provider_session_machines::session_owner::DispatchResult,
        provider_session_machines::harness_lifecycle::HandOverRefusal,
    > {
        self.client
            .owner_wire()
            .try_recovered_handover_for_test(authorization)
    }
}

impl ExternalProviderRuntime {
    pub(super) async fn fixture(&self) -> Result<&RuntimeFixture, ExternalProviderRuntimeError> {
        self.fixture
            .get_or_try_init(|| async {
                let binding = switchboard_session_store::store_fixture::mock_binding();
                let (directory, store, hub, binding) = if let Some((hub, endpoint)) =
                    &self.fixture_hub
                {
                    let endpoint = serde_json::from_value(
                        serde_json::to_value(endpoint).map_err(fixture_error)?,
                    )
                    .map_err(fixture_error)?;
                    let binding = ProviderBindingIdentity {
                        endpoint,
                        ..binding
                    };
                    (
                        None,
                        self.fixture_store
                            .clone()
                            .ok_or_else(|| fixture_error("missing fixture session store"))?,
                        hub.clone(),
                        binding,
                    )
                } else {
                    let directory = tempfile::tempdir().map_err(fixture_error)?;
                    let store = Arc::new(Mutex::new(
                        ProviderOperationStore::open(&directory.path().join("operations.sqlite"))
                            .await
                            .map_err(fixture_error)?,
                    ));
                    let hub = Arc::new(ProviderSessionEventHub::new(
                        self.client.runtime_clock(),
                        crate::provider_test_support::registration_scope(store.clone()),
                    ));
                    (Some(directory), store, hub, binding)
                };
                let door = self.session_owner_door(store.clone(), hub);
                Ok(RuntimeFixture {
                    _directory: directory,
                    store,
                    binding,
                    door,
                })
            })
            .await
    }

    pub async fn create_session(
        &self,
        cwd: PathBuf,
    ) -> Result<String, ExternalProviderRuntimeError> {
        self.create_session_with_settings(cwd, RequestedProviderSettings::default())
            .await
    }

    pub(super) async fn create_session_with_settings(
        &self,
        cwd: PathBuf,
        settings: RequestedProviderSettings,
    ) -> Result<String, ExternalProviderRuntimeError> {
        let fixture = self.fixture().await?;
        let operation = OperationId::generate();
        fixture
            .admit(
                operation.clone(),
                ProviderOperationKind::ConversationCreate,
                None,
            )
            .await?;
        let result = fixture
            .door
            .create_with_harness(
                fixture.binding.endpoint.clone(),
                operation.clone(),
                OpenSetup {
                    cwd: cwd.clone(),
                    work_roots: Default::default(),
                    workspace_plugin_paths: Vec::new(),
                    scratch_folder: None,
                    mcp_session_auth: None,
                },
                settings,
                Default::default(),
            )
            .await;
        let id = crate::provider_test_support::acp_failures::fixture_created_session(result)?;
        let record = RuntimeFixture::record(fixture.target(id.clone())?, cwd)?;
        fixture
            .store
            .lock()
            .await
            .settle_session_operation(&operation, &record)
            .await
            .map_err(fixture_error)?;
        Ok(id)
    }

    pub async fn load_session(
        &self,
        provider_id: String,
        cwd: PathBuf,
    ) -> Result<(), ExternalProviderRuntimeError> {
        let fixture = self.fixture().await?;
        let target = fixture.target(provider_id)?;
        let operation = fixture
            .admit(
                OperationId::generate(),
                ProviderOperationKind::ConversationLoad,
                Some(&target),
            )
            .await?;
        let result = fixture
            .owner(&target)?
            .restore_explicit(
                operation,
                RestoreVia::Load,
                Box::new(RuntimeFixture::record(target, cwd)?),
            )
            .await
            .map_err(|error| match error {
                crate::session_owner_door::OwnerDoorError::Refused { .. } => {
                    ExternalProviderRuntimeError::LocalBusy {
                        answer: error.to_string(),
                    }
                }
                error => fixture_error(error),
            })?;
        match result.reply {
            SessionOwnerReply::RestoreFinished(result) => match result.disposition {
                RestoreDisposition::Restored { .. } => Ok(()),
                RestoreDisposition::Retired {
                    failure: provider_session_machines::session_owner::RestoreFailure::Closed,
                    ..
                } => Err(ExternalProviderRuntimeError::SessionReleased),
                RestoreDisposition::Retired { failure, .. }
                    if let Some(coded) = failure.coded_evidence() =>
                {
                    Err(coded.into())
                }
                RestoreDisposition::Retired {
                    failure: provider_session_machines::session_owner::RestoreFailure::Disconnected,
                    ..
                } => Err(ExternalProviderRuntimeError::TransportFailure),
                RestoreDisposition::Retired { failure, .. } => {
                    Err(fixture_error(failure.next_step()))
                }
            },
            _ => Err(ExternalProviderRuntimeError::TransportFailure),
        }
    }

    pub async fn close_session(
        &self,
        provider_id: String,
    ) -> Result<(), ExternalProviderRuntimeError> {
        self.fixture_close(provider_id, true).await
    }

    pub async fn release_session(
        &self,
        provider_id: String,
    ) -> Result<(), ExternalProviderRuntimeError> {
        self.fixture_close(provider_id, false).await
    }

    async fn fixture_close(
        &self,
        provider_id: String,
        supported: bool,
    ) -> Result<(), ExternalProviderRuntimeError> {
        let fixture = self.fixture().await?;
        let target = fixture.target(provider_id)?;
        let owner = fixture.owner(&target)?;
        let generation = match owner.snapshots().borrow().lifecycle {
            SessionLifecycle::Live { generation }
            | SessionLifecycle::Loading { generation, .. } => generation,
            _ => return Err(ExternalProviderRuntimeError::LocalNotFound),
        };
        let operation = fixture
            .admit(
                OperationId::generate(),
                ProviderOperationKind::ConversationClose,
                Some(&target),
            )
            .await?;
        let result = owner
            .settle(
                operation,
                SessionOwnerCommand::CloseWithCapability(CloseRequest {
                    run: RunAttempt {
                        generation,
                        attempt: CloseAttempt(operation),
                    },
                    provider_supports_close: supported,
                }),
            )
            .await
            .map_err(fixture_error)?;
        match result.reply {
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

    pub async fn session_activity(
        &self,
        provider_id: String,
    ) -> Result<acp_client_runtime::ProviderSessionActivity, ExternalProviderRuntimeError> {
        use acp_client_runtime::ProviderSessionActivity;
        let fixture = self.fixture().await?;
        let Some(owner) = fixture.door.existing(&fixture.target(provider_id)?) else {
            return Ok(ProviderSessionActivity::NotLoaded);
        };
        Ok(owner.snapshots().borrow().activity())
    }

    pub async fn prompt(
        &self,
        provider_id: String,
        prompt: String,
    ) -> Result<ExternalProviderPromptOutcome, ExternalProviderRuntimeError> {
        self.prompt_with_approval_context(
            provider_id.clone(),
            prompt,
            test_approval_context(&provider_id, None),
        )
        .await
    }

    pub async fn prompt_with_approval_context(
        &self,
        provider_id: String,
        prompt: String,
        context: ExternalProviderApprovalContext,
    ) -> Result<ExternalProviderPromptOutcome, ExternalProviderRuntimeError> {
        self.prompt_from_fixture(provider_id, prompt, context, None)
            .await
    }

    pub(super) async fn prompt_for_operation(
        &self,
        provider_id: String,
        operation: Option<OperationId>,
        prompt: String,
        dispatch: Option<tokio::sync::oneshot::Sender<ProviderPromptDispatchObservation>>,
    ) -> Result<ExternalProviderPromptOutcome, ExternalProviderRuntimeError> {
        self.prompt_from_fixture(
            provider_id.clone(),
            prompt,
            test_approval_context(&provider_id, operation),
            dispatch,
        )
        .await
    }

    async fn prompt_from_fixture(
        &self,
        provider_id: String,
        prompt: String,
        context: ExternalProviderApprovalContext,
        dispatch: Option<tokio::sync::oneshot::Sender<ProviderPromptDispatchObservation>>,
    ) -> Result<ExternalProviderPromptOutcome, ExternalProviderRuntimeError> {
        let fixture = self.fixture().await?;
        let target = fixture.target(provider_id.clone())?;
        let owner = fixture.owner(&target)?;
        let SessionLifecycle::Live { generation } = owner.snapshots().borrow().lifecycle else {
            return Err(ExternalProviderRuntimeError::LocalNotFound);
        };
        let operation = fixture
            .admit(
                context.operation_id.clone(),
                ProviderOperationKind::ConversationPrompt,
                Some(&target),
            )
            .await?;
        let content = self
            .prepare_owner_prompt(
                &provider_id,
                acp_client_runtime::ProviderTurnInput::Prompt(ProviderSubmission::plain(
                    text_contents(prompt)?,
                )),
            )
            .await?;
        let input = OwnerInput {
            generation,
            operation,
            input: InputId::generate(),
            turn: TurnId(Uuid::now_v7()),
        };
        let operation_id = context.operation_id.clone();
        owner.remember_approval(input.input.clone(), context);
        let receipt = owner
            .start_delivery(
                input.clone(),
                content,
                SessionOwnerCommand::Prompt {
                    input,
                    admission: PromptAdmission::Direct,
                },
            )
            .await
            .map_err(|error| {
                use provider_session_machines::session_owner::{
                    SessionOwnerRefusal, SessionOwnerRejection,
                };
                if matches!(
                    error,
                    crate::session_owner_door::OwnerDoorError::Refused {
                        rejection: SessionOwnerRejection::Refused(
                            SessionOwnerRefusal::EffectInProgress(_)
                        ),
                        ..
                    }
                ) {
                    ExternalProviderRuntimeError::LocalBusy {
                        answer: error.to_string(),
                    }
                } else {
                    fixture_error(error)
                }
            })?;
        if let Some(dispatch) = dispatch {
            let started = receipt.accepted.await == Ok(InputAcceptance::Started);
            let _observer_gone = dispatch.send(if started {
                ProviderPromptDispatchObservation::Submitted
            } else {
                ProviderPromptDispatchObservation::NotSubmitted
            });
        }
        let settled = receipt.terminal.await.map_err(fixture_error)?;
        match settled.reply {
            SessionOwnerReply::PromptFailed { failure, .. } => Err(failure.into()),
            SessionOwnerReply::PromptCompleted { ref completion, .. }
                if completion.local_cause
                    == Some(session_event_model::LocalCause::OutputOverflow) =>
            {
                Err(ExternalProviderRuntimeError::PromptOutputLimitExceeded)
            }
            SessionOwnerReply::PromptCompleted { completion, .. } => {
                host_prompt_outcome(acp_client_runtime::ExternalProviderPromptOutcome {
                    output: completion.response,
                    stop_reason: completion.stop_reason,
                    permission_refusal_reason: self.take_permission_refusal(&operation_id),
                })
            }
            _ if self.frame_limit_exceeded() => {
                Err(ExternalProviderRuntimeError::FrameLimitExceeded)
            }
            _ => Err(ExternalProviderRuntimeError::TransportFailure),
        }
    }
}

fn fixture_error(error: impl std::fmt::Display) -> ExternalProviderRuntimeError {
    ExternalProviderRuntimeError::Operation(error.to_string())
}

impl ExternalProviderRuntime {
    pub async fn set_setting(
        &self,
        provider_id: String,
        request: acp_client_runtime::ProviderSettingRequest,
    ) -> Result<provider_session_machines::EffectiveProviderSettings, ExternalProviderRuntimeError>
    {
        use provider_session_machines::{
            session_owner::{OwnerSetting, RemoteEffect},
            session_setting_machine::{SettingApplication, SettingValueId},
        };
        let fixture = self.fixture().await?;
        let target = fixture.target(provider_id.clone())?;
        let owner = fixture.owner(&target)?;
        let SessionLifecycle::Live { generation } = owner.snapshots().borrow().lifecycle else {
            return Err(ExternalProviderRuntimeError::LocalNotFound);
        };
        let operation = Uuid::now_v7();
        let setting = OwnerSetting {
            change: RunAttempt {
                generation,
                attempt: SettingApplication(operation),
            },
            kind: request.kind,
        };
        let input = InputId::generate();
        let value = SettingValueId(request.value.clone());
        let command = match request.intent {
            session_event_model::SettingApplicationIntent::ExplicitChange => {
                owner.expect_confirmed_mode(setting, request.value.clone());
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
                    reuse_confirmed: self.can_reuse_setting_confirmation(request.kind),
                }
            }
        };
        let settled = owner
            .settle(operation, command)
            .await
            .map_err(fixture_error)?;
        match settled.reply {
            SessionOwnerReply::SettingFinished {
                remote: RemoteEffect::Unknown,
                ..
            } => Err(ExternalProviderRuntimeError::SettingOutcomeUnknown {
                provider_session_id: provider_id,
                setting: request.kind,
                value: request.value,
            }),
            SessionOwnerReply::SettingFinished { .. } | SessionOwnerReply::SettingKept { .. } => {
                Ok(crate::external_provider_supervisor::snapshot_settings(
                    &owner.snapshots().borrow(),
                ))
            }
            _ => Err(ExternalProviderRuntimeError::TransportFailure),
        }
    }

    pub async fn steer_session(
        &self,
        provider_id: String,
        prompt: String,
    ) -> Result<crate::ProviderSteeringOutcome, ExternalProviderRuntimeError> {
        let fixture = self.fixture().await?;
        let target = fixture.target(provider_id.clone())?;
        let owner = fixture.owner(&target)?;
        let snapshot = owner.snapshots().borrow().clone();
        let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
            return Err(ExternalProviderRuntimeError::LocalNotFound);
        };
        let (op, scope) = (OperationId::generate(), snapshot.turn);
        let operation = fixture
            .admit(op, ProviderOperationKind::ConversationPrompt, Some(&target))
            .await?;
        let content = self
            .prepare_owner_prompt(
                &provider_id,
                acp_client_runtime::ProviderTurnInput::Prompt(ProviderSubmission::plain(
                    text_contents(prompt)?,
                )),
            )
            .await?;
        let turn = match scope {
            SessionTurn::Running { turn } => turn,
            _ => TurnId(Uuid::now_v7()),
        };
        let input = OwnerInput {
            generation,
            operation,
            input: InputId::generate(),
            turn,
        };
        let supported = snapshot
            .projection
            .capabilities
            .is_some_and(|report| report.steer);
        let receipt = owner
            .start_delivery(
                input.clone(),
                content,
                SessionOwnerCommand::Steer {
                    input,
                    supported,
                    origin: provider_session_machines::session_owner::SteerOrigin::Named,
                },
            )
            .await
            .map_err(fixture_error)?;
        match receipt.accepted.await.map_err(fixture_error)? {
            InputAcceptance::ProviderStarted | InputAcceptance::Started => {
                Ok(crate::ProviderSteeringOutcome::StartedNewTurn)
            }
            InputAcceptance::Steered { joined_operation } => {
                Ok(crate::ProviderSteeringOutcome::Injected {
                    running_operation_id: joined_operation
                        .and_then(|id| OperationId::try_from(id.to_string()).ok()),
                    joined_turn: None,
                })
            }
            InputAcceptance::Unsent { .. } => Ok(crate::ProviderSteeringOutcome::Failed),
            _ => Err(ExternalProviderRuntimeError::TransportFailure),
        }
    }
}
