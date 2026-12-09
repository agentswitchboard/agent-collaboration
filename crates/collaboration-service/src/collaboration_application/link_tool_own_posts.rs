//! Which of the caller's own pending posts a thread read lists beside Central's answer (R9).
//!
//! The overlay is a view, not a lifecycle: each post's state is the outbox row's, and this
//! module only picks the posts the read covers and drops those Central's answer already shows.
use std::collections::HashSet;

use central_tool_port::{
    ChangePosition, ItemView, LinkRefusal, PendingPostState, PendingThreadPost, ReplyPayload,
    WorkspaceAnswer, WorkspaceReply, WorkspaceResult,
};
use switchboard_workspace_ports::link_tool_result::LinkToolResult;
use switchboard_workspace_ports::outgoing_write_tools::{OwnPendingPosts, PostId};
use switchboard_workspace_ports::workspace_list_tools::{ListCursor, ListOrder};
use switchboard_workspace_ports::workspace_tools::{ThreadId, WorkspaceId};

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
/// A confirmed post is dropped when Central's page holds its ID, when it lies outside the
/// positions a page covers (older history, or another page), or when a thread view was read
/// at or after the post's confirmed position: the view then reflects it, and its text is read
/// with `post_list`. A post confirmed after the view was read stays listed, so the reader
/// knows it landed after this view. Without a done answer, every covered post is listed.
///
/// `page_from` is the cursor a `post_list` page was requested from; a thread view has none.
pub(super) fn own_pending_posts(
    pending: Result<Vec<PendingThreadPost>, LinkRefusal>,
    shown: &OwnPostsInRead,
    page_from: Option<ListCursor>,
    result: &LinkToolResult,
) -> OwnPendingPosts {
    let posts = match pending {
        Ok(posts) => posts,
        Err(code) => return OwnPendingPosts::Unavailable { code },
    };
    let seen = SeenPosts::of(result, page_from);
    OwnPendingPosts::Listed {
        posts: posts
            .into_iter()
            .filter(|post| shown.covers(post))
            .filter(|post| match &post.state {
                PendingPostState::Confirmed { post_id, position } => {
                    !seen.shows(post_id, *position)
                }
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
    /// A page: exactly these posts, out of the positions it covers.
    Page {
        ids: HashSet<PostId>,
        covered: PageWindow,
    },
    /// A thread view read when the workspace was at `observed_through`: it reflects every post
    /// confirmed at or before that position.
    ThreadView { observed_through: ChangePosition },
}

/// The change positions one page covers, from the cursor it was requested from and the
/// cursor Central returned after it. A bound is `None` where the page runs to that end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PageWindow {
    /// Positions strictly after this one.
    after: Option<ChangePosition>,
    /// Positions strictly before this one.
    before: Option<ChangePosition>,
    /// The last position the page reached when more remain, inclusive.
    through: Option<(ListOrder, ChangePosition)>,
}

impl PageWindow {
    /// Oldest-first continues strictly after its cursor, newest-first strictly before it, and
    /// `next_cursor` names the last item the page shows.
    fn of(from: ListCursor, next: Option<ListCursor>) -> Self {
        let (after, before) = match from.order() {
            ListOrder::OldestFirst => (from.position(), None),
            ListOrder::NewestFirst => (None, from.position()),
        };
        Self {
            after,
            before,
            through: next
                .and_then(|next| next.position())
                .map(|last| (from.order(), last)),
        }
    }

    /// A page without its request cursor (never a `post_list` page) covers every position.
    const EVERYTHING: Self = Self {
        after: None,
        before: None,
        through: None,
    };

    fn covers(self, position: ChangePosition) -> bool {
        self.after.is_none_or(|after| position > after)
            && self.before.is_none_or(|before| position < before)
            && self.through.is_none_or(|(order, last)| match order {
                ListOrder::OldestFirst => position <= last,
                ListOrder::NewestFirst => position >= last,
            })
    }
}

impl SeenPosts {
    fn of(result: &LinkToolResult, page_from: Option<ListCursor>) -> Self {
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
            WorkspaceAnswer::Page { items, next_cursor } => Self::Page {
                ids: items
                    .iter()
                    .filter_map(|item| match item {
                        ItemView::Post(post) => Some(post.post_id.clone()),
                        _ => None,
                    })
                    .collect(),
                covered: page_from.map_or(PageWindow::EVERYTHING, |from| {
                    PageWindow::of(from, *next_cursor)
                }),
            },
            WorkspaceAnswer::Item {
                item: ItemView::Thread {
                    observed_through, ..
                },
            } => Self::ThreadView {
                observed_through: *observed_through,
            },
            _ => Self::None,
        }
    }

    /// Whether the reader already sees, or has no reason to see beside this read, a post
    /// confirmed at `confirmed_at`. On a page, only a covered post missing from it landed
    /// after the read.
    fn shows(&self, post_id: &PostId, confirmed_at: ChangePosition) -> bool {
        match self {
            Self::None => false,
            Self::Page { ids, covered } => ids.contains(post_id) || !covered.covers(confirmed_at),
            Self::ThreadView { observed_through } => *observed_through >= confirmed_at,
        }
    }
}
