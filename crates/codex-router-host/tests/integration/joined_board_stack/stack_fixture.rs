//! One joined stack on one manual clock: real Tokio Central, one enrolled Mac's real message
//! system and SQLite outbox, the link tools over that Mac's front, and the served collaboration
//! API the CLI's own client calls on `/mcp/workspace`.
use std::{
    future::{Future, ready},
    os::unix::fs::PermissionsExt as _,
    pin::Pin,
    sync::Arc,
};

use central_link_client::WelcomeClockAnchor;
use collaboration_central_tokio::test_support::{
    MachineLinkFixture, start_production_link_fixture,
};
use collaboration_client::{
    CollaborationClient,
    central_tool_port::{
        CentralSubmission, CentralToolPayload, CentralToolPort, ItemRef, ItemView,
        PendingPostState, ReplyPayload, RequestStatus, WorkspaceAnswer, WorkspaceOperation,
        WorkspaceReply, WorkspaceRequest, WorkspaceResult,
    },
    switchboard_workspace_ports::{
        link_tool_result::{LinkToolOutput, LinkToolResult, OwnPendingPosts},
        thread_write_tools::ThreadCreateArguments,
    },
};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture,
    collaboration_application::{
        link_tool_operations::LinkToolOperations,
        message_operations::{MessageSessionDirectory, MessageSessionPresence, V0MessageAdmission},
    },
};
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use switchboard_central_link::DialAddress;
use switchboard_machine_core_store::{InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalStore};
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent,
    flush_clock::{FlushJitter, MachineFlushJitter, wake_for_mark},
    handover_notice::ManagedNoticePort,
    outbox_dispatch::FlushReport,
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};
use switchboard_message_system::{
    CloseReport, MessageFront,
    test_support::{
        AdmittedLocalSession, EPOCH, EnrolledFixtureMac, RunningFixtureMac, next_flush,
    },
};
use workspace_ids::{AreaId, ProjectId, RequestId, SessionId, SessionRef, ThreadId, WorkspaceId};

#[path = "session_bindings.rs"]
mod session_bindings;
use session_bindings::{BoardSessionBindings, seed_home_workspace};

/// The session that writes on the board; its name is also the fixture Mac's.
pub(super) const AUTHOR: &str = "board-author";
/// A second session on the same Mac, which must never see the author's own writes.
pub(super) const NEIGHBOUR: &str = "board-neighbour";
pub(super) const FIRST_POST: &str = "Opening the release thread";
/// More marks than a redial after a resumed link needs; past it the journey has stalled.
const FLUSH_MARKS_BEFORE_GIVING_UP: usize = 5;

/// The two sessions this Mac's admission knows.
struct BoardSessions;

impl MessageSessionDirectory for BoardSessions {
    fn lookup<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>> {
        Box::pin(ready(
            if [AUTHOR, NEIGHBOUR].contains(&session_id.as_str()) {
                MessageSessionPresence::KnownOnce
            } else {
                MessageSessionPresence::UnknownSession
            },
        ))
    }
}

/// The two sessions this Mac's inbox admits as local recipients.
struct BoardRecipients;

impl RecipientSessionDirectory for BoardRecipients {
    fn query_recipient_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(ready(
            if [AUTHOR, NEIGHBOUR].contains(&session_id.as_str()) {
                RecipientSessionAnswer::KnownOnce
            } else {
                RecipientSessionAnswer::UnknownSession
            },
        ))
    }
}

/// The joined stack and the board its author set up: a workspace this Mac may serve, with an
/// area, a project and one thread.
pub(super) struct JoinedBoardStack {
    pub(super) clock: Arc<ManualClock>,
    central: Option<MachineLinkFixture>,
    pub(super) mac: RunningFixtureMac,
    pub(super) api: ServedCollaborationApi,
    pub(super) client: CollaborationClient,
    pub(super) author: AdmittedLocalSession,
    pub(super) workspace: WorkspaceId,
    pub(super) project: ProjectId,
    pub(super) thread: ThreadId,
    anchor: WelcomeClockAnchor,
    application: collaboration_service::CollaborationApplication,
    directory: tempfile::TempDir,
    /// The fixture Mac's own root, holding its machine-local store.
    mac_root: std::path::PathBuf,
    /// The enrollment Central granted this Mac, for fresh bearers.
    enrollment: String,
}

/// A request ID unique to `case` and `index`, so cases never share a write.
pub(super) fn request(case: u8, index: u8) -> RequestId {
    format!("019f0000-0000-7000-8000-0000{case:02x}00ce{index:02x}")
        .parse()
        .unwrap()
}

pub(super) fn session(name: &str) -> SessionId {
    name.parse().unwrap()
}

/// Central's done answer inside a tool's output.
pub(super) fn done(output: &LinkToolOutput) -> &WorkspaceAnswer {
    let LinkToolResult::Answered {
        reply:
            ReplyPayload::Workspace(WorkspaceReply {
                result: WorkspaceResult::Done(answer),
                ..
            }),
    } = &output.result
    else {
        panic!("Central did not apply the request: {output:?}");
    };
    answer
}

/// The post bodies of Central's page inside a tool's output.
pub(super) fn page_bodies(output: &LinkToolOutput) -> Vec<String> {
    let WorkspaceAnswer::Page { items, .. } = done(output) else {
        panic!("Central did not answer with a page: {output:?}");
    };
    items
        .iter()
        .map(|item| match item {
            ItemView::Post(post) => post.body.as_str().to_owned(),
            other => panic!("a post page held {other:?}"),
        })
        .collect()
}

/// The states of the caller's own pending posts a read listed.
pub(super) fn pending_states(output: &LinkToolOutput) -> Vec<PendingPostState> {
    let Some(OwnPendingPosts::Listed { posts }) = &output.own_pending_posts else {
        panic!("the read listed no own pending posts: {output:?}");
    };
    posts.iter().map(|post| post.state.clone()).collect()
}

/// The status `request_status` answered.
pub(super) fn status(output: &LinkToolOutput) -> &RequestStatus {
    let LinkToolResult::Status { status, .. } = &output.result else {
        panic!("request_status answered no status: {output:?}");
    };
    status
}

impl JoinedBoardStack {
    /// Starts the stack for `case` and sets up its board; its thread is created through the
    /// `thread_create` tool.
    pub(super) async fn start(case: u8) -> Self {
        Self::start_with_notice_port(case, |_| None).await
    }

    /// Starts the stack for `case` with the managed session writer `notice_port` builds over the
    /// stack's clock, so the notices this Mac keeps are handed to a ready session.
    pub(super) async fn start_with_notice_port(
        case: u8,
        notice_port: impl FnOnce(Arc<ManualClock>) -> Option<Arc<dyn ManagedNoticePort>>,
    ) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
        let central = start_production_link_fixture(clock.clone()).await.unwrap();
        let workspace = request(case, 1).as_str().parse().unwrap();
        seed_home_workspace(&central, &workspace).await;
        let approval = request(case, 0).to_string();
        let granted = std::sync::OnceLock::new();
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            AUTHOR,
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine_id| {
                let central = &central;
                let granted = &granted;
                let workspace = &workspace;
                async move {
                    let (enrollment, bearer) = central
                        .grant_machine(machine_id.as_str(), &approval)
                        .await
                        .unwrap();
                    central
                        .allow_workspaces(machine_id.as_str(), std::slice::from_ref(workspace))
                        .await
                        .unwrap();
                    granted.set(enrollment.clone()).unwrap();
                    (
                        enrollment.parse().unwrap(),
                        switchboard_machine_enrollment::SecretValue::new(bearer).unwrap(),
                    )
                }
            },
        )
        .await;
        let enrollment = granted.into_inner().unwrap();
        let link = central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1);
        let bindings = Arc::new(BoardSessionBindings::default());
        let mac = enrolled
            .start_with_events(
                DialAddress::test_loopback(&link).unwrap(),
                clock.clone(),
                Arc::new(BoardRecipients),
                |events| {
                    let events = events.with_request_session_proofs(bindings.clone());
                    match notice_port(clock.clone()) {
                        Some(port) => events.with_managed_notice(move |_| port.clone()),
                        None => events,
                    }
                },
            )
            .await;
        let mac_root = enrolled.root().to_owned();
        let anchor = WelcomeClockAnchor {
            central_time: clock.utc_now(),
            observed_at: clock.monotonic_now(),
        };
        let machine = enrolled.address.machine_id.clone();
        bindings
            .register(&central, &mac, &machine, &workspace, [AUTHOR, NEIGHBOUR])
            .await;
        let author = AdmittedLocalSession::admitted_by_local_session_directory(SessionRef {
            machine_id: machine.clone(),
            session_id: session(AUTHOR),
        });
        let link_tools = LinkToolOperations::new(
            Arc::new(V0MessageAdmission::new(machine, Arc::new(BoardSessions))),
            Arc::new(mac.front.clone()),
            clock.clone(),
        );
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let application = ApplicationFixture::new(
            "00000000-0000-4000-8000-000000000521",
            "00000000-0000-4000-8000-000000000522",
        )
        .unwrap()
        .build()
        .with_link_tools(link_tools);
        let api = ServedCollaborationApi::start(directory.path(), application.clone()).unwrap();
        let client = api.client("joined-board-stack").await.unwrap();
        let (area, project) = seed_board(&mac.front, &author, &workspace, case).await;
        let created = client
            .thread_create(ThreadCreateArguments {
                caller_session_id: session(AUTHOR),
                workspace_id: workspace.clone(),
                area_id: area.clone(),
                title: "Release 0.2".to_owned().try_into().unwrap(),
                body: FIRST_POST.to_owned().try_into().unwrap(),
                addressees: vec![],
                request_id: Some(request(case, 4)),
            })
            .await
            .unwrap();
        let WorkspaceAnswer::Created {
            item: ItemRef::Thread(thread),
            ..
        } = done(&created)
        else {
            panic!("thread_create did not create a thread: {created:?}");
        };
        let thread = thread.clone();
        Self {
            clock,
            central: Some(central),
            mac,
            api,
            client,
            author,
            workspace,
            project,
            thread,
            anchor,
            application,
            directory,
            mac_root,
            enrollment,
        }
    }

    /// Renews this Mac's bearer with a fresh grant from Central at the current time, as
    /// sign-in would, so a journey that runs past the bearer's lifetime keeps its link.
    pub(super) async fn renew_mac_credential(&self) {
        let Some(central) = self.central.as_ref() else {
            panic!("Central was stopped");
        };
        let bearer = central
            .grant_machine_token(
                &self.author.address().machine_id.to_string(),
                &self.enrollment,
            )
            .await
            .unwrap();
        self.mac
            .refresh
            .renew(switchboard_machine_enrollment::SecretValue::new(bearer).unwrap());
    }

    /// This Mac's machine-local store, where its inbox keeps what Central offered.
    pub(super) async fn mac_inbox(&self) -> InboxStore {
        InboxStore::new(
            MachineLocalStore::open(&self.mac_root.join(MACHINE_LOCAL_DATABASE))
                .await
                .unwrap(),
        )
    }

    /// Path to this Mac's `machine_local.sqlite` database file on disk.
    pub(super) fn mac_database_path(&self) -> std::path::PathBuf {
        self.mac_root.join(MACHINE_LOCAL_DATABASE)
    }

    /// Runs one guarded SQL write statement against Central's organization store, for O2
    /// fault-isolation scenarios that inject a damaged stored record.
    pub(super) async fn mutate_central_row(
        &self,
        sql: &'static str,
        args: Vec<central_storage::SqlValue>,
    ) {
        let Some(central) = self.central.as_ref() else {
            panic!("Central was stopped");
        };
        let runtime = central
            .host
            .central(&central.organization_id)
            .await
            .unwrap();
        let outcome = runtime
            .runtime()
            .statement_host()
            .run_batch(central_storage::StatementBatch {
                statements: vec![central_storage::GuardedStatement {
                    statement: central_storage::Statement { sql, args },
                    expect: central_storage::RowExpectation::Exactly(1),
                }],
                alarm: central_storage::AlarmUpdate::Unchanged,
            })
            .await
            .unwrap();
        assert!(
            matches!(outcome, central_storage::BatchOutcome::Applied { .. }),
            "Central fixture mutation was not applied: {outcome:?}"
        );
    }

    /// Reads Central's own organization store, for evidence no tool returns.
    pub(super) async fn read_central(
        &self,
        sql: &'static str,
    ) -> Vec<Vec<central_storage::SqlValue>> {
        let Some(central) = self.central.as_ref() else {
            panic!("Central was stopped");
        };
        let runtime = central
            .host
            .central(&central.organization_id)
            .await
            .unwrap();
        runtime
            .runtime()
            .statement_host()
            .read(central_storage::Statement { sql, args: vec![] })
            .await
            .unwrap()
            .rows
    }

    /// Reads Central's workspace SQLite store read-only, for IDs no read tool surfaces yet
    /// (such as `workspace_deliverable_dependencies.dependency_id`).
    pub(super) async fn read_workspace_rows(
        &self,
        sql: &'static str,
    ) -> Vec<sqlx::sqlite::SqliteRow> {
        let Some(central) = self.central.as_ref() else {
            panic!("Central was stopped");
        };
        let path = central
            .root_path()
            .join("modern")
            .join("workspace-stores")
            .join(format!("{}.sqlite", self.workspace));
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .read_only(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        let rows = sqlx::query(sql).fetch_all(&pool).await.unwrap();
        pool.close().await;
        rows
    }

    /// Runs a read-only `WorkspaceOperation` through the Central port as the author and returns
    /// Central's raw `WorkspaceResult` (including `NotFound` after removals).
    pub(super) async fn read_in_workspace_result(
        &self,
        operation: WorkspaceOperation,
    ) -> WorkspaceResult {
        let submission = self
            .mac
            .front
            .submit(
                &self.author,
                CentralToolPayload::Workspace(WorkspaceRequest {
                    request_id: None,
                    workspace_id: Some(self.workspace.clone()),
                    operation,
                }),
            )
            .await
            .unwrap();
        let CentralSubmission::Answered(ReplyPayload::Workspace(WorkspaceReply { result, .. })) =
            submission
        else {
            panic!("Central did not answer the read request: {submission:?}");
        };
        result
    }

    /// Runs a read-only `WorkspaceOperation` through the Central port as the author, expecting
    /// `WorkspaceResult::Done`.
    pub(super) async fn read_in_workspace(&self, operation: WorkspaceOperation) -> WorkspaceAnswer {
        let result = self.read_in_workspace_result(operation).await;
        let WorkspaceResult::Done(answer) = result else {
            panic!("Central did not answer Done for the read request: {result:?}");
        };
        answer
    }

    /// Moves the clock to this Mac's wake for `mark` and answers the flush custody reports.
    pub(super) async fn flush_at(&mut self, mark: SyncTime) -> FlushReport {
        let wake = wake_for_mark(
            self.anchor,
            mark,
            MachineFlushJitter::new(&self.author.address().machine_id).jitter_millis(mark),
        );
        self.clock.not_due_check_now(wake).await;
        move_clock(&self.clock, wake);
        next_flush(&mut self.mac.events).await
    }

    /// The next flush custody reports that ends a write, passing over link failures and empty
    /// flushes while Central is unreachable.
    pub(super) async fn next_ending(&mut self) -> FlushReport {
        loop {
            match self.mac.events.recv().await {
                Some(CustodyTaskEvent::Flush(report)) if !report.ended.is_empty() => {
                    return report;
                }
                Some(_) => {}
                None => panic!("custody stopped before it ended a write"),
            }
        }
    }

    /// One raw MCP `tools/call` over HTTP to `/mcp/workspace` on a loopback listener serving
    /// the same application; answers the JSON-RPC response.
    pub(super) async fn raw_workspace_call(
        &self,
        tool: &str,
        arguments: serde_json::Value,
    ) -> serde_json::Value {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let config = collaboration_mcp::CollaborationApiConfig {
            application: self.application.clone(),
            service_directory: self.directory.path().to_owned(),
            native_definitions: None,
            router_executable_check: Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                collaboration_protocol::RouterExecutableRelation::Match,
            )),
            concurrent_requests: collaboration_mcp::DEFAULT_CONCURRENT_REQUESTS,
            shutdown: shutdown.clone(),
        };
        let api = collaboration_mcp::collaboration_api_router(
            &config,
            collaboration_mcp::CollaborationApiListener::LoopbackTcp {
                address,
                proxy_authority: None,
            },
        );
        let serving = tokio::spawn(collaboration_mcp::serve_collaboration_api(
            listener,
            api,
            shutdown.clone(),
        ));
        let response = reqwest::Client::new()
            .post(format!(
                "http://{address}{}",
                collaboration_protocol::WORKSPACE_MCP_PATH
            ))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-11-25")
            .json(
                &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":tool,"arguments":arguments}}),
            )
            .send()
            .await
            .unwrap();
        let answer = response.json().await.unwrap();
        shutdown.cancel();
        serving.await.unwrap().unwrap();
        answer
    }

    /// Flushes at `mark`, then at each later minute mark, until custody's flush answers a
    /// write. A flush made while the link is still redialling answers nothing and keeps the
    /// write for the next mark.
    pub(super) async fn flush_until_answered(&mut self, mark: SyncTime) -> FlushReport {
        let mut mark = mark;
        for _ in 0..FLUSH_MARKS_BEFORE_GIVING_UP {
            let report = self.flush_at(mark).await;
            if !report.answered.is_empty() {
                return report;
            }
            mark = mark.after(std::time::Duration::from_secs(60));
        }
        panic!("no flush answered a write within {FLUSH_MARKS_BEFORE_GIVING_UP} marks");
    }

    /// Applies `operation` in the board's workspace as its author, through the Central port,
    /// for setup no tool performs.
    pub(super) async fn apply_in_workspace(
        &self,
        request_id: RequestId,
        operation: WorkspaceOperation,
    ) -> WorkspaceAnswer {
        apply_through_port(
            &self.mac.front,
            &self.author,
            request_id,
            Some(self.workspace.clone()),
            operation,
        )
        .await
    }

    /// Interrupts Central's machine link, as an outage would: the Mac's socket closes and its
    /// dials are refused, while Central keeps its stores.
    pub(super) async fn interrupt_central(&mut self) {
        let Some(central) = self.central.as_mut() else {
            panic!("Central was stopped");
        };
        central.interrupt_link().await.unwrap();
    }

    /// Serves Central's machine link again at its address, over the same stores; the Mac
    /// redials on its own once its clock reaches the retry.
    pub(super) async fn resume_central(&mut self) {
        let Some(central) = self.central.as_mut() else {
            panic!("Central was stopped");
        };
        central.resume_link().await.unwrap();
    }

    /// Restarts Central from its stores on disk: the host and every store close, and a new host
    /// opens over the same SQLite files at the same address. The Mac redials on its own once its
    /// clock reaches the retry.
    pub(super) async fn restart_central(&mut self) {
        let Some(central) = self.central.as_mut() else {
            panic!("Central was stopped");
        };
        central.restart_host().await.unwrap();
    }

    /// Closes Central, so the Mac's link can no longer reach it.
    pub(super) async fn stop_central(&mut self) {
        if let Some(central) = self.central.take() {
            central.close().await.unwrap();
        }
    }

    pub(super) async fn close(mut self) {
        let central = self.central.take();
        self.api.stop().await.unwrap();
        assert_eq!(self.mac.system.close().await, CloseReport::Closed);
        if let Some(central) = central {
            central.close().await.unwrap();
        }
    }
}

pub(super) fn move_clock(clock: &ManualClock, deadline: ClockInstant) {
    clock
        .advance(deadline.saturating_duration_since(clock.monotonic_now()))
        .unwrap();
}

/// A workspace, its allowance for this Mac, an area and a project, through the Central port
/// where no tool creates them.
async fn seed_board(
    front: &MessageFront,
    author: &AdmittedLocalSession,
    workspace: &WorkspaceId,
    case: u8,
) -> (AreaId, ProjectId) {
    let submit = |request_id, workspace: Option<WorkspaceId>, operation| {
        apply_through_port(front, author, request_id, workspace, operation)
    };
    let WorkspaceAnswer::Created {
        item: ItemRef::Area(area),
        ..
    } = submit(
        request(case, 2),
        Some(workspace.clone()),
        WorkspaceOperation::CreateArea {
            name: "Releases".to_owned().try_into().unwrap(),
            description: "Release coordination".to_owned().try_into().unwrap(),
        },
    )
    .await
    else {
        panic!("Central did not create an area");
    };
    let WorkspaceAnswer::Created {
        item: ItemRef::Project(project),
        ..
    } = submit(
        request(case, 3),
        Some(workspace.clone()),
        WorkspaceOperation::CreateProject {
            area_id: area.clone(),
            title: "Release 0.2".to_owned().try_into().unwrap(),
            description: "Ship the release".to_owned().try_into().unwrap(),
            lead: None,
        },
    )
    .await
    else {
        panic!("Central did not create a project");
    };
    (area, project)
}

/// One workspace request through this Mac's Central port, answered at once; for setup no tool
/// performs.
async fn apply_through_port(
    front: &MessageFront,
    author: &AdmittedLocalSession,
    request_id: RequestId,
    workspace_id: Option<WorkspaceId>,
    operation: WorkspaceOperation,
) -> WorkspaceAnswer {
    let submission = front
        .submit(
            author,
            CentralToolPayload::Workspace(WorkspaceRequest {
                request_id: Some(request_id),
                workspace_id,
                operation,
            }),
        )
        .await
        .unwrap();
    let CentralSubmission::Answered(ReplyPayload::Workspace(WorkspaceReply {
        result: WorkspaceResult::Done(answer),
        ..
    })) = submission
    else {
        panic!("Central did not apply the setup request: {submission:?}");
    };
    answer
}
