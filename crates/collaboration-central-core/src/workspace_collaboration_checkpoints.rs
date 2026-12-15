//! Live CentralObject enforcement helpers for the three cross-workspace checkpoints
//! (`workspace-collaboration/DEL-01`, `R1`, `R2`, `sessions/D85`).
//!
//! Every checkpoint reads live `actor_machine_sessions`, `login_machine_allowances`,
//! `workspace_collaborations`, and `workspace_shared_threads` rows (and, for cross-workspace
//! `Link`/`Reference` notices, verifies the recorded parent in the owning workspace store) and
//! delegates the admission decision exclusively to
//! `workspace_rules::workspace_collaboration_checkpoints`.
use crate::workspace_bot_store as bot_store;
use crate::workspace_collaboration_store as store;
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_runtime::FleetRuntime;
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores,
    guarded_statements::text,
    stored_values::{column, string},
    workspace_decode_error::corrupt,
};
use fleet_workspace_access::WorkspaceAccess;
use workspace_ids::{
    LinkId, PersonId, ReferenceId, SessionRef, ThreadId, WorkspaceCollaborationId, WorkspaceId,
};
use workspace_model::workspace_collaboration_wire::CanonicalWorkspacePair;
use workspace_model::{
    Identity, ItemRef, ResolvedSender,
    central_mail::{MessageBody, MessageRecord, MessageSender},
};
use workspace_rules::workspace_collaboration_checkpoints::{
    BilateralCollaborationStatus, DirectSendEnqueueCheck, DirectSendEnqueueDecision,
    MailDeliveryCheck, MailDeliveryDecision, MailDeliveryScope, WorkspaceDrainNoticeCheck,
    WorkspaceDrainNoticeDecision, WorkspaceResourceVisibility, admit_direct_send_enqueue,
    admit_mail_delivery, admit_workspace_drain_notice,
};

pub(crate) const SELECT_LINK_PARENT_THREAD_SQL: &str = "\
SELECT l.source_kind, \
       CASE \
           WHEN l.source_kind = 'thread' THEN l.source_id \
           WHEN l.source_kind = 'post' THEN p.thread_id \
           ELSE NULL \
       END AS resolved_thread_id \
FROM workspace_links l \
LEFT JOIN workspace_posts p \
  ON l.source_kind = 'post' AND p.post_id = l.source_id \
WHERE l.link_id = ?1";

pub(crate) const SELECT_REFERENCE_PARENT_THREAD_SQL: &str = "\
SELECT r.source_kind, \
       CASE \
           WHEN r.source_kind = 'thread' THEN r.source_id \
           WHEN r.source_kind = 'post' THEN p.thread_id \
           ELSE NULL \
       END AS resolved_thread_id \
FROM workspace_item_references r \
LEFT JOIN workspace_posts p \
  ON r.source_kind = 'post' AND p.post_id = r.source_id \
WHERE r.reference_id = ?1";

pub(crate) const SELECT_RELATION_CREATED_THREAD_SQL: &str = "\
SELECT thread_id \
FROM workspace_changes \
WHERE item_kind = ?1 AND item_id = ?2 AND change_kind = 'created' \
ORDER BY position ASC \
LIMIT 1";

/// Strict item-kind classification shared by CP2 (notice fanout/window firing) and CP3
/// (in-flight notice delivery). Private items (`Project`, `WorkLogEntry`, etc.) can never be
/// upgraded to a shared-thread resource merely by carrying an invited `thread_id`, and
/// `Link`/`Reference` items must have their recorded parent verified against the owning workspace
/// store before being treated as a thread resource.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NoticeItemKind<'a> {
    Thread(&'a ThreadId),
    LinkOnThread {
        link_id: &'a LinkId,
        thread_id: &'a ThreadId,
    },
    ReferenceOnThread {
        reference_id: &'a ReferenceId,
        thread_id: &'a ThreadId,
    },
    InternalProject,
    InternalWorkLog,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResolvedNoticeResource<'a> {
    Thread(&'a ThreadId),
    InternalProject,
    InternalWorkLog,
}

fn classify_notice_item_kind<'a>(
    item: &'a ItemRef,
    thread_id: Option<&'a ThreadId>,
) -> NoticeItemKind<'a> {
    match item {
        ItemRef::Thread(tid) => match thread_id {
            None => NoticeItemKind::Thread(tid),
            Some(declared) if declared == tid => NoticeItemKind::Thread(tid),
            Some(_) => NoticeItemKind::InternalWorkLog,
        },
        ItemRef::Post(_) => match thread_id {
            Some(tid) => NoticeItemKind::Thread(tid),
            None => NoticeItemKind::InternalWorkLog,
        },
        ItemRef::Link(link_id) => match thread_id {
            Some(tid) => NoticeItemKind::LinkOnThread {
                link_id,
                thread_id: tid,
            },
            None => NoticeItemKind::InternalWorkLog,
        },
        ItemRef::Reference(reference_id) => match thread_id {
            Some(tid) => NoticeItemKind::ReferenceOnThread {
                reference_id,
                thread_id: tid,
            },
            None => NoticeItemKind::InternalWorkLog,
        },
        ItemRef::Workspace(_)
        | ItemRef::Area(_)
        | ItemRef::Project(_)
        | ItemRef::Initiative(_)
        | ItemRef::Deliverable(_)
        | ItemRef::Issue(_)
        | ItemRef::BacklogItem(_)
        | ItemRef::ProjectRole(_)
        | ItemRef::DeliverableRole(_) => NoticeItemKind::InternalProject,
        ItemRef::WorkLogEntry(_) | ItemRef::ThreadMember(_) => NoticeItemKind::InternalWorkLog,
    }
}

/// Checkpoint 1 — `direct_send_requests` enqueue admission.
///
/// Enforces live `login_machine_allowances` + live `workspace_collaborations` for registered
/// sessions. Preserves legacy `messages/D6` fallback ONLY when neither sender nor recipient is
/// registered in `actor_machine_sessions`; mixed registration `(Some, None)` / `(None, Some)`
/// fails closed.
pub(crate) async fn admit_direct_send_held<Host: CentralStore>(
    host: &Host,
    sender_identity: &Identity,
    recipient: &SessionRef,
) -> Result<bool, StoreFailure> {
    let sender_registered = match sender_identity {
        Identity::AgentSession { session } => store::read_session_home_workspace(host, session)
            .await?
            .map(|workspace_id| (session, workspace_id)),
        Identity::Person { .. } => None,
    };
    let recipient_ws = store::read_session_home_workspace(host, recipient).await?;

    match (sender_registered, recipient_ws) {
        (Some((sender, sender_workspace_id)), Some(recipient_workspace_id)) => {
            let sender_allowance = store::read_machine_workspace_allowance(
                host,
                &sender.machine_id,
                &sender_workspace_id,
            )
            .await?;
            let recipient_allowance = store::read_machine_workspace_allowance(
                host,
                &recipient.machine_id,
                &recipient_workspace_id,
            )
            .await?;
            let bilateral_state =
                read_bilateral_status_if_cross(host, &sender_workspace_id, &recipient_workspace_id)
                    .await?;
            let decision = admit_direct_send_enqueue(&DirectSendEnqueueCheck {
                sender_workspace_id,
                sender_allowance,
                recipient_workspace_id,
                recipient_allowance,
                bilateral_state,
            });
            Ok(matches!(decision, DirectSendEnqueueDecision::Admitted))
        }
        (Some(_), None) | (None, Some(_)) => Ok(false),
        (None, None) => Ok(true),
    }
}

/// Checkpoint 2 — `workspace_drain` notice fanout admission.
///
/// Blocks cross-workspace internal projects, internal work logs, uninvited threads, private links
/// or references carrying an invited `thread_id`, withdrawn machine allowances, and non-active
/// bilateral collaborations for registered sessions.
pub(crate) async fn admit_notice_recipient_held<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    source_workspace_id: &WorkspaceId,
    target: &SessionRef,
    thread_id: Option<&ThreadId>,
    item: &ItemRef,
) -> Result<bool, StoreFailure> {
    let host = execution.statement_host();
    let Some(recipient_workspace_id) = store::read_session_home_workspace(host, target).await?
    else {
        return Ok(true);
    };
    let recipient_allowance =
        store::read_machine_workspace_allowance(host, &target.machine_id, &recipient_workspace_id)
            .await?;
    let (bilateral_state, collaboration_id) =
        read_bilateral_record_if_cross(host, source_workspace_id, &recipient_workspace_id).await?;
    let resource = classify_resource_visibility(
        execution,
        source_workspace_id,
        &recipient_workspace_id,
        collaboration_id.as_ref(),
        thread_id,
        item,
    )
    .await?;
    let decision = admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
        source_workspace_id: source_workspace_id.clone(),
        recipient_workspace_id,
        recipient_allowance,
        bilateral_state,
        resource,
    });
    Ok(matches!(decision, WorkspaceDrainNoticeDecision::Fanout))
}

pub(crate) enum MailAdmissionFailure {
    Corrupt(central_storage::CorruptReason),
    RemoteWorkspaceUnavailable,
    CentralUnavailable(StoreFailure),
}

impl From<StoreFailure> for MailAdmissionFailure {
    fn from(error: StoreFailure) -> Self {
        match error {
            StoreFailure::Corrupt { reason } => Self::Corrupt(reason),
            other => Self::CentralUnavailable(other),
        }
    }
}

/// Checkpoint 3 — `mail_delivery_authority` live in-flight delivery admission.
///
/// Re-evaluates live `login_machine_allowances`, live `workspace_collaborations`, live
/// `workspace_shared_threads` PK lookup (including collaboration ID match), and owning-workspace
/// recorded parents for `Link`/`Reference` notices before offering or delivering any `Direct` or
/// `Notice` message. For `Direct` mail, preserves legacy `messages/D6` fallback ONLY when neither
/// sender nor recipient is registered; mixed registration `(Some, None)` / `(None, Some)` fails
/// closed.
pub(crate) async fn admit_mail_delivery_held<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    message: &MessageRecord,
    resolved_sender: Option<&ResolvedSender>,
) -> Result<bool, MailAdmissionFailure> {
    let host = execution.statement_host();
    let recipient_ws = store::read_session_home_workspace(host, &message.target).await?;

    match &message.body {
        MessageBody::Direct { .. } => {
            let sender_ws = if let MessageSender::Actor(actor_id) = &message.sender
                && let Some(bot) = bot_store::read_workspace_bot_by_actor_id(host, actor_id).await?
            {
                if bot.state() != workspace_model::workspace_bot_wire::WorkspaceBotState::Active {
                    return Ok(false);
                }
                Some(bot.workspace_id().clone())
            } else {
                match resolve_direct_sender(execution, &message.sender, resolved_sender).await? {
                    Some(DirectSenderOrigin::Session(session)) => {
                        store::read_session_home_workspace(host, &session).await?
                    }
                    // A person's nudge is delivered only while the person still
                    // uses the recipient workspace's Board and the recipient
                    // machine is still allowed into it (`DEL-BN-1` R1). An
                    // unregistered recipient keeps the `messages/D6` path.
                    Some(DirectSenderOrigin::Person(person_id)) => {
                        let Some(recipient_workspace_id) = recipient_ws else {
                            return Ok(true);
                        };
                        return crate::person_direct_send_boundary::admit_person_mail_delivery_held(
                            host,
                            execution.organization().as_str(),
                            &person_id,
                            &recipient_workspace_id,
                            &message.target.machine_id,
                        )
                        .await.map_err(Into::into);
                    }
                    None => None,
                }
            };
            let (origin_workspace_id, recipient_workspace_id) = match (sender_ws, recipient_ws) {
                (None, None) => return Ok(true),
                (Some(_), None) | (None, Some(_)) => return Ok(false),
                (Some(origin_ws), Some(recipient_ws)) => (origin_ws, recipient_ws),
            };
            let recipient_allowance = store::read_machine_workspace_allowance(
                host,
                &message.target.machine_id,
                &recipient_workspace_id,
            )
            .await?;
            let bilateral_state =
                read_bilateral_status_if_cross(host, &origin_workspace_id, &recipient_workspace_id)
                    .await?;
            let decision = admit_mail_delivery(&MailDeliveryCheck {
                origin_workspace_id,
                recipient_workspace_id,
                recipient_allowance,
                bilateral_state,
                scope: MailDeliveryScope::DirectMessage,
            });
            Ok(matches!(decision, MailDeliveryDecision::Deliver))
        }
        MessageBody::Notice { items } => {
            let Some(recipient_workspace_id) = recipient_ws else {
                return Ok(true);
            };
            if items.is_empty() {
                return Ok(false);
            }
            let recipient_allowance = store::read_machine_workspace_allowance(
                host,
                &message.target.machine_id,
                &recipient_workspace_id,
            )
            .await?;
            for item in items {
                if item.workspace_id == recipient_workspace_id {
                    let decision = admit_mail_delivery(&MailDeliveryCheck {
                        origin_workspace_id: item.workspace_id.clone(),
                        recipient_workspace_id: recipient_workspace_id.clone(),
                        recipient_allowance,
                        bilateral_state: BilateralCollaborationStatus::Absent,
                        scope: MailDeliveryScope::DirectMessage,
                    });
                    if matches!(decision, MailDeliveryDecision::Block(_)) {
                        return Ok(false);
                    }
                    continue;
                }
                let ResolvedNoticeResource::Thread(thread_id) = resolve_cross_workspace_resource(
                    execution,
                    &item.workspace_id,
                    &item.item,
                    item.thread_id.as_ref(),
                )
                .await
                .map_err(|failure| match failure {
                    StoreFailure::Corrupt { reason } => MailAdmissionFailure::Corrupt(reason),
                    _ => MailAdmissionFailure::RemoteWorkspaceUnavailable,
                })?
                else {
                    return Ok(false);
                };
                let (bilateral_state, collaboration_id) = read_bilateral_record_if_cross(
                    host,
                    &item.workspace_id,
                    &recipient_workspace_id,
                )
                .await?;
                let invitation_still_active =
                    store::verify_shared_thread_invitation_for_collaboration(
                        host,
                        &item.workspace_id,
                        thread_id,
                        &recipient_workspace_id,
                        collaboration_id.as_ref(),
                    )
                    .await?;
                let decision = admit_mail_delivery(&MailDeliveryCheck {
                    origin_workspace_id: item.workspace_id.clone(),
                    recipient_workspace_id: recipient_workspace_id.clone(),
                    recipient_allowance,
                    bilateral_state,
                    scope: MailDeliveryScope::SharedThreadNotice {
                        thread_id: thread_id.clone(),
                        invitation_still_active,
                    },
                });
                if matches!(decision, MailDeliveryDecision::Block(_)) {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        MessageBody::Wake { .. }
        | MessageBody::Automation { .. }
        | MessageBody::DeliveryOutcome { .. } => Ok(true),
    }
}

/// Who sent a direct message, when it is a session or a signed-in person.
enum DirectSenderOrigin {
    Session(SessionRef),
    Person(PersonId),
}

async fn resolve_direct_sender<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    sender: &MessageSender,
    resolved_sender: Option<&ResolvedSender>,
) -> Result<Option<DirectSenderOrigin>, StoreFailure> {
    if let Some(resolved) = resolved_sender {
        return Ok(match resolved {
            ResolvedSender::Session { session, .. } => {
                Some(DirectSenderOrigin::Session(session.clone()))
            }
            ResolvedSender::Person { person_id, .. } => {
                Some(DirectSenderOrigin::Person(person_id.clone()))
            }
            ResolvedSender::Central {} => None,
        });
    }
    let MessageSender::Actor(actor_id) = sender else {
        return Ok(None);
    };
    let access = WorkspaceAccess::new(execution);
    let views = access.actor_views(std::slice::from_ref(actor_id)).await?;
    Ok(match views.first().map(|view| &view.identity) {
        Some(Identity::AgentSession { session }) => {
            Some(DirectSenderOrigin::Session(session.clone()))
        }
        Some(Identity::Person { person_id }) => Some(DirectSenderOrigin::Person(person_id.clone())),
        None => None,
    })
}

pub(crate) async fn read_bilateral_record_if_cross<Host: CentralStore>(
    host: &Host,
    one: &WorkspaceId,
    other: &WorkspaceId,
) -> Result<
    (
        BilateralCollaborationStatus,
        Option<WorkspaceCollaborationId>,
    ),
    StoreFailure,
> {
    let Ok(pair) = CanonicalWorkspacePair::new(one.clone(), other.clone()) else {
        return Ok((BilateralCollaborationStatus::Absent, None));
    };
    Ok(
        match store::read_collaboration_by_pair(host, &pair).await? {
            Some(record) => (
                BilateralCollaborationStatus::State(record.state()),
                Some(record.collaboration_id().clone()),
            ),
            None => (BilateralCollaborationStatus::Absent, None),
        },
    )
}

pub(crate) async fn read_bilateral_status_if_cross<Host: CentralStore>(
    host: &Host,
    one: &WorkspaceId,
    other: &WorkspaceId,
) -> Result<BilateralCollaborationStatus, StoreFailure> {
    Ok(read_bilateral_record_if_cross(host, one, other).await?.0)
}

pub(crate) async fn resolve_cross_workspace_resource<
    'a,
    Host: CentralStore,
    Stores: WorkspaceStores,
>(
    execution: &FleetRuntime<Host, Stores>,
    source_workspace_id: &WorkspaceId,
    item: &'a ItemRef,
    thread_id: Option<&'a ThreadId>,
) -> Result<ResolvedNoticeResource<'a>, StoreFailure> {
    match classify_notice_item_kind(item, thread_id) {
        NoticeItemKind::Thread(tid) => Ok(ResolvedNoticeResource::Thread(tid)),
        NoticeItemKind::LinkOnThread {
            link_id,
            thread_id: expected_tid,
        } => {
            let recorded =
                read_link_parent_thread_id(execution, source_workspace_id, link_id).await?;
            if recorded.as_ref() == Some(expected_tid) {
                Ok(ResolvedNoticeResource::Thread(expected_tid))
            } else {
                Ok(ResolvedNoticeResource::InternalWorkLog)
            }
        }
        NoticeItemKind::ReferenceOnThread {
            reference_id,
            thread_id: expected_tid,
        } => {
            let recorded =
                read_reference_parent_thread_id(execution, source_workspace_id, reference_id)
                    .await?;
            if recorded.as_ref() == Some(expected_tid) {
                Ok(ResolvedNoticeResource::Thread(expected_tid))
            } else {
                Ok(ResolvedNoticeResource::InternalWorkLog)
            }
        }
        NoticeItemKind::InternalProject => Ok(ResolvedNoticeResource::InternalProject),
        NoticeItemKind::InternalWorkLog => Ok(ResolvedNoticeResource::InternalWorkLog),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LiveRelationParent {
    FoundThread(ThreadId),
    FoundPrivate,
    Absent,
}

async fn read_link_parent_thread_id<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    source_workspace_id: &WorkspaceId,
    link_id: &LinkId,
) -> Result<Option<ThreadId>, StoreFailure> {
    read_relation_parent_thread_id(
        execution,
        source_workspace_id,
        SELECT_LINK_PARENT_THREAD_SQL,
        "workspace_links.source_kind",
        "link",
        link_id.as_str(),
    )
    .await
}

async fn read_reference_parent_thread_id<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    source_workspace_id: &WorkspaceId,
    reference_id: &ReferenceId,
) -> Result<Option<ThreadId>, StoreFailure> {
    read_relation_parent_thread_id(
        execution,
        source_workspace_id,
        SELECT_REFERENCE_PARENT_THREAD_SQL,
        "workspace_item_references.source_kind",
        "reference",
        reference_id.as_str(),
    )
    .await
}

async fn read_relation_parent_thread_id<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    source_workspace_id: &WorkspaceId,
    live_sql: &'static str,
    source_kind_field: &'static str,
    item_kind: &'static str,
    item_id: &str,
) -> Result<Option<ThreadId>, StoreFailure> {
    let rows = execution
        .read_workspace(
            source_workspace_id,
            Statement {
                sql: live_sql,
                args: vec![text(item_id)],
            },
        )
        .await?;
    match decode_relation_parent_thread(&rows, source_kind_field)? {
        LiveRelationParent::FoundThread(thread_id) => Ok(Some(thread_id)),
        LiveRelationParent::FoundPrivate => Ok(None),
        LiveRelationParent::Absent => {
            let change_rows = execution
                .read_workspace(
                    source_workspace_id,
                    Statement {
                        sql: SELECT_RELATION_CREATED_THREAD_SQL,
                        args: vec![text(item_kind), text(item_id)],
                    },
                )
                .await?;
            decode_created_relation_thread(&change_rows)
        }
    }
}

pub(crate) fn decode_relation_parent_thread(
    rows: &ReadOutcome,
    source_kind_field: &'static str,
) -> Result<LiveRelationParent, StoreFailure> {
    let Some(row) = rows.rows.first() else {
        return Ok(LiveRelationParent::Absent);
    };
    let source_kind = string(rows, row, "source_kind")?;
    // Strictly match the 6 permitted `workspace_model::ReferenceSource` kinds.
    match source_kind {
        "thread" => match column(rows, row, "resolved_thread_id")? {
            SqlValue::Text(raw) => raw
                .parse::<ThreadId>()
                .map(LiveRelationParent::FoundThread)
                .map_err(|_| corrupt(source_kind_field)),
            _ => Err(corrupt(source_kind_field)),
        },
        "post" => match column(rows, row, "resolved_thread_id")? {
            SqlValue::Null => Ok(LiveRelationParent::FoundPrivate),
            SqlValue::Text(raw) => raw
                .parse::<ThreadId>()
                .map(LiveRelationParent::FoundThread)
                .map_err(|_| corrupt(source_kind_field)),
            _ => Err(corrupt(source_kind_field)),
        },
        "initiative" | "deliverable" | "workLogEntry" | "backlogItem" => {
            Ok(LiveRelationParent::FoundPrivate)
        }
        _ => Err(corrupt(source_kind_field)),
    }
}

pub(crate) fn decode_created_relation_thread(
    rows: &ReadOutcome,
) -> Result<Option<ThreadId>, StoreFailure> {
    let Some(row) = rows.rows.first() else {
        return Ok(None);
    };
    match column(rows, row, "thread_id")? {
        SqlValue::Null => Ok(None),
        SqlValue::Text(raw) => raw
            .parse::<ThreadId>()
            .map(Some)
            .map_err(|_| corrupt("workspace_changes.thread_id")),
        _ => Err(corrupt("workspace_changes.thread_id")),
    }
}

pub(crate) async fn classify_resource_visibility<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    source_workspace_id: &WorkspaceId,
    recipient_workspace_id: &WorkspaceId,
    expected_collaboration_id: Option<&WorkspaceCollaborationId>,
    thread_id: Option<&ThreadId>,
    item: &ItemRef,
) -> Result<WorkspaceResourceVisibility, StoreFailure> {
    if source_workspace_id == recipient_workspace_id {
        return Ok(match classify_notice_item_kind(item, thread_id) {
            NoticeItemKind::Thread(tid)
            | NoticeItemKind::LinkOnThread { thread_id: tid, .. }
            | NoticeItemKind::ReferenceOnThread { thread_id: tid, .. } => {
                WorkspaceResourceVisibility::Thread {
                    thread_id: tid.clone(),
                    invited_to_recipient_workspace: true,
                }
            }
            NoticeItemKind::InternalProject => WorkspaceResourceVisibility::InternalProject,
            NoticeItemKind::InternalWorkLog => WorkspaceResourceVisibility::InternalWorkLog,
        });
    }
    match resolve_cross_workspace_resource(execution, source_workspace_id, item, thread_id).await? {
        ResolvedNoticeResource::Thread(thread_id) => {
            let invited = store::verify_shared_thread_invitation_for_collaboration(
                execution.statement_host(),
                source_workspace_id,
                thread_id,
                recipient_workspace_id,
                expected_collaboration_id,
            )
            .await?;
            Ok(WorkspaceResourceVisibility::Thread {
                thread_id: thread_id.clone(),
                invited_to_recipient_workspace: invited,
            })
        }
        ResolvedNoticeResource::InternalProject => Ok(WorkspaceResourceVisibility::InternalProject),
        ResolvedNoticeResource::InternalWorkLog => Ok(WorkspaceResourceVisibility::InternalWorkLog),
    }
}

#[cfg(test)]
#[path = "workspace_collaboration_checkpoints_test.rs"]
mod tests;
