const PERMISSION_MODE_AGENT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/permission-mode-agent.ts"
);

/// Records every approval that reaches the Router's approval path and
/// answers it with the outcome the test chose.
struct RecordingApprovals {
    asked: Mutex<Vec<ApprovalRequest>>,
    answer: ApprovalPortOutcome,
}

impl InteractionPort for RecordingApprovals {
    type Context = ();
    type OperationId = u64;
    fn operation_id(_context: &Self::Context) -> Self::OperationId {
        1
    }
    fn binding_retirement(_context: &Self::Context) -> CancellationToken {
        CancellationToken::new()
    }
    fn request_approval(
        &self,
        _context: Self::Context,
        request: ApprovalRequest,
        _turn_cancellation: acp_client_runtime::FixtureCancellation,
        _agent_cancellation: acp_client_runtime::FixtureCancellation,
    ) -> InteractionFuture<'_, ApprovalPortOutcome> {
        if let Ok(mut asked) = self.asked.lock() {
            asked.push(request);
        }
        let answer = self.answer.clone();
        Box::pin(async move { answer })
    }
    fn request_question(
        &self,
        _context: Self::Context,
        _request: session_event_model::QuestionRequest,
        _turn_cancellation: acp_client_runtime::FixtureCancellation,
        _agent_cancellation: acp_client_runtime::FixtureCancellation,
    ) -> InteractionFuture<'_, session_event_model::QuestionResponse> {
        Box::pin(async { session_event_model::QuestionResponse::Cancelled })
    }
    fn record_refusal(
        &self,
        _context: Self::Context,
        _refusal: RefusedApprovalOffer,
    ) -> InteractionFuture<'_, ()> {
        Box::pin(async {})
    }
    fn cancel_all(
        &self,
        _context: Self::Context,
        _reason: &'static str,
    ) -> InteractionFuture<'_, ()> {
        Box::pin(async {})
    }
}

struct NoopEventSink;
impl SessionEventSink for NoopEventSink {
    fn publish_skill_view(
        &self,
        _session_id: &str,
        _view: session_event_model::SkillView,
    ) -> Result<(), EventSinkClosed> {
        Ok(())
    }
    fn begin_history_replay(&self, _session_id: &str) -> HistoryReplayFuture<'_> {
        Box::pin(async { Ok(()) })
    }
    fn publish_typed_item(
        &self,
        _: &str,
        _: session_event_model::TypedItemFact,
    ) -> Result<(), EventSinkClosed> {
        Ok(())
    }

    fn publish(&self, _session_id: &str, _event: SessionEvent) -> Result<(), EventSinkClosed> {
        Ok(())
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    project: PathBuf,
    scratch_root: PathBuf,
    receipt: PathBuf,
    approvals: Arc<RecordingApprovals>,
    client: FixtureClient<RecordingApprovals>,
}

impl Fixture {
    async fn start(
        profile: &str,
        directories: &str,
        behavior: Arc<dyn ProviderBehavior>,
        answer: ApprovalPortOutcome,
        behaviours: &[&str],
    ) -> Self {
        let root = tempfile::tempdir().expect("fixture root");
        let base = std::fs::canonicalize(root.path()).expect("canonical root");
        let project = base.join("project");
        let scratch_root = base.join("scratch");
        std::fs::create_dir_all(&project).expect("project");
        std::fs::create_dir_all(&scratch_root).expect("scratch root");
        let receipt = base.join("receipt.json");
        let mut arguments = vec![
            PERMISSION_MODE_AGENT.to_owned(),
            receipt.display().to_string(),
            profile.to_owned(),
            directories.to_owned(),
        ];
        arguments.extend(behaviours.iter().map(|behaviour| (*behaviour).to_owned()));
        let approvals = Arc::new(RecordingApprovals {
            asked: Mutex::new(Vec::new()),
            answer,
        });
        let client = FixtureClient::initialize(
            ExternalProviderLaunch {
                env_policy: Default::default(),
                executable: PathBuf::from("node"),
                arguments,
                environment: Vec::new(),
                persistence_target: ProviderPersistenceTarget::CursorAllowlist,
            },
            Arc::clone(&approvals),
            Arc::new(NoopEventSink),
            behavior,
        )
        .await
        .expect("fixture initializes");
        Self {
            _root: root,
            project,
            scratch_root,
            receipt,
            approvals,
            client,
        }
    }

    fn scratch(&self, name: &str) -> PathBuf {
        let folder = self.scratch_root.join(name);
        std::fs::create_dir_all(&folder).expect("scratch folder");
        folder
    }

    async fn create(
        &self,
        scratch: Option<&Path>,
        mode: Option<&str>,
    ) -> Result<acp_client_runtime::ExternalProviderCreatedSession, ExternalProviderRuntimeError>
    {
        self.client
            .create_session_with_settings(
                self.project.clone(),
                scratch.map(Path::to_path_buf),
                RequestedProviderSettings {
                    mode: mode.map(str::to_owned),
                    model: None,
                    effort: None,
                    ..Default::default()
                },
            )
            .await
    }

    /// Prompts the session; the fixture asks permission for `tool_call`.
    async fn ask(&self, session: &str, tool_call: &Value) {
        self.client
            .submit_with_approval_dispatch_for_input(
                session.to_owned(),
                session_event_model::InputId::generate(),
                acp_client_runtime::ProviderTurnInput::Prompt(
                    session_event_model::ProviderSubmission::plain(vec![
                        session_event_model::PromptContent::text(tool_call.to_string())
                            .expect("text prompt"),
                    ]),
                ),
                (),
                None,
            )
            .await
            .expect("prompt completes");
    }

    fn receipt(&self) -> Value {
        serde_json::from_slice(&std::fs::read(&self.receipt).expect("receipt")).expect("JSON")
    }

    fn approvals_asked(&self) -> usize {
        self.approvals.asked.lock().expect("approval lock").len()
    }
}

fn claude() -> Arc<dyn ProviderBehavior> {
    Arc::new(ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated))
}

fn report(
    actual: &str,
    requested: Option<&str>,
    reason: Option<PermissionModeReason>,
) -> PermissionModeReport {
    PermissionModeReport {
        requested: requested.map(str::to_owned),
        actual: Some(actual.to_owned()),
        reason,
    }
}

/// An in-folder edit the fixture asks permission for.
fn in_folder_edit(folder: &Path) -> Value {
    json!({"kind":"edit","locations":[{"path":folder.join("note.txt")}]})
}

/// Oracle: D1 spec R2 row "Confirms auto" — `--mode auto` on Claude asks for
/// Claude's own `auto`; the agent confirms it, so the start reports actual
/// auto with no reason and an explicit permission request still asks.
#[tokio::test]
async fn claude_auto_runs_its_own_auto() {
    let fixture = Fixture::start(
        "claude",
        "grants-directories",
        claude(),
        ApprovalPortOutcome::Cancelled,
        &[],
    )
    .await;
    let own = fixture.scratch("session-a");
    let auto = fixture
        .create(Some(&own), Some("auto"))
        .await
        .expect("created");
    fixture
        .ask("fixture-session-1", &in_folder_edit(&own))
        .await;
    let plan = fixture.create(None, Some("plan")).await.expect("created");
    let approvals_asked = fixture.approvals_asked();
    fixture.client.shutdown().await;
    assert_eq!(auto.permission_mode, report("auto", Some("auto"), None));
    assert_eq!(
        approvals_asked, 1,
        "the harness request reaches approval dispatch"
    );
    assert_eq!(plan.permission_mode, report("plan", Some("plan"), None));
    assert_eq!(
        fixture.receipt()["modeRequests"],
        json!([
            {"sessionId":"fixture-session-1","value":"auto"},
            {"sessionId":"fixture-session-2","value":"plan"},
        ])
    );
}

#[tokio::test]
async fn claude_opening_requests_attach_only_their_selected_workspace_plugin() {
    use acp_client_runtime::{SessionRestoreSetup, SessionWorkRoots};
    use provider_session_machines::session_lifecycle_machine::RestoreVia;

    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("requests.jsonl");
    let script = json!([
        {"action":"expect_request","requestName":"init","method":"initialize","params":{}},
        {"action":"respond","requestName":"init","result":{
            "protocolVersion":1,
            "agentCapabilities":{"loadSession":true,"sessionCapabilities":{"resume":{},"additionalDirectories":{}}}
        }},
        {"action":"expect_request","requestName":"new","method":"session/new","params":{},"recordPath":receipt},
        {"action":"respond","requestName":"new","result":{"sessionId":"created"}},
        {"action":"expect_request","requestName":"load","method":"session/load","params":{},"recordPath":receipt},
        {"action":"respond","requestName":"load","result":{}},
        {"action":"expect_request","requestName":"resume","method":"session/resume","params":{},"recordPath":receipt},
        {"action":"respond","requestName":"resume","result":{}}
    ]);
    let client = FixtureClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: "node".into(),
            arguments: vec![
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../verification/fixtures/scripted-acp-agent.ts"
                )
                .into(),
                script.to_string(),
            ],
            environment: vec![],
            persistence_target: ProviderPersistenceTarget::ClaudeSettingsRule,
        },
        Arc::new(RecordingApprovals {
            asked: Mutex::default(),
            answer: ApprovalPortOutcome::Cancelled,
        }),
        Arc::new(NoopEventSink),
        claude(),
    )
    .await
    .expect("scripted agent");
    let cwd = root.path().join("project");
    let work = root.path().join("additional");
    let scratch = root.path().join("scratch");
    for folder in [&cwd, &work, &scratch] {
        std::fs::create_dir_all(folder).expect("session directory");
    }
    let plugin = |suffix| {
        root.path().join(format!(
            "workspace-plugins/019abcde-f001-7a23-8b45-6789abcdef2{suffix}"
        ))
    };
    for suffix in 1..=3 {
        std::fs::create_dir_all(plugin(suffix)).expect("existing plugin directory");
    }
    let roots = SessionWorkRoots {
        roots: vec![work.clone(), work.clone(), root.path().join("missing")],
        router_auto: false,
    };
    client
        .create_session_with_setup(
            acp_client_runtime::owner_session_open::OwnerSessionOpenSetup {
                cwd: cwd.clone(),
                scratch_folder: Some(scratch.clone()),
                work_roots: roots.clone(),
                workspace_plugin_paths: vec![plugin(1)],
                mcp_session_auth: None,
            },
            RequestedProviderSettings::default(),
        )
        .await
        .expect("create");
    for (id, via, suffix) in [
        ("loaded", RestoreVia::Load, 2),
        ("resumed", RestoreVia::Resume, 3),
    ] {
        client
            .restore(
                id.into(),
                cwd.clone(),
                SessionRestoreSetup {
                    scratch_folder: Some(scratch.clone()),
                    work_roots: roots.clone(),
                    workspace_plugin_paths: vec![plugin(suffix)],
                    ..Default::default()
                },
                via,
            )
            .await
            .expect("restore");
    }
    client.shutdown().await;
    let requests = std::fs::read_to_string(receipt).expect("captured ACP requests");
    assert_eq!(requests.lines().count(), 3);
    for (line, suffix) in requests.lines().zip(1..=3) {
        let request: Value = serde_json::from_str(line).expect("ACP request");
        assert_eq!(
            request["params"]["_meta"],
            json!({
                "claudeCode":{"options":{"plugins":[{"type":"local","path":plugin(suffix)}]}}
            })
        );
        assert_eq!(
            request["params"]["additionalDirectories"],
            json!([scratch, work])
        );
    }
}
