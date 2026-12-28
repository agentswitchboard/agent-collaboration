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
    /// The Host's clock, which stamps every proof it issues.
    pub(super) clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
    pub(super) interactive_admission: Option<
        std::sync::Arc<switchboard_session_registration::InteractiveSessionAdmissionService>,
    >,
    /// Connection-scoped work the lifecycle loop joins; admission runs here so a slow
    /// Central exchange never blocks lifecycle ownership.
    pub(super) connection_tasks: &'a mut tokio::task::JoinSet<()>,
}

pub(super) fn spawn_operator_connection(
    connection_tasks: &mut tokio::task::JoinSet<()>,
    mut stream: UnixStream,
    operator_sender: mpsc::Sender<OperatorWork>,
    request_deadline: std::time::Duration,
    permit: tokio::sync::OwnedSemaphorePermit,
) {
    connection_tasks.spawn(async move {
        let _permit = permit;
        let deadline_at = tokio::time::Instant::now() + request_deadline;
        let Ok(request) =
            crate::operator_connection::read_request_from_stream(&mut stream, deadline_at).await
        else {
            return;
        };
        let (response_sender, mut response_receiver) = mpsc::channel(16);
        let (reexecuting_ack_sender, reexecuting_ack_receiver) = tokio::sync::oneshot::channel();
        if operator_sender
            .send(OperatorWork {
                peer: stream
                    .peer_cred()
                    .ok()
                    .and_then(|cred| Some((cred.uid(), cred.pid()?))),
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
            // The peer is the Host's own OS user (`operator_peer_is_owner`); the enrollment is
            // read when the proof is issued, so a re-enrollment names its owner at once.
            context
                .connection_tasks
                .spawn(super::local_owner_proof_work::issue_local_owner_proof(
                    context.local_owner_proofs.issuer(),
                    context
                        .config
                        .coordination_paths()
                        .router_root()
                        .map(|root| root.join(switchboard_credentials_store::CREDENTIALS_DATABASE)),
                    std::sync::Arc::clone(&context.clock),
                    snapshot,
                    work.response,
                ));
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
            if let Err(message) = validate_host_restart_executable(&executable) {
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
            let Some(router_command) = context.child_launch_plans.router_command.clone() else {
                *context.router_child = current_child;
                send_terminal_response(
                    work.response,
                    work.request,
                    TerminalClassification::Failed,
                    snapshot,
                    "owned router launch projection is unavailable",
                );
                return;
            };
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

fn validate_host_restart_executable(executable: &std::path::Path) -> Result<(), &'static str> {
    use std::os::unix::fs::PermissionsExt;

    if !executable.is_absolute() {
        return Err("host replacement executable must be an absolute path");
    }
    let Ok(metadata) = std::fs::metadata(executable) else {
        return Err("host replacement executable is unavailable");
    };
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err("host replacement executable must be an executable regular file");
    }
    Ok(())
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
        let permit = semaphore.clone().try_acquire_owned()?;
        spawn_operator_connection(
            &mut connection_tasks,
            server,
            operator_sender,
            std::time::Duration::from_millis(20),
            permit,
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
