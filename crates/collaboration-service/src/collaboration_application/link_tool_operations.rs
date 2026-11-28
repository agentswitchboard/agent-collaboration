//! The link family: each Central-backed tool becomes exactly one request on the shared port.
//!
//! The family is built from the caller admission, the port and the injected clock only, so it
//! can reach Central and nothing else. It maps a tool's inputs to its one request, submits it,
//! and returns one closed result with its wording.
use std::sync::Arc;

use collaboration_protocol::central_tool_port::{
    CentralSubmission, CentralToolPayload, CentralToolPort, RequestId, WorkspaceRequest,
};
use collaboration_protocol::link_tool_result::{
    LinkRefusal, LinkToolOutput, LinkToolResult, MessageCallerRefusal,
};
use collaboration_protocol::message_tools::{MessageToolRefusal, SessionId};
use collaboration_protocol::thread_write_tools::{ThreadLeaveArguments, ThreadResolveArguments};
use collaboration_protocol::workspace_list_tools::{
    PostListArguments, PostSearchArguments, ThreadListArguments, WorkTrailShowArguments,
    WorkspaceListArguments,
};
use collaboration_protocol::workspace_tools::{
    PostShowArguments, ProjectShowArguments, ThreadShowArguments,
};
use router_clock::RuntimeClock;

use super::link_answers::link_tool_output;
use super::message_operations::MessageCallerAdmission;
use super::request_id_mint::mint_request_id;
use link_tool_requests::{
    post_list_request, post_search_request, post_show_request, project_show_request,
    thread_leave_request, thread_list_request, thread_resolve_request, thread_show_request,
    work_trail_show_request, workspace_list_request,
};

#[path = "link_tool_requests.rs"]
mod link_tool_requests;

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

    /// `thread_show`: one immediate workspace Show of the thread itself (R1, R9).
    pub async fn show_thread(&self, input: ThreadShowArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, thread_show_request(input)).await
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

    /// `post_list`: one immediate List of posts in a workspace, area or thread scope (R1).
    pub async fn list_posts(&self, input: PostListArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        self.workspace(caller, post_list_request(input)).await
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
        let Some(services) = self.0.as_deref() else {
            return refused(LinkRefusal::CentralUnavailable);
        };
        // The Router's readiness comes first: a Router that is not enrolled or not ready cannot
        // judge the caller, so it must not answer "unknown caller".
        if let Err(code) = services.central.check_available() {
            return refused(code);
        }
        let caller = match services.admission.admit(Some(caller)).await {
            Ok(caller) => caller,
            Err(refusal) => return refused(admission_refusal(refusal)),
        };
        let payload = match payload_for(services) {
            Ok(payload) => payload,
            Err(code) => return refused(code),
        };
        match services.central.submit(&caller, payload).await {
            Ok(submission) => answered(submission),
            Err(code) => refused(code),
        }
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
        | MessageToolRefusal::InvalidBody
        | MessageToolRefusal::InvalidRequestId
        | MessageToolRefusal::InvalidArguments
        | MessageToolRefusal::InvalidInboxLimit
        | MessageToolRefusal::InvalidInboxReadToken
        | MessageToolRefusal::InboxAcknowledgmentNotKept
        | MessageToolRefusal::InboxChanged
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
#[path = "link_tool_list_test.rs"]
mod list_tests;
#[cfg(test)]
#[path = "link_tool_show_test.rs"]
mod show_tests;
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
