//! Lifecycle constructors, readbacks, and `FixtureSession` operations for `PolicyFixtureClient`.

use std::{path::PathBuf, sync::Arc};

use super::{FixtureResult, FixtureSession, PolicyFixtureClient, fixture_error, lock};
use acp_client_runtime::{
    AcpRequestPayloads, AgentSessionClient, ExternalProviderCreatedSession, ExternalProviderLaunch,
    ExternalProviderRuntimeError, ProviderBehavior, ProviderCapabilityReport, ProviderModelPicker,
    RequestedProviderSettings, SessionEventSink, owner_session_open::OwnerSessionOpenSetup,
};
use provider_session_machines::{
    EffectiveProviderSettings, ProviderSettingsCatalog, SessionGeneration,
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{
        CancelDrainReport, OwnerInput, RevokeReason, SessionOwnerCommand, SessionOwnerReply,
    },
    session_turn_machine::SessionTurn,
};
use router_clock::RuntimeClock;
use session_event_model::InputId;
use tokio::sync::oneshot;
use uuid::Uuid;

impl<P: AcpRequestPayloads> PolicyFixtureClient<P> {
    pub async fn create_session(&self, cwd: PathBuf) -> FixtureResult<String> {
        self.create_session_with_settings(cwd, None, RequestedProviderSettings::default())
            .await
            .map(|created| created.provider_session_id)
    }

    pub async fn create_session_with_settings(
        &self,
        cwd: PathBuf,
        scratch_folder: Option<PathBuf>,
        requested: RequestedProviderSettings,
    ) -> FixtureResult<ExternalProviderCreatedSession> {
        self.create_session_with_setup(
            OwnerSessionOpenSetup {
                cwd,
                scratch_folder,
                work_roots: Default::default(),
                workspace_plugin_paths: Vec::new(),
                mcp_session_auth: None,
            },
            requested,
        )
        .await
    }

    pub async fn initialize(
        launch: ExternalProviderLaunch,
        interactions: Arc<dyn switchboard_harness_contracts::RequestPolicy<P>>,
        sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn ProviderBehavior>,
    ) -> FixtureResult<Self> {
        let connection =
            AgentSessionClient::initialize(launch, interactions, sink.clone(), behavior).await?;
        Ok(Self::from_connection(connection, sink))
    }

    pub async fn initialize_with_model_picker(
        launch: ExternalProviderLaunch,
        picker: ProviderModelPicker,
        interactions: Arc<dyn switchboard_harness_contracts::RequestPolicy<P>>,
        sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn ProviderBehavior>,
    ) -> FixtureResult<Self> {
        let connection = AgentSessionClient::initialize_with_model_picker(
            launch,
            picker,
            interactions,
            sink.clone(),
            behavior,
        )
        .await?;
        Ok(Self::from_connection(connection, sink))
    }

    pub async fn initialize_with_mcp_http(
        launch: ExternalProviderLaunch,
        picker: ProviderModelPicker,
        mcp_servers: Vec<acp_client_runtime::McpHttpServer>,
        interactions: Arc<dyn switchboard_harness_contracts::RequestPolicy<P>>,
        sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn ProviderBehavior>,
        clock: Arc<dyn RuntimeClock>,
    ) -> FixtureResult<Self> {
        let connection = AgentSessionClient::initialize_with_mcp_http(
            launch,
            picker,
            mcp_servers,
            interactions,
            sink.clone(),
            behavior,
            clock,
        )
        .await?;
        Ok(Self::from_connection(connection, sink))
    }

    pub async fn initialize_in_process(
        io: tokio::io::DuplexStream,
        agent_task: tokio::task::JoinHandle<()>,
        interactions: Arc<dyn switchboard_harness_contracts::RequestPolicy<P>>,
        sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn ProviderBehavior>,
        clock: Arc<dyn RuntimeClock>,
    ) -> FixtureResult<Self> {
        let connection = AgentSessionClient::initialize_in_process(
            io,
            agent_task,
            interactions,
            sink.clone(),
            behavior,
            clock,
        )
        .await?;
        Ok(Self::from_connection(connection, sink))
    }

    pub fn session_activity(
        &self,
        id: String,
    ) -> FixtureResult<acp_client_runtime::ProviderSessionActivity> {
        use acp_client_runtime::ProviderSessionActivity;
        let snapshot = self.session(&id)?.owner.snapshots().borrow().clone();
        Ok(match (snapshot.lifecycle, snapshot.turn) {
            (SessionLifecycle::Live { .. }, SessionTurn::Idle) => ProviderSessionActivity::Idle,
            (SessionLifecycle::Live { .. }, _) => ProviderSessionActivity::Running,
            _ => ProviderSessionActivity::NotLoaded,
        })
    }

    pub async fn cancel_active_prompt(&self, id: String) -> FixtureResult<()> {
        self.cancel_with_report_fixture(id).await.map(|_| ())
    }

    pub async fn cancel_with_report_fixture(&self, id: String) -> FixtureResult<CancelDrainReport> {
        let session = self.session(&id)?;
        let snapshot = session.owner.snapshots().borrow().clone();
        let SessionTurn::Running { turn } = snapshot.turn else {
            return Err(ExternalProviderRuntimeError::LocalCancelTargetMismatch);
        };
        let mut reports = {
            let state = lock(&session.state);
            state.cancel_report.send_replace(None);
            state.cancel_report.subscribe()
        };
        session
            .admit(SessionOwnerCommand::CancelTurn {
                generation: session.generation()?,
                turn,
            })
            .await?;
        let result = reports
            .wait_for(Option::is_some)
            .await
            .map_err(fixture_error)?;
        result
            .clone()
            .ok_or(ExternalProviderRuntimeError::TransportFailure)?
            .map_err(|reason| fixture_error(reason.human_phrase()))
    }

    pub async fn end_session_actor(&self, id: String) -> FixtureResult<()> {
        let session = self.session(&id)?;
        let generation = session.generation()?;
        let completion = session
            .owner
            .completion_port()
            .reserve(session.address)
            .map_err(fixture_error)?;
        completion.send(provider_session_machines::session_owner::OwnerEvent::RunLost(generation));
        session
            .owner
            .snapshots()
            .wait_for(|snapshot| matches!(snapshot.lifecycle, SessionLifecycle::NotLoaded { .. }))
            .await
            .map_err(fixture_error)?;
        Ok(())
    }

    pub fn signal_run_loss_fixture(&self, id: &str) -> FixtureResult<()> {
        let session = self.session(id)?;
        let generation = session.generation()?;
        let completion = session
            .owner
            .completion_port()
            .reserve(session.address)
            .map_err(fixture_error)?;
        tokio::spawn(async move {
            acp_client_runtime::sim_points::reach(
                acp_client_runtime::sim_points::ClientSimPoint::RunLossReady,
            )
            .await;
            completion
                .send(provider_session_machines::session_owner::OwnerEvent::RunLost(generation));
        });
        Ok(())
    }

    pub async fn accept_session_settings(
        &self,
        id: String,
    ) -> FixtureResult<EffectiveProviderSettings> {
        let session = self.session(&id)?;
        session
            .admit(SessionOwnerCommand::AcceptSettings {
                generation: session.generation()?,
            })
            .await
            .map_err(|_| ExternalProviderRuntimeError::SettingsOutcomeUncertain)?;
        Ok(session.effective_settings())
    }

    pub fn settings_catalog(&self, id: &str) -> Option<ProviderSettingsCatalog> {
        let session = self.session(id).ok()?;
        let mut catalog =
            self.owner_wire()
                .session_catalog(acp_client_runtime::acp_transport::TransportRun {
                    incarnation: session.address.incarnation,
                    generation: session.generation().ok()?,
                })?;
        catalog.current_mode = session.effective_settings().mode;
        if catalog.current_mode.is_none() {
            catalog.mode_observation =
                provider_session_machines::ProviderModeObservation::Unconfirmed;
        }
        Some(catalog)
    }

    pub async fn capability_report(&self, id: &str) -> ProviderCapabilityReport {
        let connection = self.connection.connection_capability_report().await;
        let observed = self.session(id).ok().and_then(|session| {
            session
                .owner
                .snapshots()
                .borrow()
                .projection
                .capabilities
                .clone()
        });
        match observed {
            Some(observed) => connection.with_session_model(&observed),
            None => connection,
        }
    }

    pub async fn wait_for_input(&self, id: &str, input_id: &InputId) -> FixtureResult<OwnerInput> {
        let owner = self.session(id)?;
        let mut snapshots = owner.owner.snapshots();
        let waiting = snapshots
            .wait_for(|snapshot| {
                snapshot
                    .queue
                    .iter()
                    .any(|entry| &entry.input.input == input_id)
            })
            .await
            .map_err(fixture_error)?;
        waiting
            .queue
            .iter()
            .find(|entry| &entry.input.input == input_id)
            .map(|entry| entry.input.clone())
            .ok_or(ExternalProviderRuntimeError::LocalNotFound)
    }

    pub fn settings_unresolved(&self, id: &str) -> bool {
        self.session(id)
            .is_ok_and(|session| session.owner.snapshots().borrow().settings_block_input)
    }

    pub async fn shutdown(&self) {
        self.connection.shutdown().await;
        let sessions: Vec<_> = lock(&self.sessions).values().cloned().collect();
        for session in sessions {
            let mut snapshots = session.owner.snapshots();
            let _settled = snapshots
                .wait_for(|snapshot| {
                    matches!(snapshot.lifecycle, SessionLifecycle::NotLoaded { .. })
                })
                .await;
            session.stop.cancel();
        }
    }
}

impl<P: AcpRequestPayloads> Drop for FixtureSession<P> {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl<P: AcpRequestPayloads> FixtureSession<P> {
    pub(super) fn generation(&self) -> FixtureResult<SessionGeneration> {
        match self.owner.snapshots().borrow().lifecycle {
            SessionLifecycle::Live { generation }
            | SessionLifecycle::Loading { generation, .. } => Ok(generation),
            _ => Err(ExternalProviderRuntimeError::LocalNotFound),
        }
    }

    pub(super) async fn admit(&self, command: SessionOwnerCommand) -> FixtureResult<()> {
        self.owner
            .try_submit(self.address, command)
            .map_err(fixture_error)?
            .await
            .map_err(fixture_error)?
            .map_err(|rejection| {
                use provider_session_machines::session_owner::{
                    SessionOwnerRefusal, SessionOwnerRejection,
                };
                match rejection.rejection {
                    SessionOwnerRejection::Refused(SessionOwnerRefusal::SettingsUnresolved) => {
                        ExternalProviderRuntimeError::SettingsUnresolved {
                            answer:
                                "settings-uncertain: resolve the unknown setting before sending input"
                                    .into(),
                        }
                    }
                    SessionOwnerRejection::Refused(SessionOwnerRefusal::SettingContextChanged) => {
                        ExternalProviderRuntimeError::SettingsContextChanged
                    }
                    SessionOwnerRejection::Refused(SessionOwnerRefusal::CannotSteer) => {
                        ExternalProviderRuntimeError::UnsupportedSteering
                    }
                    SessionOwnerRejection::Refused(SessionOwnerRefusal::NoActiveTurn) => {
                        ExternalProviderRuntimeError::LocalBusy {
                            answer: RevokeReason::NoActiveTurn.human_phrase().into(),
                        }
                    }
                    SessionOwnerRejection::Refused(SessionOwnerRefusal::SkillSelectionChanged) => {
                        ExternalProviderRuntimeError::Behavior(
                            acp_client_runtime::ProviderError::InvalidSelection,
                        )
                    }
                    SessionOwnerRejection::Refused(SessionOwnerRefusal::EffectInProgress(
                        provider_session_machines::session_owner::EffectInProgress::TurnInProgress,
                    )) => ExternalProviderRuntimeError::LocalBusy {
                        answer: "a turn is running; queue the message or cancel the turn".into(),
                    },
                    other => ExternalProviderRuntimeError::LocalBusy {
                        answer: format!("{other:?}"),
                    },
                }
            })
    }

    pub(super) async fn settle(
        &self,
        operation: Uuid,
        command: SessionOwnerCommand,
    ) -> FixtureResult<SessionOwnerReply> {
        let (reply, answer) = oneshot::channel();
        lock(&self.state).replies.insert(operation, reply);
        if let Err(error) = self.admit(command).await {
            lock(&self.state).replies.remove(&operation);
            return Err(error);
        }
        answer.await.map_err(fixture_error)
    }

    pub(super) fn effective_settings(&self) -> EffectiveProviderSettings {
        use provider_session_machines::{ProviderSettingKind, session_owner::ObservedSetting};
        let current = self.owner.snapshots();
        let snapshot = current.borrow();
        let confirmed = |kind| match &snapshot.settings.get(&kind)?.value {
            ObservedSetting::Confirmed(value) => Some(value.0.clone()),
            ObservedSetting::LastConfirmed(_) | ObservedSetting::Unknown => None,
        };
        EffectiveProviderSettings {
            mode: confirmed(ProviderSettingKind::Mode),
            model: confirmed(ProviderSettingKind::Model),
            effort: confirmed(ProviderSettingKind::Effort),
            fast: confirmed(ProviderSettingKind::Fast).map(|state| {
                if state == "off" {
                    provider_session_machines::FastObserved::Off
                } else {
                    provider_session_machines::FastObserved::On
                }
            }),
        }
    }
}
