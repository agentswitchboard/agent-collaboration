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
use workspace_ids::{SessionRef, ThreadId, WorkspaceId};
use workspace_model::workspace_collaboration_wire::CanonicalWorkspacePair;
use workspace_model::{
    Identity, ItemRef, ResolvedSender,
    central_mail::{MessageBody, MessageRecord, MessageSender},
};
use workspace_rules::workspace_collaboration_checkpoints::{
    BilateralCollaborationStatus, DirectSendEnqueueCheck, DirectSendEnqueueDecision,
    MachineWorkspaceAllowance, MailDeliveryCheck, MailDeliveryDecision, MailDeliveryScope,
    WorkspaceDrainNoticeCheck, WorkspaceDrainNoticeDecision, WorkspaceResourceVisibility,
    admit_direct_send_enqueue, admit_mail_delivery, admit_workspace_drain_notice,
};

/// Checkpoint 1 — `direct_send_requests` enqueue admission.
///
/// Enforces live `login_machine_allowances` + live `workspace_collaborations` for any session
/// registered in `actor_machine_sessions`. Preserves legacy `messages/D6` fallback only when
/// neither sender nor recipient is registered in `actor_machine_sessions`.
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
        (Some((sender, sender_workspace_id)), None) => {
            let sender_allowance = store::read_machine_workspace_allowance(
                host,
                &sender.machine_id,
                &sender_workspace_id,
            )
            .await?;
            let decision = admit_direct_send_enqueue(&DirectSendEnqueueCheck {
                sender_workspace_id: sender_workspace_id.clone(),
                sender_allowance,
                recipient_workspace_id: sender_workspace_id,
                recipient_allowance: MachineWorkspaceAllowance::Active,
                bilateral_state: BilateralCollaborationStatus::Absent,
            });
            Ok(matches!(decision, DirectSendEnqueueDecision::Admitted))
        }
        (None, Some(recipient_workspace_id)) => {
            let recipient_allowance = store::read_machine_workspace_allowance(
                host,
                &recipient.machine_id,
                &recipient_workspace_id,
            )
            .await?;
            let decision = admit_direct_send_enqueue(&DirectSendEnqueueCheck {
                sender_workspace_id: recipient_workspace_id.clone(),
                sender_allowance: MachineWorkspaceAllowance::Active,
                recipient_workspace_id,
                recipient_allowance,
                bilateral_state: BilateralCollaborationStatus::Absent,
            });
            Ok(matches!(decision, DirectSendEnqueueDecision::Admitted))
        }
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
    let bilateral_state =
        read_bilateral_status_if_cross(host, source_workspace_id, &recipient_workspace_id).await?;
    let resource = classify_resource_visibility(
        host,
        source_workspace_id,
        &recipient_workspace_id,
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
/// message to a registered session.
pub(crate) async fn admit_mail_delivery_held<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    message: &MessageRecord,
    resolved_sender: Option<&ResolvedSender>,
) -> Result<bool, StoreFailure> {
    let host = execution.statement_host();
    let Some(recipient_workspace_id) =
        store::read_session_home_workspace(host, &message.target).await?
    else {
        return Ok(true);
    };
    let recipient_allowance = store::read_machine_workspace_allowance(
        host,
        &message.target.machine_id,
        &recipient_workspace_id,
    )
    .await?;

    match &message.body {
        MessageBody::Direct { .. } => {
            let sender_session =
                resolve_direct_sender_session(execution, &message.sender, resolved_sender).await?;
            let origin_workspace_id = match sender_session {
                Some(session) => store::read_session_home_workspace(host, &session).await?,
                None => None,
            };
            let (origin_workspace_id, bilateral_state) = match origin_workspace_id {
                Some(origin_ws) => {
                    let bilateral =
                        read_bilateral_status_if_cross(host, &origin_ws, &recipient_workspace_id)
                            .await?;
                    (origin_ws, bilateral)
                }
                None => (
                    recipient_workspace_id.clone(),
                    BilateralCollaborationStatus::Absent,
                ),
            };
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
            if items.is_empty() {
                return Ok(false);
            }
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
                let thread_id = item.thread_id.as_ref().or(match &item.item {
                    ItemRef::Thread(thread_id) => Some(thread_id),
                    ItemRef::Workspace(_)
                    | ItemRef::Area(_)
                    | ItemRef::Project(_)
                    | ItemRef::Initiative(_)
                    | ItemRef::Deliverable(_)
                    | ItemRef::Issue(_)
                    | ItemRef::Post(_)
                    | ItemRef::WorkLogEntry(_)
                    | ItemRef::BacklogItem(_)
                    | ItemRef::Reference(_)
                    | ItemRef::Link(_)
                    | ItemRef::ThreadMember(_)
                    | ItemRef::ProjectRole(_)
                    | ItemRef::DeliverableRole(_) => None,
                });
                let Some(thread_id) = thread_id else {
                    return Ok(false);
                };
                let bilateral_state = read_bilateral_status_if_cross(
                    host,
                    &item.workspace_id,
                    &recipient_workspace_id,
                )
                .await?;
                let invitation_still_active = store::has_shared_thread_invitation(
                    host,
                    &item.workspace_id,
                    thread_id,
                    &recipient_workspace_id,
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

async fn read_bilateral_status_if_cross<Host: CentralStore>(
    host: &Host,
    one: &WorkspaceId,
    other: &WorkspaceId,
) -> Result<BilateralCollaborationStatus, StoreFailure> {
    let Ok(pair) = CanonicalWorkspacePair::new(one.clone(), other.clone()) else {
        return Ok(BilateralCollaborationStatus::Absent);
    };
    store::read_bilateral_status(host, &pair).await
}

async fn classify_resource_visibility<Host: CentralStore>(
    host: &Host,
    source_workspace_id: &WorkspaceId,
    recipient_workspace_id: &WorkspaceId,
    thread_id: Option<&ThreadId>,
    item: &ItemRef,
) -> Result<WorkspaceResourceVisibility, StoreFailure> {
    let effective_thread = thread_id.or(match item {
        ItemRef::Thread(id) => Some(id),
        ItemRef::Workspace(_)
        | ItemRef::Area(_)
        | ItemRef::Project(_)
        | ItemRef::Initiative(_)
        | ItemRef::Deliverable(_)
        | ItemRef::Issue(_)
        | ItemRef::Post(_)
        | ItemRef::WorkLogEntry(_)
        | ItemRef::BacklogItem(_)
        | ItemRef::Reference(_)
        | ItemRef::Link(_)
        | ItemRef::ThreadMember(_)
        | ItemRef::ProjectRole(_)
        | ItemRef::DeliverableRole(_) => None,
    });
    if let Some(thread_id) = effective_thread {
        let invited = if source_workspace_id == recipient_workspace_id {
            true
        } else {
            store::has_shared_thread_invitation(
                host,
                source_workspace_id,
                thread_id,
                recipient_workspace_id,
            )
            .await?
        };
        return Ok(WorkspaceResourceVisibility::Thread {
            thread_id: thread_id.clone(),
            invited_to_recipient_workspace: invited,
        });
    }
    Ok(match item {
        ItemRef::Workspace(_)
        | ItemRef::Area(_)
        | ItemRef::Project(_)
        | ItemRef::Initiative(_)
        | ItemRef::Deliverable(_)
        | ItemRef::Issue(_)
        | ItemRef::BacklogItem(_)
        | ItemRef::ProjectRole(_)
        | ItemRef::DeliverableRole(_) => WorkspaceResourceVisibility::InternalProject,
        ItemRef::WorkLogEntry(_)
        | ItemRef::Reference(_)
        | ItemRef::Link(_)
        | ItemRef::Post(_)
        | ItemRef::ThreadMember(_)
        | ItemRef::Thread(_) => WorkspaceResourceVisibility::InternalWorkLog,
    })
}
