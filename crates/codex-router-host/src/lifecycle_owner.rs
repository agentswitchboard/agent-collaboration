//! Single lifecycle-owner task and foreground event loop.

use std::sync::Arc;

use thiserror::Error;
use tokio::sync::Semaphore;
use tokio::sync::mpsc;

use crate::AppServerChild;
use crate::AppServerCondition;
use crate::AppServerEndpointError;
use crate::AppServerLaunchPlan;
use crate::AppServerReadiness;
use crate::AppServerReadinessError;
use crate::AppServerShutdownError;
use crate::ChildCommandSpec;
use crate::ExecutableRelation;
use crate::HostConfig;
use crate::HostInstance;
use crate::HostOperation;
use crate::HostPhase;
use crate::HostSnapshot;
use crate::HostSnapshotDimensions;
use crate::InstanceAcquireError;
use crate::LifecycleOutcome;
use crate::LifecycleOutcomeClassification;
use crate::OperatorRequest;
use crate::ProcessGroupChild;
use crate::ProcessGroupError;
use crate::RecoveryBudget;
use crate::RemoteControlCondition;
use crate::RouterChild;
use crate::RouterCondition;
use crate::RouterOwnership;
use crate::RouterProbeError;
use crate::RouterProbeResult;
use crate::RouterShutdownError;
use crate::ShutdownOutcome;
use crate::TerminalClassification;
use crate::probe_router;
use crate::require_unowned_app_server_endpoint;

mod collaboration_lifecycle;
#[cfg(test)]
mod host_restart_admission_tests;
mod host_restart_executable;
pub(crate) use host_restart_executable::select_verified_router_executable;
mod lifecycle_convergence;
#[cfg(test)]
mod local_owner_proof_work;
#[cfg(all(
    debug_assertions,
    any(all(test, feature = "runtime-test-support"), feature = "test-support")
))]
pub(crate) mod operator_exchange_test_support;
mod request_admission;
mod retained_lifecycle;
mod session_admission_work;
mod session_approval_work;
mod startup_convergence;
mod status_observation;
mod stop_signals;
#[cfg(test)]
pub(crate) use stop_signals::watch_stop_signals;
#[cfg(test)]
#[path = "lifecycle_owner_test.rs"]
mod tests;
mod update_activation;

use retained_lifecycle::RuntimeState;
use retained_lifecycle::restart_lifecycle_classification;

const OPERATOR_QUEUE_CAPACITY: usize = 8;
const OPERATOR_CONNECTION_LIMIT: usize = 8;
const OPERATOR_PRE_AUTH_CONNECTION_LIMIT: usize = 64;

/// Managed-child launch projections retained by the lifecycle owner.
pub struct ManagedChildLaunchPlans {
    /// Optional router command used only when no compatible external router exists.
    router_command: Option<ChildCommandSpec>,
    /// Exact managed app-server launch projection.
    app_server: AppServerLaunchPlan,
}

impl ManagedChildLaunchPlans {
    /// Captures already-resolved managed-child launch projections.
    #[must_use]
    pub const fn new(
        router_command: Option<ChildCommandSpec>,
        app_server: AppServerLaunchPlan,
    ) -> Self {
        Self {
            router_command,
            app_server,
        }
    }
}

/// Inputs for conditional managed-Codex updates and whole-Host replacement.
pub struct ManagedUpdateInputs {
    update_deadlines: crate::UpdateDeadlines,
    updater_command: Option<ChildCommandSpec>,
    replacement_command: Option<ChildCommandSpec>,
    pre_exec_telemetry: Option<Arc<dyn PreExecTelemetry>>,
    clock: Option<Arc<dyn router_clock::RuntimeClock>>,
}

impl ManagedUpdateInputs {
    /// Creates production update inputs with no replacement command or telemetry adapter.
    #[must_use]
    pub fn production() -> Self {
        Self {
            update_deadlines: crate::UpdateDeadlines::production(),
            updater_command: None,
            replacement_command: None,
            pre_exec_telemetry: None,
            clock: None,
        }
    }

    /// Replaces the wall clock used for bounded restore retries in deterministic tests.
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn router_clock::RuntimeClock>) -> Self {
        self.clock = Some(clock);
        self
    }

    /// Replaces production update bounds for deterministic fixtures.
    #[must_use]
    pub const fn with_deadlines(mut self, deadlines: crate::UpdateDeadlines) -> Self {
        self.update_deadlines = deadlines;
        self
    }

    /// Supplies a fixture updater command; production uses the official installer pipeline.
    #[must_use]
    pub fn with_updater_command(mut self, command: ChildCommandSpec) -> Self {
        self.updater_command = Some(command);
        self
    }

    /// Supplies the exact current `codex-router host` foreground re-exec command.
    #[must_use]
    pub fn with_replacement_command(mut self, command: ChildCommandSpec) -> Self {
        self.replacement_command = Some(command);
        self
    }

    /// Supplies the CLI-owned provider flush adapter for whole-Host replacement.
    #[must_use]
    pub fn with_pre_exec_telemetry(mut self, telemetry: Arc<dyn PreExecTelemetry>) -> Self {
        self.pre_exec_telemetry = Some(telemetry);
        self
    }
}

/// Provider-specific bounded blocking flush run before replacement verification and exec.
pub trait PreExecTelemetry: Send + Sync + 'static {
    /// Flushes buffered telemetry without shutting down providers so logging stays alive
    /// if replacement verification fails.
    fn flush(&self);
}

/// Normal foreground runtime terminal reason.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostExit {
    /// SIGINT, SIGTERM, or SIGHUP requested foreground shutdown.
    Signal,
}

/// Startup or owner-loop failure.
#[derive(Debug, Error)]
pub enum HostError {
    #[error("agent collaboration runtime failed: {0}")]
    Collaboration(#[source] std::io::Error),
    /// Singleton authority or operator socket publication failed.
    #[error(transparent)]
    Instance(#[from] InstanceAcquireError),
    /// Router compatibility observation failed.
    #[error(transparent)]
    RouterProbe(#[from] RouterProbeError),
    /// The local owner proof key could not be drawn at Host start.
    #[error(transparent)]
    LocalOwnerProofKey(#[from] switchboard_ticket_authority::LocalOwnerProofRandomnessError),
    /// The session read run id minted at Host start was not a UUIDv7.
    #[error("session read run id: {0}")]
    SessionReadRun(workspace_ids::IdValidationError),
    /// No compatible router was available and no owned launch command was supplied.
    #[error("no compatible Codex router is available")]
    RouterUnavailable,
    /// Router-root secret path could not be derived for the startup migration.
    #[error("router secret root is unavailable for the credential migration")]
    RouterSecretRootUnavailable,
    /// Local Router token could not be created or loaded before owned Router startup.
    #[error("the local Router token could not be ensured: {0}")]
    LocalRouterToken(#[from] codex_router_secret_store::local_router_token::LocalRouterTokenError),
    /// An existing listener requires unsupported local authentication.
    #[error("the configured Codex router requires unsupported local authentication")]
    RouterAuthenticationRequired,
    /// The configured listener does not satisfy the router compatibility contract.
    #[error("the configured listener is not a compatible Codex router")]
    RouterIncompatible,
    /// Retained child spawn or observation failed.
    #[error(transparent)]
    Process(#[from] ProcessGroupError),
    /// Native app-server endpoint ownership inspection failed.
    #[error(transparent)]
    AppServerEndpoint(#[from] AppServerEndpointError),
    /// Managed app-server readiness failed.
    #[error(transparent)]
    AppServerReadiness(#[from] AppServerReadinessError),
    /// Retained app-server shutdown failed.
    #[error(transparent)]
    AppServerShutdown(#[from] AppServerShutdownError),
    /// Retained owned-router shutdown failed.
    #[error(transparent)]
    RouterShutdown(#[from] RouterShutdownError),
    /// Unix signal registration failed.
    #[error("failed registering foreground host signals: {0}")]
    Signal(#[source] std::io::Error),
    /// Same-process foreground replacement returned instead of replacing the image.
    #[error("failed replacing foreground shared Codex host: {0}")]
    Exec(#[source] std::io::Error),
}

/// Foreground host composition and its single lifecycle owner task.
pub struct HostRuntime;

pub type HostProgressCallback<'a> = &'a mut (dyn FnMut(Option<crate::HostProgress>) + Send);

fn cancel_status_observation(
    active_status: &mut Option<request_admission::ActiveStatusObservation>,
    snapshot: HostSnapshot,
) {
    let Some(active) = active_status.take() else {
        return;
    };
    for (request, response) in active.responses {
        request_admission::send_terminal_response(
            response,
            request,
            TerminalClassification::Unavailable,
            snapshot.clone(),
            "status observation cancelled because the collaboration runtime is retiring",
        );
    }
    // Release any storage owner retained by the cancelled read before retirement.
    drop(active.future);
}

impl HostRuntime {
    /// Acquires authority, converges startup, then owns all retained handles.
    pub async fn run(
        config: HostConfig,
        child_launch_plans: ManagedChildLaunchPlans,
        update_inputs: ManagedUpdateInputs,
    ) -> Result<HostExit, HostError> {
        let startup_started_at = tokio::time::Instant::now();
        let instance = HostInstance::acquire(config.coordination_paths().clone())?;
        Box::pin(Self::run_owned(
            config,
            child_launch_plans,
            update_inputs,
            instance,
            startup_started_at,
            None,
        ))
        .await
    }

    /// Consumes and validates singleton authority inherited across whole-Host replacement.
    pub async fn run_inherited(
        config: HostConfig,
        child_launch_plans: ManagedChildLaunchPlans,
        update_inputs: ManagedUpdateInputs,
        marker: &std::ffi::OsStr,
    ) -> Result<HostExit, HostError> {
        let startup_started_at = tokio::time::Instant::now();
        let instance =
            HostInstance::acquire_inherited(config.coordination_paths().clone(), marker)?;
        Box::pin(Self::run_owned(
            config,
            child_launch_plans,
            update_inputs,
            instance,
            startup_started_at,
            None,
        ))
        .await
    }

    /// Starts lifecycle convergence with singleton authority already acquired.
    pub async fn run_acquired(
        config: HostConfig,
        child_launch_plans: ManagedChildLaunchPlans,
        update_inputs: ManagedUpdateInputs,
        instance: HostInstance,
    ) -> Result<HostExit, HostError> {
        Box::pin(Self::run_acquired_with_progress(
            config,
            child_launch_plans,
            update_inputs,
            instance,
            None,
        ))
        .await
    }

    pub async fn run_acquired_with_progress(
        config: HostConfig,
        child_launch_plans: ManagedChildLaunchPlans,
        update_inputs: ManagedUpdateInputs,
        instance: HostInstance,
        progress: Option<HostProgressCallback<'_>>,
    ) -> Result<HostExit, HostError> {
        Box::pin(Self::run_owned(
            config,
            child_launch_plans,
            update_inputs,
            instance,
            tokio::time::Instant::now(),
            progress,
        ))
        .await
    }

    async fn run_owned(
        config: HostConfig,
        child_launch_plans: ManagedChildLaunchPlans,
        update_inputs: ManagedUpdateInputs,
        instance: HostInstance,
        startup_started_at: tokio::time::Instant,
        progress: Option<HostProgressCallback<'_>>,
    ) -> Result<HostExit, HostError> {
        let stop_signals = stop_signals::HostStopSignals::listen().map_err(HostError::Signal)?;
        let outcome = Box::pin(Self::run_with_signals(
            config,
            child_launch_plans,
            update_inputs,
            instance,
            startup_started_at,
            progress,
            &stop_signals,
        ))
        .await;
        stop_signals.close().await;
        outcome
    }

    async fn run_with_signals(
        config: HostConfig,
        child_launch_plans: ManagedChildLaunchPlans,
        update_inputs: ManagedUpdateInputs,
        instance: HostInstance,
        startup_started_at: tokio::time::Instant,
        progress: Option<HostProgressCallback<'_>>,
        stop_signals: &stop_signals::HostStopSignals,
    ) -> Result<HostExit, HostError> {
        if config.own_program_policy().is_same_user_only() {
            tracing::info!(
                policy = config.own_program_policy().policy_summary(),
                "local socket caller verification policy"
            );
        }
        let running_version = std::env::var("CODEX_ROUTER_DEBUG_RUNNING_VERSION")
            .ok()
            .filter(|_| cfg!(debug_assertions))
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
        let router_executable_observer = std::sync::Arc::new(tokio::sync::Mutex::new(
            crate::RouterExecutableObserver::capture(std::env::current_exe(), running_version),
        ));
        // pq-cryptography/R10: one key for this Host, from the CSPRNG, for the owner's OS user.
        let local_owner_proofs = switchboard_ticket_authority::LocalOwnerProofAuthority::new(
            rustix::process::geteuid().as_raw(),
        )?;
        if let Err(endpoint_error) = require_unowned_app_server_endpoint(
            config.app_server_socket(),
            config.deadlines().endpoint_inspection(),
        )
        .await
        {
            return Err(HostError::AppServerEndpoint(endpoint_error));
        }
        let (login_reload_status, mut login_reload) = crate::auth_file_reload::prepare(
            config.collaboration_codex_home(),
            config.app_server_socket(),
        )
        .await;
        let host_clock = Arc::new(router_clock::SystemRuntimeClock::new());
        let restore_clock: Arc<dyn router_clock::RuntimeClock> = update_inputs
            .clock
            .clone()
            .unwrap_or_else(|| Arc::clone(&host_clock) as Arc<dyn router_clock::RuntimeClock>);
        let mut last_good_router_executable = child_launch_plans
            .router_command
            .as_ref()
            .and_then(|spec| std::fs::canonicalize(spec.executable()).ok())
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|path| std::fs::canonicalize(path).ok())
            });
        // mac-cutover/G11: one read run per Host start; positions survive link reconnects.
        let session_read_facts =
            crate::collaboration_runtime::session_read_composition::SessionReadHostFacts::mint(
                local_owner_proofs.verifier(),
                host_clock.as_ref(),
            )
            .map_err(HostError::SessionReadRun)?;
        let (router_result, app_server_result) = tokio::join!(
            startup_convergence::start_router(
                &config,
                child_launch_plans.router_command.as_ref(),
                host_clock.as_ref(),
                #[cfg(test)]
                None,
            ),
            startup_convergence::start_app_server(&config, child_launch_plans.app_server.clone()),
        );
        let (router_condition, mut router_child) = match router_result {
            Ok(started) => started,
            Err(error) => {
                if let Ok((mut app_server, _readiness)) = app_server_result {
                    app_server.shutdown().await?;
                }
                return Err(error);
            }
        };
        let (mut app_server, readiness) = match app_server_result {
            Ok(started) => started,
            Err(error) => {
                startup_convergence::shutdown_owned_router_after_startup_failure(&mut router_child)
                    .await?;
                return Err(error);
            }
        };
        if let Some(emit) = progress {
            emit(Some(crate::HostProgress::StartingRouter));
            emit(Some(crate::HostProgress::StartingAppServer));
            emit(Some(crate::HostProgress::RouterReady));
            emit(Some(crate::HostProgress::AppServerReady));
            emit(Some(crate::HostProgress::WaitingForRemoteControl));
            if matches!(readiness, crate::AppServerReadiness::Ready { .. }) {
                emit(Some(crate::HostProgress::RemoteControlReady));
            } else {
                emit(Some(crate::HostProgress::RemoteControlDegraded));
            }
            emit(None);
        }
        let router_executable_check: Arc<dyn collaboration_mcp::RouterExecutableCheck> = Arc::new(
            crate::SharedRouterExecutableCheck(Arc::clone(&router_executable_observer)),
        );
        let mut collaboration = match collaboration_lifecycle::CollaborationLifecycle::start(
            &config,
            &instance,
            &app_server,
            readiness.remote_control_server_name().cloned(),
            router_executable_check,
            Arc::clone(&host_clock),
            session_read_facts,
            stop_signals,
        )
        .await
        {
            Ok(collaboration) => collaboration,
            Err(error) => {
                app_server.shutdown().await?;
                startup_convergence::shutdown_owned_router_after_startup_failure(&mut router_child)
                    .await?;
                return Err(HostError::Collaboration(error));
            }
        };
        let mut state = RuntimeState::ready(router_condition, readiness);
        state.login_reload = Some(login_reload_status);
        let initial_router_relation = router_executable_observer.lock().await.relation();
        state.observe_router_executable(initial_router_relation);
        state.record_lifecycle(
            HostOperation::Start,
            "succeeded",
            startup_started_at.elapsed(),
        );

        let (operator_sender, mut operator_receiver) =
            mpsc::channel::<request_admission::OperatorWork>(OPERATOR_QUEUE_CAPACITY);
        let mut connection_tasks = tokio::task::JoinSet::new();
        let connection_permits = Arc::new(Semaphore::new(OPERATOR_CONNECTION_LIMIT));
        let pre_auth_permits = Arc::new(Semaphore::new(OPERATOR_PRE_AUTH_CONNECTION_LIMIT));
        let operator_peer_tracker =
            Arc::new(switchboard_local_peer_auth::PeerVerificationTracker::new());
        let mut accept_failure_reported = false;
        let mut app_server = Some(app_server);
        let mut recovery = None::<lifecycle_convergence::RecoveryFuture>;
        let mut recovery_started_at = None::<tokio::time::Instant>;
        let mut active_restart = None::<request_admission::ActiveAppServerRestart>;
        let mut active_router_restart = None::<request_admission::ActiveRouterRestart>;
        let mut active_update = None::<request_admission::ActiveUpdate>;
        let mut active_host_replacement = None::<request_admission::ActiveHostReplacement>;
        let mut active_router_restore = None::<update_activation::ActiveRouterRestore>;
        let mut active_status = None::<request_admission::ActiveStatusObservation>;
        let mut pending_identity = None::<codex_native_integration::ExecutableIdentityTask>;
        let mut retained_updater = None::<ProcessGroupChild>;
        loop {
            if let Some(owner) = &mut collaboration
                && !stop_signals.stop_requested.is_cancelled()
            {
                let result = if active_host_replacement.is_some() {
                    cancel_status_observation(&mut active_status, state.snapshot());
                    owner.shutdown().await
                } else {
                    owner
                        .synchronize(
                            &instance,
                            if matches!(state.app_server, AppServerCondition::NativeReady { .. }) {
                                app_server.as_ref()
                            } else {
                                None
                            },
                            || cancel_status_observation(&mut active_status, state.snapshot()),
                        )
                        .await
                };
                if let Err(error) = result {
                    tracing::error!("collaboration lifecycle synchronization failed");
                    cancel_status_observation(&mut active_status, state.snapshot());
                    let cleanup = owner.shutdown().await;
                    if config.remote_access().is_some() {
                        let error = match cleanup {
                            Ok(()) => error,
                            Err(cleanup) => std::io::Error::other(format!(
                                "{error}; exposure cleanup: {cleanup}"
                            )),
                        };
                        state.phase = HostPhase::Stopping;
                        return lifecycle_convergence::settle_failed_tailnet_exposure(
                            error,
                            lifecycle_convergence::ShutdownContext {
                                activation: &mut active_host_replacement,
                                active_router_restore: &mut active_router_restore,
                                active_update: &mut active_update,
                                pending_identity: &mut pending_identity,
                                retained_updater: &mut retained_updater,
                                active_app_server_restart: &mut active_restart,
                                active_router_restart: &mut active_router_restart,
                                recovery: &mut recovery,
                                app_server: &mut app_server,
                                router: &mut router_child,
                            },
                        )
                        .await;
                    }
                    // Preserve lifecycle ownership and cleanup; no listener remains advertised.
                    let _reported = error;
                }
            }
            tokio::select! {
                never = &mut login_reload, if matches!(state.phase, HostPhase::Steady) && app_server.is_some() => match never {},
                failure = collaboration_lifecycle::wait_failure(&mut collaboration), if collaboration.is_some() => {
                    cancel_status_observation(&mut active_status, state.snapshot());
                    match failure {
                        crate::CollaborationFailure::LocalListener(error) => {
                            tracing::error!("collaboration listener failed");
                            let _failure = error;
                            if let Some(owner) = &mut collaboration { let _closed = owner.shutdown().await; }
                        }
                        crate::CollaborationFailure::TailnetExposure(error) => {
                            let cleanup = match &mut collaboration {
                                Some(owner) => owner.shutdown().await,
                                None => Ok(()),
                            };
                            state.phase = HostPhase::Stopping;
                            let error = match cleanup {
                                Ok(()) => error,
                                Err(cleanup) => std::io::Error::other(format!("{error}; exposure cleanup: {cleanup}")),
                            };
                            return lifecycle_convergence::settle_failed_tailnet_exposure(error, lifecycle_convergence::ShutdownContext {
                                activation: &mut active_host_replacement,
                                active_router_restore: &mut active_router_restore,
                                active_update: &mut active_update,
                                pending_identity: &mut pending_identity,
                                retained_updater: &mut retained_updater,
                                active_app_server_restart: &mut active_restart,
                                active_router_restart: &mut active_router_restart,
                                recovery: &mut recovery,
                                app_server: &mut app_server,
                                router: &mut router_child,
                            }).await;
                        }
                    }
                }
                accepted = instance.listener().accept() => {
                    let Ok((stream, _peer)) = accepted else {
                        if !accept_failure_reported {
                            tracing::warn!(reason = "acceptFailed", "Host declined operator connection");
                            accept_failure_reported = true;
                        }
                        continue;
                    };
                    accept_failure_reported = false;
                    if !crate::host_singleton_authority::operator_peer_is_owner(&stream) {
                        tracing::warn!(reason = "callerNotVerified", "Host declined operator connection");
                        continue;
                    }
                    let Ok(pre_auth_permit) = Arc::clone(&pre_auth_permits).try_acquire_owned() else {
                        tracing::warn!(reason = "tooManyConnections", "Host declined operator connection");
                        continue;
                    };
                    request_admission::spawn_operator_connection(
                        &mut connection_tasks,
                        stream,
                        operator_sender.clone(),
                        config.deadlines().operator_request(),
                        request_admission::OperatorConnectionAdmission {
                            pre_auth_permit,
                            connection_permits: Arc::clone(&connection_permits),
                            own_program_policy: config.own_program_policy().clone(),
                            peer_tracker: Arc::clone(&operator_peer_tracker),
                            #[cfg(all(test, target_os = "macos"))]
                            initial_peer_admitted: None,
                        },
                    );
                }
                Some(work) = operator_receiver.recv() => {
                    let update_drain_active = pending_identity.is_some()
                        || retained_updater.is_some()
                        || active_status.is_some();
                    request_admission::handle_operator_work(work, request_admission::OperatorRuntimeContext {
                        state: &mut state,
                        app_server: &mut app_server,
                        router_child: &mut router_child,
                        config: &config,
                        mcp_listen_address: collaboration.as_ref().and_then(|owner| owner.mcp_listen_address()),
                        child_launch_plans: &child_launch_plans,
                        update_inputs: &update_inputs,
                        last_good_router_executable: last_good_router_executable.clone(),
                        active_router_restore_active: active_router_restore.is_some(),
                        active_app_server_restart: &mut active_restart,
                        active_router_restart: &mut active_router_restart,
                        active_update: &mut active_update,
                        active_host_replacement: &mut active_host_replacement,
                        active_status: &mut active_status,
                        update_drain_active,
                        router_executable_observer: std::sync::Arc::clone(&router_executable_observer),
                        local_owner_proofs: &local_owner_proofs,
                        account_status:collaboration.as_ref().and_then(|owner|owner.account_status_source()),
                        rex_binding:collaboration.as_ref().and_then(|owner|owner.rex_binding()),
                        interactive_admission: collaboration.as_ref().and_then(|owner| owner.interactive_session_admission()),
                        connection_tasks: &mut connection_tasks,
                    }).await;
                }
                completed = connection_tasks.join_next(), if !connection_tasks.is_empty() => {
                    let _completed_connection = completed;
                }
                restart_completion = lifecycle_convergence::wait_for_active_restart(&mut active_restart), if active_restart.is_some() => {
                    let Some(active) = active_restart.take() else {
                        continue;
                    };
                    app_server = restart_completion.child;
                    let classification = if restart_completion.succeeded {
                        if matches!(restart_completion.shutdown_outcome, Some(crate::ShutdownOutcome::Killed)) {
                            request_admission::send_progress(&active.response, crate::HostProgress::AppServerKilled);
                        }
                        if let Some(readiness) = restart_completion.readiness {
                            request_admission::send_progress(&active.response, crate::HostProgress::AppServerReady);
                            if matches!(readiness, crate::AppServerReadiness::Ready { .. }) {
                                request_admission::send_progress(&active.response, crate::HostProgress::RemoteControlReady);
                            }
                            state.apply_readiness(readiness);
                        }
                        state.recovery_budget = RecoveryBudget::Available;
                        if active.operation == HostOperation::UpdateCodex {
                            state.executable_relation = ExecutableRelation::Match;
                        }
                        state.last_lifecycle_outcome = Some(LifecycleOutcome {
                            operation: active.operation,
                            classification: restart_lifecycle_classification(
                                true,
                                restart_completion.shutdown_outcome,
                            ),
                        });
                        TerminalClassification::Succeeded
                    } else {
                        state.app_server = if app_server.is_some() {
                            AppServerCondition::ShutdownTimedOut
                        } else {
                            AppServerCondition::Failed
                        };
                        state.remote_control = RemoteControlCondition::Unavailable;
                        state.last_lifecycle_outcome = Some(LifecycleOutcome {
                            operation: active.operation,
                            classification: restart_lifecycle_classification(
                                false,
                                restart_completion.shutdown_outcome,
                            ),
                        });
                        TerminalClassification::Failed
                    };
                    state.phase = HostPhase::Steady;
                    state.record_lifecycle(
                        HostOperation::RestartAppServer,
                        if restart_completion.succeeded { "succeeded" } else { "failed" },
                        active.started_at.elapsed(),
                    );
                    request_admission::send_terminal_response(
                        active.response,
                        active.request,
                        classification,
                        state.snapshot(),
                        restart_completion.message,
                    );
                }
                router_restart_completion = lifecycle_convergence::wait_for_active_router_restart(&mut active_router_restart), if active_router_restart.is_some() => {
                    let Some(active) = active_router_restart.take() else {
                        continue;
                    };
                    router_child = router_restart_completion.child;
                    if router_restart_completion.succeeded
                        && let Some(verified) = router_restart_completion.verified_executable
                    {
                        last_good_router_executable = Some(verified);
                    }
                    let classification = if router_restart_completion.succeeded {
                        request_admission::send_progress(&active.response, crate::HostProgress::RouterReady);
                        state.router = RouterCondition::OwnedReachable;
                        state.last_lifecycle_outcome = Some(LifecycleOutcome {
                            operation: HostOperation::RestartRouter,
                            classification: LifecycleOutcomeClassification::Succeeded,
                        });
                        TerminalClassification::Succeeded
                    } else {
                        state.router = if router_child.is_some() {
                            RouterCondition::OwnedTransitioning
                        } else {
                            RouterCondition::Unavailable
                        };
                        state.last_lifecycle_outcome = Some(LifecycleOutcome {
                            operation: HostOperation::RestartRouter,
                            classification: LifecycleOutcomeClassification::Failed,
                        });
                        TerminalClassification::Failed
                    };
                    state.phase = HostPhase::Steady;
                    state.record_lifecycle(
                        HostOperation::RestartRouter,
                        if router_restart_completion.succeeded { "succeeded" } else { "failed" },
                        active.started_at.elapsed(),
                    );
                    request_admission::send_terminal_response(
                        active.response,
                        OperatorRequest::RestartRouter,
                        classification,
                        state.snapshot(),
                        router_restart_completion.message,
                    );
                }
                update_preparation = lifecycle_convergence::wait_for_active_update(&mut active_update), if active_update.is_some() => {
                    let Some(active) = active_update.take() else {
                        continue;
                    };
                    update_activation::apply_preparation(update_activation::PreparationContext {
                        preparation: update_preparation,
                        active,
                        state: &mut state,
                        config: &config,
                        child_launch_plans: &child_launch_plans,
                        active_app_server_restart: &mut active_restart,
                        app_server: &mut app_server,
                        pending_identity: &mut pending_identity,
                        retained_updater: &mut retained_updater,
                    });
                }
                activation_completion = lifecycle_convergence::wait_for_host_replacement(&mut active_host_replacement), if active_host_replacement.is_some() && !stop_signals.stop_requested.is_cancelled() => {
                    let Some(active) = active_host_replacement.take() else {
                        continue;
                    };
                    update_activation::apply_activation(update_activation::ActivationContext {
                        completion: activation_completion,
                        active,
                        state: &mut state,
                        config: &config,
                        child_launch_plans: &child_launch_plans,
                        host_clock: Arc::clone(&host_clock),
                        restore_clock: Arc::clone(&restore_clock),
                        last_good_router_executable: &mut last_good_router_executable,
                        active_router_restore: &mut active_router_restore,
                        collaboration: &mut collaboration,
                        app_server: &mut app_server,
                        router: &mut router_child,
                        update_inputs: &update_inputs,
                        instance: &instance,
                    }).await?;
                }
                restore_outcome = lifecycle_convergence::wait_for_router_restore(&mut active_router_restore), if active_router_restore.is_some() && !stop_signals.stop_requested.is_cancelled() => {
                    let Some(active) = active_router_restore.take() else {
                        continue;
                    };
                    update_activation::finish_router_restore(
                        active,
                        restore_outcome,
                        &mut state,
                        &mut router_child,
                        &mut last_good_router_executable,
                    );
                }
                identity_result = lifecycle_convergence::wait_for_pending_identity(&mut pending_identity), if pending_identity.is_some() => {
                    let _identity_result = identity_result;
                    pending_identity = None;
                }
                updater_result = lifecycle_convergence::wait_for_retained_updater(&mut retained_updater), if retained_updater.is_some() => {
                    let _updater_result = updater_result;
                    retained_updater = None;
                }
                status_observation = lifecycle_convergence::wait_for_status_observation(&mut active_status), if active_status.is_some() => {
                    let Some(active) = active_status.take() else {
                        continue;
                    };
                    state.executable_relation = status_observation.executable_relation();
                    state.observe_router_executable(status_observation.router_executable_relation());
                    let mcp_listen_address = collaboration.as_ref()
                        .and_then(|owner| owner.mcp_listen_address());
                    let (snapshot, status_identity) = status_observation.snapshot(&state, mcp_listen_address);
                    let snapshot = snapshot.with_message_system_observation(
                        collaboration.as_ref().and_then(|owner| owner.message_system_status()),
                    );
                    if pending_identity.is_none() {
                        pending_identity = status_identity;
                    }
                    let classification = match snapshot.hosted_readiness() {
                        crate::HostedReadiness::Ready => TerminalClassification::Ready,
                        crate::HostedReadiness::LocalReadyRemoteDegraded => {
                            TerminalClassification::LocalReadyRemoteDegraded
                        }
                        crate::HostedReadiness::Unavailable => TerminalClassification::Unavailable,
                    };
                    for (request, response) in active.responses {
                        if matches!(snapshot.router(), RouterCondition::ExternalReachable | RouterCondition::OwnedReachable) {
                            request_admission::send_progress(&response, crate::HostProgress::RouterReady);
                        }
                        if matches!(snapshot.app_server(), AppServerCondition::NativeReady { .. }) {
                            request_admission::send_progress(&response, crate::HostProgress::AppServerReady);
                        }
                        if matches!(snapshot.remote_control(), crate::RemoteControlCondition::Connected) {
                            request_admission::send_progress(&response, crate::HostProgress::RemoteControlReady);
                        }
                        request_admission::send_terminal_response(
                            response,
                            request,
                            classification,
                            snapshot.clone(),
                            "shared Codex host status",
                        );
                    }
                }
                exit = lifecycle_convergence::wait_for_app_server_exit(&mut app_server), if app_server.is_some() && recovery.is_none() && active_restart.is_none() => {
                    let exit = exit?;
                    let _exit_status = exit.status;
                    app_server = None;
                    state.app_server = AppServerCondition::Absent;
                    state.remote_control = RemoteControlCondition::Unavailable;
                    if !exit.expected
                        && state.recovery_budget == RecoveryBudget::Available
                        && active_router_restart.is_none()
                        && active_update.is_none()
                    {
                        state.recovery_budget = RecoveryBudget::Consumed;
                        state.phase = HostPhase::Mutating {
                            operation: HostOperation::RestartAppServer,
                            phase: "automatic-recovery".to_owned(),
                        };
                        state.app_server = AppServerCondition::Starting;
                        recovery_started_at = Some(tokio::time::Instant::now());
                        recovery = Some(lifecycle_convergence::recovery_future(&config, child_launch_plans.app_server.clone()));
                    } else if !exit.expected {
                        state.last_lifecycle_outcome = Some(LifecycleOutcome {
                            operation: HostOperation::RestartAppServer,
                            classification: LifecycleOutcomeClassification::Failed,
                        });
                    }
                }
                recovery_result = lifecycle_convergence::wait_for_recovery_completion(&mut recovery), if recovery.is_some() => {
                    recovery = None;
                    match recovery_result {
                        lifecycle_convergence::RecoveryCompletion::Ready(recovered_child, recovered_readiness) => {
                            app_server = Some(recovered_child);
                            state.apply_readiness(recovered_readiness);
                            state.last_lifecycle_outcome = Some(LifecycleOutcome {
                                operation: HostOperation::RestartAppServer,
                                classification: LifecycleOutcomeClassification::Succeeded,
                            });
                        }
                        lifecycle_convergence::RecoveryCompletion::Failed { retained_child, shutdown_outcome } => {
                            app_server = retained_child;
                            state.app_server = if app_server.is_some() {
                                AppServerCondition::ShutdownTimedOut
                            } else {
                                AppServerCondition::Failed
                            };
                            state.remote_control = RemoteControlCondition::Unavailable;
                            state.last_lifecycle_outcome = Some(LifecycleOutcome {
                                operation: HostOperation::RestartAppServer,
                                classification: restart_lifecycle_classification(false, shutdown_outcome),
                            });
                        }
                    }
                    state.phase = HostPhase::Steady;
                    state.record_lifecycle(
                        HostOperation::RestartAppServer,
                        if matches!(
                            state.last_lifecycle_outcome,
                            Some(LifecycleOutcome {
                                classification: LifecycleOutcomeClassification::Succeeded,
                                ..
                            })
                        ) {
                            "succeeded"
                        } else {
                            "failed"
                        },
                        recovery_started_at
                            .take()
                            .map_or(std::time::Duration::ZERO, |started_at| started_at.elapsed()),
                    );
                }
                router_exit = lifecycle_convergence::wait_for_router_exit(&mut router_child), if router_child.is_some() && active_router_restart.is_none() => {
                    let _exit_status = router_exit?;
                    router_child = None;
                    state.router = RouterCondition::Unavailable;
                    state.last_lifecycle_outcome = Some(LifecycleOutcome {
                        operation: HostOperation::RestartRouter,
                        classification: LifecycleOutcomeClassification::Failed,
                    });
                }
                () = stop_signals.stop_requested.cancelled() => {
                    cancel_status_observation(&mut active_status, state.snapshot());
                    let collaboration_shutdown = match &mut collaboration {
                        Some(owner) => owner.shutdown().await,
                        None => Ok(()),
                    };
                    state.phase = HostPhase::Stopping;
                    lifecycle_convergence::settle_for_shutdown(lifecycle_convergence::ShutdownContext {
                        activation: &mut active_host_replacement,
                        active_router_restore: &mut active_router_restore,
                        active_update: &mut active_update,
                        pending_identity: &mut pending_identity,
                        retained_updater: &mut retained_updater,
                        active_app_server_restart: &mut active_restart,
                        active_router_restart: &mut active_router_restart,
                        recovery: &mut recovery,
                        app_server: &mut app_server,
                        router: &mut router_child,
                    }).await?;
                    if config.remote_access().is_some() {
                        collaboration_shutdown.map_err(HostError::Collaboration)?;
                    }
                    return Ok(HostExit::Signal);
                }
            }
        }
    }
}
