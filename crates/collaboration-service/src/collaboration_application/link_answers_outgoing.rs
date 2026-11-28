//! The wording of the caller's own outgoing writes: one write's status (`request_status`), and
//! the posts on their way that a thread read lists beside Central's answer.
use collaboration_protocol::central_tool_port::RequestId;
use collaboration_protocol::link_tool_result::LinkToolResult;
use collaboration_protocol::outgoing_write_tools::{
    MessageWriteRefusal, OwnPendingPosts, PendingPostState, PendingThreadPost, RequestEndReason,
    RequestStatus,
};

use super::{Wording, link_tool_text, mail_refusal, refusal_wording, workspace_refusal};

/// The status of one write, named by its request ID, with the next step it allows.
pub(super) fn request_status_text(request_id: &RequestId, status: &RequestStatus) -> String {
    match status {
        RequestStatus::InOutbox { flush_at } => format!(
            "Request {request_id} is in this Mac's outbox; it leaves at {}.",
            flush_at.to_rfc3339()
        ),
        RequestStatus::Sent => Wording::new(
            format!("Request {request_id} left this Mac; Central's answer has not arrived yet"),
            "Check again shortly.",
        )
        .sentence(),
        RequestStatus::Answered { reply } => format!(
            "Request {request_id}: Central answered.\n{}",
            link_tool_text(&LinkToolResult::Answered {
                reply: reply.clone()
            })
        ),
        RequestStatus::Refused { reason } => {
            let refusal = write_refusal(reason);
            Wording::new(
                format!("Request {request_id} was refused: {}", refusal.state),
                refusal.next_step,
            )
            .sentence()
        }
        RequestStatus::Ended { reason } => {
            let (state, next_step) = end_wording(*reason);
            Wording::new(format!("Request {request_id} ended: {state}"), next_step).sentence()
        }
        RequestStatus::NotFound => Wording::new(
            format!("Not found: you have no write with request {request_id} in this scope"),
            "Check the requestId; pass workspaceId for a workspace write and omit it for a direct message.",
        )
        .sentence(),
        RequestStatus::StatusUnavailable => Wording::new(
            format!(
                "Status unavailable: the Router could not read request {request_id}'s status now; this says nothing about whether it exists"
            ),
            "Try again shortly.",
        )
        .sentence(),
    }
}

/// The posts on their way, after Central's answer; nothing when there are none to list.
pub(super) fn own_pending_posts_text(own: &OwnPendingPosts) -> Option<String> {
    match own {
        OwnPendingPosts::Listed { posts } if posts.is_empty() => None,
        OwnPendingPosts::Listed { posts } => {
            let mut blocks = vec![format!(
                "Your posts not yet shown by Central here: {}",
                posts.len()
            )];
            blocks.extend(posts.iter().map(pending_post_text));
            Some(blocks.join("\n\n"))
        }
        OwnPendingPosts::Unavailable { code } => {
            let reason = refusal_wording(code);
            Some(
                Wording::new(
                    format!(
                        "Your pending posts are unknown: this Mac's outbox could not be read ({})",
                        reason.state
                    ),
                    "Read again shortly to see them.",
                )
                .sentence(),
            )
        }
    }
}

/// One post on its way: its request, where it stands, and its text while the Mac holds it.
fn pending_post_text(post: &PendingThreadPost) -> String {
    let mut lines = vec![
        format!("Pending post: request {}", post.request_id),
        format!("Thread ID: {}", post.thread_id),
    ];
    match &post.state {
        PendingPostState::InOutbox { body } => {
            lines.push(format!(
                "State: in outbox; it leaves this Mac at {}",
                post.flush_at.to_rfc3339()
            ));
            lines.push(format!("Text: {}", body.as_str()));
        }
        PendingPostState::SentAwaitingConfirmation { body } => {
            lines.push(
                "State: sent, awaiting Central's confirmation; it may already be in Central".into(),
            );
            lines.push(format!("Text: {}", body.as_str()));
        }
        PendingPostState::Confirmed { post_id, position } => {
            lines.push(format!(
                "State: confirmed by Central as post {post_id} at change {}; it is not on this page",
                position.get()
            ));
        }
        PendingPostState::Refused { reason } => {
            let refusal = write_refusal(reason);
            lines.push(format!("State: refused, not posted: {}", refusal.state));
            lines.push(format!("Next: {}", refusal.next_step));
        }
        PendingPostState::Ended { reason } => {
            let (state, next_step) = end_wording(*reason);
            lines.push(format!("State: ended, {state}"));
            lines.push(format!("Next: {next_step}"));
        }
    }
    lines.join("\n")
}

fn write_refusal(reason: &MessageWriteRefusal) -> Wording {
    match reason {
        MessageWriteRefusal::RequestIdConflict => Wording::new(
            "this request ID already names a different write",
            "Use a new request ID for a new write.",
        ),
        MessageWriteRefusal::CentralWorkspace(reason) => workspace_refusal(reason),
        MessageWriteRefusal::CentralMail(reason) => mail_refusal(reason),
    }
}

const fn end_wording(reason: RequestEndReason) -> (&'static str, &'static str) {
    match reason {
        RequestEndReason::NotSentWithin15Minutes => (
            "it never left this Mac within 15 minutes, and its text is gone",
            "Write it again under a new request ID if it is still wanted.",
        ),
        RequestEndReason::NotConfirmedWithin15Minutes => (
            "it left this Mac, but Central's answer never arrived within 15 minutes, so it may have applied",
            "Read the thread before writing it again.",
        ),
    }
}
