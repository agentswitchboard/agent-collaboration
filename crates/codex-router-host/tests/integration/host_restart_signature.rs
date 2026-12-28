//! Integration proof for verified `codex-router` launches across `RestartHost`
//! teardown recovery, bounded retry on Homebrew symlink gaps, independent child
//! restoration, and `host router restart`.

use std::net::SocketAddr;
#[cfg(target_os = "macos")]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
#[cfg(target_os = "macos")]
use std::sync::{Arc, Mutex};
#[cfg(target_os = "macos")]
use std::time::Duration;

use codex_router_core::router_compatibility::RouterCompatibility;
#[cfg(target_os = "macos")]
use codex_router_host::{
    AppServerCondition, AppServerLaunchPlan, ChildCommandSpec, ChildOutput, HostConfig,
    HostConfigInputs, HostCoordinationPaths, HostDeadlineInputs, HostDeadlines, HostOperation,
    HostPhase, HostRuntime, HostSnapshot, ManagedChildLaunchPlans, ManagedUpdateInputs,
    OperatorFrame, OperatorRequest, RouterCondition, TerminalClassification,
};
use codex_router_test_support::native_app_server::run_native_app_server_fixture;
#[cfg(target_os = "macos")]
use router_clock::ManualClock;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[cfg(target_os = "macos")]
use crate::host_replacement_cleanup::{finish_fixture_proof, terminate_logged_fixture_processes};
#[cfg(target_os = "macos")]
use crate::operator_client::send_operator_request;

#[cfg(target_os = "macos")]
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "macos")]
fn pinned_router_policy()
-> Result<switchboard_local_peer_auth::OwnProgramPolicy, Box<dyn std::error::Error>> {
    let pin = switchboard_local_peer_auth::PinnedTestProgram::current_process(
        switchboard_local_peer_auth::OwnProgram::Router,
    )
    .map_err(|_| std::io::Error::other("signed test binary identity unavailable"))?;
    Ok(switchboard_local_peer_auth::OwnProgramPolicy::pinned_test(
        vec![pin],
    ))
}

#[cfg(target_os = "macos")]
fn check(condition: bool, message: &str) -> Result<(), Box<dyn std::error::Error>> {
    if condition {
        Ok(())
    } else {
        Err(std::io::Error::other(message).into())
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, Default)]
struct RecordingTelemetryStandIn {
    flushes: Arc<AtomicUsize>,
    shut_down: Arc<AtomicBool>,
    lines: Arc<Mutex<Vec<String>>>,
}

#[cfg(target_os = "macos")]
impl RecordingTelemetryStandIn {
    fn flushes(&self) -> usize {
        self.flushes.load(Ordering::Acquire)
    }

    fn is_shut_down(&self) -> bool {
        self.shut_down.load(Ordering::Acquire)
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().map_or_else(|_| Vec::new(), |g| g.clone())
    }

    fn layer(&self) -> StandInLogLayer {
        StandInLogLayer {
            shut_down: Arc::clone(&self.shut_down),
            lines: Arc::clone(&self.lines),
        }
    }
}

#[cfg(target_os = "macos")]
impl codex_router_host::PreExecTelemetry for RecordingTelemetryStandIn {
    fn flush(&self) {
        self.flushes.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(target_os = "macos")]
struct StandInLogLayer {
    shut_down: Arc<AtomicBool>,
    lines: Arc<Mutex<Vec<String>>>,
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct MessageVisitor(String);

#[cfg(target_os = "macos")]
impl tracing::field::Visit for MessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.0 = value.to_owned();
        }
    }
}

#[cfg(target_os = "macos")]
impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for StandInLogLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if self.shut_down.load(Ordering::Acquire) {
            return;
        }
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        if !visitor.0.is_empty()
            && let Ok(mut lines) = self.lines.lock()
        {
            lines.push(visitor.0);
        }
    }
}

#[cfg(target_os = "macos")]
struct RestartFixture {
    dir: TestDirectory,
    router_log: PathBuf,
    app_server_log: PathBuf,
    release_gate: PathBuf,
    fail_app_server_gate: PathBuf,
    fail_once_router_gate: PathBuf,
    good_router: PathBuf,
    backup_router: PathBuf,
    restart_link: PathBuf,
    coordination_paths: HostCoordinationPaths,
    acp_socket: PathBuf,
    runtime:
        tokio::task::JoinHandle<Result<codex_router_host::HostExit, codex_router_host::HostError>>,
}

#[cfg(target_os = "macos")]
impl RestartFixture {
    async fn start(
        name: &str,
        clock: Option<Arc<ManualClock>>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_with_telemetry(name, clock, None).await
    }

    async fn start_with_telemetry(
        name: &str,
        clock: Option<Arc<ManualClock>>,
        telemetry: Option<Arc<RecordingTelemetryStandIn>>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let dir = TestDirectory::new(name)?;
        let router_probe =
            tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let router_address = router_probe.local_addr()?;
        drop(router_probe);

        let router_log = dir.path().join("router.log");
        let app_server_log = dir.path().join("app-server.log");
        let release_gate = dir.path().join("release-router-stop");
        let fail_app_server_gate = dir.path().join("fail-app-server");
        let fail_once_router_gate = dir.path().join("fail-once-router");
        std::fs::write(&router_log, b"")?;
        std::fs::write(&app_server_log, b"")?;

        let current_executable = std::env::current_exe()?;
        let good_router = dir.path().join("good-router");
        let backup_router = dir.path().join("backup-router");
        std::fs::hard_link(&current_executable, &good_router)?;
        std::fs::hard_link(&current_executable, &backup_router)?;

        let restart_link = dir.path().join("codex-router-link");
        symlink(&good_router, &restart_link)?;

        let app_server_socket = dir.path().join("app.sock");
        let identity = codex_native_integration::executable_identity(&current_executable).await?;
        let app_server = AppServerLaunchPlan::new(
            ChildCommandSpec::new(current_executable)
                .with_arguments([
                    "--exact",
                    &crate::child_test_selector(
                        module_path!(),
                        "restart_swap_app_server_entrypoint",
                    ),
                    "--nocapture",
                ])
                .with_environment("CODEX_HOST_SWAP_APP_SOCKET", &app_server_socket)
                .with_environment("CODEX_HOST_SWAP_APP_LOG", &app_server_log)
                .with_environment("CODEX_HOST_SWAP_APP_FAIL_GATE", &fail_app_server_gate)
                .with_output(ChildOutput::Null),
            identity,
            "1.2.3".to_owned(),
        );
        // The Router child launches by the EXACT SAME symlink as RestartHost.
        let router_command = ChildCommandSpec::new(restart_link.clone())
            .with_arguments([
                "--exact",
                &crate::child_test_selector(module_path!(), "restart_swap_router_entrypoint"),
                "--nocapture",
            ])
            .with_environment("CODEX_HOST_SWAP_ROUTER_ADDRESS", router_address.to_string())
            .with_environment("CODEX_HOST_SWAP_ROUTER_LOG", &router_log)
            .with_environment("CODEX_HOST_SWAP_ROUTER_RELEASE", &release_gate)
            .with_environment("CODEX_HOST_SWAP_ROUTER_FAIL_ONCE", &fail_once_router_gate)
            .with_output(ChildOutput::Null);
        let coordination_paths = HostCoordinationPaths::new(
            dir.path().join("operator.sock"),
            dir.path().join("instance.lock"),
        );
        let collaboration_dir = dir.path().join("c");
        let codex_home = dir.path().join("h");
        std::fs::create_dir_all(&collaboration_dir)?;
        std::fs::create_dir_all(&codex_home)?;
        std::fs::set_permissions(&collaboration_dir, std::fs::Permissions::from_mode(0o700))?;
        let acp_socket = collaboration_dir.join("codex-acp.sock");

        let mut updates = ManagedUpdateInputs::production().with_replacement_command(
            ChildCommandSpec::new(PathBuf::from("/configured/old/codex-router")),
        );
        if let Some(clock) = clock {
            updates = updates.with_clock(clock);
        }
        let telemetry_subscriber = telemetry.as_ref().map(|stand_in| {
            use tracing_subscriber::layer::SubscriberExt as _;
            let sub: Arc<dyn tracing::Subscriber + Send + Sync> =
                Arc::new(tracing_subscriber::registry().with(stand_in.layer()));
            sub
        });
        if let Some(stand_in) = telemetry {
            updates = updates.with_pre_exec_telemetry(stand_in);
        }
        let host_future = HostRuntime::run(
            HostConfig::new(HostConfigInputs {
                coordination_paths: coordination_paths.clone(),
                router_endpoint: router_address,
                mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                app_server_socket,
                managed_executable: dir.path().join("unused-managed-codex"),
                deadlines: fixture_host_deadlines()?,
            })
            .with_collaboration_directory(collaboration_dir, codex_home)
            .with_own_program_policy(pinned_router_policy()?),
            ManagedChildLaunchPlans::new(Some(router_command), app_server),
            updates,
        );
        let runtime = match telemetry_subscriber {
            Some(subscriber) => {
                use tracing::instrument::WithSubscriber as _;
                tokio::spawn(host_future.with_subscriber(subscriber))
            }
            None => tokio::spawn(host_future),
        };

        let startup = match send_operator_request(
            coordination_paths.operator_socket(),
            OperatorRequest::AwaitHostStart,
            Duration::from_secs(20),
        )
        .await
        {
            Ok(frames) => frames,
            Err(error) => {
                let host_detail = if runtime.is_finished() {
                    format!(" (HostRuntime exited: {:?})", runtime.await)
                } else {
                    runtime.abort();
                    let _ = runtime.await;
                    String::new()
                };
                let _ = terminate_logged_fixture_processes(&[
                    router_log.as_path(),
                    app_server_log.as_path(),
                ]);
                return Err(std::io::Error::other(format!("{error}{host_detail}")).into());
            }
        };
        let startup_snapshot = terminal_snapshot(&startup)?;
        check(
            startup_snapshot.router() == RouterCondition::OwnedReachable
                && startup_snapshot.phase() == &HostPhase::Steady
                && matches!(
                    startup_snapshot.app_server(),
                    AppServerCondition::NativeReady { .. }
                ),
            &format!(
                "fixture Host must start with Router and native app-server ready, got: {startup:?}"
            ),
        )?;
        let initial_pids = wait_for_pids(&router_log, 1).await?;
        check(initial_pids.len() == 1, "expected one initial router PID")?;
        verify_acp_initialize(&acp_socket).await?;

        Ok(Self {
            dir,
            router_log,
            app_server_log,
            release_gate,
            fail_app_server_gate,
            fail_once_router_gate,
            good_router,
            backup_router,
            restart_link,
            coordination_paths,
            acp_socket,
            runtime,
        })
    }

    fn spawn_restart_host(
        &self,
    ) -> tokio::task::JoinHandle<Result<Vec<OperatorFrame>, std::io::Error>> {
        let sock = self.coordination_paths.operator_socket().to_owned();
        let target = self.restart_link.clone();
        tokio::spawn(async move {
            send_operator_request(
                &sock,
                OperatorRequest::RestartHost { executable: target },
                Duration::from_secs(20),
            )
            .await
            .map_err(|error| std::io::Error::other(error.to_string()))
        })
    }

    async fn finish(
        self,
        proof_result: Result<(), Box<dyn std::error::Error>>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let runtime_result = if self.runtime.is_finished() {
            Some(self.runtime.await)
        } else {
            self.runtime.abort();
            let _ = self.runtime.await;
            None
        };
        let proof_result = match (proof_result, runtime_result) {
            (Err(error), Some(Ok(Err(host_error)))) => Err(std::io::Error::other(format!(
                "{error} (HostRuntime exited with: {host_error})"
            ))
            .into()),
            (result, _) => result,
        };
        let cleanup = terminate_logged_fixture_processes(&[
            self.router_log.as_path(),
            self.app_server_log.as_path(),
        ]);
        let _keep_dir = self.dir;
        finish_fixture_proof(proof_result, [cleanup])
    }
}

/// (a) Symlink removed at second check while the last-good file still exists:
/// Host stays alive and restores Router from the verified last-good file, plus
/// app-server and collaboration runtime.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn restart_host_restores_from_last_good_file_when_link_removed_during_teardown()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = RestartFixture::start("a", None).await?;
    let proof_result: Result<(), Box<dyn std::error::Error>> = async {
        let restart_task = fixture.spawn_restart_host();
        wait_for_marker(&fixture.router_log, "sigterm").await?;
        std::fs::remove_file(&fixture.restart_link)?;
        std::fs::write(&fixture.release_gate, b"go\n")?;

        let frames = tokio::time::timeout(Duration::from_secs(20), restart_task).await???;
        check(
            !saw_reexecuting(&frames),
            "missing link at second check must never emit ReExecuting",
        )?;
        check(
            terminal_classification(&frames)? == TerminalClassification::Failed,
            "missing link at second check must report Failed after restoring previous Host",
        )?;
        check(
            terminal_snapshot(&frames)?.router() == RouterCondition::OwnedReachable,
            "Router must be restored from last-good file",
        )?;
        let router_pids = wait_for_pids(&fixture.router_log, 2).await?;
        check(
            router_pids.len() >= 2 && router_pids[0] != router_pids[1],
            "Router child must restart from verified last-good file",
        )?;
        let status = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::Status,
            Duration::from_secs(10),
        )
        .await?;
        let status_snapshot = terminal_snapshot(&status)?;
        check(
            status_snapshot.router() == RouterCondition::OwnedReachable
                && status_snapshot.phase() == &HostPhase::Steady
                && matches!(
                    status_snapshot.app_server(),
                    AppServerCondition::NativeReady { .. }
                ),
            &format!(
                "restored Host must have Router OwnedReachable and Steady phase, got: {status:?}"
            ),
        )?;
        verify_acp_initialize(&fixture.acp_socket).await?;
        Ok(())
    }
    .await;
    fixture.finish(proof_result).await
}

/// (b) Symlink swapped to a script during teardown while Router child uses that same link:
/// script never runs (verified by marker file), and previous Host restores Router from the
/// verified last-good file along with app-server and collaboration runtime.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn restart_host_restores_previous_host_when_file_exchanged_during_teardown()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = RestartFixture::start("b", None).await?;
    let proof_result: Result<(), Box<dyn std::error::Error>> = async {
        let restart_task = fixture.spawn_restart_host();
        wait_for_marker(&fixture.router_log, "sigterm").await?;

        let script_mark = fixture.dir.path().join("rogue-ran.mark");
        let rogue_script = fixture.dir.path().join("rogue-script");
        std::fs::write(
            &rogue_script,
            format!(
                "#!/bin/sh\necho RAN > \"{}\"\nexit 0\n",
                script_mark.display()
            ),
        )?;
        std::fs::set_permissions(&rogue_script, std::fs::Permissions::from_mode(0o700))?;
        let replacement_link = fixture.dir.path().join("codex-router-link.new");
        symlink(&rogue_script, &replacement_link)?;
        std::fs::rename(&replacement_link, &fixture.restart_link)?;
        std::fs::write(&fixture.release_gate, b"go\n")?;

        let frames = tokio::time::timeout(Duration::from_secs(20), restart_task).await???;
        check(
            !saw_reexecuting(&frames),
            &format!("second check failure must never emit ReExecuting: {frames:?}"),
        )?;
        check(
            terminal_classification(&frames)? == TerminalClassification::Failed,
            &format!(
                "second check failure must report Failed after restoring previous Host: {frames:?}"
            ),
        )?;
        check(
            !script_mark.exists(),
            "swapped script must NEVER be executed as replacement Host or Router child",
        )?;

        let router_pids = wait_for_pids(&fixture.router_log, 2).await?;
        check(
            router_pids.len() >= 2 && router_pids[0] != router_pids[1],
            "previous Host must restart its router child from verified last-good file",
        )?;
        let app_pids = wait_for_pids(&fixture.app_server_log, 2).await?;
        check(
            app_pids.len() >= 2 && app_pids[0] != app_pids[1],
            "previous Host must restart its app-server child",
        )?;
        let status = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::Status,
            Duration::from_secs(20),
        )
        .await?;
        let status_snapshot = terminal_snapshot(&status)?;
        check(
            status_snapshot.router() == RouterCondition::OwnedReachable
                && status_snapshot.phase() == &HostPhase::Steady
                && matches!(
                    status_snapshot.app_server(),
                    AppServerCondition::NativeReady { .. }
                ),
            &format!(
                "restored Host must have Router OwnedReachable and Steady phase, got: {status:?}"
            ),
        )?;
        verify_acp_initialize(&fixture.acp_socket).await?;
        check(
            !script_mark.exists(),
            "swapped script must remain unexecuted after restore",
        )?;
        Ok(())
    }
    .await;
    fixture.finish(proof_result).await
}

/// (c) Both symlink and last-good file are gone at second check; symlink returns after
/// a few seconds on the injected clock and Router comes back automatically.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn restart_host_retries_router_restore_on_clock_until_link_returns()
-> Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse()?));
    let fixture = RestartFixture::start("c", Some(Arc::clone(&clock))).await?;
    let proof_result: Result<(), Box<dyn std::error::Error>> = async {
        let restart_task = fixture.spawn_restart_host();
        wait_for_marker(&fixture.router_log, "sigterm").await?;
        std::fs::remove_file(&fixture.restart_link)?;
        std::fs::remove_file(&fixture.good_router)?;
        std::fs::write(&fixture.release_gate, b"go\n")?;

        // Wait until the restore retry loop is parked on the injected clock.
        wait_for_clock_wait(&clock).await?;
        for _ in 0..2 {
            clock.advance(Duration::from_secs(1))?;
            wait_for_clock_wait(&clock).await?;
        }
        // Restore the symlink to a signed binary and advance one more second.
        symlink(&fixture.backup_router, &fixture.restart_link)?;
        clock.advance(Duration::from_secs(1))?;

        let frames = tokio::time::timeout(Duration::from_secs(20), restart_task).await???;
        check(
            !saw_reexecuting(&frames),
            "rejected restart must never emit ReExecuting",
        )?;
        check(
            terminal_classification(&frames)? == TerminalClassification::Failed,
            "rejected restart must report Failed with restored Router",
        )?;
        check(
            terminal_snapshot(&frames)?.router() == RouterCondition::OwnedReachable,
            "Router must come back once the symlink returns within 30s",
        )?;
        let status = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::Status,
            Duration::from_secs(10),
        )
        .await?;
        let status_snapshot = terminal_snapshot(&status)?;
        check(
            status_snapshot.router() == RouterCondition::OwnedReachable
                && status_snapshot.phase() == &HostPhase::Steady,
            &format!(
                "Host must be Steady with Router OwnedReachable after delayed restore, got: {status:?}"
            ),
        )?;
        Ok(())
    }
    .await;
    fixture.finish(proof_result).await
}

/// (d) Both symlink and last-good file stay gone for the full 30s window: Host answers
/// `status` during the retry window, ends honestly telling the operator to run
/// `codex-router host router restart`, and a later `host router restart` brings Router back.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn restart_host_answers_status_during_30s_gap_and_recovers_via_router_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse()?));
    let fixture = RestartFixture::start("d", Some(Arc::clone(&clock))).await?;
    let proof_result: Result<(), Box<dyn std::error::Error>> = async {
        let restart_task = fixture.spawn_restart_host();
        wait_for_marker(&fixture.router_log, "sigterm").await?;
        std::fs::remove_file(&fixture.restart_link)?;
        std::fs::remove_file(&fixture.good_router)?;
        std::fs::write(&fixture.release_gate, b"go\n")?;

        wait_for_clock_wait(&clock).await?;
        // While retrying on the clock, Host must answer `status` immediately.
        let during_status = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::Status,
            Duration::from_secs(5),
        )
        .await?;
        let during_snapshot = terminal_snapshot(&during_status)?;
        check(
            during_snapshot.router() == RouterCondition::Unavailable
                && matches!(
                    during_snapshot.phase(),
                    HostPhase::Mutating {
                        operation: HostOperation::RestartHost,
                        phase,
                    } if phase == "restoring-router"
                ),
            &format!(
                "Host must answer Status honestly during retry, got: {during_status:?}"
            ),
        )?;

        // Advance through all 30 one-second ticks on the injected clock.
        for step in 0..30 {
            clock.advance(Duration::from_secs(1))?;
            if step < 29 {
                wait_for_clock_wait(&clock).await?;
            }
        }

        let frames = tokio::time::timeout(Duration::from_secs(20), restart_task).await???;
        check(
            terminal_classification(&frames)? == TerminalClassification::Failed,
            "exhausted 30s restore must report Failed",
        )?;
        check(
            terminal_snapshot(&frames)?.router() == RouterCondition::Unavailable,
            "exhausted 30s restore must report Router Unavailable",
        )?;
        check(
            terminal_message(&frames)?.contains("codex-router host router restart"),
            &format!(
                "exhausted restore message must instruct `codex-router host router restart`, got: {}",
                terminal_message(&frames)?
            ),
        )?;

        let after_status = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::Status,
            Duration::from_secs(5),
        )
        .await?;
        check(
            terminal_snapshot(&after_status)?.router() == RouterCondition::Unavailable,
            "Status after exhausted retry must report Router Unavailable",
        )?;

        // Restore the symlink to a signed binary and bring Router back with `host router restart`.
        symlink(&fixture.backup_router, &fixture.restart_link)?;
        let router_restart = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::RestartRouter,
            Duration::from_secs(10),
        )
        .await?;
        check(
            terminal_classification(&router_restart)? == TerminalClassification::Succeeded,
            &format!("later RestartRouter must succeed, got: {router_restart:?}"),
        )?;
        check(
            terminal_snapshot(&router_restart)?.router() == RouterCondition::OwnedReachable,
            "later RestartRouter must leave Router OwnedReachable",
        )?;
        let final_status = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::Status,
            Duration::from_secs(5),
        )
        .await?;
        let final_snapshot = terminal_snapshot(&final_status)?;
        check(
            final_snapshot.router() == RouterCondition::OwnedReachable
                && final_snapshot.phase() == &HostPhase::Steady,
            &format!(
                "Host must be Steady with Router OwnedReachable after RestartRouter, got: {final_status:?}"
            ),
        )?;
        Ok(())
    }
    .await;
    fixture.finish(proof_result).await
}

/// (e) On the way back, app-server fails to restart while Router succeeds:
/// the two children are independent, so Router stays up and healthy and each
/// child's state is reported honestly.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn restart_host_keeps_restored_router_when_app_server_fails_to_come_back()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = RestartFixture::start("e", None).await?;
    let proof_result: Result<(), Box<dyn std::error::Error>> = async {
        let restart_task = fixture.spawn_restart_host();
        wait_for_marker(&fixture.router_log, "sigterm").await?;
        std::fs::write(&fixture.fail_app_server_gate, b"fail\n")?;
        std::fs::remove_file(&fixture.restart_link)?;
        std::fs::write(&fixture.release_gate, b"go\n")?;

        let frames = tokio::time::timeout(Duration::from_secs(20), restart_task).await???;
        check(
            terminal_classification(&frames)? == TerminalClassification::Failed,
            "rejected restart with failed app-server must report Failed",
        )?;
        let snapshot = terminal_snapshot(&frames)?;
        check(
            snapshot.router() == RouterCondition::OwnedReachable,
            &format!("Router must stay OwnedReachable when app-server fails: {snapshot:?}"),
        )?;
        check(
            snapshot.app_server() == &AppServerCondition::Failed,
            &format!("app-server state must be reported honestly as Failed: {snapshot:?}"),
        )?;

        let status = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::Status,
            Duration::from_secs(10),
        )
        .await?;
        let status_snapshot = terminal_snapshot(&status)?;
        check(
            status_snapshot.router() == RouterCondition::OwnedReachable,
            "Router must remain OwnedReachable on subsequent Status",
        )?;
        check(
            matches!(
                status_snapshot.app_server(),
                AppServerCondition::Absent | AppServerCondition::Failed
            ),
            &format!(
                "app-server must remain Absent/Failed on subsequent Status, got: {status_snapshot:?}"
            ),
        )?;
        Ok(())
    }
    .await;
    fixture.finish(proof_result).await
}

/// (f) `host router restart` when the symlink points to a foreign script (and no
/// verified last-good file remains): refuses before stopping the running Router child,
/// never runs the script, and leaves the old Router child running.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn host_router_restart_with_foreign_file_keeps_old_router_running()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = RestartFixture::start("f", None).await?;
    let proof_result: Result<(), Box<dyn std::error::Error>> = async {
        let initial_pids = wait_for_pids(&fixture.router_log, 1).await?;
        let script_mark = fixture.dir.path().join("router-restart-rogue.mark");
        let rogue_script = fixture.dir.path().join("rogue-router-script");
        std::fs::write(
            &rogue_script,
            format!(
                "#!/bin/sh\necho RAN > \"{}\"\nexit 0\n",
                script_mark.display()
            ),
        )?;
        std::fs::set_permissions(&rogue_script, std::fs::Permissions::from_mode(0o700))?;
        let replacement_link = fixture.dir.path().join("codex-router-link.new");
        symlink(&rogue_script, &replacement_link)?;
        std::fs::rename(&replacement_link, &fixture.restart_link)?;
        std::fs::remove_file(&fixture.good_router)?;

        let frames = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::RestartRouter,
            Duration::from_secs(10),
        )
        .await?;
        check(
            terminal_classification(&frames)? == TerminalClassification::Failed,
            &format!("RestartRouter with foreign file must fail: {frames:?}"),
        )?;
        check(
            !script_mark.exists(),
            "foreign script must never be executed by RestartRouter",
        )?;
        let log_after = std::fs::read_to_string(&fixture.router_log)?;
        check(
            !log_after.lines().any(|line| line == "sigterm"),
            "old Router child must never be stopped when RestartRouter is refused",
        )?;
        let pids_after = wait_for_pids(&fixture.router_log, 1).await?;
        check(
            pids_after == initial_pids,
            "old Router child PID must remain unchanged",
        )?;

        let status = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::Status,
            Duration::from_secs(10),
        )
        .await?;
        let status_snapshot = terminal_snapshot(&status)?;
        check(
            status_snapshot.router() == RouterCondition::OwnedReachable
                && status_snapshot.phase() == &HostPhase::Steady,
            &format!("Host must remain Steady with old Router child running, got: {status:?}"),
        )?;
        Ok(())
    }
    .await;
    fixture.finish(proof_result).await
}

/// (g) After a refused second check, pre-exec telemetry was flushed (not shut down)
/// and log lines written afterwards still reach the telemetry sink.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn restart_host_refused_second_check_flushes_telemetry_without_shutting_down_logging()
-> Result<(), Box<dyn std::error::Error>> {
    use tracing_subscriber::layer::SubscriberExt as _;
    let telemetry = Arc::new(RecordingTelemetryStandIn::default());
    let fixture =
        RestartFixture::start_with_telemetry("g", None, Some(Arc::clone(&telemetry))).await?;
    let proof_result: Result<(), Box<dyn std::error::Error>> = async {
        let restart_task = fixture.spawn_restart_host();
        wait_for_marker(&fixture.router_log, "sigterm").await?;
        std::fs::remove_file(&fixture.restart_link)?;
        std::fs::write(&fixture.release_gate, b"go\n")?;

        let frames = tokio::time::timeout(Duration::from_secs(20), restart_task).await???;
        check(
            !saw_reexecuting(&frames),
            "refused second check must not emit ReExecuting",
        )?;
        check(
            terminal_classification(&frames)? == TerminalClassification::Failed,
            "refused second check must report Failed after restoring previous Host",
        )?;
        check(
            telemetry.flushes() == 1,
            &format!("expected telemetry stand-in to be flushed once, got {}", telemetry.flushes()),
        )?;
        check(
            !telemetry.is_shut_down(),
            "telemetry stand-in must remain open after flush",
        )?;
        check(
            telemetry.lines().iter().any(|line| {
                line.contains(
                    "Host replacement executable failed verification after teardown; restoring previous Host",
                )
            }),
            &format!(
                "expected post-flush refusal warning to arrive at telemetry stand-in, got: {:?}",
                telemetry.lines()
            ),
        )?;
        let post_refusal_subscriber = tracing_subscriber::registry().with(telemetry.layer());
        tracing::subscriber::with_default(post_refusal_subscriber, || {
            tracing::warn!(target: "codex_router_host", "post-refusal-log-still-arrives");
        });
        check(
            telemetry
                .lines()
                .iter()
                .any(|line| line == "post-refusal-log-still-arrives"),
            &format!(
                "expected log line emitted after refusal to arrive at telemetry stand-in, got: {:?}",
                telemetry.lines()
            ),
        )?;
        Ok(())
    }
    .await;
    fixture.finish(proof_result).await
}

/// (h) When a verified file is present at restore time but the Router child fails to
/// start on the first try, the Host enters the same 30 s retry loop as later tries.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn restart_host_retries_router_restore_when_first_start_of_verified_file_fails()
-> Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse()?));
    let fixture = RestartFixture::start("h", Some(Arc::clone(&clock))).await?;
    let proof_result: Result<(), Box<dyn std::error::Error>> = async {
        let restart_task = fixture.spawn_restart_host();
        wait_for_marker(&fixture.router_log, "sigterm").await?;
        std::fs::remove_file(&fixture.restart_link)?;
        std::fs::write(&fixture.fail_once_router_gate, b"fail-once\n")?;
        std::fs::write(&fixture.release_gate, b"go\n")?;

        wait_for_marker(&fixture.router_log, "fail-once").await?;
        wait_for_clock_wait(&clock).await?;
        let mid_status = send_operator_request(
            fixture.coordination_paths.operator_socket(),
            OperatorRequest::Status,
            Duration::from_secs(5),
        )
        .await?;
        let mid_snapshot = terminal_snapshot(&mid_status)?;
        check(
            matches!(
                mid_snapshot.phase(),
                HostPhase::Mutating { phase, .. } if phase == "restoring-router"
            ),
            &format!(
                "first verified-start failure must enter restoring-router retry loop, got: {mid_snapshot:?}"
            ),
        )?;

        clock.advance(Duration::from_secs(1))?;
        let frames = tokio::time::timeout(Duration::from_secs(20), restart_task).await???;
        check(
            terminal_classification(&frames)? == TerminalClassification::Failed,
            "refused RestartHost must still report Failed after Router recovers",
        )?;
        check(
            terminal_snapshot(&frames)?.router() == RouterCondition::OwnedReachable
                && terminal_snapshot(&frames)?.phase() == &HostPhase::Steady,
            &format!(
                "second restore try must return Router to OwnedReachable and Steady, got: {frames:?}"
            ),
        )?;
        let router_pids = wait_for_pids(&fixture.router_log, 2).await?;
        check(
            router_pids.len() >= 2 && router_pids[0] != router_pids[1],
            "recovered Router child must have a fresh PID after retry",
        )?;
        verify_acp_initialize(&fixture.acp_socket).await?;
        Ok(())
    }
    .await;
    fixture.finish(proof_result).await
}

#[tokio::test]
async fn restart_swap_router_entrypoint() -> Result<(), Box<dyn std::error::Error>> {
    let Some(address) = std::env::var_os("CODEX_HOST_SWAP_ROUTER_ADDRESS") else {
        return Ok(());
    };
    let log = required_path("CODEX_HOST_SWAP_ROUTER_LOG")?;
    if let Some(fail_once) = std::env::var_os("CODEX_HOST_SWAP_ROUTER_FAIL_ONCE")
        && std::fs::remove_file(&fail_once).is_ok()
    {
        append_log(&log, "fail-once\n")?;
        return Err(std::io::Error::other("injected first router restore failure").into());
    }
    let release_gate = required_path("CODEX_HOST_SWAP_ROUTER_RELEASE")?;
    let address: SocketAddr = address.to_string_lossy().parse()?;
    let listener = tokio::net::TcpListener::bind(address).await?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    append_log(&log, &format!("{}\n", std::process::id()))?;
    loop {
        tokio::select! {
            _ = terminate.recv() => {
                append_log(&log, "sigterm\n")?;
                while !release_gate.exists() {
                    tokio::task::yield_now().await;
                }
                return Ok(());
            }
            accepted = listener.accept() => {
                let (mut stream, _peer) = accepted?;
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).await?;
                let body = serde_json::to_vec(&RouterCompatibility::current(false))?;
                let headers = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len(),
                );
                stream.write_all(headers.as_bytes()).await?;
                stream.write_all(&body).await?;
                stream.shutdown().await?;
            }
        }
    }
}

#[tokio::test]
async fn restart_swap_app_server_entrypoint() -> Result<(), Box<dyn std::error::Error>> {
    let Some(socket) = std::env::var_os("CODEX_HOST_SWAP_APP_SOCKET") else {
        return Ok(());
    };
    if let Some(fail_gate) = std::env::var_os("CODEX_HOST_SWAP_APP_FAIL_GATE")
        && Path::new(&fail_gate).exists()
    {
        return Err(std::io::Error::other("injected app-server restart failure").into());
    }
    let log = required_path("CODEX_HOST_SWAP_APP_LOG")?;
    run_native_app_server_fixture(Path::new(&socket), "1.2.3", Some(&log)).await
}

#[cfg(target_os = "macos")]
async fn wait_for_clock_wait(clock: &ManualClock) -> Result<(), Box<dyn std::error::Error>> {
    use router_clock::RuntimeClock as _;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let now = clock.monotonic_now();
            if clock.active_waits().iter().any(|wait| wait.deadline > now) {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await?;
    Ok(())
}

#[cfg(target_os = "macos")]
async fn verify_acp_initialize(socket: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use tokio::io::AsyncBufReadExt as _;

    let stream = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match tokio::net::UnixStream::connect(socket).await {
                Ok(stream) => return stream,
                Err(_) => tokio::task::yield_now().await,
            }
        }
    })
    .await?;
    let (reader, mut writer) = stream.into_split();
    let mut lines = tokio::io::BufReader::new(reader).lines();
    writer
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":1,\"clientCapabilities\":{}}}\n",
        )
        .await?;
    let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await??
        .ok_or("codex-acp.sock closed before initialize response")?;
    let response: serde_json::Value = serde_json::from_str(&line)?;
    check(
        response
            .pointer("/result/protocolVersion")
            .and_then(serde_json::Value::as_u64)
            == Some(1),
        &format!("expected ACP protocolVersion 1 after restore, got: {response}"),
    )
}

#[cfg(target_os = "macos")]
fn fixture_host_deadlines() -> Result<HostDeadlines, Box<dyn std::error::Error>> {
    Ok(HostDeadlines::new(HostDeadlineInputs {
        router_start: Duration::from_secs(5),
        app_server_start: Duration::from_secs(5),
        remote_control: Duration::from_secs(2),
        endpoint_inspection: Duration::from_millis(500),
        operator_request: Duration::from_secs(15),
    })?)
}

#[cfg(target_os = "macos")]
fn saw_reexecuting(frames: &[OperatorFrame]) -> bool {
    frames.iter().any(|frame| {
        matches!(
            frame,
            OperatorFrame::Progress(codex_router_host::HostProgress::ReExecuting)
        )
    })
}

#[cfg(target_os = "macos")]
fn terminal_classification(
    frames: &[OperatorFrame],
) -> Result<TerminalClassification, Box<dyn std::error::Error>> {
    frames
        .iter()
        .find_map(|frame| match frame {
            OperatorFrame::Terminal(response) => Some(response.classification()),
            OperatorFrame::Progress(_) => None,
        })
        .ok_or_else(|| std::io::Error::other("operator terminal response is missing").into())
}

#[cfg(target_os = "macos")]
fn terminal_snapshot(
    frames: &[OperatorFrame],
) -> Result<&HostSnapshot, Box<dyn std::error::Error>> {
    frames
        .iter()
        .find_map(|frame| match frame {
            OperatorFrame::Terminal(response) => Some(response.snapshot()),
            OperatorFrame::Progress(_) => None,
        })
        .ok_or_else(|| std::io::Error::other("operator terminal snapshot is missing").into())
}

#[cfg(target_os = "macos")]
fn terminal_message(frames: &[OperatorFrame]) -> Result<&str, Box<dyn std::error::Error>> {
    frames
        .iter()
        .find_map(|frame| match frame {
            OperatorFrame::Terminal(response) => Some(response.message()),
            OperatorFrame::Progress(_) => None,
        })
        .ok_or_else(|| std::io::Error::other("operator terminal message is missing").into())
}

#[cfg(target_os = "macos")]
async fn wait_for_pids(
    log: &Path,
    min_count: usize,
) -> Result<Vec<u32>, Box<dyn std::error::Error>> {
    Ok(tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let pids: Vec<u32> = std::fs::read_to_string(log)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| line.parse::<u32>().ok())
                .collect();
            if pids.len() >= min_count {
                return pids;
            }
            tokio::task::yield_now().await;
        }
    })
    .await?)
}

#[cfg(target_os = "macos")]
async fn wait_for_marker(log: &Path, marker: &str) -> Result<(), Box<dyn std::error::Error>> {
    Ok(tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if std::fs::read_to_string(log)
                .unwrap_or_default()
                .lines()
                .any(|line| line == marker)
            {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await?)
}

fn append_log(log: &Path, value: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().append(true).open(log)?;
    file.write_all(value.as_bytes())
}

fn required_path(name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(PathBuf::from(std::env::var_os(name).ok_or_else(|| {
        std::io::Error::other(format!("{name} is missing"))
    })?))
}

#[cfg(target_os = "macos")]
struct TestDirectory {
    path: PathBuf,
}

#[cfg(target_os = "macos")]
impl TestDirectory {
    fn new(name: &str) -> std::io::Result<Self> {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        // The collaboration sockets add a directory component. macOS's per-user
        // temporary root can otherwise exhaust sockaddr_un.sun_path.
        let path =
            PathBuf::from("/tmp").join(format!("crhs-{name}-{}-{counter}", std::process::id()));
        std::fs::create_dir_all(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(target_os = "macos")]
impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
