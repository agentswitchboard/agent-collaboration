struct IgnoredEvents;
impl SessionEventSink for IgnoredEvents {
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

pub(crate) struct Fixture {
    _root: tempfile::TempDir,
    pub(crate) project: PathBuf,
    pub(crate) scratch: PathBuf,
    receipt: PathBuf,
    pub(crate) client: AgentSessionClient<CancellingApprovals>,
}

impl Fixture {
    async fn start(behaviours: &[&str]) -> Self {
        Self::start_in_profile("claude", behaviours).await
    }

    async fn start_in_profile(profile: &str, behaviours: &[&str]) -> Self {
        Self::start_with_approval_policy(profile, behaviours, None).await
    }

    pub(crate) async fn start_managed(profile: &str, behaviours: &[&str]) -> Self {
        Self::start_with_approval_policy(
            profile,
            behaviours,
            Some(ManagedInteractionRefusal::ApprovalsUnavailableOnBuild),
        )
        .await
    }

    async fn start_with_approval_policy(
        profile: &str,
        behaviours: &[&str],
        managed_refusal: Option<ManagedInteractionRefusal>,
    ) -> Self {
        let root = tempfile::tempdir().expect("fixture root");
        let base = std::fs::canonicalize(root.path()).expect("canonical root");
        let project = base.join("project");
        let scratch = base.join("scratch/session-a");
        std::fs::create_dir_all(&project).expect("project");
        std::fs::create_dir_all(&scratch).expect("scratch");
        let receipt = base.join("receipt.json");
        let mut arguments = vec![
            PERMISSION_MODE_AGENT.to_owned(),
            receipt.display().to_string(),
            profile.to_owned(),
            "grants-directories".to_owned(),
        ];
        arguments.extend(behaviours.iter().map(|behaviour| (*behaviour).to_owned()));
        let client = AgentSessionClient::initialize_with_mcp_http(
            ExternalProviderLaunch {
                env_policy: Default::default(),
                executable: PathBuf::from("node"),
                arguments,
                environment: Vec::new(),
                persistence_target: ProviderPersistenceTarget::Unspecified,
            },
            acp_client_runtime::ProviderModelPicker::Standard,
            vec![acp_client_runtime::McpHttpServer::new(
                "fixture",
                "http://127.0.0.1:1/mcp",
            )],
            Arc::new(CancellingApprovals(managed_refusal)),
            Arc::new(IgnoredEvents),
            Arc::new(crate::test_behavior::ClaudeLikeAutoBehavior),
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        )
        .await
        .expect("fixture initializes");
        Self {
            _root: root,
            project,
            scratch,
            receipt,
            client,
        }
    }

    pub(crate) async fn create(
        &self,
        mode: &str,
    ) -> Result<acp_client_runtime::ExternalProviderCreatedSession, ExternalProviderRuntimeError>
    {
        self.client
            .create_session_with_settings(
                self.project.clone(),
                Some(self.scratch.clone()),
                RequestedProviderSettings {
                    mode: Some(mode.to_owned()),
                    ..RequestedProviderSettings::default()
                },
            )
            .await
    }

    async fn prompt_in_folder_edit(
        &self,
        session: &str,
    ) -> Result<(), ExternalProviderRuntimeError> {
        self.prompt_tool(session, "edit", &self.scratch.join("note.txt"))
            .await
            .map(|_| ())
    }

    async fn set_mode(
        &self,
        session: &str,
        mode: &str,
    ) -> Result<EffectiveProviderSettings, ExternalProviderRuntimeError> {
        self.client
            .set_setting(
                session.to_owned(),
                ProviderSettingRequest {
                    kind: ProviderSettingKind::Mode,
                    value: mode.to_owned(),
                    intent: SettingApplicationIntent::ExplicitChange,
                    expected_model: None,
                },
            )
            .await
    }

    pub(crate) async fn prompt_tool(
        &self,
        session: &str,
        kind: &str,
        path: &Path,
    ) -> Result<(ExternalProviderPromptOutcome, CancellationToken), ExternalProviderRuntimeError>
    {
        let edit = json!({"kind":kind,"locations":[{"path":path}]});
        let input = InputId::generate();
        let managed_cancellation = CancellationToken::new();
        self.client
            .submit_with_approval_dispatch_for_input(
                session.to_owned(),
                input.clone(),
                acp_client_runtime::ProviderTurnInput::Prompt(
                    session_event_model::ProviderSubmission::plain(vec![
                        session_event_model::PromptContent::text(edit.to_string())
                            .expect("text prompt"),
                    ]),
                ),
                PromptApprovalContext {
                    input,
                    binding_retirement: CancellationToken::new(),
                    managed_cancellation: managed_cancellation.clone(),
                },
                None,
            )
            .await
            .map(|outcome| (outcome, managed_cancellation))
    }

    fn receipt(&self) -> Value {
        serde_json::from_slice(&std::fs::read(&self.receipt).expect("receipt")).expect("JSON")
    }

    pub(crate) fn last_permission_reply(&self, session: &str) -> Value {
        let receipt = self.receipt();
        let answer = receipt
            .get("permissionAnswers")
            .and_then(Value::as_array)
            .and_then(|answers| answers.last())
            .expect("one permission reply for the prompt");
        assert_eq!(
            answer.get("sessionId").and_then(Value::as_str),
            Some(session)
        );
        answer
            .get("answer")
            .expect("permission reply payload")
            .clone()
    }

    async fn assert_managed_allowance(&self, session: &str) {
        let (outcome, cancellation) = self
            .prompt_tool(session, "edit", &self.scratch.join("note.txt"))
            .await
            .expect("the prompt reaches its terminal response");
        assert_eq!(
            self.last_permission_reply(session),
            json!({"outcome":{"outcome":"selected","optionId":"allow"}}),
            "an eligible grant selects the provider's allow-once option"
        );
        assert_eq!(outcome.stop_reason, StopReason::EndTurn);
        assert_eq!(outcome.permission_refusal_reason, None);
        assert!(
            !cancellation.is_cancelled(),
            "the allowed turn keeps running"
        );
    }

    async fn assert_managed_refusal(&self, session: &str, path: &Path) {
        let (outcome, cancellation) = self
            .prompt_tool(session, "edit", path)
            .await
            .expect("the prompt reaches its terminal response");
        assert_eq!(
            self.last_permission_reply(session),
            json!({"outcome":{"outcome":"cancelled"}}),
        );
        // The denial detail is pinned in `managed_permission_denial`.
        assert_eq!(
            outcome.permission_refusal_reason.as_ref().map(Reason::code),
            Some("approvalsUnavailableOnBuild")
        );
        assert!(
            cancellation.is_cancelled(),
            "the managed port cancels the refused turn"
        );
    }
}
