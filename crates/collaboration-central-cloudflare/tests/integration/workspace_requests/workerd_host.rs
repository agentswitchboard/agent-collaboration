//! Rust-owned control transport for one isolated real workerd process.
use super::support::FixtureCaller;
use central_storage::{
    BatchOutcome, ReadOutcome, Statement, StatementBatch, StoreCall, StoreFailure, StoreReply,
};
use collaboration_central_conformance::signin_fixtures as signed;
use collaboration_central_core::DrainResult;
use fleet_contracts::AlarmResult;
use fleet_identity_protocol::OrganizationId;
use runtime_primitives::Clock;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};
use workspace_model::central_mail::{CentralMailRequest, CentralMailResult};
use workspace_model::{RequestId, WorkspaceId, WorkspaceReply, WorkspaceRequest};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ready {
    origin: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MissingBundle {
    path: std::path::PathBuf,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AlarmReceipt {
    pub organization: Option<OrganizationId>,
    pub initialized_cold: bool,
    #[expect(
        dead_code,
        reason = "the receipt wire shape denies unknown fields; no kept row compares it after isolation"
    )]
    pub alarm_before: Option<i64>,
    pub alarm_after: Option<i64>,
    pub result: AlarmReceiptResult,
}
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum AlarmReceiptResult {
    Applied {
        wakes_fired: usize,
        automations_fired: usize,
        windows_fired: usize,
        workspaces_drained: usize,
    },
    Error {
        message: String,
        failure: Option<StoreFailure>,
    },
    Unprovisioned,
}
impl AlarmReceipt {
    fn into_result(
        self,
        organization: &OrganizationId,
        require_cold: bool,
    ) -> Result<AlarmResult, StoreFailure> {
        if require_cold && !self.initialized_cold {
            return Err(StoreFailure::Unavailable);
        }
        match self.result {
            AlarmReceiptResult::Applied {
                wakes_fired,
                automations_fired,
                windows_fired,
                workspaces_drained,
            } if self.organization.as_ref() == Some(organization) => Ok(AlarmResult {
                wakes_fired,
                automations_fired,
                windows_fired,
                workspaces_drained,
            }),
            AlarmReceiptResult::Unprovisioned if self.organization.is_none() => {
                Ok(AlarmResult::default())
            }
            AlarmReceiptResult::Error { message, failure } => {
                eprintln!("workerd alarm failed: {message}");
                Err(failure.unwrap_or(StoreFailure::Unavailable))
            }
            _ => Err(StoreFailure::Unavailable),
        }
    }
}
#[path = "workerd_bridge_process.rs"]
mod bridge_process;
pub(super) use bridge_process::Process;
#[path = "workerd_c2_controls.rs"]
pub(super) mod c2_controls;
struct Transport {
    origin: String,
    client: reqwest::Client,
    process: Arc<Process>,
    clock_responses: AtomicUsize,
}
pub(super) fn workerd_control_http_client() -> reqwest::Client {
    // These independent fixture RPCs must not borrow an idle socket while
    // workerd closes it. A lost POST is not a missing object clock.
    super::support::http_client_builder()
        .pool_max_idle_per_host(0)
        .build()
        .expect("workerd control HTTP client")
}
impl Transport {
    async fn control<T: DeserializeOwned>(
        &self,
        organization: &OrganizationId,
        operation: &str,
        body: &impl Serialize,
    ) -> Result<T, StoreFailure> {
        let response = self
            .client
            .post(format!(
                "{}/test-support/workspace/{}/{operation}",
                self.origin,
                organization.as_str()
            ))
            .json(body)
            .send()
            .await
            .map_err(|failure| {
                let mut source = std::error::Error::source(&failure);
                let mut io_kind = None;
                while let Some(error) = source {
                    if let Some(error) = error.downcast_ref::<std::io::Error>() {
                        io_kind = Some(error.kind());
                    }
                    source = error.source();
                }
                eprintln!(
                    "workerd control {operation}: transport failure connect={} timeout={} request={} body={} io_kind={io_kind:?}",
                    failure.is_connect(), failure.is_timeout(), failure.is_request(), failure.is_body()
                );
                StoreFailure::Unavailable
            })?;
        if !response.status().is_success() {
            eprintln!("workerd control {operation}: HTTP {}", response.status());
            return Err(StoreFailure::Unavailable);
        }
        if operation == "clock" {
            self.clock_responses.fetch_add(1, Ordering::SeqCst);
        }
        response.json().await.map_err(|error| {
            eprintln!("workerd control {operation} decode: {error}");
            StoreFailure::Unavailable
        })
    }
}
async fn wait_for_logs(
    logs: &Mutex<Vec<String>>,
    mut changed: tokio::sync::watch::Receiver<usize>,
    ready: impl Fn(&[String]) -> bool,
) {
    loop {
        changed.borrow_and_update();
        if ready(&logs.lock().unwrap_or_else(PoisonError::into_inner)) {
            return;
        }
        assert!(
            changed.changed().await.is_ok(),
            "worker log stream ended before event"
        );
    }
}

pub(super) struct WorkerdHost {
    transport: Arc<Transport>,
    clock: Arc<dyn Clock>,
    orgs: Mutex<BTreeMap<OrganizationId, Arc<RemoteRuntime>>>,
    captured_logs: Arc<Mutex<Vec<String>>>,
    log_changed: tokio::sync::watch::Receiver<usize>,
    _fixture_keys: Option<signed::SignInKeys>,
    _fixture_plan: Option<tempfile::TempDir>,
}
impl Drop for WorkerdHost {
    fn drop(&mut self) {
        // Remote handles borrow this host's runtime; they never extend its
        // child lifetime past the owning fixture, including panic unwinding.
        if !self.transport.process.stop() {
            assert!(
                std::thread::panicking(),
                "workerd bridge did not close successfully"
            );
        }
    }
}
impl WorkerdHost {
    pub async fn open(clock: Arc<dyn Clock>) -> Result<Self, StoreFailure> {
        c2_controls::open_fixture(clock, None, false).await
    }
    pub async fn open_capturing_logs(clock: Arc<dyn Clock>) -> Result<Self, StoreFailure> {
        c2_controls::open_fixture(clock, None, true).await
    }
    pub async fn open_with_persistence(
        clock: Arc<dyn Clock>,
        directory: &Path,
    ) -> Result<Self, StoreFailure> {
        let directory = directory
            .canonicalize()
            .map_err(|_| StoreFailure::Unavailable)?;
        c2_controls::open_fixture(clock, Some(directory), false).await
    }
    pub fn now_seconds(&self) -> i64 {
        self.clock.now().unix_millis().div_euclid(1000)
    }
    /// The public Worker with no sign-in configuration at all.
    pub async fn open_without_sign_in(clock: Arc<dyn Clock>) -> Result<Self, StoreFailure> {
        Self::open_configured(clock, None, false, false, None).await
    }
    pub async fn open_signin(clock: Arc<dyn Clock>, plan: &Path) -> Result<Self, StoreFailure> {
        Self::open_configured(clock, Some(plan.to_owned()), false, true, None).await
    }
    /// Negative control: the central bundle started without the
    /// `webcrypto_modern_algorithms` compatibility flag.
    pub async fn open_without_modern_webcrypto(
        clock: Arc<dyn Clock>,
    ) -> Result<Self, StoreFailure> {
        Self::open_with_bridge_arguments(
            clock,
            None,
            false,
            false,
            None,
            &["--without-webcrypto-modern-algorithms"],
        )
        .await
    }
    /// `capture_logs` gives the bridge a private stderr the fixture reads; without
    /// it the bridge inherits this process's stderr, so that pipe's EOF means
    /// the bridge exited (the lifecycle tests' completion barrier).
    async fn open_configured(
        clock: Arc<dyn Clock>,
        plan: Option<std::path::PathBuf>,
        c2_witness: bool,
        capture_logs: bool,
        persistence: Option<std::path::PathBuf>,
    ) -> Result<Self, StoreFailure> {
        Self::open_with_bridge_arguments(clock, plan, c2_witness, capture_logs, persistence, &[])
            .await
    }
    async fn open_with_bridge_arguments(
        clock: Arc<dyn Clock>,
        plan: Option<std::path::PathBuf>,
        c2_witness: bool,
        capture_logs: bool,
        persistence: Option<std::path::PathBuf>,
        bridge_arguments: &'static [&'static str],
    ) -> Result<Self, StoreFailure> {
        let signin = plan.is_some();
        let initial_time_ms = clock.now().unix_millis();
        let captured_logs = Arc::new(Mutex::new(Vec::new()));
        let (process_changed, log_changed) = tokio::sync::watch::channel(0usize);
        let process_logs = captured_logs.clone();
        let (origin, process) = tokio::task::spawn_blocking(move || {
            let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
            let root = manifest.parent().unwrap().parent().unwrap();
            let mut command = Command::new("node");
            command.arg(manifest.join("tests/support/workerd-bridge.mts"));
            command.args(bridge_arguments);
            if let Some(plan) = plan {
                command.arg("--signin-plan").arg(plan);
            }
            if let Some(directory) = persistence {
                command.arg("--persistence-directory").arg(directory);
            }
            if c2_witness {
                command
                    .arg("--c2-witness")
                    .arg("--launcher-time-ms")
                    .arg(initial_time_ms.to_string());
            }
            let child = command
                .current_dir(root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(if capture_logs {
                    Stdio::piped()
                } else {
                    Stdio::inherit()
                })
                .spawn()
                .unwrap();
            // Own the child before pipe setup, readiness parsing or a reader
            // thread can fail. Every unwind closes stdin and settles the PID.
            let process = Arc::new(Process::own(child));
            let (stdout, stderr) =
                process.with_child(|child| (child.stdout.take().unwrap(), child.stderr.take()));
            let reply_sender = process.reply_sender();
            let error_drain = stderr.map(|stderr| {
                let replies = reply_sender.clone();
                let logs = process_logs.clone();
                let changed = process_changed.clone();
                std::thread::spawn(move || {
                    for line in BufReader::new(stderr)
                        .lines()
                        .map_while(std::result::Result::ok)
                    {
                        if c2_controls::is_control_reply(&line) {
                            let _ = replies.send(Some(line.clone()));
                        }
                        logs.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(line);
                        changed.send_modify(|count| *count += 1);
                    }
                    let _ = replies.send(None);
                })
            });
            process.set_error_drain(error_drain);
            let mut output = BufReader::new(stdout);
            let mut line = String::new();
            let read = output.read_line(&mut line).unwrap();
            if read == 0 {
                // Join the stderr drain before reading its final diagnostic. Never
                // print arbitrary bridge logs: only a known build artifact path.
                process.stop();
                let logs = process_logs.lock().unwrap_or_else(PoisonError::into_inner);
                let missing = logs.iter().find_map(|line| {
                    let diagnostic = line.strip_prefix("WORKERD_BUNDLE_MISSING ")?;
                    let missing: MissingBundle = serde_json::from_str(diagnostic).ok()?;
                    ["build-test-support", "build-link-test-support"]
                        .iter()
                        .flat_map(|directory| {
                            ["index.js", "index_bg.wasm"]
                                .map(|name| manifest.join(directory).join(name))
                        })
                        .find(|expected| *expected == missing.path)
                });
                if let Some(path) = missing {
                    panic!("workerd bridge missing bundle: {}", path.display());
                }
            }
            assert!(read > 0, "workerd bridge exited before readiness");
            let ready: Ready = serde_json::from_str(&line).unwrap();
            let url = reqwest::Url::parse(&ready.origin).unwrap();
            assert_eq!(url.host_str(), Some("127.0.0.1"));
            let drain = std::thread::spawn(move || {
                let mut line = String::new();
                while output.read_line(&mut line).unwrap_or(0) > 0 {
                    if capture_logs {
                        process_logs
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(line.clone());
                        process_changed.send_modify(|count| *count += 1);
                    } else {
                        eprint!("{line}");
                    }
                    line.clear();
                }
            });
            process.set_output_drain(drain);
            (ready.origin, process)
        })
        .await
        .map_err(|_| StoreFailure::Unavailable)?;
        Ok(Self {
            transport: Arc::new(Transport {
                origin: if signin {
                    format!("{origin}/public")
                } else {
                    origin
                },
                client: workerd_control_http_client(),
                process,
                clock_responses: AtomicUsize::new(0),
            }),
            clock,
            orgs: Mutex::new(BTreeMap::new()),
            captured_logs,
            log_changed,
            _fixture_keys: None,
            _fixture_plan: None,
        })
    }
    pub fn captured_logs(&self) -> Vec<String> {
        self.captured_logs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    pub async fn until_log(&self, fragment: &str) {
        self.until_log_after(0, fragment).await;
    }
    pub async fn until_log_after(&self, after: usize, fragment: &str) {
        self.wait_for_logs(|logs| logs.iter().skip(after).any(|line| line.contains(fragment)))
            .await;
    }
    pub async fn wait_for_logs(&self, ready: impl Fn(&[String]) -> bool) {
        wait_for_logs(&self.captured_logs, self.log_changed.clone(), ready).await;
    }
    pub fn signin_origin(&self) -> String {
        format!(
            "{}/private",
            self.transport
                .origin
                .strip_suffix("/public")
                .expect("sign-in topology")
        )
    }
    pub fn public_origin(&self) -> &str {
        &self.transport.origin
    }
    pub async fn central(&self, organization: &OrganizationId) -> Arc<RemoteRuntime> {
        let runtime = self.cold_runtime(organization);
        runtime.apply_clock().await;
        runtime
    }
    pub fn cold_runtime(&self, organization: &OrganizationId) -> Arc<RemoteRuntime> {
        self.orgs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(organization.clone())
            .or_insert_with(|| {
                Arc::new(RemoteRuntime {
                    organization: organization.clone(),
                    transport: self.transport.clone(),
                    clock: self.clock.clone(),
                    lost_answers: Mutex::new(vec![]),
                })
            })
            .clone()
    }
    pub async fn request(
        &self,
        caller: &FixtureCaller,
        request: WorkspaceRequest,
    ) -> Result<WorkspaceReply, StoreFailure> {
        self.cold_runtime(&caller.organization_id)
            .request(caller, request)
            .await
    }
    pub async fn request_central(
        &self,
        caller: &FixtureCaller,
        request: CentralMailRequest,
    ) -> Result<CentralMailResult, StoreFailure> {
        self.cold_runtime(&caller.organization_id)
            .request_central(caller, request)
            .await
    }
    pub async fn close(&self) {
        let process = self.transport.process.clone();
        assert!(
            tokio::task::spawn_blocking(move || process.stop())
                .await
                .unwrap(),
            "workerd bridge did not close successfully"
        );
    }
    pub async fn reset_owners(&self, organization: &OrganizationId, workspace: &WorkspaceId) {
        let _: bool = self
            .transport
            .control(organization, "reset-store", workspace)
            .await
            .unwrap();
        // The reset route deliberately destroys its own request; transport failure is expected.
        let _ = self
            .transport
            .client
            .post(format!(
                "{}/test-support/workspace/{}/crash",
                self.transport.origin,
                organization.as_str()
            ))
            .body("null")
            .send()
            .await;
        self.central(organization).await;
    }
}

#[cfg(test)]
#[path = "workerd_clock_dispatch_test.rs"]
mod clock_dispatch_tests;
#[cfg(test)]
#[path = "workerd_lifecycle_test.rs"]
pub(crate) mod lifecycle_tests;
#[cfg(test)]
#[path = "workerd_host_test.rs"]
mod tests;
pub(super) struct RemoteRuntime {
    organization: OrganizationId,
    transport: Arc<Transport>,
    clock: Arc<dyn Clock>,
    lost_answers: Mutex<Vec<RequestId>>,
}
impl RemoteRuntime {
    pub async fn fail_machine_restore_after(
        &self,
        skip: usize,
        failure: StoreFailure,
    ) -> Result<(), StoreFailure> {
        let _: bool = self
            .control("machine-restore-failure", &(skip, failure))
            .await?;
        Ok(())
    }
    pub async fn fail_held_machine_restore_after(
        &self,
        skip: usize,
        failure: StoreFailure,
    ) -> Result<(), StoreFailure> {
        let _: bool = self
            .control("held-machine-restore-failure", &(skip, failure))
            .await?;
        Ok(())
    }
    pub async fn inject_engine_commit_fault(&self, fault: fleet_runtime::EngineCommitFault) {
        let _: bool = self.control("engine-commit-fault", &fault).await.unwrap();
    }
    pub async fn legacy_unit_invocations(&self) -> fleet_runtime::LegacyUnitInvocations {
        self.control("legacy-unit-invocations", &()).await.unwrap()
    }
    /// Every unit the object's due batches started, in start order (R2/R3).
    pub async fn due_unit_starts(&self) -> Vec<fleet_runtime::DueUnitStart> {
        self.control("due-unit-starts", &()).await.unwrap()
    }
    pub async fn engine_commit_fault_pending(&self) -> bool {
        self.control("engine-commit-fault-pending", &())
            .await
            .unwrap()
    }
    pub async fn inject_engine_read_fault(&self, fault: fleet_runtime::EngineReadFault) {
        let _: bool = self.control("engine-read-fault", &fault).await.unwrap();
    }
    /// Arms one keyed engine hold (`point` in camelCase, e.g. "afterEngineLoad").
    pub async fn hold_engine(&self, point: &str, key: &str) -> u64 {
        self.control(
            "hold-engine",
            &serde_json::json!({"point": point, "key": key}),
        )
        .await
        .unwrap()
    }
    pub async fn until_held_engine(&self, hold: u64) {
        let _: bool = self.control("until-held-engine", &hold).await.unwrap();
    }
    pub async fn release_engine(&self, hold: u64) {
        let _: bool = self.control("release-engine", &hold).await.unwrap();
    }
    pub async fn seed_probe(
        &self,
        seed: collaboration_central_core::engine_probe::SeedProbe,
    ) -> Result<BatchOutcome, StoreFailure> {
        self.apply_clock().await;
        self.control("engine-probe-seed", &seed).await?
    }
    pub async fn seed_owed_reply(
        &self,
        seed: collaboration_central_core::engine_owed_probe::SeedOwedReply,
    ) -> Result<BatchOutcome, StoreFailure> {
        self.apply_clock().await;
        self.control("engine-owed-seed", &seed).await?
    }
    pub async fn request_owed_reply(
        &self,
        caller: &super::support::FixtureCaller,
        request: collaboration_central_core::engine_owed_probe::OwedReplyRequest,
    ) -> Result<
        collaboration_central_core::engine_owed_probe::EngineRequestOutcome<
            collaboration_central_core::engine_owed_probe::OwedState,
            collaboration_central_core::engine_owed_probe::OwedReplyRefusal,
        >,
        StoreFailure,
    > {
        self.apply_clock().await;
        self.control(
            "engine-owed-request",
            &serde_json::json!({"caller":caller.caller,"token":caller.token,"request":request}),
        )
        .await?
    }
    /// Admits a probe caller once, as an open socket would be, ahead of a held turn.
    pub async fn admit_probe_caller(&self, caller: &super::support::FixtureCaller) -> bool {
        self.apply_clock().await;
        self.control(
            "engine-probe-admit",
            &serde_json::json!({"caller":caller.caller,"token":caller.token}),
        )
        .await
        .unwrap()
    }
    /// A probe request from the caller admitted by `admit_probe_caller`, with no
    /// admission of its own.
    pub async fn request_probe_admitted(
        &self,
        request: collaboration_central_core::engine_probe::ProbeRequest,
    ) -> Result<
        collaboration_central_core::engine_probe::EngineRequestOutcome<
            collaboration_central_core::engine_probe::ProbeState,
            collaboration_central_core::engine_probe::ProbeRefusal,
        >,
        StoreFailure,
    > {
        self.apply_clock().await;
        self.control("engine-probe-request-admitted", &request)
            .await?
    }
    pub async fn request_probe(
        &self,
        caller: &super::support::FixtureCaller,
        request: collaboration_central_core::engine_probe::ProbeRequest,
    ) -> Result<
        collaboration_central_core::engine_probe::EngineRequestOutcome<
            collaboration_central_core::engine_probe::ProbeState,
            collaboration_central_core::engine_probe::ProbeRefusal,
        >,
        StoreFailure,
    > {
        self.apply_clock().await;
        self.control(
            "engine-probe-request",
            &serde_json::json!({"caller":caller.caller,"token":caller.token,"request":request}),
        )
        .await?
    }
    async fn apply_clock(&self) {
        let _: bool = self
            .control("clock", &self.clock.now().unix_millis())
            .await
            .unwrap();
    }
    pub async fn control<T: DeserializeOwned>(
        &self,
        operation: &str,
        body: &impl Serialize,
    ) -> Result<T, StoreFailure> {
        self.transport
            .control(&self.organization, operation, body)
            .await
    }
    pub fn statement_host(&self) -> &Self {
        self
    }
    pub async fn request_central(
        &self,
        caller: &FixtureCaller,
        request: CentralMailRequest,
    ) -> Result<CentralMailResult, StoreFailure> {
        self.apply_clock().await;
        let losses = std::mem::take(
            &mut *self
                .lost_answers
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for id in losses {
            let _: bool = self.control("lose-reply", &id).await?;
        }
        self.control(
            "mail",
            &serde_json::json!({"token":caller.token,"caller":caller.caller,"request":request}),
        )
        .await?
    }
    pub async fn drain_workspace(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<DrainResult, StoreFailure> {
        self.apply_clock().await;
        self.control("drain", workspace).await?
    }
    pub async fn queued_for_session(
        &self,
        session: &workspace_ids::SessionRef,
    ) -> Result<workspace_model::central_mail::SessionQueue, StoreFailure> {
        self.apply_clock().await;
        self.control("queue", session).await?
    }
    pub async fn execute_workspace_collaboration(
        &self,
        command: workspace_model::workspace_collaboration_wire::WorkspaceCollaborationCommand,
    ) -> Result<
        workspace_model::workspace_collaboration_wire::WorkspaceCollaborationResult,
        StoreFailure,
    > {
        self.apply_clock().await;
        self.control("workspace-collaboration-command", &command)
            .await?
    }
    pub async fn execute_workspace_bot(
        &self,
        command: workspace_model::workspace_bot_wire::WorkspaceBotCommand,
    ) -> Result<workspace_model::workspace_bot_wire::WorkspaceBotResult, StoreFailure> {
        self.apply_clock().await;
        self.control("workspace-bot-command", &command).await?
    }
    pub async fn list_registered_sessions(
        &self,
    ) -> Result<Vec<workspace_ids::CentralSessionId>, StoreFailure> {
        self.apply_clock().await;
        self.control("list-sessions", &()).await?
    }
    pub async fn admit_workspace_bot_workspace_access(
        &self,
        bot_id: &workspace_ids::WorkspaceBotId,
        target_workspace_id: &WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        self.apply_clock().await;
        self.control(
            "workspace-bot-boundary",
            &serde_json::json!({
                "kind": "workspaceAccess",
                "botId": bot_id,
                "targetWorkspaceId": target_workspace_id,
            }),
        )
        .await?
    }
    pub async fn send_direct_message_from_workspace_bot(
        &self,
        bot_id: &workspace_ids::WorkspaceBotId,
        request: workspace_model::central_mail::CentralMailRequest,
    ) -> Result<workspace_model::central_mail::CentralMailResult, StoreFailure> {
        self.apply_clock().await;
        self.control(
            "workspace-bot-direct-send",
            &serde_json::json!({
                "botId": bot_id,
                "request": request,
            }),
        )
        .await?
    }
    pub async fn admit_workspace_bot_direct_send_to_session(
        &self,
        bot_id: &workspace_ids::WorkspaceBotId,
        recipient: &workspace_ids::SessionRef,
    ) -> Result<bool, StoreFailure> {
        self.apply_clock().await;
        self.control(
            "workspace-bot-boundary",
            &serde_json::json!({
                "kind": "directSendToSession",
                "botId": bot_id,
                "recipient": recipient,
            }),
        )
        .await?
    }
    pub async fn admit_workspace_bot_notice_fanout(
        &self,
        source_workspace_id: &WorkspaceId,
        bot_id: &workspace_ids::WorkspaceBotId,
        thread_id: Option<&workspace_ids::ThreadId>,
        item: &workspace_model::ItemRef,
    ) -> Result<bool, StoreFailure> {
        self.apply_clock().await;
        self.control(
            "workspace-bot-boundary",
            &serde_json::json!({
                "kind": "noticeFanout",
                "sourceWorkspaceId": source_workspace_id,
                "botId": bot_id,
                "threadId": thread_id,
                "item": item,
            }),
        )
        .await?
    }
    pub async fn admit_workspace_bot_mail_delivery(
        &self,
        origin_workspace_id: &WorkspaceId,
        bot_id: &workspace_ids::WorkspaceBotId,
        notice_item: Option<(&workspace_model::ItemRef, Option<&workspace_ids::ThreadId>)>,
    ) -> Result<bool, StoreFailure> {
        self.apply_clock().await;
        let (item, thread_id) = match notice_item {
            Some((item, tid)) => (Some(item), tid),
            None => (None, None),
        };
        self.control(
            "workspace-bot-boundary",
            &serde_json::json!({
                "kind": "mailDelivery",
                "originWorkspaceId": origin_workspace_id,
                "botId": bot_id,
                "item": item,
                "threadId": thread_id,
            }),
        )
        .await?
    }
    pub async fn windowed_welcome_ids(
        &self,
        token: &str,
    ) -> Result<Option<Vec<workspace_ids::MessageId>>, StoreFailure> {
        self.apply_clock().await;
        self.control("windowed-welcome-ids", &token).await?
    }
    pub async fn prepare_windowed_delivery_status(
        &self,
        token: &str,
        message_id: &workspace_ids::MessageId,
    ) -> Result<String, StoreFailure> {
        self.apply_clock().await;
        self.control("prepare-windowed-delivery", &(token, message_id))
            .await?
    }
    pub async fn after_event(&self) -> Result<AlarmResult, StoreFailure> {
        self.apply_clock().await;
        let _: bool = self
            .control("raw-arm-alarm", &self.clock.now().unix_millis())
            .await?;
        let receipt: AlarmReceipt = self.control("raw-until-alarm", &()).await?;
        receipt.into_result(&self.organization, false)
    }
    pub async fn dispatch_due_alarm(&self) -> Result<Option<AlarmResult>, StoreFailure> {
        let dispatched: bool = self
            .control("raw-dispatch-due", &self.clock.now().unix_millis())
            .await?;
        if !dispatched {
            return Ok(None);
        }
        let receipt: AlarmReceipt = self.control("raw-until-alarm", &()).await?;
        receipt.into_result(&self.organization, false).map(Some)
    }
    pub async fn cold_alarm(&self) -> Result<AlarmResult, StoreFailure> {
        let _: bool = self.control("raw-clear-alarm-receipt", &()).await?;
        let reset: Result<bool, StoreFailure> = self
            .control("raw-arm-cold-alarm", &self.clock.now().unix_millis())
            .await;
        if reset.is_ok() {
            return Err(StoreFailure::Unavailable);
        }
        let receipt: AlarmReceipt = self.control("raw-until-alarm", &()).await?;
        receipt.into_result(&self.organization, true)
    }
    pub async fn run_batch(&self, batch: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        self.control("central-batch", &batch).await?
    }
    pub async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        self.control("central-read", &statement).await?
    }
    pub async fn inspect_workspace(
        &self,
        workspace: &WorkspaceId,
        statement: Statement,
    ) -> Result<ReadOutcome, StoreFailure> {
        match self.store(workspace, StoreCall::Read(statement)).await? {
            StoreReply::Read(rows) => Ok(rows),
            StoreReply::Batch(_) => panic!("read returned a batch"),
        }
    }
    pub async fn workspace_batch(
        &self,
        workspace: &WorkspaceId,
        batch: StatementBatch,
    ) -> Result<BatchOutcome, StoreFailure> {
        match self.store(workspace, StoreCall::Batch(batch)).await? {
            StoreReply::Batch(result) => Ok(result),
            StoreReply::Read(_) => panic!("batch returned a read"),
        }
    }
    async fn store(
        &self,
        workspace: &WorkspaceId,
        call: StoreCall,
    ) -> Result<StoreReply, StoreFailure> {
        self.control(
            "store",
            &serde_json::json!({"workspace":workspace,"call":call}),
        )
        .await?
    }
    pub fn lose_reply_after_apply(&self, id: RequestId) {
        self.lost_answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(id);
    }
    pub async fn request(
        &self,
        caller: &FixtureCaller,
        request: WorkspaceRequest,
    ) -> Result<WorkspaceReply, StoreFailure> {
        self.apply_clock().await;
        let losses = std::mem::take(
            &mut *self
                .lost_answers
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for id in losses {
            let _: bool = self.control("lose-reply", &id).await?;
        }
        self.control(
            "request",
            &serde_json::json!({"token":caller.token,"caller":caller.caller,"request":request}),
        )
        .await?
    }
}
