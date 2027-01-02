//! Managed-update preparation and shared Host replacement finalization.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use router_clock::RuntimeClock;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    AppServerChild, AppServerCondition, ExecutableRelation, HostConfig, HostError, HostInstance,
    HostOperation, HostPhase, LifecycleOutcome, LifecycleOutcomeClassification,
    ManagedChildLaunchPlans, ManagedUpdateInputs, OperatorRequest, ProcessGroupChild, RouterChild,
    RouterCondition, RuntimeState, TerminalClassification, collaboration_lifecycle,
    host_restart_executable, lifecycle_convergence, request_admission, retained_lifecycle,
    startup_convergence,
};

const ROUTER_RESTORE_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const ROUTER_RESTORE_RETRY_WINDOW: Duration = Duration::from_secs(30);

pub(super) struct PreparationContext<'a> {
    pub(super) host_clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
    pub(super) preparation: crate::codex_update_preparation::UpdatePreparation,
    pub(super) active: request_admission::ActiveUpdate,
    pub(super) state: &'a mut RuntimeState,
    pub(super) config: &'a HostConfig,
    pub(super) child_launch_plans: &'a ManagedChildLaunchPlans,
    pub(super) active_app_server_restart: &'a mut Option<request_admission::ActiveAppServerRestart>,
    pub(super) app_server: &'a mut Option<AppServerChild>,
    pub(super) pending_identity: &'a mut Option<codex_native_integration::ExecutableIdentityTask>,
    pub(super) retained_updater: &'a mut Option<ProcessGroupChild>,
}

pub(super) fn apply_preparation(context: PreparationContext<'_>) {
    let (classification, result, message) = match context.preparation {
        crate::codex_update_preparation::UpdatePreparation::NoChange => {
            context.state.executable_relation = ExecutableRelation::Match;
            (
                TerminalClassification::Succeeded,
                LifecycleOutcomeClassification::Succeeded,
                "managed Codex is already current",
            )
        }
        crate::codex_update_preparation::UpdatePreparation::Changed => {
            context.state.executable_relation = ExecutableRelation::Drift;
            context.state.phase = HostPhase::Mutating {
                operation: HostOperation::UpdateCodex,
                phase: "restarting-updated-app-server".to_owned(),
            };
            context.state.app_server = AppServerCondition::Stopping;
            let current_child = context.app_server.take();
            let stop_intent = crate::explicit_app_server_restart::StopIntent::default();
            *context.active_app_server_restart = Some(request_admission::ActiveAppServerRestart {
                future: crate::explicit_app_server_restart::restart_app_server(
                    context.config.clone(),
                    context.child_launch_plans.app_server.clone(),
                    current_child,
                    stop_intent.clone(),
                    context.active.response.clone(),
                    context.host_clock,
                ),
                stop_intent,
                response: context.active.response,
                operation: HostOperation::UpdateCodex,
                started_at: context.active.started_at,
                request: OperatorRequest::UpdateCodex,
            });
            return;
        }
        crate::codex_update_preparation::UpdatePreparation::Failed(failure) => {
            context.state.executable_relation = ExecutableRelation::Unknown;
            *context.pending_identity = failure.pending_identity;
            *context.retained_updater = failure.retained_updater;
            (
                TerminalClassification::Failed,
                LifecycleOutcomeClassification::Failed,
                failure.message,
            )
        }
    };
    context.state.phase = HostPhase::Steady;
    context.state.last_lifecycle_outcome = Some(LifecycleOutcome {
        operation: HostOperation::UpdateCodex,
        classification: result,
    });
    context.state.record_lifecycle(
        HostOperation::UpdateCodex,
        if classification == TerminalClassification::Succeeded {
            "succeeded"
        } else {
            "failed"
        },
        context.active.started_at.elapsed(),
    );
    request_admission::send_terminal_response(
        context.active.response,
        OperatorRequest::UpdateCodex,
        classification,
        context.state.snapshot(),
        message,
    );
}

pub(super) enum RouterRestoreOutcome {
    Ready {
        condition: RouterCondition,
        child: Option<RouterChild>,
        verified_executable: PathBuf,
    },
    Failed {
        reason: String,
    },
    Cancelled {
        child: Option<RouterChild>,
    },
}

pub(super) type RouterRestoreFuture =
    Pin<Box<dyn Future<Output = RouterRestoreOutcome> + Send + 'static>>;

/// Non-blocking Router child restore retry running in the lifecycle owner's `select!` loop
/// so `host status` remains responsive during Homebrew's brief symlink replacement window.
pub(super) struct ActiveRouterRestore {
    pub(super) future: RouterRestoreFuture,
    pub(super) cancel: CancellationToken,
    pub(super) response: mpsc::Sender<crate::OperatorFrame>,
    pub(super) request: OperatorRequest,
    pub(super) operation: HostOperation,
    pub(super) rejection_reason: &'static str,
    pub(super) app_server_restore_error: Option<String>,
}

pub(super) struct ActivationContext<'a> {
    pub(super) completion: crate::host_replacement_activation::HostReplacementCompletion,
    pub(super) active: request_admission::ActiveHostReplacement,
    pub(super) state: &'a mut RuntimeState,
    pub(super) config: &'a HostConfig,
    pub(super) child_launch_plans: &'a ManagedChildLaunchPlans,
    pub(super) host_clock: Arc<router_clock::SystemRuntimeClock>,
    pub(super) restore_clock: Arc<dyn RuntimeClock>,
    pub(super) last_good_router_executable: &'a mut Option<PathBuf>,
    pub(super) active_router_restore: &'a mut Option<ActiveRouterRestore>,
    pub(super) collaboration: &'a mut Option<collaboration_lifecycle::CollaborationLifecycle>,
    pub(super) app_server: &'a mut Option<AppServerChild>,
    pub(super) router: &'a mut Option<RouterChild>,
    pub(super) update_inputs: &'a ManagedUpdateInputs,
    pub(super) instance: &'a HostInstance,
}

fn exec_verified_host(
    replacement_command: &crate::ChildCommandSpec,
    verified: &host_restart_executable::VerifiedRouterExecutable,
) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let command = replacement_command
        .clone()
        .with_executable(verified.launch_path().to_path_buf())
        .with_environment(
            crate::inherited_lock_environment(),
            crate::inherited_lock_marker(),
        );
    command.std_command().exec()
}

pub(super) async fn apply_activation(mut context: ActivationContext<'_>) -> Result<(), HostError> {
    *context.app_server = context.completion.app_server.take();
    *context.router = context.completion.router.take();
    if let Some(failure) = context.completion.failure {
        context.state.phase = HostPhase::Steady;
        context.state.app_server = if context.app_server.is_some() {
            AppServerCondition::ShutdownTimedOut
        } else {
            AppServerCondition::Absent
        };
        context.state.router = if context.router.is_some() {
            RouterCondition::OwnedTransitioning
        } else {
            RouterCondition::Unavailable
        };
        context.state.last_lifecycle_outcome = Some(LifecycleOutcome {
            operation: context.active.operation,
            classification: retained_lifecycle::restart_lifecycle_classification(
                false,
                context.completion.app_server_shutdown,
            ),
        });
        request_admission::send_terminal_response(
            context.active.response,
            context.active.request,
            TerminalClassification::Failed,
            context.state.snapshot(),
            replacement_failure_message(context.active.operation, failure),
        );
        return Ok(());
    }

    // Flush telemetry BEFORE the final verification check so the remaining window
    // between check and exec is only the ~100 ms ReExecuting ack, not the 2 s flush.
    // Providers stay open on flush so logging continues if the check refuses replacement.
    lifecycle_convergence::flush_pre_exec_telemetry(
        context.update_inputs.pre_exec_telemetry.clone(),
    )
    .await;

    // Resolve and verify the wished replacement executable directly before emitting
    // ReExecuting and removing the operator socket. If it no longer passes, keep the
    // previous Host running and restore its children independently.
    let verified_replacement = match host_restart_executable::select_verified_router_executable(
        context
            .active
            .replacement_command
            .executable()
            .to_path_buf(),
        None,
        context.config.own_program_policy().clone(),
    )
    .await
    {
        Ok(verified) => verified,
        Err(reason) => {
            tracing::warn!(
                reason = "replacement_recheck_failed",
                "Host replacement executable failed verification after teardown; restoring previous Host"
            );
            restore_previous_host_after_rejected_replacement(&mut context, reason).await;
            return Ok(());
        }
    };

    context.state.record_lifecycle(
        context.active.operation,
        if matches!(
            context.completion.app_server_shutdown,
            Some(crate::ShutdownOutcome::Killed)
        ) {
            "forced-replacement-starting"
        } else {
            "replacement-starting"
        },
        context.active.started_at.elapsed(),
    );
    if matches!(
        context.completion.app_server_shutdown,
        Some(crate::ShutdownOutcome::Killed)
    ) {
        request_admission::send_progress(
            &context.active.response,
            crate::HostProgress::AppServerKilled,
        );
    }
    let _ = context
        .active
        .response
        .send(crate::OperatorFrame::Progress(
            crate::HostProgress::ReExecuting,
        ))
        .await;
    // Do not remove the operator socket until the writer has flushed the
    // ReExecuting frame. Queue admission alone is insufficient because exec
    // tears down the writer task with any queued bytes.
    let pre_exec_started_at = std::time::Instant::now();
    let _ = tokio::time::timeout(
        std::time::Duration::from_millis(100),
        context.active.reexecuting_ack,
    )
    .await;
    crate::record_debug_readiness_timing("reExecutingAcked", pre_exec_started_at);
    context.instance.remove_operator_socket_for_exec()?;
    crate::record_debug_readiness_timing("operatorSocketRemoved", pre_exec_started_at);
    context.instance.prepare_lock_for_exec()?;
    crate::record_debug_readiness_timing("lockPrepared", pre_exec_started_at);
    // Start by the path given in the request (for example a Homebrew symlink) so the
    // replaced Host keeps that stable path across future upgrades. About a tenth of a
    // second (the ReExecuting flush ack) remains between the check above and exec
    // because macOS provides no start by an open file descriptor.
    let first_error =
        exec_verified_host(&context.active.replacement_command, &verified_replacement);
    if let Some(last_good) = context.last_good_router_executable.clone()
        && let Ok(verified_fallback) = host_restart_executable::select_verified_router_executable(
            last_good,
            None,
            context.config.own_program_policy().clone(),
        )
        .await
    {
        tracing::warn!(
            reason = "replacement_exec_failed_trying_last_good",
            "Host replacement exec failed; retrying once with verified last-good executable"
        );
        let fallback_error =
            exec_verified_host(&context.active.replacement_command, &verified_fallback);
        context
            .instance
            .release_prepared_lock_after_exec_failure()?;
        return Err(HostError::Exec(fallback_error));
    }
    context
        .instance
        .release_prepared_lock_after_exec_failure()?;
    Err(HostError::Exec(first_error))
}

async fn restore_previous_host_after_rejected_replacement(
    context: &mut ActivationContext<'_>,
    rejection_reason: &'static str,
) {
    // Restore the two children independently: a failed app-server never stops a healthy
    // Router, and a missing/retrying Router never stops a healthy app-server.
    let router_command = context.child_launch_plans.router_command.clone();
    let last_good = context.last_good_router_executable.clone();
    let policy = context.config.own_program_policy().clone();

    let (router_attempt, app_server_result) = tokio::join!(
        async {
            match &router_command {
                None => startup_convergence::start_router(
                    context.config,
                    None,
                    context.host_clock.as_ref(),
                    #[cfg(test)]
                    None,
                )
                .await
                .map(|(condition, child)| (condition, child, None))
                .map_err(|error| (false, error.to_string())),
                Some(command) => {
                    match host_restart_executable::select_verified_router_executable(
                        command.executable().to_path_buf(),
                        last_good,
                        policy,
                    )
                    .await
                    {
                        Ok(verified) => startup_convergence::start_verified_router(
                            context.config,
                            command,
                            &verified,
                            context.host_clock.as_ref(),
                        )
                        .await
                        .map(|(condition, child)| {
                            (
                                condition,
                                child,
                                Some(verified.resolved_path().to_path_buf()),
                            )
                        })
                        .map_err(|error| (true, error.to_string())),
                        Err(reason) => Err((true, reason.to_owned())),
                    }
                }
            }
        },
        startup_convergence::start_app_server(
            context.config,
            context.child_launch_plans.app_server.clone(),
            context.host_clock.as_ref(),
        ),
    );

    let mut app_server_error = None;
    match app_server_result {
        Ok((restored_app_server, readiness)) => {
            *context.app_server = Some(restored_app_server);
            context.state.apply_readiness(readiness);
            if let Some(owner) = context.collaboration.as_mut()
                && let Err(error) = owner
                    .synchronize(context.instance, context.app_server.as_ref(), || {})
                    .await
            {
                app_server_error = Some(format!("collaboration restore failed: {error}"));
            }
        }
        Err(error) => {
            *context.app_server = None;
            context.state.app_server = AppServerCondition::Failed;
            context.state.remote_control = super::RemoteControlCondition::Unavailable;
            app_server_error = Some(format!("app-server restore failed: {error}"));
        }
    }

    match router_attempt {
        Ok((router_condition, restored_router, verified_path)) => {
            *context.router = restored_router;
            context.state.router = router_condition;
            if let Some(path) = verified_path {
                *context.last_good_router_executable = Some(path);
            }
            context.state.phase = HostPhase::Steady;
            context.state.last_lifecycle_outcome = Some(LifecycleOutcome {
                operation: context.active.operation,
                classification: LifecycleOutcomeClassification::Failed,
            });
            let message = match app_server_error {
                None => format!("{rejection_reason}; restored previous Host"),
                Some(app_error) => {
                    format!("{rejection_reason}; restored Router, but {app_error}")
                }
            };
            request_admission::send_terminal_response(
                context.active.response.clone(),
                context.active.request.clone(),
                TerminalClassification::Failed,
                context.state.snapshot(),
                message,
            );
        }
        Err((true, initial_reason)) => {
            // The first restore try failed (either no verified binary was ready yet or
            // the verified child did not start). Retry every second for up to 30 s on the
            // injected clock outside the Host's main loop so `host status` keeps answering.
            let Some(command) = router_command else {
                *context.router = None;
                context.state.router = RouterCondition::Unavailable;
                context.state.phase = HostPhase::Steady;
                request_admission::send_terminal_response(
                    context.active.response.clone(),
                    context.active.request.clone(),
                    TerminalClassification::Failed,
                    context.state.snapshot(),
                    format!("{rejection_reason}; router restore failed ({initial_reason})"),
                );
                return;
            };
            *context.router = None;
            context.state.router = RouterCondition::OwnedTransitioning;
            context.state.phase = HostPhase::Mutating {
                operation: context.active.operation,
                phase: "restoring-router".to_owned(),
            };
            let cancel = CancellationToken::new();
            let future = spawn_router_restore_retry(
                context.config.clone(),
                command,
                context.last_good_router_executable.clone(),
                Arc::clone(&context.host_clock),
                Arc::clone(&context.restore_clock),
                cancel.clone(),
                initial_reason,
            );
            *context.active_router_restore = Some(ActiveRouterRestore {
                future,
                cancel,
                response: context.active.response.clone(),
                request: context.active.request.clone(),
                operation: context.active.operation,
                rejection_reason,
                app_server_restore_error: app_server_error,
            });
        }
        Err((false, router_error)) => {
            *context.router = None;
            context.state.router = RouterCondition::Unavailable;
            context.state.phase = HostPhase::Steady;
            context.state.last_lifecycle_outcome = Some(LifecycleOutcome {
                operation: context.active.operation,
                classification: LifecycleOutcomeClassification::Failed,
            });
            let message = match app_server_error {
                None => format!(
                    "{rejection_reason}; router restore failed ({router_error}); run `codex-router host router restart`"
                ),
                Some(app_error) => format!(
                    "{rejection_reason}; router restore failed ({router_error}) and {app_error}; run `codex-router host router restart`"
                ),
            };
            request_admission::send_terminal_response(
                context.active.response.clone(),
                context.active.request.clone(),
                TerminalClassification::Failed,
                context.state.snapshot(),
                message,
            );
        }
    }
}

fn spawn_router_restore_retry(
    config: HostConfig,
    command: crate::ChildCommandSpec,
    last_good: Option<PathBuf>,
    host_clock: Arc<router_clock::SystemRuntimeClock>,
    restore_clock: Arc<dyn RuntimeClock>,
    cancel: CancellationToken,
    initial_reason: String,
) -> RouterRestoreFuture {
    Box::pin(async move {
        let deadline_at = restore_clock
            .monotonic_now()
            .after(ROUTER_RESTORE_RETRY_WINDOW);
        let mut last_reason = initial_reason;
        loop {
            let now = restore_clock.monotonic_now();
            if now >= deadline_at {
                return RouterRestoreOutcome::Failed {
                    reason: last_reason,
                };
            }
            let next_try_at = deadline_at.min(now.after(ROUTER_RESTORE_RETRY_INTERVAL));
            tokio::select! {
                () = cancel.cancelled() => return RouterRestoreOutcome::Cancelled { child: None },
                () = restore_clock.sleep_until(next_try_at) => {}
            }
            if cancel.is_cancelled() {
                return RouterRestoreOutcome::Cancelled { child: None };
            }
            match host_restart_executable::select_verified_router_executable(
                command.executable().to_path_buf(),
                last_good.clone(),
                config.own_program_policy().clone(),
            )
            .await
            {
                Ok(verified) => {
                    match startup_convergence::start_verified_router(
                        &config,
                        &command,
                        &verified,
                        host_clock.as_ref(),
                    )
                    .await
                    {
                        Ok((condition, child)) => {
                            if cancel.is_cancelled() {
                                return RouterRestoreOutcome::Cancelled { child };
                            }
                            return RouterRestoreOutcome::Ready {
                                condition,
                                child,
                                verified_executable: verified.resolved_path().to_path_buf(),
                            };
                        }
                        Err(error) => {
                            last_reason = error.to_string();
                        }
                    }
                }
                Err(reason) => {
                    last_reason = reason.to_owned();
                }
            }
        }
    })
}

pub(super) fn finish_router_restore(
    active: ActiveRouterRestore,
    outcome: RouterRestoreOutcome,
    state: &mut RuntimeState,
    router: &mut Option<RouterChild>,
    last_good_router_executable: &mut Option<PathBuf>,
) {
    match outcome {
        RouterRestoreOutcome::Ready {
            condition,
            child,
            verified_executable,
        } => {
            *router = child;
            state.router = condition;
            *last_good_router_executable = Some(verified_executable);
            state.phase = HostPhase::Steady;
            state.last_lifecycle_outcome = Some(LifecycleOutcome {
                operation: active.operation,
                classification: LifecycleOutcomeClassification::Failed,
            });
            let message = match active.app_server_restore_error {
                None => format!("{}; restored previous Host", active.rejection_reason),
                Some(app_error) => {
                    format!(
                        "{}; restored Router, but {app_error}",
                        active.rejection_reason
                    )
                }
            };
            request_admission::send_terminal_response(
                active.response,
                active.request,
                TerminalClassification::Failed,
                state.snapshot(),
                message,
            );
        }
        RouterRestoreOutcome::Failed { reason } => {
            *router = None;
            state.router = RouterCondition::Unavailable;
            state.phase = HostPhase::Steady;
            state.last_lifecycle_outcome = Some(LifecycleOutcome {
                operation: active.operation,
                classification: LifecycleOutcomeClassification::Failed,
            });
            tracing::warn!(
                reason = %reason,
                "Router child could not be restored within 30s; run `codex-router host router restart`"
            );
            let message = match active.app_server_restore_error {
                None => format!(
                    "{}; router restore failed ({reason}); run `codex-router host router restart` once a signed binary is in place",
                    active.rejection_reason
                ),
                Some(app_error) => format!(
                    "{}; router restore failed ({reason}) and {app_error}; run `codex-router host router restart` once a signed binary is in place",
                    active.rejection_reason
                ),
            };
            request_admission::send_terminal_response(
                active.response,
                active.request,
                TerminalClassification::Failed,
                state.snapshot(),
                message,
            );
        }
        RouterRestoreOutcome::Cancelled { child } => {
            *router = child;
            state.router = RouterCondition::Unavailable;
            state.phase = HostPhase::Steady;
        }
    }
}

const fn replacement_failure_message(
    operation: HostOperation,
    failure: crate::host_replacement_activation::HostReplacementFailure,
) -> &'static str {
    match (operation, failure) {
        (
            HostOperation::RestartHost,
            crate::host_replacement_activation::HostReplacementFailure::AppServerTeardown,
        ) => "host restart app-server teardown failed",
        (
            HostOperation::RestartHost,
            crate::host_replacement_activation::HostReplacementFailure::RouterTeardown,
        ) => "host restart router teardown failed",
        (
            HostOperation::UpdateCodex,
            crate::host_replacement_activation::HostReplacementFailure::AppServerTeardown,
        ) => "updated Codex but app-server teardown failed",
        (
            HostOperation::UpdateCodex,
            crate::host_replacement_activation::HostReplacementFailure::RouterTeardown,
        ) => "updated Codex but router teardown failed",
        _ => "host replacement teardown failed",
    }
}
