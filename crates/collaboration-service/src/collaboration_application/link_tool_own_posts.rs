//! Which of the caller's own pending posts a thread read lists beside Central's answer (R9).
//!
//! The overlay is a view, not a lifecycle: each post's state is the outbox row's, and this
//! module only picks the posts the read covers and drops those Central's answer already shows.
use std::collections::HashSet;

use collaboration_protocol::central_tool_port::{
    ItemView, ReplyPayload, WorkspaceAnswer, WorkspaceReply, WorkspaceResult,
};
use collaboration_protocol::link_tool_result::{LinkRefusal, LinkToolResult};
use collaboration_protocol::outgoing_write_tools::{
    OwnPendingPosts, PendingPostState, PendingThreadPost, PostId,
};
use collaboration_protocol::workspace_tools::{ThreadId, WorkspaceId};

/// What a read shows of the board, and so which pending posts belong beside it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum OwnPostsInRead {
    /// One thread: `thread_show`, or `post_list` with a thread scope.
    Thread {
        workspace_id: WorkspaceId,
        thread_id: ThreadId,
    },
    /// A whole workspace: `post_list` with a workspace scope.
    Workspace { workspace_id: WorkspaceId },
}

impl OwnPostsInRead {
    fn covers(&self, post: &PendingThreadPost) -> bool {
        let Some(posted_to) = post.workspace_id.as_ref() else {
            return false;
        };
        match self {
            Self::Thread {
                workspace_id,
                thread_id,
            } => posted_to == workspace_id && &post.thread_id == thread_id,
            Self::Workspace { workspace_id } => posted_to == workspace_id,
        }
    }
}

/// The pending posts the read covers, minus the confirmed ones the reader already sees.
///
/// A confirmed post is dropped when Central's page holds its ID. A thread view holds no posts,
/// so it drops every confirmed post: those are read with `post_list`. Without a done answer,
/// nothing is shown twice, so every covered post is listed.
pub(super) fn own_pending_posts(
    pending: Result<Vec<PendingThreadPost>, LinkRefusal>,
    shown: &OwnPostsInRead,
    result: &LinkToolResult,
) -> OwnPendingPosts {
    let posts = match pending {
        Ok(posts) => posts,
        Err(code) => return OwnPendingPosts::Unavailable { code },
    };
    let seen = SeenPosts::of(result);
    OwnPendingPosts::Listed {
        posts: posts
            .into_iter()
            .filter(|post| shown.covers(post))
            .filter(|post| match &post.state {
                PendingPostState::Confirmed { post_id, .. } => !seen.shows(post_id),
                PendingPostState::InOutbox { .. }
                | PendingPostState::SentAwaitingConfirmation { .. }
                | PendingPostState::Refused { .. }
                | PendingPostState::Ended { .. } => true,
            })
            .collect(),
    }
}

/// The posts Central's answer shows the reader.
enum SeenPosts {
    /// No done answer: the reader sees no posts.
    None,
    /// A page: exactly these posts.
    Page(HashSet<PostId>),
    /// A thread view: no posts, but the thread's confirmed posts are read with `post_list`.
    ThreadView,
}

impl SeenPosts {
    fn of(result: &LinkToolResult) -> Self {
        let LinkToolResult::Answered {
            reply:
                ReplyPayload::Workspace(WorkspaceReply {
                    result: WorkspaceResult::Done(answer),
                    ..
                }),
        } = result
        else {
            return Self::None;
        };
        match answer {
            WorkspaceAnswer::Page { items, .. } => Self::Page(
                items
                    .iter()
                    .filter_map(|item| match item {
                        ItemView::Post(post) => Some(post.post_id.clone()),
                        _ => None,
                    })
                    .collect(),
            ),
            WorkspaceAnswer::Item {
                item: ItemView::Thread { .. },
            } => Self::ThreadView,
            _ => Self::None,
        }
    }

    fn shows(&self, post_id: &PostId) -> bool {
        match self {
            Self::None => false,
            Self::Page(ids) => ids.contains(post_id),
            Self::ThreadView => true,
        }
    }
}
