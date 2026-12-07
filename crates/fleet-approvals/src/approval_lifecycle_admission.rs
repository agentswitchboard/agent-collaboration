use approval_request_protocol::{RequestContentsDigest, StopRequest};
use workspace_ids::{ApprovalRequestId, RouterRunId};

use crate::{ApprovalActor, ApprovalDestinations, ApprovalRequestKey, RetainedApproval};

pub(super) fn is_destination(saved: &RetainedApproval, actor: &ApprovalActor) -> bool {
    match actor {
        ApprovalActor::Person(_) => {
            matches!(saved.destinations, ApprovalDestinations::People { .. })
        }
        ApprovalActor::Session(session) => saved
            .destinations
            .sessions()
            .any(|member| member == session),
    }
}

pub(crate) fn stop_binding(
    stop: &StopRequest,
) -> (&ApprovalRequestId, &RouterRunId, &RequestContentsDigest) {
    match stop {
        StopRequest::Provider {
            request_id,
            router_run,
            contents_digest,
            ..
        } => (request_id, router_run, contents_digest),
    }
}

pub(super) fn matches_key(
    key: &ApprovalRequestKey,
    request_id: &ApprovalRequestId,
    run: &RouterRunId,
) -> bool {
    &key.request_id == request_id && &key.run.router_run == run
}
