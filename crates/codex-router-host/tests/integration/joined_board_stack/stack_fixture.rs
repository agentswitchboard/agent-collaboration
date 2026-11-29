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
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_machine_link_fixture};
use collaboration_client::{
    CollaborationClient,
    central_tool_port::{
        CentralSubmission, CentralToolPayload, CentralToolPort, ItemRef, ReplyPayload,
        WorkspaceAnswer, WorkspaceOperation, WorkspaceReply, WorkspaceRequest, WorkspaceResult,
    },
    switchboard_workspace_ports::{
        link_tool_result::{LinkToolOutput, LinkToolResult},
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
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent,
    flush_clock::{FlushJitter, MachineFlushJitter, wake_for_mark},
    outbox_dispatch::FlushReport,
};
use switchboard_message_system::{
    CloseReport, MessageFront,
    test_support::{
        AdmittedLocalSession, EPOCH, EnrolledFixtureMac, KnownRecipient, RunningFixtureMac,
        next_flush,
    },
};
use workspace_ids::{AreaId, ProjectId, RequestId, SessionId, SessionRef, ThreadId, WorkspaceId};

/// The session that writes on the board; its name is also the fixture Mac's.
pub(super) const AUTHOR: &str = "board-author";
/// A second session on the same Mac, which must never see the author's own writes.
pub(super) const NEIGHBOUR: &str = "board-neighbour";
pub(super) const FIRST_POST: &str = "Opening the release thread";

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

impl JoinedBoardStack {
    /// Starts the stack for `case` and sets up its board; its thread is created through the
    /// `thread_create` tool.
    pub(super) async fn start(case: u8) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
        let central = start_machine_link_fixture(clock.clone()).await.unwrap();
        let approval = request(case, 0).to_string();
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            AUTHOR,
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine_id| {
                let central = &central;
                async move {
                    let (enrollment, bearer) = central
                        .grant_machine(machine_id.as_str(), &approval)
                        .await
                        .unwrap();
                    (
                        enrollment.parse().unwrap(),
                        switchboard_machine_enrollment::SecretValue::new(bearer).unwrap(),
                    )
                }
            },
        )
        .await;
        let link = central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1);
        let mac = enrolled
            .start(
                DialAddress::test_loopback(&link).unwrap(),
                clock.clone(),
                Arc::new(KnownRecipient(session(AUTHOR))),
                None,
            )
            .await;
        let anchor = WelcomeClockAnchor {
            central_time: clock.utc_now(),
            observed_at: clock.monotonic_now(),
        };
        let machine = enrolled.address.machine_id.clone();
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
        let (workspace, area, project) = seed_board(&central, &mac.front, &author, case).await;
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
        }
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
    central: &MachineLinkFixture,
    front: &MessageFront,
    author: &AdmittedLocalSession,
    case: u8,
) -> (WorkspaceId, AreaId, ProjectId) {
    let submit = |request_id, workspace: Option<WorkspaceId>, operation| async move {
        let submission = front
            .submit(
                author,
                CentralToolPayload::Workspace(WorkspaceRequest {
                    request_id: Some(request_id),
                    workspace_id: workspace,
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
            panic!("Central did not apply the seed request: {submission:?}");
        };
        answer
    };
    let WorkspaceAnswer::WorkspaceCreated { workspace } = submit(
        request(case, 1),
        None,
        WorkspaceOperation::CreateWorkspace {
            name: "Release board".to_owned().try_into().unwrap(),
        },
    )
    .await
    else {
        panic!("Central did not create the workspace");
    };
    let workspace = workspace.workspace_id;
    central
        .allow_workspaces(
            &author.address().machine_id.to_string(),
            std::slice::from_ref(&workspace),
        )
        .await
        .unwrap();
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
    (workspace, area, project)
}
