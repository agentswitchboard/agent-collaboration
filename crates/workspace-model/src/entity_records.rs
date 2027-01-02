use crate::{
    ActorIdentityId, AreaId, BacklogItemId, ChangeId, ChangePosition, DeliverableId,
    DeliverableRoleId, DependencyId, Description, InitiativeId, IssueId, IssueTitle, ItemRef,
    PersonId, PostId, PostText, ProjectId, ProjectRoleId, ReadMarkId, RequiredDescription,
    ResourceName, ThreadId, ThreadMemberId, TrailTag, TrailText, WorkLogEntryId, WorkspaceId,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use workspace_ids::SessionRef;

pub type Timestamp = DateTime<Utc>;

macro_rules! closed_states {
    ($name:ident { $($variant:ident),+ }) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $($variant),+ }
    };
}
closed_states!(WorkStatus {
    Backlog,
    Open,
    OnHold,
    Closed
});
closed_states!(DeliverableStatus { Open, Closed });
closed_states!(BacklogStatus { Open, Closed });
closed_states!(WorkspaceState { Active, Archived });
closed_states!(AreaState { Open, Archived });
closed_states!(ThreadState { Open, Resolved });
// A decision an agent recorded, a decision the owner made (a signed-in person), or a log line.
closed_states!(WorkLogCategory {
    DecisionAgent,
    DecisionOwner,
    Log
});
impl WorkLogCategory {
    /// The stored `workspace_work_log_entries.category` text, the same as its wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DecisionAgent => "decisionAgent",
            Self::DecisionOwner => "decisionOwner",
            Self::Log => "log",
        }
    }
}
closed_states!(ProjectRole { Lead, Advisor });
closed_states!(DeliverableRole {
    Implementer,
    Verifier,
    Reviewer
});
closed_states!(MemberRole {
    Participant,
    Observer
});
closed_states!(NotificationSetting { On, Off });

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    content = "role",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum RoleName {
    Project(ProjectRole),
    Deliverable(DeliverableRole),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum AssignmentState {
    Active,
    Ended { at: Timestamp },
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum MembershipState {
    Joined,
    Left { at: Timestamp },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Initiative {
    pub initiative_id: InitiativeId,
    pub name: ResourceName,
    pub description: Description,
    pub status: WorkStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_ids: Vec<ProjectId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Deliverable {
    pub deliverable_id: DeliverableId,
    pub project_id: ProjectId,
    pub title: ResourceName,
    /// Saved work status. The view also reports closure derived from child issues.
    #[serde(
        default = "initial_deliverable_status",
        skip_serializing_if = "is_initial_deliverable_status"
    )]
    pub status: WorkStatus,
}

const fn initial_deliverable_status() -> WorkStatus {
    WorkStatus::Open
}

fn is_initial_deliverable_status(status: impl std::borrow::Borrow<WorkStatus>) -> bool {
    *status.borrow() == initial_deliverable_status()
}

macro_rules! records {
    ($($name:ident { $($field:ident: $value:ty),* $(,)? }),+ $(,)?) => {$ (
        #[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        pub struct $name { $(pub $field: $value),* }
    )+};
}
records! {
    Workspace { workspace_id: WorkspaceId, name: ResourceName, description: Description, state: WorkspaceState },
    Area { area_id: AreaId, workspace_id: WorkspaceId, name: ResourceName, description: RequiredDescription, state: AreaState },
    Project { project_id: ProjectId, area_id: AreaId, title: ResourceName, description: RequiredDescription, status: WorkStatus, lead: ActorIdentityId },
    ActorIdentity { actor_identity_id: ActorIdentityId, identity: Identity },
    ProjectRoleAssignment { project_role_id: ProjectRoleId, project_id: ProjectId, role: ProjectRole, holder: ActorIdentityId, granted_at: Timestamp, state: AssignmentState },
    DeliverableRoleAssignment { deliverable_role_id: DeliverableRoleId, deliverable_id: DeliverableId, role: DeliverableRole, holder: ActorIdentityId, granted_at: Timestamp, state: AssignmentState },
    DeliverableDependency { dependency_id: DependencyId, blocking: DeliverableId, blocked: DeliverableId },
    Issue { issue_id: IssueId, deliverable_id: DeliverableId, title: IssueTitle, status: WorkStatus },
    Thread { thread_id: ThreadId, area_id: AreaId, title: ResourceName, creator: ActorIdentityId, state: ThreadState },
    ThreadMember { thread_member_id: ThreadMemberId, thread_id: ThreadId, actor_identity_id: ActorIdentityId, role: MemberRole, notifications: NotificationSetting, state: MembershipState },
    Post { post_id: PostId, thread_id: ThreadId, author: ActorIdentityId, body: PostText, addressees: Vec<Addressee> },
    WorkLogEntry { entry_id: WorkLogEntryId, project_id: ProjectId, author: ActorIdentityId, body: TrailText, tags: Vec<TrailTag>, category: WorkLogCategory, standing: WorkLogStanding, deliverable_id: Option<DeliverableId> },
    BacklogItem { item_id: BacklogItemId, area_id: AreaId, title: ResourceName, description: RequiredDescription, creator: ActorIdentityId, status: BacklogStatus, closing_note: Option<String> },
    Change { change_id: ChangeId, position: ChangePosition, item: ItemRef, actor: ActorIdentityId, event: ChangeEvent },
    ReadMark { read_mark_id: ReadMarkId, actor_identity_id: ActorIdentityId, scope: ReadScope, through_position: ChangePosition }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Identity {
    AgentSession { session: SessionRef },
    Person { person_id: PersonId },
}
impl Identity {
    /// The `actor_identities.identity_kind` text stored beside the identity.
    #[must_use]
    pub fn stored_kind(&self) -> &'static str {
        match self {
            Self::AgentSession { .. } => "agentSession",
            Self::Person { .. } => "person",
        }
    }
}
/// Whether an entry still stands, or a later entry superseded it: only a superseded entry
/// names the entry that superseded it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkLogStanding {
    // A struct variant, so an internally tagged `current` with extra fields is refused too;
    // serde does not apply deny_unknown_fields to unit variants.
    Current {},
    Superseded { by: WorkLogEntryId },
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Addressee {
    Actor {
        actor_identity_id: ActorIdentityId,
    },
    ProjectRole {
        project_id: ProjectId,
        role: ProjectRole,
    },
    DeliverableRole {
        deliverable_id: DeliverableId,
        role: DeliverableRole,
    },
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReadScope {
    Inbox,
    Thread { thread_id: ThreadId },
}

/// A subject exists only for events about a holder/member; there is no nullable bag.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ChangeEvent {
    Created,
    Updated,
    Removed,
    Posted,
    Resolved,
    StateChanged,
    Joined {
        member: ActorIdentityId,
    },
    Left {
        member: ActorIdentityId,
    },
    NotificationsOff {
        member: ActorIdentityId,
    },
    NotificationsOn {
        member: ActorIdentityId,
    },
    ProjectRoleGranted {
        holder: ActorIdentityId,
        role: ProjectRole,
    },
    ProjectRoleEnded {
        holder: ActorIdentityId,
        role: ProjectRole,
    },
    DeliverableRoleGranted {
        holder: ActorIdentityId,
        role: DeliverableRole,
    },
    DeliverableRoleEnded {
        holder: ActorIdentityId,
        role: DeliverableRole,
    },
}
