//! Live CentralObject enforcement helpers for the three cross-workspace checkpoints
//! (`workspace-collaboration/DEL-01`, `R1`, `R2`, `sessions/D85`).
//!
//! Every checkpoint reads live `actor_machine_sessions`, `login_machine_allowances`,
//! `workspace_collaborations`, and `workspace_shared_threads` rows and delegates the admission
//! decision exclusively to `workspace_rules::workspace_collaboration_checkpoints`.
use crate::workspace_collaboration_store as store;
use central_storage::StoreFailure;
use fleet_runtime::FleetRuntime;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_workspace_access::WorkspaceAccess;
use workspace_ids::{SessionRef, ThreadId, WorkspaceCollaborationId, WorkspaceId};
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

/// Strict item-kind classification shared by CP2 (notice fanout/window firing) and CP3
/// (in-flight notice delivery). Private items (`Project`, `WorkLogEntry`, etc.) can never be
/// upgraded to a shared-thread resource merely by carrying an invited `thread_id`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NoticeItemKind<'a> {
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
        ItemRef::Post(_) | ItemRef::Link(_) | ItemRef::Reference(_) => match thread_id {
            Some(tid) => NoticeItemKind::Thread(tid),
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
        Identity::Person { .. } | Identity::RouterComponent { .. } => None,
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
/// Blocks cross-workspace internal projects, internal work logs, uninvited threads, withdrawn
/// machine allowances, and non-active bilateral collaborations for registered sessions.
pub(crate) async fn admit_notice_recipient_held<Host: CentralStore>(
    host: &Host,
    source_workspace_id: &WorkspaceId,
    target: &SessionRef,
    thread_id: Option<&ThreadId>,
    item: &ItemRef,
) -> Result<bool, StoreFailure> {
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
        host,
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

/// Checkpoint 3 — `mail_delivery_authority` live in-flight delivery admission.
///
/// Re-evaluates live `login_machine_allowances`, live `workspace_collaborations`, and live
/// `workspace_shared_threads` PK lookup before offering or delivering any `Direct` or `Notice`
/// message. For `Direct` mail, preserves legacy `messages/D6` fallback ONLY when neither sender
/// nor recipient is registered; mixed registration `(Some, None)` / `(None, Some)` fails closed.
pub(crate) async fn admit_mail_delivery_held<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    message: &MessageRecord,
    resolved_sender: Option<&ResolvedSender>,
) -> Result<bool, StoreFailure> {
    let host = execution.statement_host();
    let recipient_ws = store::read_session_home_workspace(host, &message.target).await?;

    match &message.body {
        MessageBody::Direct { .. } => {
            let sender_session =
                resolve_direct_sender_session(execution, &message.sender, resolved_sender).await?;
            let sender_ws = match sender_session {
                Some(session) => store::read_session_home_workspace(host, &session).await?,
                None => None,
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
                let NoticeItemKind::Thread(thread_id) =
                    classify_notice_item_kind(&item.item, item.thread_id.as_ref())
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

async fn resolve_direct_sender_session<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    sender: &MessageSender,
    resolved_sender: Option<&ResolvedSender>,
) -> Result<Option<SessionRef>, StoreFailure> {
    if let Some(resolved) = resolved_sender {
        return Ok(match resolved {
            ResolvedSender::Session { session, .. } => Some(session.clone()),
            ResolvedSender::Person { .. } | ResolvedSender::Central {} => None,
        });
    }
    let MessageSender::Actor(actor_id) = sender else {
        return Ok(None);
    };
    let access = WorkspaceAccess::new(execution);
    let views = access.actor_views(std::slice::from_ref(actor_id)).await?;
    Ok(match views.first().map(|view| &view.identity) {
        Some(Identity::AgentSession { session }) => Some(session.clone()),
        Some(Identity::Person { .. } | Identity::RouterComponent { .. }) | None => None,
    })
}

async fn read_bilateral_record_if_cross<Host: CentralStore>(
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

async fn read_bilateral_status_if_cross<Host: CentralStore>(
    host: &Host,
    one: &WorkspaceId,
    other: &WorkspaceId,
) -> Result<BilateralCollaborationStatus, StoreFailure> {
    Ok(read_bilateral_record_if_cross(host, one, other).await?.0)
}

async fn classify_resource_visibility<Host: CentralStore>(
    host: &Host,
    source_workspace_id: &WorkspaceId,
    recipient_workspace_id: &WorkspaceId,
    expected_collaboration_id: Option<&WorkspaceCollaborationId>,
    thread_id: Option<&ThreadId>,
    item: &ItemRef,
) -> Result<WorkspaceResourceVisibility, StoreFailure> {
    match classify_notice_item_kind(item, thread_id) {
        NoticeItemKind::Thread(thread_id) => {
            let invited = if source_workspace_id == recipient_workspace_id {
                true
            } else {
                store::verify_shared_thread_invitation_for_collaboration(
                    host,
                    source_workspace_id,
                    thread_id,
                    recipient_workspace_id,
                    expected_collaboration_id,
                )
                .await?
            };
            Ok(WorkspaceResourceVisibility::Thread {
                thread_id: thread_id.clone(),
                invited_to_recipient_workspace: invited,
            })
        }
        NoticeItemKind::InternalProject => Ok(WorkspaceResourceVisibility::InternalProject),
        NoticeItemKind::InternalWorkLog => Ok(WorkspaceResourceVisibility::InternalWorkLog),
    }
}

#[cfg(test)]
#[path = "workspace_collaboration_checkpoints_test.rs"]
mod tests;
