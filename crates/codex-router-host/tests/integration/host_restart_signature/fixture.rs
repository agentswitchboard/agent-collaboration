//! Fixture, telemetry stand-in, and helpers for `host_restart_signature` integration tests.

#[cfg(target_os = "macos")]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
#[cfg(target_os = "macos")]
use std::sync::{Arc, Mutex};
#[cfg(target_os = "macos")]
use std::time::Duration;

#[cfg(target_os = "macos")]
use codex_router_host::{
    AppServerCondition, AppServerLaunchPlan, ChildCommandSpec, ChildOutput, HostConfig,
    HostConfigInputs, HostCoordinationPaths, HostDeadlineInputs, HostDeadlines, HostPhase,
    HostRuntime, HostSnapshot, ManagedChildLaunchPlans, ManagedUpdateInputs, OperatorFrame,
    OperatorRequest, TerminalClassification,
};
#[cfg(target_os = "macos")]
use router_clock::ManualClock;
#[cfg(target_os = "macos")]
use tokio::io::AsyncWriteExt;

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
pub(super) fn check(condition: bool, message: &str) -> Result<(), Box<dyn std::error::Error>> {
    if condition {
        Ok(())
    } else {
        Err(std::io::Error::other(message).into())
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, Default)]
pub(super) struct RecordingTelemetryStandIn {
    flushes: Arc<AtomicUsize>,
    shut_down: Arc<AtomicBool>,
    lines: Arc<Mutex<Vec<String>>>,
}

#[cfg(target_os = "macos")]
impl RecordingTelemetryStandIn {
    pub(super) fn flushes(&self) -> usize {
        self.flushes.load(Ordering::Acquire)
    }

    pub(super) fn is_shut_down(&self) -> bool {
        self.shut_down.load(Ordering::Acquire)
    }

    pub(super) fn lines(&self) -> Vec<String> {
        self.lines.lock().map_or_else(|_| Vec::new(), |g| g.clone())
    }

    pub(super) fn layer(&self) -> StandInLogLayer {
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
pub(super) struct StandInLogLayer {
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
pub(super) struct RestartFixture {
    pub(super) dir: TestDirectory,
    pub(super) router_log: PathBuf,
    pub(super) app_server_log: PathBuf,
    pub(super) release_gate: PathBuf,
    pub(super) fail_app_server_gate: PathBuf,
    pub(super) fail_once_router_gate: PathBuf,
    pub(super) good_router: PathBuf,
    pub(super) backup_router: PathBuf,
    pub(super) restart_link: PathBuf,
    pub(super) coordination_paths: HostCoordinationPaths,
    pub(super) acp_socket: PathBuf,
    runtime:
        tokio::task::JoinHandle<Result<codex_router_host::HostExit, codex_router_host::HostError>>,
}

#[cfg(target_os = "macos")]
impl RestartFixture {
    pub(super) async fn start(
        host_module: &str,
        name: &str,
        clock: Option<Arc<ManualClock>>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_with_telemetry(host_module, name, clock, None).await
    }

    pub(super) async fn start_with_telemetry(
        host_module: &str,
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
                    &crate::child_test_selector(host_module, "restart_swap_app_server_entrypoint"),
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
                &crate::child_test_selector(host_module, "restart_swap_router_entrypoint"),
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
            startup_snapshot.router() == codex_router_host::RouterCondition::OwnedReachable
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

    pub(super) fn spawn_restart_host(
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

    pub(super) async fn finish(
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

#[cfg(target_os = "macos")]
pub(super) async fn wait_for_clock_wait(
    clock: &ManualClock,
) -> Result<(), Box<dyn std::error::Error>> {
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
pub(super) async fn verify_acp_initialize(socket: &Path) -> Result<(), Box<dyn std::error::Error>> {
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
pub(super) fn saw_reexecuting(frames: &[OperatorFrame]) -> bool {
    frames.iter().any(|frame| {
        matches!(
            frame,
            OperatorFrame::Progress(codex_router_host::HostProgress::ReExecuting)
        )
    })
}

#[cfg(target_os = "macos")]
pub(super) fn terminal_classification(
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
pub(super) fn terminal_snapshot(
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
pub(super) fn terminal_message(
    frames: &[OperatorFrame],
) -> Result<&str, Box<dyn std::error::Error>> {
    frames
        .iter()
        .find_map(|frame| match frame {
            OperatorFrame::Terminal(response) => Some(response.message()),
            OperatorFrame::Progress(_) => None,
        })
        .ok_or_else(|| std::io::Error::other("operator terminal message is missing").into())
}

#[cfg(target_os = "macos")]
pub(super) async fn wait_for_pids(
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
pub(super) async fn wait_for_marker(
    log: &Path,
    marker: &str,
) -> Result<(), Box<dyn std::error::Error>> {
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

pub(super) fn append_log(log: &Path, value: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().append(true).open(log)?;
    file.write_all(value.as_bytes())
}

pub(super) fn required_path(name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(PathBuf::from(std::env::var_os(name).ok_or_else(|| {
        std::io::Error::other(format!("{name} is missing"))
    })?))
}

#[cfg(target_os = "macos")]
pub(super) struct TestDirectory {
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

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(target_os = "macos")]
impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
