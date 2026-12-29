//! The text of each item Central shows: one fact per line, so an agent reads it at a glance.
use central_tool_port::{
    Addressee, Area, AreaState, ChangeEvent, ChangePosition, DeliverableRole, InboxEntry, ItemView,
    ListCursor, MemberRole, NotificationSetting, Post, Project, ProjectRole, ReadScope, Thread,
    ThreadReaderView, ThreadState, WorkLogCategory, WorkLogEntry, WorkLogStanding, WorkStatus,
    Workspace, WorkspaceState,
};

use super::done;
use central_tool_port::{ActorView, Identity};
use workspace_ids::ActorIdentityId;

fn actor_display_text(actors: &[ActorView], id: &ActorIdentityId) -> String {
    match actors
        .iter()
        .find(|actor| &actor.actor_identity_id == id)
        .map(|actor| &actor.identity)
    {
        Some(Identity::AgentSession { session }) => {
            format!("Session {} on {}", session.session_id, session.machine_id)
        }
        Some(Identity::Person { person_id }) => format!("Person {person_id}"),
        None => "Unknown actor".to_owned(),
    }
}

/// Every variant is listed, so a new one fails to compile until it is worded; items whose
/// tools have not landed keep the generic line.
pub(super) fn item_view_text(item: &ItemView, actors: &[ActorView]) -> String {
    match item {
        ItemView::Thread { thread, me, .. } => thread_text(thread, me.as_ref(), actors),
        ItemView::Project(project) => project_text(project, actors),
        ItemView::Post(post) => post_text(post, actors),
        ItemView::WorkLogEntry(entry) => work_log_entry_text(entry, actors),
        ItemView::Workspace(workspace) => workspace_text(workspace),
        ItemView::Area(area) => area_text(area),
        ItemView::Initiative(_)
        | ItemView::Deliverable { .. }
        | ItemView::Issue(_)
        | ItemView::ThreadMember(_)
        | ItemView::ProjectRole(_)
        | ItemView::DeliverableRole(_)
        | ItemView::BacklogItem(_)
        | ItemView::Reference(_)
        | ItemView::Link(_)
        | ItemView::Removed { .. } => done(),
    }
}

/// The thread, then the caller's own standing when Central reports one.
fn thread_text(thread: &Thread, me: Option<&ThreadReaderView>, actors: &[ActorView]) -> String {
    let state = match thread.state {
        ThreadState::Open => "open",
        ThreadState::Resolved => "resolved",
    };
    let mut lines = vec![
        format!("Thread: {}", thread.title.as_str()),
        format!("State: {state}"),
        format!("Thread ID: {}", thread.thread_id),
        format!("Area ID: {}", thread.area_id),
        format!(
            "Created by: {}",
            actor_display_text(actors, &thread.creator)
        ),
    ];
    if let Some(me) = me {
        let role = match me.role {
            MemberRole::Participant => "participant",
            MemberRole::Observer => "observer",
        };
        let notifications = match me.notifications {
            NotificationSetting::On => "on",
            NotificationSetting::Off => "off",
        };
        lines.push(format!("Your role: {role}"));
        lines.push(format!("Your notifications: {notifications}"));
        lines.push(me.read_through.map_or_else(
            || "You have not read this thread yet".to_owned(),
            |position| format!("You have read through change {}", position.get()),
        ));
    }
    lines.join("\n")
}

/// The project's facts; its description, which may span lines, comes last.
fn project_text(project: &Project, actors: &[ActorView]) -> String {
    [
        format!("Project: {}", project.title.as_str()),
        format!("Status: {}", work_status(project.status)),
        format!("Project ID: {}", project.project_id),
        format!("Area ID: {}", project.area_id),
        format!("Lead: {}", actor_display_text(actors, &project.lead)),
        format!("Description: {}", project.description.as_str()),
    ]
    .join("\n")
}

/// The post's facts; its text, which may span lines, comes last.
fn post_text(post: &Post, actors: &[ActorView]) -> String {
    let mut lines = vec![
        format!("Post ID: {}", post.post_id),
        format!("Thread ID: {}", post.thread_id),
        format!("Author: {}", actor_display_text(actors, &post.author)),
    ];
    if !post.addressees.is_empty() {
        let addressees = post
            .addressees
            .iter()
            .map(|entry| addressee_text(entry, actors))
            .collect::<Vec<_>>()
            .join("; ");
        lines.push(format!("Addressed to: {addressees}"));
    }
    lines.push(format!("Text: {}", post.body.as_str()));
    lines.join("\n")
}

/// The area's facts; its description, which may span lines, comes last.
fn area_text(area: &Area) -> String {
    let state = match area.state {
        AreaState::Open => "open",
        AreaState::Archived => "archived",
    };
    [
        format!("Area: {}", area.name.as_str()),
        format!("State: {state}"),
        format!("Area ID: {}", area.area_id),
        format!("Description: {}", area.description.as_str()),
    ]
    .join("\n")
}

/// The workspace's facts; its description, when it has one, comes last.
fn workspace_text(workspace: &Workspace) -> String {
    let state = match workspace.state {
        WorkspaceState::Active => "active",
        WorkspaceState::Archived => "archived",
    };
    let mut lines = vec![
        format!("Workspace: {}", workspace.name.as_str()),
        format!("State: {state}"),
        format!("Workspace ID: {}", workspace.workspace_id),
    ];
    if !workspace.description.as_str().is_empty() {
        lines.push(format!("Description: {}", workspace.description.as_str()));
    }
    lines.join("\n")
}

/// The entry's facts; its text, which may span lines, comes last.
fn work_log_entry_text(entry: &WorkLogEntry, actors: &[ActorView]) -> String {
    let tags = if entry.tags.is_empty() {
        "none".to_owned()
    } else {
        entry
            .tags
            .iter()
            .map(|tag| tag.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let category = match entry.category {
        WorkLogCategory::DecisionAgent => "decision by an agent",
        WorkLogCategory::DecisionOwner => "decision by the owner",
        WorkLogCategory::Log => "log",
    };
    let standing = match &entry.standing {
        WorkLogStanding::Current {} => "current".to_owned(),
        WorkLogStanding::Superseded { by } => format!("superseded by entry {by}"),
    };
    let mut lines = vec![
        format!("Work log entry ID: {}", entry.entry_id),
        format!("Project ID: {}", entry.project_id),
        format!("Author: {}", actor_display_text(actors, &entry.author)),
        format!("Category: {category}"),
        format!("Standing: {standing}"),
    ];
    if let Some(deliverable_id) = &entry.deliverable_id {
        lines.push(format!("Deliverable ID: {deliverable_id}"));
    }
    lines.push(format!("Tags: {tags}"));
    lines.push(format!("Text: {}", entry.body.as_str()));
    lines.join("\n")
}

fn addressee_text(addressee: &Addressee, actors: &[ActorView]) -> String {
    match addressee {
        Addressee::Actor { actor_identity_id } => actor_display_text(actors, actor_identity_id),
        Addressee::ProjectRole { project_id, role } => {
            let role = match role {
                ProjectRole::Lead => "lead",
                ProjectRole::Advisor => "advisor",
            };
            format!("{role} of project {project_id}")
        }
        Addressee::DeliverableRole {
            deliverable_id,
            role,
        } => {
            let role = match role {
                DeliverableRole::Implementer => "implementer",
                DeliverableRole::Verifier => "verifier",
                DeliverableRole::Reviewer => "reviewer",
            };
            format!("{role} of deliverable {deliverable_id}")
        }
    }
}

const fn work_status(status: WorkStatus) -> &'static str {
    match status {
        WorkStatus::Backlog => "backlog",
        WorkStatus::Open => "open",
        WorkStatus::OnHold => "on hold",
        WorkStatus::Closed => "closed",
    }
}

/// One page of a list: how many items it holds, each item's text, then how to continue.
pub(super) fn page_text(
    items: &[ItemView],
    next_cursor: Option<&ListCursor>,
    actors: &[ActorView],
) -> String {
    let mut blocks = vec![format!("Items on this page: {}", items.len())];
    blocks.extend(items.iter().map(|item| item_view_text(item, actors)));
    blocks.push(next_cursor.map_or_else(
        || "No more items".to_owned(),
        |cursor| {
            serde_json::to_string(cursor).map_or_else(
                |_| "More items exist, but the next cursor could not be written".to_owned(),
                |cursor| format!("Next page: pass cursor {cursor}"),
            )
        },
    ));
    blocks.join("\n\n")
}

/// One page of unread changes: how many, each change with the item as it is now, then where
/// the caller has read through and how to continue.
pub(super) fn inbox_text(
    actors: &[ActorView],
    entries: &[InboxEntry],
    next_after: Option<ChangePosition>,
    read_through: ChangePosition,
) -> String {
    let mut blocks = vec![format!("Unread changes on this page: {}", entries.len())];
    blocks.extend(entries.iter().map(|entry| {
        let (kind, id) = entry.change.item.kind_and_id();
        format!(
            "Change {}: {} {kind} {id} by {}\n{}",
            entry.position.get(),
            change_event_text(&entry.change.event, actors),
            actor_display_text(actors, &entry.change.actor),
            item_view_text(&entry.item, actors)
        )
    }));
    blocks.push(format!(
        "You have read through change {}",
        read_through.get()
    ));
    blocks.push(next_after.map_or_else(
        || "No more unread changes".to_owned(),
        |position| format!("More unread changes: pass after {}", position.get()),
    ));
    blocks.join("\n\n")
}

/// A read mark moved: what it covers and through which change.
pub(super) fn marked_text(scope: &ReadScope, through: ChangePosition) -> String {
    match scope {
        ReadScope::Inbox => format!("Marked read: your inbox through change {}", through.get()),
        ReadScope::Thread { thread_id } => format!(
            "Marked read: thread {thread_id} through change {}",
            through.get()
        ),
    }
}

/// Every change kind Central reports is worded, so a new one fails to compile until it is.
fn change_event_text(event: &ChangeEvent, actors: &[ActorView]) -> String {
    match event {
        ChangeEvent::Created => "created".to_owned(),
        ChangeEvent::Updated => "updated".to_owned(),
        ChangeEvent::Removed => "removed".to_owned(),
        ChangeEvent::Posted => "posted to".to_owned(),
        ChangeEvent::Resolved => "resolved".to_owned(),
        ChangeEvent::StateChanged => "changed the state of".to_owned(),
        ChangeEvent::Joined { member } => format!("{} joined", actor_display_text(actors, member)),
        ChangeEvent::Left { member } => format!("{} left", actor_display_text(actors, member)),
        ChangeEvent::NotificationsOff { member } => {
            format!(
                "{} turned notifications off for",
                actor_display_text(actors, member)
            )
        }
        ChangeEvent::NotificationsOn { member } => format!(
            "{} turned notifications on for",
            actor_display_text(actors, member)
        ),
        ChangeEvent::ProjectRoleGranted { holder, role } => {
            format!(
                "{} was granted {} on",
                actor_display_text(actors, holder),
                project_role(*role)
            )
        }
        ChangeEvent::ProjectRoleEnded { holder, role } => {
            format!(
                "{} no longer holds {} on",
                actor_display_text(actors, holder),
                project_role(*role)
            )
        }
        ChangeEvent::DeliverableRoleGranted { holder, role } => {
            format!(
                "{} was granted {} on",
                actor_display_text(actors, holder),
                deliverable_role(*role)
            )
        }
        ChangeEvent::DeliverableRoleEnded { holder, role } => {
            format!(
                "{} no longer holds {} on",
                actor_display_text(actors, holder),
                deliverable_role(*role)
            )
        }
    }
}

const fn project_role(role: ProjectRole) -> &'static str {
    match role {
        ProjectRole::Lead => "lead",
        ProjectRole::Advisor => "advisor",
    }
}

const fn deliverable_role(role: DeliverableRole) -> &'static str {
    match role {
        DeliverableRole::Implementer => "implementer",
        DeliverableRole::Verifier => "verifier",
        DeliverableRole::Reviewer => "reviewer",
    }
}
