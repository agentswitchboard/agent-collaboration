//! Drive the native peer and collect scheduled prompt outcomes.
use super::*;

impl Server {
    pub(super) async fn receive(&mut self) -> Value {
        let frame = self.0.next().await.unwrap().unwrap();
        serde_json::from_str(frame.to_text().unwrap()).unwrap()
    }

    pub(super) async fn send(&mut self, message: Value) {
        let frame = Message::text(message.to_string());
        self.0.send(frame).await.unwrap();
    }

    pub(super) async fn request(&mut self, method: &str) -> Value {
        let request = self.receive().await;
        assert_eq!(request["method"], method);
        request
    }

    pub(super) async fn reply(&mut self, request: &Value, result: Value) {
        self.send(json!({"id":request["id"],"result":result})).await;
    }

    pub(super) async fn reject(&mut self, request: &Value, message: &str) {
        self.send(json!({"id":request["id"],"error":{"code":-32600,"message":message}}))
            .await;
    }

    pub(super) async fn read(&mut self) -> Value {
        let read = self.request("thread/read").await;
        let params = json!({"threadId":THREAD,"includeTurns":false});
        assert_eq!(read["params"], params);
        read
    }

    pub(super) async fn resume(&mut self, status: &str) -> Value {
        let read = self.read().await;
        if status == "missing" {
            self.reject(&read, &format!("thread not loaded: {THREAD}"))
                .await;
        } else {
            self.reply(&read, thread(status)).await;
        }
        let resume = self.request("thread/resume").await;
        assert_eq!(resume["params"], json!({"threadId":THREAD}));
        resume
    }

    pub(super) async fn accept_turn(&mut self, reports: &Reports) {
        let start = self.request("turn/start").await;
        reports.check(1, &[]);
        let params = &start["params"];
        assert_eq!(params["threadId"], THREAD);
        assert_eq!(params["input"], json!([{"type":"text","text":TEXT}]));
        let id = params["clientUserMessageId"].as_str().unwrap();
        assert_eq!(uuid::Uuid::parse_str(id).unwrap().get_version_num(), 7);
        self.reply(&start, json!({"turn":{"id":TURN}})).await;
    }

    pub(super) async fn unanswered(&mut self, message: &str) {
        assert_eq!(
            self.receive().await,
            json!({"id":0,"error":{"code":-32000,"message":message}})
        );
    }
}

impl Fixture {
    pub(super) fn approvals(&self) -> NativeApprovalPeer {
        NativeApprovalPeer::attach(self.runner.holder.approvals(), self.clock.clone())
    }
    pub(super) fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("sock-")
            .tempdir_in("/tmp")
            .unwrap();
        let path = root.path().join("n");
        let listener = UnixListener::bind(&path).unwrap();
        let backend = test_support::backend(root.path().to_owned(), path, schemas());
        let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
        let runner = NativeScheduledPromptRunner::new(backend, Arc::default(), clock.clone());
        let runner = Arc::new(runner);
        Self {
            root,
            listener,
            runner,
            clock,
            reports: Arc::default(),
        }
    }

    pub(super) fn spawn(&self) -> Task {
        let runner = self.runner.clone();
        let reports = self.reports.clone();
        tokio::spawn(async move { runner.try_execute(THREAD, TEXT, reports.as_ref()).await })
    }

    pub(super) async fn server(&self) -> Server {
        let (stream, _) = self.listener.accept().await.unwrap();
        let mut server = Server(tokio_tungstenite::accept_async(stream).await.unwrap());
        let init = server.request("initialize").await;
        server.reply(&init, json!({})).await;
        server.request("initialized").await;
        server
    }

    pub(super) async fn ready(&self, status: &str) -> (Task, Server) {
        let task = self.spawn();
        let mut server = self.server().await;
        let resume = server.resume(status).await;
        server.reply(&resume, thread("idle")).await;
        (task, server)
    }

    pub(super) async fn started(&self, status: &str) -> (Task, Server) {
        let (task, mut server) = self.ready(status).await;
        server.accept_turn(&self.reports).await;
        (task, server)
    }

    pub(super) async fn check(&self, task: Task, marks: usize, expected: &[Outcome]) {
        assert_eq!(task.await.unwrap(), ScheduledPromptTierOutcome::Handled);
        self.reports.check(marks, expected);
        assert!(self.runner.active_threads.lock().unwrap().is_empty());
    }

    pub(super) async fn terminal(&self, task: Task, outcome: Outcome) {
        self.check(task, 1, &[accepted(), outcome]).await;
    }

    pub(super) async fn held(&self) -> Server {
        let scope = format!("session-{OTHER}");
        let scratch = self.root.path().join("scratch").join(&scope);
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700)).unwrap();
        let admission = self.runner.backend.gate.acquire().unwrap();
        let (connection, mut server) =
            tokio::join!(Connection::connect(admission.backend_path()), self.server());
        let actor = json!({"endpoint":self.runner.backend.endpoint,"sessionId":OTHER});
        let cwd = self.root.path();
        let inputs = SessionSetupInputs {
            actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
            connection: connection.unwrap(),
            schemas: admission.schemas().unwrap(),
            generation: admission.generation().clone(),
            params: json!({"cwd":cwd,"mcpServers":[],"_meta":{"codexRouter":{
                "model":"fixture","effort":"medium","access":"workspace-write","createdBy":actor,"approver":actor,
                "scratchScope":scope,"scratchPath":scratch
            }}}),
            operation_id: None,
            recorder: Arc::new(AcceptingConversationRecorder),
            scratch_scopes: Arc::new(crate::OpenScratchScopes::new()),
        };
        let mut catalog = AcpSchemaCatalog::load().unwrap();
        let (binding, ()) = tokio::join!(AcpSessionBinding::create(&mut catalog, inputs), async {
            let request = server.request("thread/start").await;
            server
                .reply(
                    &request,
                    json!({"model":"fixture","cwd":cwd,"thread":{"id":THREAD,"cwd":cwd}}),
                )
                .await;
        });
        self.runner.holder.hold(binding.unwrap());
        server
    }
}
