//! The link family: each Central-backed tool becomes exactly one request on the shared port.
//!
//! The family is built from the caller admission, the port and the injected clock only, so it
//! can reach Central and nothing else. It maps a tool's inputs to its one request, submits it,
//! and returns one closed result with its wording.
use std::sync::Arc;

use central_tool_port::{
    AdmittedLocalSession, CentralSubmission, CentralToolPayload, CentralToolPort, LinkRefusal,
    MessageCallerRefusal, RequestId, RequestScope, WorkspaceOperation, WorkspaceRequest,
};
use router_clock::RuntimeClock;
use switchboard_coordination_ports::message_tools::{MessageToolRefusal, SessionId};
use switchboard_workspace_ports::inbox_tools::{InboxAcknowledgeArguments, InboxFetchArguments};
use switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult};
use switchboard_workspace_ports::outgoing_write_tools::RequestStatusArguments;
use switchboard_workspace_ports::thread_write_tools::{
    ThreadCreateArguments, ThreadJoinArguments, ThreadLeaveArguments, ThreadPostArguments,
    ThreadResolveArguments,
};
use switchboard_workspace_ports::work_trail_write_tools::{
    ProposeOwnerDecisionArguments, WorkTrailAddArguments,
};
use switchboard_workspace_ports::workspace_list_tools::{
    AreaListArguments, PostListArguments, PostSearchArguments, ProjectListArguments,
    ThreadListArguments, WorkTrailShowArguments, WorkspaceListArguments,
};
use switchboard_workspace_ports::workspace_list_tools::{ListCursor, PostScope};
use switchboard_workspace_ports::workspace_tools::{
    PostShowArguments, ProjectShowArguments, ThreadShowArguments,
};
use switchboard_workspace_ports::workspace_write_tools::{
    AreaCreateArguments, ProjectCreateArguments,
};

use super::link_answers::{link_tool_output, read_output_with_own_posts};
use super::message_operations::MessageCallerAdmission;
use super::request_id_mint::mint_request_id;
use link_tool_requests::{
    area_create_request, area_list_request, inbox_acknowledge_request, inbox_fetch_request,
    post_list_request, post_search_request, post_show_request, project_create_request,
    project_list_request, project_show_request, thread_create_request, thread_join_request,
    thread_leave_request, thread_list_request, thread_post_request, thread_resolve_request,
    thread_show_request, work_trail_add_request, work_trail_show_request, workspace_list_request,
};
use own_pending_posts::{OwnPostsInRead, own_pending_posts};

#[path = "link_tool_board_writes.rs"]
mod board_writes;
#[path = "link_tool_requests.rs"]
mod link_tool_requests;
#[path = "link_tool_notice_cadence.rs"]
mod notice_cadence;
#[path = "link_tool_own_posts.rs"]
mod own_pending_posts;
#[path = "link_tool_relation_writes.rs"]
mod relation_writes;

struct LinkToolServices {
    admission: Arc<dyn MessageCallerAdmission>,
    central: Arc<dyn CentralToolPort>,
    /// Stamps a fresh write ID when the caller sent none.
    clock: Arc<dyn RuntimeClock>,
}

/// The collaboration application's Central-backed tools, configured by the Host's composition.
#[derive(Clone, Default)]
pub struct LinkToolOperations(Option<Arc<LinkToolServices>>);

impl LinkToolOperations {
    pub fn new(
        admission: Arc<dyn MessageCallerAdmission>,
        central: Arc<dyn CentralToolPort>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self(Some(Arc::new(LinkToolServices {
            admission,
            central,
            clock,
        })))
    }

    /// `thread_show`: one immediate workspace Show of the thread itself, with the caller's own
    /// posts to it still on their way (R1, R9).
    pub async fn show_thread(&self, input: ThreadShowArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let shown = OwnPostsInRead::Thread {
            workspace_id: input.workspace_id.clone(),
            thread_id: input.thread_id.clone(),
        };
        self.read_with_own_posts(caller, thread_show_request(input), shown, None)
            .await
    }

    /// `project_show`: one immediate workspace Show of the project (R1).
    pub async fn show_project(&self, input: ProjectShowArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, project_show_request(input)).await
    }

    /// `post_show`: one immediate workspace Show of the post (R1).
    pub async fn show_post(&self, input: PostShowArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, post_show_request(input)).await
    }

    /// `thread_list`: one immediate List of threads (R1).
    pub async fn list_threads(&self, input: ThreadListArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, thread_list_request(input)).await
    }

    /// `post_list`: one immediate List of posts in a workspace, area or thread scope (R1). A
    /// workspace or thread page lists the caller's own posts there still on their way (R9); an
    /// area page does not, as the outbox does not know a thread's area.
    pub async fn list_posts(&self, input: PostListArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let shown = match &input.scope {
            PostScope::Workspace => Some(OwnPostsInRead::Workspace {
                workspace_id: input.workspace_id.clone(),
            }),
            PostScope::Thread { thread_id } => Some(OwnPostsInRead::Thread {
                workspace_id: input.workspace_id.clone(),
                thread_id: thread_id.clone(),
            }),
            PostScope::Area { .. } => None,
        };
        let page_from = input.cursor;
        let request = post_list_request(input);
        match shown {
            Some(shown) => {
                self.read_with_own_posts(caller, request, shown, Some(page_from))
                    .await
            }
            None => self.workspace(caller, request).await,
        }
    }

    /// `post_search`: one immediate List of the posts that contain the text (R1).
    pub async fn search_posts(&self, input: PostSearchArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, post_search_request(input)).await
    }

    /// `work_trail_show`: one immediate List of the project's work log (R1).
    pub async fn show_work_trail(&self, input: WorkTrailShowArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, work_trail_show_request(input)).await
    }

    /// `workspace_list`: one immediate List of the workspaces this Mac may serve (D79).
    pub async fn list_workspaces(&self, input: WorkspaceListArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, workspace_list_request(input)).await
    }

    /// `thread_resolve`: one immediate ResolveThread whose closing post is the reason (R1, R6).
    pub async fn resolve_thread(&self, input: ThreadResolveArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            thread_resolve_request(input, request_id)
        })
        .await
    }

    /// `thread_leave`: one immediate LeaveThread (R1, R6).
    pub async fn leave_thread(&self, input: ThreadLeaveArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            thread_leave_request(input, request_id)
        })
        .await
    }

    /// `thread_create`: one immediate CreateThread in an area; the caller becomes a participant
    /// (R4, D1).
    pub async fn create_thread(&self, input: ThreadCreateArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            thread_create_request(input, request_id)
        })
        .await
    }

    /// `thread_join`: one immediate JoinThread (R4, D1).
    pub async fn join_thread(&self, input: ThreadJoinArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            thread_join_request(input, request_id)
        })
        .await
    }

    /// `work_trail_add`: one immediate WorkLogAdd in the project's work log (R4, D1).
    pub async fn add_work_trail_entry(&self, input: WorkTrailAddArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            work_trail_add_request(input, request_id)
        })
        .await
    }

    pub async fn propose_owner_decision(
        &self,
        input: ProposeOwnerDecisionArguments,
    ) -> LinkToolOutput {
        self.write(input.caller_session_id, input.request_id, |request_id| {
            WorkspaceRequest {
                request_id: Some(request_id),
                workspace_id: Some(input.workspace_id),
                operation: WorkspaceOperation::ProposeOwnerDecision { draft: input.draft },
            }
        })
        .await
    }

    /// `inbox_fetch`: one immediate read of the workspace's unread changes (R4, D1, 2A).
    pub async fn fetch_inbox(&self, input: InboxFetchArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, inbox_fetch_request(input)).await
    }

    /// `inbox_acknowledge`: one immediate MarkRead of the inbox or a thread (R4, D1, 2A).
    pub async fn acknowledge_inbox(&self, input: InboxAcknowledgeArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            inbox_acknowledge_request(input, request_id)
        })
        .await
    }

    /// `area_list`: one immediate List of the workspace's areas (R4, D1).
    pub async fn list_areas(&self, input: AreaListArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, area_list_request(input)).await
    }

    /// `project_list`: one immediate List of the area's projects (R4, D1).
    pub async fn list_projects(&self, input: ProjectListArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, project_list_request(input)).await
    }

    /// `area_create`: one immediate CreateArea in a workspace.
    pub async fn create_area(&self, input: AreaCreateArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            area_create_request(input, request_id)
        })
        .await
    }

    /// `project_create`: one immediate CreateProject in an area of a workspace.
    pub async fn create_project(&self, input: ProjectCreateArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            project_create_request(input, request_id)
        })
        .await
    }

    /// `thread_post`: one ThreadPost, kept in this Mac's outbox until the next minute mark
    /// (R1, R5, R11).
    pub async fn post_to_thread(&self, input: ThreadPostArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            thread_post_request(input, request_id)
        })
        .await
    }

    /// `request_status` (#16): what became of one of the caller's own writes in its workspace.
    pub async fn request_status(&self, input: RequestStatusArguments) -> LinkToolOutput {
        let (services, caller) = match self.admitted(input.caller_session_id).await {
            Ok(admitted) => admitted,
            Err(code) => return link_tool_output(refused(code)),
        };
        let scope = RequestScope::Workspace(input.workspace_id);
        let request_id = input.request_id;
        let result = match services
            .central
            .request_status(&caller, request_id.clone(), scope)
            .await
        {
            Ok(status) => LinkToolResult::Status { request_id, status },
            Err(code) => refused(code),
        };
        link_tool_output(result)
    }

    /// Reads Central, then the caller's own posts still on their way, and lists those the read
    /// covers beside Central's answer. Central is read first, so a post committed meanwhile is
    /// already confirmed in the outbox and Central's page drops it by its ID. `page_from` is a
    /// `post_list` page's request cursor, which bounds the positions that page covers.
    async fn read_with_own_posts(
        &self,
        caller: SessionId,
        request: WorkspaceRequest,
        shown: OwnPostsInRead,
        page_from: Option<ListCursor>,
    ) -> LinkToolOutput {
        let (services, caller) = match self.admitted(caller).await {
            Ok(admitted) => admitted,
            Err(code) => return link_tool_output(refused(code)),
        };
        let result = send(services, &caller, |_| {
            Ok(CentralToolPayload::Workspace(request))
        })
        .await;
        let pending = services.central.pending_thread_posts(&caller).await;
        let own = own_pending_posts(pending, &shown, page_from, &result);
        read_output_with_own_posts(result, own)
    }

    /// Submits one workspace read and words its result.
    async fn workspace(&self, caller: SessionId, request: WorkspaceRequest) -> LinkToolOutput {
        link_tool_output(
            self.submit(caller, |_| Ok(CentralToolPayload::Workspace(request)))
                .await,
        )
    }

    /// Submits one workspace write under the caller's own request ID, unchanged, or else a
    /// fresh UUIDv7 from the injected clock (R11), and words its result.
    async fn write(
        &self,
        caller: SessionId,
        requested: Option<RequestId>,
        request_for: impl FnOnce(RequestId) -> WorkspaceRequest,
    ) -> LinkToolOutput {
        link_tool_output(
            self.submit(caller, |services| {
                let request_id = match requested {
                    Some(request_id) => request_id,
                    None => mint_request_id(services.clock.as_ref())
                        .ok_or(LinkRefusal::RequestIdUnavailable)?,
                };
                Ok(CentralToolPayload::Workspace(request_for(request_id)))
            })
            .await,
        )
    }

    /// Checks readiness, then the caller, then builds the one payload and submits it.
    async fn submit(
        &self,
        caller: SessionId,
        payload_for: impl FnOnce(&LinkToolServices) -> Result<CentralToolPayload, LinkRefusal>,
    ) -> LinkToolResult {
        match self.admitted(caller).await {
            Ok((services, caller)) => send(services, &caller, payload_for).await,
            Err(code) => refused(code),
        }
    }

    /// The configured services and the admitted caller, or the refusal that ends the call.
    async fn admitted(
        &self,
        caller: SessionId,
    ) -> Result<(&LinkToolServices, AdmittedLocalSession), LinkRefusal> {
        let Some(services) = self.0.as_deref() else {
            return Err(LinkRefusal::CentralUnavailable);
        };
        // The Router's readiness comes first: a Router that is not enrolled or not ready cannot
        // judge the caller, so it must not answer "unknown caller".
        services.central.check_available()?;
        let caller = services
            .admission
            .admit(Some(caller))
            .await
            .map_err(admission_refusal)?;
        Ok((services, caller))
    }
}

/// Builds the one payload for an admitted caller and submits it.
async fn send(
    services: &LinkToolServices,
    caller: &AdmittedLocalSession,
    payload_for: impl FnOnce(&LinkToolServices) -> Result<CentralToolPayload, LinkRefusal>,
) -> LinkToolResult {
    let payload = match payload_for(services) {
        Ok(payload) => payload,
        Err(code) => return refused(code),
    };
    match services.central.submit(caller, payload).await {
        Ok(submission) => answered(submission),
        Err(code) => refused(code),
    }
}

fn answered(submission: CentralSubmission) -> LinkToolResult {
    match submission {
        CentralSubmission::Answered(reply) => LinkToolResult::Answered { reply },
        CentralSubmission::InOutbox {
            request_id,
            flush_at,
        } => LinkToolResult::InOutbox {
            request_id,
            flush_at,
        },
        CentralSubmission::Uncertain { request_id } => LinkToolResult::Uncertain { request_id },
        CentralSubmission::ReadAnswerLost => LinkToolResult::ReadAnswerLost,
    }
}

const fn refused(code: LinkRefusal) -> LinkToolResult {
    LinkToolResult::Refused { code }
}

/// Caller admission reports the caller's own refusal or the link's state. It shares the message
/// family's refusal type, so every other variant is listed: none is produced by an admission,
/// and each means the caller could not be admitted.
fn admission_refusal(refusal: MessageToolRefusal) -> LinkRefusal {
    match refusal {
        MessageToolRefusal::Caller(reason) => LinkRefusal::Caller { reason },
        MessageToolRefusal::Front(state) => LinkRefusal::RouterNotReady { state },
        MessageToolRefusal::NoMessageLink | MessageToolRefusal::TransportUnavailable => {
            LinkRefusal::CentralUnavailable
        }
        MessageToolRefusal::InvalidCaller
        | MessageToolRefusal::InvalidAddress
        | MessageToolRefusal::RouterServiceIdAddress
        | MessageToolRefusal::InvalidBody
        | MessageToolRefusal::InvalidRequestId
        | MessageToolRefusal::InvalidArguments
        | MessageToolRefusal::InvalidInboxLimit
        | MessageToolRefusal::InboxUnavailable
        | MessageToolRefusal::Submission(_)
        | MessageToolRefusal::Recorded(_)
        | MessageToolRefusal::RequestIdUnavailable
        | MessageToolRefusal::UnexpectedReply
        | MessageToolRefusal::ReadAnswerLost => LinkRefusal::Caller {
            reason: MessageCallerRefusal::CouldNotTell,
        },
    }
}

#[cfg(test)]
#[path = "link_tool_board_writes_test.rs"]
mod board_write_tests;
#[cfg(test)]
#[path = "link_tool_inbox_test.rs"]
mod inbox_tests;
#[cfg(test)]
#[path = "link_tool_list_test.rs"]
mod list_tests;
#[cfg(test)]
#[path = "link_tool_notice_cadence_test.rs"]
mod notice_cadence_tests;
#[cfg(test)]
#[path = "link_tool_own_posts_test.rs"]
mod own_posts_tests;
#[cfg(test)]
#[path = "link_tool_own_posts_window_test.rs"]
mod own_posts_window_tests;
#[cfg(test)]
#[path = "link_tool_relation_writes_test.rs"]
mod relation_write_tests;
#[cfg(test)]
#[path = "link_tool_show_test.rs"]
mod show_tests;
#[cfg(test)]
#[path = "link_tool_status_test.rs"]
mod status_tests;
#[cfg(test)]
#[path = "link_tool_test_fixture.rs"]
mod test_fixture;
#[cfg(test)]
#[path = "link_tool_operations_test.rs"]
mod tests;
#[cfg(test)]
#[path = "link_tool_work_trail_test.rs"]
mod work_trail_tests;
#[cfg(test)]
#[path = "link_tool_workspace_test.rs"]
mod workspace_tests;
#[cfg(test)]
#[path = "link_tool_write_test.rs"]
mod write_tests;
