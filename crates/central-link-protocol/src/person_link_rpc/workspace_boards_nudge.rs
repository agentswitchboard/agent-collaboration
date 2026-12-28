//! A signed-in person reads and writes the Board of a workspace they belong to,
//! and nudges one agent session privately (`workspaces-boards-and-nudge/DEL-BN-1`).
//!
//! Reads need the workspace's `viewWorkspace`; a post and a nudge need its
//! `useBoard`. Central decides both from the caller's live membership on every
//! call, so a cursor carries a position and never an authority. A nudge is a
//! direct message from the person to one session: it never becomes a Board post.

use super::person_wire_codec::{person_wire_record, person_wire_union};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{IndependentReplyRpc, Rpc};
use serde::{Deserialize, Serialize};
use workspace_ids::{
    ActorIdentityId, MachineId, MessageId, PersonId, PostId, RequestId, SessionId, SessionRef,
    ThreadId, WorkspaceId,
};
use workspace_model::{Identity, PostText, ResourceName};

pub const PERSON_BOARD_PAGE_LIMIT: u16 = 100;

/// How many threads, posts or inbox items one page may hold: 1 to 100.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "u16", into = "u16")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct PersonBoardPageLimit(#[schemars(range(min = 1, max = PERSON_BOARD_PAGE_LIMIT))] u16);

impl PersonBoardPageLimit {
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("board page limit is outside 1..=100")]
pub struct InvalidPersonBoardPageLimit;

impl TryFrom<u16> for PersonBoardPageLimit {
    type Error = InvalidPersonBoardPageLimit;

    fn try_from(limit: u16) -> Result<Self, Self::Error> {
        (1..=PERSON_BOARD_PAGE_LIMIT)
            .contains(&limit)
            .then_some(Self(limit))
            .ok_or(InvalidPersonBoardPageLimit)
    }
}

impl From<PersonBoardPageLimit> for u16 {
    fn from(limit: PersonBoardPageLimit) -> Self {
        limit.0
    }
}

person_wire_union! {
    tag = "kind";
    /// Historical actors without a canonical identity are display-only.
    pub enum PersonBoardIdentity {
        AgentSession { session: SessionRef },
        Person { person_id: PersonId },
        Unknown {},
    }
}

impl From<Identity> for PersonBoardIdentity {
    fn from(identity: Identity) -> Self {
        match identity {
            Identity::AgentSession { session } => Self::AgentSession { session },
            Identity::Person { person_id } => Self::Person { person_id },
        }
    }
}

/// Whether a seated session can take a message now. A person, and a session
/// that ended or whose machine is not connected, is `offline`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum PersonSessionLiveness {
    Active,
    Idle,
    Offline,
}

person_wire_record! {
    /// One actor seated on a thread or named by a post. `machineId` and
    /// `sessionId` are set for an agent session only.
    pub struct PersonSeatedActor {
        pub actor_id: ActorIdentityId,
        pub identity: PersonBoardIdentity,
        pub display_name: String,
        pub machine_id: Option<MachineId> => "Option::deserialize",
        pub session_id: Option<SessionId> => "Option::deserialize",
        pub session_liveness: PersonSessionLiveness,
    }
}

/// A thread still taking posts is `active`; a resolved thread is `archived`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum PersonBoardThreadState {
    Active,
    Archived,
}

pub struct ListWorkspaceThreadsRpc;

impl IndependentReplyRpc for ListWorkspaceThreadsRpc {}

impl Rpc for ListWorkspaceThreadsRpc {
    type Target = OrganizationId;
    type Request = ListWorkspaceThreads;
    type Reply = PersonBoardThreadPage;
}

person_wire_record! {
    /// Both keys of the last returned thread, ordered by descending activity and thread ID.
    pub struct BoardThreadCursor {
        pub last_activity_at_ms: i64,
        pub thread_id: ThreadId,
    }
}

person_wire_record! {
    /// Workspace threads ordered by most recent activity first.
    pub struct ListWorkspaceThreads {
        pub operation_id: RequestId,
        pub workspace_id: WorkspaceId,
        pub after: Option<BoardThreadCursor>,
        pub limit: PersonBoardPageLimit,
    }
}

person_wire_record! {
    pub struct PersonBoardThreadSummary {
        pub workspace_id: WorkspaceId,
        pub thread_id: ThreadId,
        pub title: ResourceName,
        pub state: PersonBoardThreadState,
        pub post_count: u32,
        pub last_activity_at_ms: i64,
        pub last_post_at_ms: Option<i64> => "Option::deserialize",
        pub last_post_preview: Option<String> => "Option::deserialize",
        pub seated_actors: Vec<PersonSeatedActor>,
    }
}

person_wire_record! {
    /// `next` names the last thread of the page when more follow.
    pub struct PersonBoardThreadPage {
        pub threads: Vec<PersonBoardThreadSummary>,
        pub next: Option<BoardThreadCursor> => "Option::deserialize",
    }
}

/// The order a thread's posts are paged in; omitted is `ascending`.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum BoardPostOrder {
    #[default]
    Ascending,
    Descending,
}

pub struct ListThreadPostsRpc;

impl IndependentReplyRpc for ListThreadPostsRpc {}

impl Rpc for ListThreadPostsRpc {
    type Target = OrganizationId;
    type Request = ListThreadPosts;
    type Reply = PersonBoardPostPage;
}

person_wire_record! {
    /// One thread's posts in `postId` order, after `cursor` in that order.
    pub struct ListThreadPosts {
        pub operation_id: RequestId,
        pub workspace_id: WorkspaceId,
        pub thread_id: ThreadId,
        pub order: Option<BoardPostOrder>,
        pub cursor: Option<PostId>,
        pub limit: PersonBoardPageLimit,
    }
}

person_wire_record! {
    /// One post. `addressees` are the actors it names directly.
    pub struct PersonBoardPost {
        pub workspace_id: WorkspaceId,
        pub thread_id: ThreadId,
        pub post_id: PostId,
        pub author_actor_id: ActorIdentityId,
        pub author_identity: PersonBoardIdentity,
        pub body: PostText,
        pub addressees: Vec<ActorIdentityId>,
        pub created_at_ms: i64,
    }
}

person_wire_record! {
    /// `actors` describes every author and addressee on the page once.
    pub struct PersonBoardPostPage {
        pub posts: Vec<PersonBoardPost>,
        pub actors: Vec<PersonSeatedActor>,
        pub next_cursor: Option<PostId> => "Option::deserialize",
    }
}

pub struct PostToThreadRpc;

impl IndependentReplyRpc for PostToThreadRpc {}

impl Rpc for PostToThreadRpc {
    type Target = OrganizationId;
    type Request = PostToThread;
    type Reply = PersonPostToThreadReply;
}

person_wire_record! {
    /// A post by the caller. A caller who is not yet a participant of the
    /// thread joins it in the same write. Central keeps `operationId` for 24
    /// hours to answer an exact retry.
    pub struct PostToThread {
        pub operation_id: RequestId,
        pub workspace_id: WorkspaceId,
        pub thread_id: ThreadId,
        pub body: PostText,
        pub addressees: Vec<ActorIdentityId>,
    }
}

person_wire_union! {
    tag = "result";
    pub enum PersonPostToThreadReply {
        Posted { post_id: PostId },
        Refused { reason: PersonBoardRefusalReason },
    }
}

person_wire_union! {
    tag = "kind";
    /// `threadNotFound` also answers a thread in another workspace.
    pub enum PersonBoardRefusalReason {
        NotPermitted {},
        ThreadNotFound {},
        ThreadArchived {},
        RequestIdReused {},
        InvalidAddressee {},
    }
}

pub struct FetchPersonInboxRpc;

impl IndependentReplyRpc for FetchPersonInboxRpc {}

impl Rpc for FetchPersonInboxRpc {
    type Target = OrganizationId;
    type Request = FetchPersonInbox;
    type Reply = PersonInboxPage;
}

person_wire_record! {
    /// Posts that name the caller, newest `postId` first, after `after` in that
    /// order. Without `workspaceId` the walk spans every active workspace the
    /// caller may view.
    pub struct FetchPersonInbox {
        pub operation_id: RequestId,
        pub workspace_id: Option<WorkspaceId>,
        pub after: Option<PostId>,
        pub limit: PersonBoardPageLimit,
    }
}

person_wire_record! {
    /// `read` says the caller's read marks already cover the post.
    pub struct PersonInboxItem {
        pub workspace_id: WorkspaceId,
        pub thread_id: ThreadId,
        pub post_id: PostId,
        pub author_actor_id: ActorIdentityId,
        pub author_identity: PersonBoardIdentity,
        pub body: PostText,
        pub created_at_ms: i64,
        pub read: bool,
    }
}

person_wire_record! {
    pub struct PersonInboxPage {
        pub items: Vec<PersonInboxItem>,
        pub next: Option<PostId> => "Option::deserialize",
    }
}

pub struct SendPersonDirectNudgeRpc;

impl IndependentReplyRpc for SendPersonDirectNudgeRpc {}

impl Rpc for SendPersonDirectNudgeRpc {
    type Target = OrganizationId;
    type Request = SendPersonDirectNudge;
    type Reply = PersonDirectNudgeReply;
}

person_wire_record! {
    /// A private message from the caller to one session whose home is
    /// `workspaceId`. Central keeps `operationId` for 24 hours to answer an
    /// exact retry.
    pub struct SendPersonDirectNudge {
        pub operation_id: RequestId,
        pub workspace_id: WorkspaceId,
        pub target_machine_id: MachineId,
        pub target_session_id: SessionId,
        pub body: PostText,
    }
}

person_wire_union! {
    tag = "result";
    pub enum PersonDirectNudgeReply {
        Delivered { message_id: MessageId },
        Refused { reason: PersonDirectNudgeRefusalReason },
    }
}

person_wire_union! {
    tag = "kind";
    /// `unknownSession` also answers a session whose home is another workspace.
    pub enum PersonDirectNudgeRefusalReason {
        SessionClosed {},
        NotPermitted {},
        UnknownSession {},
        MachineNotAllowed {},
        RequestIdReused {},
    }
}

#[cfg(test)]
#[path = "workspace_boards_nudge_test.rs"]
mod tests;
