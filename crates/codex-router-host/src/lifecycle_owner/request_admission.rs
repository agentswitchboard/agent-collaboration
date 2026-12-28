//! Bounded connection tasks and lifecycle admission before destructive effects.

use tokio::net::UnixStream;
use tokio::sync::mpsc;

use super::{
    AppServerChild, AppServerCondition, ChildCommandSpec, HostConfig, HostOperation, HostPhase,
    HostSnapshot, ManagedChildLaunchPlans, ManagedUpdateInputs, OperatorRequest,
    RemoteControlCondition, RouterChild, RouterCondition, RuntimeState, TerminalClassification,
};
use crate::HostTerminalResponse;
use crate::OperatorFrame;

/// Admission decision made synchronously from current mutation ownership.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MutationAdmission {
    /// Read-only work remains available during lifecycle mutation.
    ReadOnly,
    /// The request acquires lifecycle mutation ownership.
    StartMutation(HostOperation),
    /// Another lifecycle mutation already owns serialization.
    Busy,
}

/// Classifies one request without awaiting or mutating runtime state.
#[must_use]
const fn classify_operator_request(
    active_mutation: Option<HostOperation>,
    request: &OperatorRequest,
) -> MutationAdmission {
    if !request.is_mutating() {
        return MutationAdmission::ReadOnly;
    }
    if active_mutation.is_some() {
        return MutationAdmission::Busy;
    }
    let operation = match request {
        OperatorRequest::RestartHost { .. } => HostOperation::RestartHost,
        OperatorRequest::RestartAppServer => HostOperation::RestartAppServer,
        OperatorRequest::UpdateCodex => HostOperation::UpdateCodex,
        OperatorRequest::RestartRouter => HostOperation::RestartRouter,
        OperatorRequest::Status
        | OperatorRequest::AwaitHostStart
        | OperatorRequest::StopHost
        | OperatorRequest::SessionWorkspace { .. }
        | OperatorRequest::BindRexSurface { .. }
        | OperatorRequest::RexPanes
        | OperatorRequest::AdmitSession { .. }
        | OperatorRequest::CheckSessionApproval { .. }
        | OperatorRequest::RequestFullAccess { .. }
        | OperatorRequest::IssueLocalOwnerProof => HostOperation::Status,
    };
    MutationAdmission::StartMutation(operation)
}

const fn drain_operation(
    update_drain_active: bool,
    request: &OperatorRequest,
) -> Option<HostOperation> {
    if !update_drain_active {
        return None;
    }
    match request {
        OperatorRequest::RestartHost { .. } => Some(HostOperation::RestartHost),
        OperatorRequest::UpdateCodex => Some(HostOperation::UpdateCodex),
        _ => None,
    }
}

pub(super) struct OperatorWork {
    pub(super) peer: Option<(u32, i32)>,
    pub(super) verified_program: Option<switchboard_local_peer_auth::OwnProgram>,
    pub(super) request: OperatorRequest,
    pub(super) response: mpsc::Sender<OperatorFrame>,
    pub(super) reexecuting_ack: tokio::sync::oneshot::Receiver<()>,
}

pub(super) struct ActiveAppServerRestart {
    pub(super) future: crate::explicit_app_server_restart::AppServerRestartFuture,
    pub(super) stop_intent: crate::explicit_app_server_restart::StopIntent,
    pub(super) response: mpsc::Sender<OperatorFrame>,
    pub(super) started_at: tokio::time::Instant,
    pub(super) request: OperatorRequest,
    pub(super) operation: HostOperation,
}

pub(super) struct ActiveRouterRestart {
    pub(super) future: crate::explicit_router_restart::RouterRestartFuture,
    pub(super) stop_intent: crate::explicit_app_server_restart::StopIntent,
    pub(super) response: mpsc::Sender<OperatorFrame>,
    pub(super) started_at: tokio::time::Instant,
}

pub(super) struct ActiveUpdate {
    pub(super) future: crate::codex_update_preparation::UpdateFuture,
    pub(super) response: mpsc::Sender<OperatorFrame>,
    pub(super) started_at: tokio::time::Instant,
}

pub(super) struct ActiveHostReplacement {
    pub(super) future: crate::host_replacement_activation::HostReplacementFuture,
    pub(super) response: mpsc::Sender<OperatorFrame>,
    pub(super) replacement_command: ChildCommandSpec,
    pub(super) request: OperatorRequest,
    pub(super) operation: HostOperation,
    pub(super) started_at: tokio::time::Instant,
    pub(super) reexecuting_ack: tokio::sync::oneshot::Receiver<()>,
}

pub(super) struct ActiveStatusObservation {
    pub(super) future: crate::lifecycle_owner::status_observation::StatusObservationFuture,
    pub(super) responses: Vec<(OperatorRequest, mpsc::Sender<OperatorFrame>)>,
}

pub(super) struct OperatorRuntimeContext<'a> {
    pub(super) rex_binding: Option<crate::rex_composition::RexHostBinding>,
    pub(super) state: &'a mut RuntimeState,
    pub(super) app_server: &'a mut Option<AppServerChild>,
    pub(super) router_child: &'a mut Option<RouterChild>,
    pub(super) config: &'a HostConfig,
    pub(super) mcp_listen_address: Option<std::net::SocketAddr>,
    pub(super) child_launch_plans: &'a ManagedChildLaunchPlans,
    pub(super) update_inputs: &'a ManagedUpdateInputs,
    pub(super) last_good_router_executable: Option<std::path::PathBuf>,
    pub(super) active_router_restore_active: bool,
    pub(super) active_app_server_restart: &'a mut Option<ActiveAppServerRestart>,
    pub(super) active_router_restart: &'a mut Option<ActiveRouterRestart>,
    pub(super) active_update: &'a mut Option<ActiveUpdate>,
    pub(super) active_host_replacement: &'a mut Option<ActiveHostReplacement>,
    pub(super) active_status: &'a mut Option<ActiveStatusObservation>,
    pub(super) update_drain_active: bool,
    pub(super) router_executable_observer:
        std::sync::Arc<tokio::sync::Mutex<crate::RouterExecutableObserver>>,
    /// The Host's one local owner proof key; every child-only Router restart rotates it.
    pub(super) local_owner_proofs: &'a switchboard_ticket_authority::LocalOwnerProofAuthority,
    pub(super) interactive_admission: Option<
        std::sync::Arc<switchboard_session_registration::InteractiveSessionAdmissionService>,
    >,
    /// Connection-scoped work the lifecycle loop joins; admission runs here so a slow
    /// Central exchange never blocks lifecycle ownership.
    pub(super) connection_tasks: &'a mut tokio::task::JoinSet<()>,
}

const OPERATOR_PEER_REFUSAL_MESSAGE: &str =
    "this program is not signed by us; use the installed `codex-router`";
const LOCAL_OWNER_PROOF_REFUSAL_MESSAGE: &str = "this proof is not given out at present";

fn unauthenticated_refusal_snapshot() -> HostSnapshot {
    HostSnapshot::new(crate::HostSnapshotDimensions {
        phase: HostPhase::Steady,
        router: RouterCondition::Unavailable,
        app_server: AppServerCondition::Absent,
        remote_control: RemoteControlCondition::Unavailable,
        remote_control_identity: None,
        executable_relation: crate::ExecutableRelation::Unknown,
        router_executable_relation: crate::RouterExecutableRelation::Unknown {
            reason: "caller not admitted".to_owned(),
        },
        recovery_budget: crate::RecoveryBudget::Available,
        last_lifecycle_outcome: None,
    })
}

async fn write_operator_peer_refusal(
    stream: &mut UnixStream,
    request: OperatorRequest,
    deadline_at: tokio::time::Instant,
) {
    let refusal = OperatorFrame::terminal(HostTerminalResponse::new(
        request,
        TerminalClassification::Failed,
        unauthenticated_refusal_snapshot(),
        OPERATOR_PEER_REFUSAL_MESSAGE.to_owned(),
    ));
    let _written =
        crate::operator_connection::write_frame_to_stream(stream, &refusal, deadline_at).await;
    let _shutdown = crate::operator_connection::shutdown_operator_stream(stream, deadline_at).await;
}

pub(super) struct OperatorConnectionAdmission {
    pub(super) pre_auth_permit: tokio::sync::OwnedSemaphorePermit,
    pub(super) connection_permits: std::sync::Arc<tokio::sync::Semaphore>,
    pub(super) own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy,
    pub(super) peer_tracker: std::sync::Arc<switchboard_local_peer_auth::PeerVerificationTracker>,
    #[cfg(test)]
    pub(super) initial_peer_admitted: Option<tokio::sync::watch::Sender<usize>>,
}

pub(super) fn spawn_operator_connection(
    connection_tasks: &mut tokio::task::JoinSet<()>,
    mut stream: UnixStream,
    operator_sender: mpsc::Sender<OperatorWork>,
    request_deadline: std::time::Duration,
    admission: OperatorConnectionAdmission,
) {
    let OperatorConnectionAdmission {
        pre_auth_permit,
        connection_permits,
        own_program_policy,
        peer_tracker,
        #[cfg(test)]
        initial_peer_admitted,
    } = admission;
    connection_tasks.spawn(async move {
        use std::os::fd::AsFd;
        let deadline_at = tokio::time::Instant::now() + request_deadline;
        // Checkpoint 1: verify the peer right after accept before reading any bytes
        // and before taking one of the 8 operator connection places.
        let initial_peer = tokio::time::timeout_at(
            deadline_at,
            collaboration_runtime::verify_unix_socket_peer(
                stream.as_fd().try_clone_to_owned(),
                own_program_policy.clone(),
                &switchboard_local_peer_auth::OwnProgram::ALL,
                "host.sock",
                &peer_tracker,
            ),
        )
        .await
        .ok()
        .flatten();
        drop(pre_auth_permit);
        if initial_peer.is_none() {
            write_operator_peer_refusal(&mut stream, OperatorRequest::Status, deadline_at).await;
            return;
        }
        #[cfg(test)]
        if let Some(sender) = &initial_peer_admitted {
            sender.send_modify(|count| *count += 1);
        }
        let Ok(operator_permit) = connection_permits.try_acquire_owned() else {
            tracing::warn!(
                reason = "tooManyConnections",
                "Host declined operator connection"
            );
            return;
        };
        // Checkpoint 2: read the first request, then verify the peer anew so a
        // handed-on connection is checked again after its bytes arrive.
        let Ok(request) =
            crate::operator_connection::read_request_from_stream(&mut stream, deadline_at).await
        else {
            return;
        };
        let verified = tokio::time::timeout_at(
            deadline_at,
            collaboration_runtime::verify_unix_socket_peer(
                stream.as_fd().try_clone_to_owned(),
                own_program_policy,
                &switchboard_local_peer_auth::OwnProgram::ALL,
                "host.sock",
                &peer_tracker,
            ),
        )
        .await
        .ok()
        .flatten();
        let Some(verified) = verified else {
            drop(operator_permit);
            write_operator_peer_refusal(&mut stream, request, deadline_at).await;
            return;
        };
        let _operator_permit = operator_permit;
        let (response_sender, mut response_receiver) = mpsc::channel(16);
        let (reexecuting_ack_sender, reexecuting_ack_receiver) = tokio::sync::oneshot::channel();
        if operator_sender
            .send(OperatorWork {
                peer: stream
                    .peer_cred()
                    .ok()
                    .and_then(|cred| Some((cred.uid(), cred.pid()?))),
                verified_program: verified.program,
                request,
                response: response_sender,
                reexecuting_ack: reexecuting_ack_receiver,
            })
            .await
            .is_err()
        {
            return;
        }
        let mut reexecuting_ack_sender = Some(reexecuting_ack_sender);
        while let Some(frame) = response_receiver.recv().await {
            let terminal = matches!(frame, OperatorFrame::Terminal(_));
            let write_deadline_at = tokio::time::Instant::now() + request_deadline;
            if crate::operator_connection::write_frame_to_stream(
                &mut stream,
                &frame,
                write_deadline_at,
            )
            .await
            .is_err()
            {
                return;
            }
            if matches!(
                frame,
                OperatorFrame::Progress(crate::HostProgress::ReExecuting)
            ) && let Some(sender) = reexecuting_ack_sender.take()
            {
                let _ = sender.send(());
            }
            if terminal {
                let _shutdown_result = crate::operator_connection::shutdown_operator_stream(
                    &mut stream,
                    tokio::time::Instant::now() + request_deadline,
                )
                .await;
                return;
            }
        }
    });
}

pub(super) async fn handle_operator_work(work: OperatorWork, context: OperatorRuntimeContext<'_>) {
    let snapshot = context.state.snapshot();
    let phase_mutation = match &context.state.phase {
        HostPhase::Mutating { operation, .. } => Some(*operation),
        HostPhase::Starting | HostPhase::Steady | HostPhase::Stopping => None,
    };
    let draining_operation = drain_operation(context.update_drain_active, &work.request);
    let active_mutation = context
        .active_app_server_restart
        .as_ref()
        .map(|_active| HostOperation::RestartAppServer)
        .or_else(|| {
            context
                .active_router_restart
                .as_ref()
                .map(|_active| HostOperation::RestartRouter)
        })
        .or_else(|| {
            context
                .active_update
                .as_ref()
                .map(|_active| HostOperation::UpdateCodex)
        })
        .or_else(|| {
            context
                .active_router_restore_active
                .then_some(HostOperation::RestartHost)
        })
        .or(draining_operation)
        .or(phase_mutation);
    if matches!(
        classify_operator_request(active_mutation, &work.request),
        MutationAdmission::Busy
    ) {
        let _send_result = work.response.try_send(OperatorFrame::busy(
            work.request.clone(),
            snapshot,
            "another lifecycle mutation is active".to_owned(),
        ));
        return;
    }
    match work.request {
        request @ OperatorRequest::BindRexSurface { .. } => {
            context
                .connection_tasks
                .spawn(super::session_admission_work::bind_rex_surface(
                    context.rex_binding,
                    work.peer,
                    request,
                    snapshot,
                    work.response,
                ));
        }
        request @ OperatorRequest::RexPanes => {
            let answer = super::session_admission_work::list_rex_panes(
                context.rex_binding.as_ref(),
                request,
                snapshot,
            );
            let _sent = work.response.try_send(OperatorFrame::terminal(answer));
        }
        request @ OperatorRequest::SessionWorkspace { .. } => {
            let Some(admission) = context.interactive_admission else {
                send_terminal_response(
                    work.response,
                    request,
                    TerminalClassification::Unavailable,
                    snapshot,
                    "session admission service unavailable. Check `codex-router host status` and `codex-router enrollment status`",
                );
                return;
            };
            context
                .connection_tasks
                .spawn(super::session_admission_work::answer_workspace(
                    admission,
                    request,
                    snapshot,
                    work.response,
                ));
        }
        OperatorRequest::AdmitSession {
            selection,
            session_id,
            workspace_id,
            harness,
            approval_id,
        } => {
            let request = OperatorRequest::AdmitSession {
                selection,
                session_id: session_id.clone(),
                workspace_id: workspace_id.clone(),
                harness: harness.clone(),
                approval_id: approval_id.clone(),
            };
            let Some(admission) = context.interactive_admission else {
                send_terminal_response(
                    work.response,
                    request,
                    TerminalClassification::Unavailable,
                    snapshot,
                    "interactive session admission needs this Host's Central message system; check `codex-router host status` and `codex-router enrollment status`",
                );
                return;
            };
            context.connection_tasks.spawn(
                super::session_admission_work::admit_interactive_session(
                    admission,
                    switchboard_session_registration::InteractiveAdmissionInput {
                        session_id,
                        workspace_id,
                        harness,
                        approval_id,
                    },
                    request,
                    snapshot,
                    work.response,
                ),
            );
        }
        OperatorRequest::IssueLocalOwnerProof => {
            let _verified_program = work.verified_program;
            send_terminal_response(
                work.response,
                OperatorRequest::IssueLocalOwnerProof,
                TerminalClassification::Failed,
                snapshot,
                LOCAL_OWNER_PROOF_REFUSAL_MESSAGE,
            );
        }
        request @ (OperatorRequest::CheckSessionApproval { .. }
        | OperatorRequest::RequestFullAccess { .. }) => {
            let Some(approvals) = context.interactive_admission else {
                send_terminal_response(
                    work.response,
                    request,
                    TerminalClassification::Unavailable,
                    snapshot,
                    "session approvals need this Host's Central message system; check `codex-router host status` and `codex-router enrollment status`",
                );
                return;
            };
            context
                .connection_tasks
                .spawn(super::session_approval_work::answer_session_approval(
                    approvals,
                    request,
                    snapshot,
                    work.response,
                ));
        }
        OperatorRequest::StopHost => {
            // A stop interrupts active work exactly as the owning terminal's SIGTERM
            // does. The signal handler remains the only owner of shutdown convergence.
            if rustix::process::kill_process(
                rustix::process::getpid(),
                rustix::process::Signal::TERM,
            )
            .is_err()
            {
                send_terminal_response(
                    work.response,
                    OperatorRequest::StopHost,
                    TerminalClassification::Failed,
                    snapshot,
                    "could not request orderly Host shutdown",
                );
            }
        }
        OperatorRequest::RestartHost { executable } => {
            let request = OperatorRequest::RestartHost {
                executable: executable.clone(),
            };
            if let Err(message) = super::host_restart_executable::select_verified_router_executable(
                executable.clone(),
                None,
                context.config.own_program_policy().clone(),
            )
            .await
            {
                send_terminal_response(
                    work.response,
                    request,
                    TerminalClassification::Failed,
                    snapshot,
                    message,
                );
                return;
            }
            let Some(replacement_command) = context.update_inputs.replacement_command.clone()
            else {
                send_terminal_response(
                    work.response,
                    request,
                    TerminalClassification::Failed,
                    snapshot,
                    "host replacement command is unavailable",
                );
                return;
            };
            let held_router = (context.router_child.is_some()
                || context.state.router == RouterCondition::ExternalReachable)
                .then_some(context.config.router_endpoint());
            if let Err(error) = crate::host_restart_preflight::preflight_restart_ports(
                context.config,
                held_router,
                context.mcp_listen_address,
            )
            .await
            {
                send_terminal_response(
                    work.response,
                    request,
                    TerminalClassification::Failed,
                    snapshot,
                    error.to_string(),
                );
                return;
            }
            let _progress_result = work.response.try_send(OperatorFrame::Progress(
                crate::operator_messages::HostProgress::ReplacementStarting,
            ));
            context.state.phase = HostPhase::Mutating {
                operation: HostOperation::RestartHost,
                phase: "host-restart-teardown".to_owned(),
            };
            context.state.app_server = if context.app_server.is_some() {
                AppServerCondition::Stopping
            } else {
                AppServerCondition::Absent
            };
            if context.router_child.is_some() {
                context.state.router = RouterCondition::OwnedTransitioning;
            }
            *context.active_host_replacement = Some(ActiveHostReplacement {
                future: crate::host_replacement_activation::activate_host_replacement(
                    context.app_server.take(),
                    context.router_child.take(),
                    work.response.clone(),
                ),
                response: work.response,
                replacement_command: replacement_command.with_executable(executable),
                request,
                operation: HostOperation::RestartHost,
                started_at: tokio::time::Instant::now(),
                reexecuting_ack: work.reexecuting_ack,
            });
        }
        OperatorRequest::Status | OperatorRequest::AwaitHostStart => {
            if let Some(active) = context.active_status.as_mut() {
                active.responses.push((work.request, work.response));
                return;
            }
            let running_identity = context
                .app_server
                .as_ref()
                .map(|child| child.identity().clone());
            *context.active_status = Some(ActiveStatusObservation {
                future: crate::lifecycle_owner::status_observation::observe_status(
                    crate::lifecycle_owner::status_observation::StatusObservationInputs {
                        config: context.config.clone(),
                        router_ownership: context.state.router_ownership,
                        owned_router_child_present: context.router_child.is_some(),
                        running_identity,
                        identity_deadline: context.update_inputs.update_deadlines.identity(),
                        observe_installed_identity: !context.update_drain_active,
                        router_executable_observer: std::sync::Arc::clone(
                            &context.router_executable_observer,
                        ),
                    },
                ),
                responses: vec![(work.request, work.response)],
            });
        }
        OperatorRequest::RestartAppServer => {
            send_progress(
                &work.response,
                crate::operator_messages::HostProgress::PreparingAppServer,
            );
            let current_child = context.app_server.take();
            context.state.phase = HostPhase::Mutating {
                operation: HostOperation::RestartAppServer,
                phase: "stopping-old-app-server".to_owned(),
            };
            context.state.app_server = if current_child.is_some() {
                AppServerCondition::Stopping
            } else {
                AppServerCondition::Starting
            };
            context.state.remote_control = RemoteControlCondition::Unavailable;
            let stop_intent = crate::explicit_app_server_restart::StopIntent::default();
            *context.active_app_server_restart = Some(ActiveAppServerRestart {
                future: crate::explicit_app_server_restart::restart_app_server(
                    context.config.clone(),
                    context.child_launch_plans.app_server.clone(),
                    current_child,
                    stop_intent.clone(),
                    work.response.clone(),
                ),
                stop_intent,
                response: work.response,
                started_at: tokio::time::Instant::now(),
                request: OperatorRequest::RestartAppServer,
                operation: HostOperation::RestartAppServer,
            });
        }
        OperatorRequest::RestartRouter
            if context.state.router_ownership == crate::RouterOwnership::External =>
        {
            send_terminal_response(
                work.response,
                work.request,
                TerminalClassification::Failed,
                snapshot,
                "compatible router is external and is not owned by this host",
            );
        }
        OperatorRequest::RestartRouter => {
            let Some(router_command) = context.child_launch_plans.router_command.clone() else {
                send_terminal_response(
                    work.response,
                    work.request,
                    TerminalClassification::Failed,
                    snapshot,
                    "owned router launch projection is unavailable",
                );
                return;
            };
            // Verify a signed codex-router binary is available BEFORE stopping the
            // running Router child or rotating keys; if none passes, the old child
            // stays running untouched.
            if let Err(reason) = super::host_restart_executable::select_verified_router_executable(
                router_command.executable().to_path_buf(),
                context.last_good_router_executable.clone(),
                context.config.own_program_policy().clone(),
            )
            .await
            {
                send_terminal_response(
                    work.response,
                    work.request,
                    TerminalClassification::Failed,
                    snapshot,
                    format!("router restart refused: {reason}"),
                );
                return;
            }
            if let Err(error) =
                crate::host_restart_preflight::preflight_router_restart(context.config).await
            {
                send_terminal_response(
                    work.response,
                    work.request,
                    TerminalClassification::Failed,
                    snapshot,
                    error.to_string(),
                );
                return;
            }
            // pq-cryptography/R10: a proof minted before this restart is refused after it.
            if context.local_owner_proofs.rotate().is_err() {
                send_terminal_response(
                    work.response,
                    work.request,
                    TerminalClassification::Failed,
                    snapshot,
                    "the local owner proof key could not be rotated; the Router was not restarted",
                );
                return;
            }
            send_progress(
                &work.response,
                crate::operator_messages::HostProgress::PreparingRouter,
            );
            let current_child = context.router_child.take();
            context.state.phase = HostPhase::Mutating {
                operation: HostOperation::RestartRouter,
                phase: "stopping-owned-router".to_owned(),
            };
            context.state.router = RouterCondition::OwnedTransitioning;
            let stop_intent = crate::explicit_app_server_restart::StopIntent::default();
            *context.active_router_restart = Some(ActiveRouterRestart {
                future: crate::explicit_router_restart::restart_router(
                    context.config.clone(),
                    router_command,
                    context.last_good_router_executable,
                    current_child,
                    stop_intent.clone(),
                    work.response.clone(),
                ),
                stop_intent,
                response: work.response,
                started_at: tokio::time::Instant::now(),
            });
        }
        OperatorRequest::UpdateCodex => {
            send_progress(
                &work.response,
                crate::operator_messages::HostProgress::UpdatingAppServer,
            );
            context.state.phase = HostPhase::Mutating {
                operation: HostOperation::UpdateCodex,
                phase: "running-official-updater".to_owned(),
            };
            *context.active_update = Some(ActiveUpdate {
                future: crate::codex_update_preparation::start_update(
                    context.config.managed_executable().to_owned(),
                    context.update_inputs.update_deadlines,
                    context.update_inputs.updater_command.clone(),
                ),
                response: work.response,
                started_at: tokio::time::Instant::now(),
            });
        }
    }
}

pub(super) fn send_terminal_response(
    response_sender: mpsc::Sender<OperatorFrame>,
    request: OperatorRequest,
    classification: TerminalClassification,
    snapshot: HostSnapshot,
    message: impl Into<String>,
) {
    let response = HostTerminalResponse::new(request, classification, snapshot, message.into());
    let _send_result = response_sender.try_send(OperatorFrame::terminal(response));
}

pub(super) fn send_progress(
    response_sender: &mpsc::Sender<OperatorFrame>,
    progress: crate::operator_messages::HostProgress,
) {
    let _send_result = response_sender.try_send(OperatorFrame::Progress(progress));
}

#[cfg(test)]
mod tests {
    use crate::{ExecutableRelation, HostSnapshotDimensions, RecoveryBudget};
    use tokio::io::AsyncReadExt;
    use tokio::io::AsyncWriteExt;

    use super::*;

    #[test]
    fn operator_request_admission_classifies_read_only_busy_and_new_mutation() {
        assert_eq!(
            classify_operator_request(
                Some(HostOperation::RestartAppServer),
                &OperatorRequest::Status,
            ),
            MutationAdmission::ReadOnly
        );
        assert_eq!(
            classify_operator_request(
                Some(HostOperation::RestartAppServer),
                &OperatorRequest::UpdateCodex,
            ),
            MutationAdmission::Busy
        );
        assert_eq!(
            classify_operator_request(None, &OperatorRequest::RestartRouter),
            MutationAdmission::StartMutation(HostOperation::RestartRouter)
        );
        let restart_host = OperatorRequest::RestartHost {
            executable: std::path::PathBuf::from("/installed/codex-router"),
        };
        assert_eq!(
            classify_operator_request(None, &restart_host),
            MutationAdmission::StartMutation(HostOperation::RestartHost)
        );
        assert_eq!(
            classify_operator_request(Some(HostOperation::UpdateCodex), &restart_host),
            MutationAdmission::Busy
        );
        assert_eq!(
            drain_operation(true, &restart_host),
            Some(HostOperation::RestartHost)
        );
    }

    #[test]
    fn session_admission_stays_available_during_a_lifecycle_mutation() {
        let admit = OperatorRequest::AdmitSession {
            selection:serde_json::from_str(r#"{"choice":{"workspaceId":"019f0000-0000-7000-8000-000000000701","workspaceSource":"explicit"},"machineId":"019f0000-0000-7000-8000-000000000555","enrollmentId":"019f0000-0000-7000-8000-000000000556","organizationId":"019f0000-0000-7000-8000-000000000557"}"#).unwrap(),
            session_id: "chat-1".to_owned(),
            workspace_id: "019f0000-0000-7000-8000-000000000701".to_owned(),
            harness: Some("claude".to_owned()),
            approval_id: None,
        };
        for active in [
            None,
            Some(HostOperation::RestartAppServer),
            Some(HostOperation::UpdateCodex),
            Some(HostOperation::RestartHost),
        ] {
            assert_eq!(
                classify_operator_request(active, &admit),
                MutationAdmission::ReadOnly
            );
        }
        assert_eq!(drain_operation(true, &admit), None);
    }

    #[tokio::test]
    async fn response_write_deadline_starts_after_long_lifecycle_work()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut client, server) = UnixStream::pair()?;
        let (operator_sender, mut operator_receiver) = mpsc::channel(1);
        let mut connection_tasks = tokio::task::JoinSet::new();
        let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let pre_auth_permit =
            std::sync::Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned()?;
        #[cfg(target_os = "macos")]
        let policy = {
            let pin = switchboard_local_peer_auth::PinnedTestProgram::current_process(
                switchboard_local_peer_auth::OwnProgram::Router,
            )
            .map_err(|_| std::io::Error::other("signed test binary unavailable"))?;
            switchboard_local_peer_auth::OwnProgramPolicy::pinned_test(vec![pin])
        };
        #[cfg(not(target_os = "macos"))]
        let policy = switchboard_local_peer_auth::OwnProgramPolicy::for_current_build();
        spawn_operator_connection(
            &mut connection_tasks,
            server,
            operator_sender,
            std::time::Duration::from_millis(20),
            OperatorConnectionAdmission {
                pre_auth_permit,
                connection_permits: semaphore,
                own_program_policy: policy,
                peer_tracker: std::sync::Arc::new(
                    switchboard_local_peer_auth::PeerVerificationTracker::new(),
                ),
                initial_peer_admitted: None,
            },
        );
        client
            .write_all(&crate::encode_operator_request(
                &OperatorRequest::RestartAppServer,
            )?)
            .await?;
        client.shutdown().await?;
        let work = operator_receiver
            .recv()
            .await
            .ok_or("operator work was not admitted")?;

        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        work.response
            .send(OperatorFrame::terminal(HostTerminalResponse::new(
                OperatorRequest::RestartAppServer,
                TerminalClassification::Succeeded,
                fixture_snapshot(),
                "restart completed".to_owned(),
            )))
            .await?;
        drop(work.response);

        let mut response = Vec::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            client.read_to_end(&mut response),
        )
        .await??;
        if !matches!(
            crate::decode_operator_frame(&response)?,
            OperatorFrame::Terminal(terminal)
                if terminal.classification() == TerminalClassification::Succeeded
        ) {
            return Err("delayed lifecycle response was not delivered".into());
        }
        let _completed = connection_tasks.join_next().await;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn operator_connection_refuses_unapproved_signed_peer_with_reason_before_dispatch()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut client, server) = UnixStream::pair()?;
        let (operator_sender, mut operator_receiver) = mpsc::channel(1);
        let mut connection_tasks = tokio::task::JoinSet::new();
        let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let pre_auth_permit =
            std::sync::Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned()?;
        // Release policy refuses the signed test binary (`dev.shravansunder.test.*`).
        spawn_operator_connection(
            &mut connection_tasks,
            server,
            operator_sender,
            std::time::Duration::from_secs(2),
            OperatorConnectionAdmission {
                pre_auth_permit,
                connection_permits: semaphore,
                own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy::release(),
                peer_tracker: std::sync::Arc::new(
                    switchboard_local_peer_auth::PeerVerificationTracker::new(),
                ),
                initial_peer_admitted: None,
            },
        );
        client
            .write_all(&crate::encode_operator_request(&OperatorRequest::Status)?)
            .await?;
        client.shutdown().await?;

        let mut response = Vec::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.read_to_end(&mut response),
        )
        .await??;
        let frame = crate::decode_operator_frame(&response)?;
        if !matches!(
            frame,
            OperatorFrame::Terminal(terminal)
                if terminal.classification() == TerminalClassification::Failed
                    && terminal.message() == OPERATOR_PEER_REFUSAL_MESSAGE
        ) {
            return Err("unapproved peer must receive a Failed terminal refusal".into());
        }
        if operator_receiver.try_recv().is_ok() {
            return Err("refused peer must never reach operator dispatch".into());
        }
        let _completed = connection_tasks.join_next().await;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn operator_connection_refuses_silent_unapproved_peer_immediately_without_eof()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut client, server) = UnixStream::pair()?;
        let (operator_sender, mut operator_receiver) = mpsc::channel(1);
        let mut connection_tasks = tokio::task::JoinSet::new();
        let connection_permits = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let pre_auth_permit =
            std::sync::Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned()?;
        spawn_operator_connection(
            &mut connection_tasks,
            server,
            operator_sender,
            std::time::Duration::from_secs(30),
            OperatorConnectionAdmission {
                pre_auth_permit,
                connection_permits: std::sync::Arc::clone(&connection_permits),
                own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy::release(),
                peer_tracker: std::sync::Arc::new(
                    switchboard_local_peer_auth::PeerVerificationTracker::new(),
                ),
                initial_peer_admitted: None,
            },
        );
        // Silent foreign peer writes nothing and does not shut down its write half.
        let mut response = Vec::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.read_to_end(&mut response),
        )
        .await??;
        let frame = crate::decode_operator_frame(&response)?;
        if !matches!(
            frame,
            OperatorFrame::Terminal(terminal)
                if terminal.classification() == TerminalClassification::Failed
                    && terminal.message() == OPERATOR_PEER_REFUSAL_MESSAGE
        ) {
            return Err("silent unapproved peer must receive a Failed terminal refusal".into());
        }
        if operator_receiver.try_recv().is_ok() {
            return Err("silent unapproved peer must never reach operator dispatch".into());
        }
        if connection_permits.available_permits() != 1 {
            return Err(
                "silent unapproved peer must not hold an operator connection permit".into(),
            );
        }
        let _completed = connection_tasks.join_next().await;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn host_sock_answers_status_while_40_silent_foreign_connections_connect()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        use tokio::io::AsyncBufReadExt as _;

        let root = tempfile::tempdir()?;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
        let socket_path = root.path().join("host.sock");
        let listener = tokio::net::UnixListener::bind(&socket_path)?;
        let pin = switchboard_local_peer_auth::PinnedTestProgram::current_process(
            switchboard_local_peer_auth::OwnProgram::Router,
        )
        .map_err(|_| std::io::Error::other("signed test binary unavailable"))?;
        let policy = switchboard_local_peer_auth::OwnProgramPolicy::pinned_test(vec![pin]);
        let peer_tracker =
            std::sync::Arc::new(switchboard_local_peer_auth::PeerVerificationTracker::new());
        let connection_permits = std::sync::Arc::new(tokio::sync::Semaphore::new(
            super::super::OPERATOR_CONNECTION_LIMIT,
        ));
        let pre_auth_permits = std::sync::Arc::new(tokio::sync::Semaphore::new(
            super::super::OPERATOR_PRE_AUTH_CONNECTION_LIMIT,
        ));
        let (operator_sender, mut operator_receiver) = mpsc::channel(8);
        let stop = tokio_util::sync::CancellationToken::new();
        let server_stop = stop.clone();
        let server_permits = std::sync::Arc::clone(&connection_permits);
        let accept_task = tokio::spawn(async move {
            let mut connection_tasks = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    _ = server_stop.cancelled() => break,
                    completed = connection_tasks.join_next(), if !connection_tasks.is_empty() => {
                        let _ = completed;
                    }
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break; };
                        let Ok(pre_auth_permit) =
                            std::sync::Arc::clone(&pre_auth_permits).try_acquire_owned()
                        else {
                            continue;
                        };
                        spawn_operator_connection(
                            &mut connection_tasks,
                            stream,
                            operator_sender.clone(),
                            std::time::Duration::from_secs(30),
                            OperatorConnectionAdmission {
                                pre_auth_permit,
                                connection_permits: std::sync::Arc::clone(&server_permits),
                                own_program_policy: policy.clone(),
                                peer_tracker: std::sync::Arc::clone(&peer_tracker),
                                initial_peer_admitted: None,
                            },
                        );
                    }
                }
            }
            connection_tasks.abort_all();
            while connection_tasks.join_next().await.is_some() {}
        });

        let responder = tokio::spawn(async move {
            if let Some(work) = operator_receiver.recv().await {
                let _ = work
                    .response
                    .send(OperatorFrame::terminal(HostTerminalResponse::new(
                        work.request,
                        TerminalClassification::Ready,
                        fixture_snapshot(),
                        "shared Codex host status".to_owned(),
                    )))
                    .await;
            }
        });

        let script = r#"
const net = require("node:net");
const path = process.argv[1];
const total = 40;
let connected = 0;
let refused = 0;
const sockets = [];
for (let i = 0; i < total; i += 1) {
  const sock = net.createConnection(path);
  let chunks = "";
  sock.on("connect", () => {
    connected += 1;
    if (connected === total) process.stdout.write("CONNECTED 40\n");
  });
  sock.on("data", (d) => { chunks += d.toString("utf8"); });
  sock.on("end", () => {
    if (chunks.includes("not signed by us")) refused += 1;
    if (refused === total) process.stdout.write("REFUSED 40\n");
  });
  sock.on("error", () => {});
  sockets.push(sock);
}
process.stdin.resume();
process.stdin.on("end", () => {
  for (const s of sockets) s.destroy();
  process.exit(0);
});
"#;
        let mut child = tokio::process::Command::new("node")
            .arg("-e")
            .arg(script)
            .arg(&socket_path)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()?;
        let mut child_stdin = child.stdin.take().ok_or("node stdin")?;
        let child_stdout = child.stdout.take().ok_or("node stdout")?;
        let mut lines = tokio::io::BufReader::new(child_stdout).lines();

        let mut saw_connected = false;
        let mut saw_refused = false;
        let connected_line =
            tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line())
                .await??
                .ok_or("node exited before reporting CONNECTED 40")?;
        if connected_line == "CONNECTED 40" {
            saw_connected = true;
        } else if connected_line == "REFUSED 40" {
            saw_refused = true;
        }

        // Now connect as our own approved process and ask for Status while all 40
        // silent foreign sockets are open in `node`.
        let mut own_client = UnixStream::connect(&socket_path).await?;
        own_client
            .write_all(&crate::encode_operator_request(&OperatorRequest::Status)?)
            .await?;
        own_client.shutdown().await?;
        let mut own_response = Vec::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            own_client.read_to_end(&mut own_response),
        )
        .await??;
        let frame = crate::decode_operator_frame(&own_response)?;
        if !matches!(
            frame,
            OperatorFrame::Terminal(terminal)
                if terminal.classification() == TerminalClassification::Ready
                    && terminal.request() == &OperatorRequest::Status
        ) {
            return Err(
                "own Status request must succeed while 40 silent foreign peers connect".into(),
            );
        }

        while !(saw_connected && saw_refused) {
            let line = tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line())
                .await??
                .ok_or("node exited before all 40 foreign peers were refused")?;
            if line == "CONNECTED 40" {
                saw_connected = true;
            } else if line == "REFUSED 40" {
                saw_refused = true;
            }
        }
        if connection_permits.available_permits() != super::super::OPERATOR_CONNECTION_LIMIT {
            return Err(
                "40 silent foreign peers must not hold any operator connection permits".into(),
            );
        }

        let _ = child_stdin.shutdown().await;
        drop(child_stdin);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), child.wait()).await;
        let _ = responder.await;
        stop.cancel();
        let _ = accept_task.await;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn require_developer_id_identity() -> Result<Option<String>, Box<dyn std::error::Error>> {
        let output = std::process::Command::new("/usr/bin/security")
            .args(["find-identity", "-v", "-p", "codesigning"])
            .output()
            .ok();
        if let Some(output) = output
            && output.status.success()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for line in stdout.lines() {
                if line.contains("Developer ID Application:")
                    && line.contains(switchboard_local_peer_auth::SWITCHBOARD_TEAM_ID)
                    && let Some((_, rest)) = line.split_once('"')
                    && let Some((name, _)) = rest.split_once('"')
                {
                    return Ok(Some(name.to_owned()));
                }
            }
        }
        if std::env::var_os("GITHUB_ACTIONS").is_some() {
            eprintln!(
                "skipping signed-helper host.sock peer auth test under GITHUB_ACTIONS: no Developer ID certificate"
            );
            return Ok(None);
        }
        Err("no Developer ID certificate".into())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn operator_connection_refuses_handed_on_connection_at_first_request()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt as _;

        let Some(identity) = require_developer_id_identity()? else {
            return Ok(());
        };
        let root = tempfile::tempdir()?;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
        let socket_path = root.path().join("host.sock");
        let helper_c = root.path().join("handoff_host_peer.c");
        let helper_bin = root.path().join("handoff_host_peer");
        let empty_plist = root.path().join("empty.plist");
        std::fs::write(
            &empty_plist,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict/></plist>\n",
        )?;
        std::fs::write(
            &helper_c,
            r#"
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 4) return 2;
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return 3;
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    if (strlen(argv[1]) >= sizeof(addr.sun_path)) return 4;
    strcpy(addr.sun_path, argv[1]);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) return 5;
    /* Wait until the test confirms Checkpoint 1 admitted this signed Router process. */
    char go = 0;
    if (read(0, &go, 1) != 1) return 6;
    /* Hand the connected socket on FD 3 to foreign node via exec so Checkpoint 2 checks anew. */
    if (fd != 3) {
        if (dup2(fd, 3) < 0) return 7;
        close(fd);
    }
    int flags = fcntl(3, F_GETFD);
    if (flags >= 0) fcntl(3, F_SETFD, flags & ~FD_CLOEXEC);
    execl("/bin/sh", "sh", "-c", "exec node -e \"$1\" \"$2\"", "sh", argv[2], argv[3], (char *)NULL);
    return 8;
}
"#,
        )?;
        let cc = std::process::Command::new("/usr/bin/cc")
            .arg(&helper_c)
            .arg("-o")
            .arg(&helper_bin)
            .status()?;
        if !cc.success() {
            return Err("cc failed".into());
        }
        let sign = std::process::Command::new("/usr/bin/codesign")
            .args([
                "--force",
                "--sign",
                &identity,
                "--options",
                "runtime,hard,kill",
                "--timestamp=none",
                "--identifier",
                switchboard_local_peer_auth::OwnProgram::Router.release_identifier(),
                "--entitlements",
            ])
            .arg(&empty_plist)
            .arg(&helper_bin)
            .status()?;
        if !sign.success() {
            return Err("codesign failed".into());
        }

        let listener = tokio::net::UnixListener::bind(&socket_path)?;
        let (admitted_tx, mut admitted_rx) = tokio::sync::watch::channel(0usize);
        let (operator_sender, mut operator_receiver) = mpsc::channel(4);
        let connection_permits = std::sync::Arc::new(tokio::sync::Semaphore::new(
            super::super::OPERATOR_CONNECTION_LIMIT,
        ));
        let pre_auth_permits = std::sync::Arc::new(tokio::sync::Semaphore::new(
            super::super::OPERATOR_PRE_AUTH_CONNECTION_LIMIT,
        ));
        let peer_tracker =
            std::sync::Arc::new(switchboard_local_peer_auth::PeerVerificationTracker::new());
        let server_permits = std::sync::Arc::clone(&connection_permits);
        let accept_task = tokio::spawn(async move {
            let mut connection_tasks = tokio::task::JoinSet::new();
            if let Ok((stream, _)) = listener.accept().await
                && let Ok(pre_auth_permit) = pre_auth_permits.try_acquire_owned()
            {
                spawn_operator_connection(
                    &mut connection_tasks,
                    stream,
                    operator_sender,
                    std::time::Duration::from_secs(5),
                    OperatorConnectionAdmission {
                        pre_auth_permit,
                        connection_permits: server_permits,
                        own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy::release(
                        ),
                        peer_tracker,
                        initial_peer_admitted: Some(admitted_tx),
                    },
                );
            }
            while connection_tasks.join_next().await.is_some() {}
        });

        let request_payload =
            String::from_utf8(crate::encode_operator_request(&OperatorRequest::Status)?)?;
        let node_script = r#"
const net = require("node:net");
const sock = new net.Socket({ fd: 3, readable: true, writable: true });
const chunks = [];
sock.on("data", (c) => chunks.push(c));
sock.on("end", () => {
  process.stdout.write(Buffer.concat(chunks));
  process.exit(0);
});
sock.on("error", () => process.exit(0));
sock.end(process.argv[1]);
"#;

        let mut child = tokio::process::Command::new(&helper_bin)
            .arg(&socket_path)
            .arg(node_script)
            .arg(&request_payload)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()?;

        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            admitted_rx.wait_for(|&count| count >= 1),
        )
        .await??;

        {
            let mut stdin = child.stdin.take().ok_or("helper stdin")?;
            stdin.write_all(b"G").await?;
            stdin.shutdown().await?;
        }

        let output =
            tokio::time::timeout(std::time::Duration::from_secs(5), child.wait_with_output())
                .await??;
        let frame = crate::decode_operator_frame(&output.stdout)?;
        if !matches!(
            &frame,
            OperatorFrame::Terminal(terminal)
                if terminal.classification() == TerminalClassification::Failed
                    && terminal.message() == OPERATOR_PEER_REFUSAL_MESSAGE
                    && terminal.request() == &OperatorRequest::Status
        ) {
            return Err(format!(
                "handed-on host.sock connection must be refused at Checkpoint 2, got: {frame:?}"
            )
            .into());
        }
        if operator_receiver.try_recv().is_ok() {
            return Err("handed-on host.sock peer must never reach operator dispatch".into());
        }
        if connection_permits.available_permits() != super::super::OPERATOR_CONNECTION_LIMIT {
            return Err("refused handed-on peer must release its operator permit".into());
        }
        let _ = accept_task.await;
        Ok(())
    }

    fn fixture_snapshot() -> HostSnapshot {
        HostSnapshot::new(HostSnapshotDimensions {
            phase: HostPhase::Steady,
            router: RouterCondition::OwnedReachable,
            app_server: AppServerCondition::NativeReady {
                running_version: "1.2.3".to_owned(),
            },
            remote_control: RemoteControlCondition::Connected,
            remote_control_identity: None,
            executable_relation: ExecutableRelation::Match,
            router_executable_relation: crate::RouterExecutableRelation::Match,
            recovery_budget: RecoveryBudget::Available,
            last_lifecycle_outcome: None,
        })
    }
}
