//! Exercise the Host conversation operations and save what the model saw.
use super::*;

impl WholeWay {
    pub(super) fn endpoint(&self, program: &str) -> EndpointRef {
        EndpointRef {
            service_id: self.runtime.service_id().clone(),
            endpoint_id: format!("{program}-local").try_into().expect("endpoint"),
        }
    }

    /// `conversation_create` of the Host's own tool server, called by the Lead.
    pub(super) async fn create(&self, program: &str) -> SessionRef {
        match self.try_create(program).await {
            Ok(ConversationCreateOutcome::Created { target, .. }) => target,
            other => panic!("{program} did not start: {other:?}"),
        }
    }

    pub(super) async fn try_create(
        &self,
        program: &str,
    ) -> Result<ConversationCreateOutcome, ConversationClientError> {
        let is_codex = program == "codex";
        let endpoint = self.endpoint(program);
        let input = ConversationCreateInput {
            session_kind: None,
            operation_id: OperationId::generate(),
            endpoint: endpoint.clone(),
            working_directory: self.work.clone(),
            access: RouterAccess::WorkspaceWrite,
            created_by: self.lead.clone().into(),
            approver: None,
            generation: None,
            model: is_codex.then(|| "gpt-5.6-sol".to_owned()),
            mode: (!is_codex).then(|| "auto".to_owned()),
            effort: is_codex.then(|| "medium".to_owned()),
            fast: None,
            fork: None,
            root_message_id: None,
            work_roots: Vec::new(),
            full_access_approval_id: None,
        };
        let create = async {
            ConversationClient::connect(&self.access, &endpoint)
                .await
                .expect("endpoint is served")
                .create(input, STEP)
                .await
        };
        self.guard.during(create).await
    }

    /// Codex's server ends and another one starts, which has no thread loaded.
    pub(super) async fn codex_starts_again(&mut self) {
        self.runtime
            .backend_unavailable(
                ready_at(),
                "it ended".to_owned().try_into().expect("reason"),
            )
            .expect("the Host knows that Codex ended");
        self.codex.server.kill().await.expect("Codex ends");
        std::fs::remove_file(&self.codex.socket).expect("its socket");
        self.codex.server = app_server(
            &self.codex.program,
            &self.codex.home,
            &self.work,
            &self.codex.socket,
        );
        self.codex.listens(self.clock.as_ref()).await;
        self.codex.serve(&mut self.runtime).await;
    }

    /// `conversation load`, asked for by the Lead.
    pub(super) async fn load(&self, target: &SessionRef) {
        let input = ConversationLoadInput {
            operation_id: (target.endpoint != self.endpoint("codex")).then(OperationId::generate),
            target: target.clone(),
            working_directory: self.work.clone(),
            requested_by: self.lead.clone().into(),
            approver: None,
            access: RouterAccess::WorkspaceWrite,
            generation: None,
        };
        let load = async {
            ConversationClient::connect(&self.access, &target.endpoint)
                .await
                .expect("endpoint is served")
                .load(input, STEP)
                .await
        };
        let loaded = self.guard.during(load).await;
        assert!(
            matches!(loaded, Ok(ConversationOperationResult::Completed { .. })),
            "{loaded:?}"
        );
    }

    /// One turn in which the model asks for `calls`, one after the other.
    pub(super) async fn turn(
        &self,
        program: &str,
        target: &SessionRef,
        mut calls: Vec<Value>,
    ) -> Turn {
        if program == "codex" {
            calls.insert(0, json!({"script": LIST_CODEX_TOOLS}));
        }
        let planned = calls.len();
        self.model.plan(calls);
        let ended = self.prompt(program, target, OperationId::generate()).await;
        self.keep(target);
        assert!(
            matches!(ended, Ok(ConversationOperationResult::Completed { .. })),
            "{program}: {ended:?}; {:?}",
            self.model.results()
        );
        let mut results = self.model.results();
        assert_eq!(results.len(), planned, "{program}: {results:?}");
        if program == "codex" {
            results.remove(0);
        }
        Turn {
            servers: self.model.offered_servers(),
            results,
        }
    }

    /// The Lead's prompt `go`, however it ends. Codex names its turns itself.
    pub(super) async fn prompt(
        &self,
        program: &str,
        target: &SessionRef,
        operation: OperationId,
    ) -> Result<ConversationOperationResult, ConversationClientError> {
        let input = ConversationPromptInput {
            operation_id: (program != "codex").then_some(operation),
            target: target.clone(),
            working_directory: (program == "codex").then(|| self.work.clone()),
            requested_by: self.lead.clone().into(),
            approver: None,
            message: PublicPromptContent::Agent {
                sender: self.lead.clone(),
                text: "go".to_owned().try_into().expect("text"),
            },
            effort: None,
            generation: None,
            delivery: collaboration_protocol::MessageDelivery::default(),
        };
        let prompt = async {
            ConversationClient::connect(&self.access, &target.endpoint)
                .await
                .expect("endpoint is served")
                .prompt(input, STEP, CancellationToken::new())
                .await
        };
        self.guard.during(prompt).await
    }

    /// Writes what the model was sent and what the calls gave back, for the one who judges.
    pub(super) fn keep(&self, target: &SessionRef) {
        let session = format!(
            "{}.{}",
            String::from(target.endpoint.endpoint_id.clone()),
            String::from(target.session_id.clone())
        );
        let folder = declared("WHOLE_WAY_OUTPUT");
        let case = case();
        let requests: String = self
            .model
            .requests()
            .iter()
            .map(|request| format!("{request}\n"))
            .collect();
        std::fs::write(
            folder.join(format!("{case}.{session}.requests.jsonl")),
            requests,
        )
        .expect("raw requests");
        let summary = json!({
            "offeredServers": self.model.offered_servers(),
            "offeredTools": self.model.offered(),
            "results": self.model.results(),
            "portsConnectedTo": self.guard.seen(),
            "portOfThisHost": self.router_port,
        });
        std::fs::write(
            folder.join(format!("{case}.{session}.seen.json")),
            serde_json::to_vec_pretty(&summary).expect("summary"),
        )
        .expect("summary");
    }
}
