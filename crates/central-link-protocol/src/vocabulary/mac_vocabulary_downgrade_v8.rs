//! Older Mac readers reject unknown fields inside board items, including
//! pages carried by a retained reply. Keep their original closure projection.
use crate::{DataFrame, ReplyPayload, RequestStatusAnswer};
use workspace_model::{ItemView, WorkStatus, WorkspaceAnswer, WorkspaceResult};

pub(super) fn adapt(frame: &DataFrame) -> Option<DataFrame> {
    match frame {
        DataFrame::Reply {
            correlation_id,
            result,
        } => Some(DataFrame::Reply {
            correlation_id: correlation_id.clone(),
            result: Box::new(older_board_reply(result)?),
        }),
        DataFrame::RequestStatusReply {
            correlation_id,
            result,
        } => {
            let RequestStatusAnswer::Answered(payload) = result.as_ref() else {
                return None;
            };
            Some(DataFrame::RequestStatusReply {
                correlation_id: correlation_id.clone(),
                result: Box::new(RequestStatusAnswer::Answered(older_board_reply(payload)?)),
            })
        }
        DataFrame::SubscribeChanges { .. }
        | DataFrame::ChangesSubscribed { .. }
        | DataFrame::CentralChanged { .. }
        | DataFrame::Welcome { .. }
        | DataFrame::ReceiptResults { .. }
        | DataFrame::Deliver { .. }
        | DataFrame::CallMac { .. }
        | DataFrame::MachineTokenRenewal { .. }
        | DataFrame::CentralCallReply { .. }
        | DataFrame::TicketAuthorityRefused(_)
        | DataFrame::RevocationSyncChunk(_)
        | DataFrame::RevocationPush(_)
        | DataFrame::RevocationSyncReady(_)
        | DataFrame::MacCapabilities(_)
        | DataFrame::Request { .. }
        | DataFrame::Batch { .. }
        | DataFrame::RequestStatus { .. }
        | DataFrame::Receipts { .. }
        | DataFrame::CallCentral { .. }
        | DataFrame::MacCallReply { .. }
        | DataFrame::RenewMachineToken { .. }
        | DataFrame::SubscribeTicketAuthority(_) => None,
    }
}

fn older_board_reply(payload: &ReplyPayload) -> Option<ReplyPayload> {
    let ReplyPayload::Workspace(reply) = payload else {
        return None;
    };
    let WorkspaceResult::Done(answer) = &reply.result else {
        return None;
    };
    let needs_projection = |item: &ItemView| {
        matches!(item, ItemView::Initiative(row) if !row.project_ids.is_empty())
            || matches!(item, ItemView::Deliverable {view,..} if view.deliverable.status != WorkStatus::Open)
    };
    let changed = match answer {
        WorkspaceAnswer::Item { item } => needs_projection(item),
        WorkspaceAnswer::Page { items, .. } => items.iter().any(needs_projection),
        WorkspaceAnswer::Inbox { entries, .. } => {
            entries.iter().any(|entry| needs_projection(&entry.item))
        }
        WorkspaceAnswer::OwnerDecisionProposed { .. }
        | WorkspaceAnswer::MessageStatus { .. }
        | WorkspaceAnswer::WorkspaceCreated { .. }
        | WorkspaceAnswer::WorkspaceUpdated { .. }
        | WorkspaceAnswer::Created { .. }
        | WorkspaceAnswer::Updated { .. }
        | WorkspaceAnswer::Removed { .. }
        | WorkspaceAnswer::Unchanged { .. }
        | WorkspaceAnswer::References { .. }
        | WorkspaceAnswer::Links { .. }
        | WorkspaceAnswer::Marked { .. } => false,
    };
    if !changed {
        return None;
    }
    let mut reply = reply.clone();
    let WorkspaceResult::Done(answer) = &mut reply.result else {
        return None;
    };
    if let WorkspaceAnswer::Item { item } = answer {
        strip_new_fields(item);
    } else if let WorkspaceAnswer::Page { items, .. } = answer {
        items.iter_mut().for_each(strip_new_fields);
    } else if let WorkspaceAnswer::Inbox { entries, .. } = answer {
        for entry in entries {
            strip_new_fields(&mut entry.item);
        }
    }
    Some(ReplyPayload::Workspace(reply))
}

fn strip_new_fields(item: &mut ItemView) {
    if let ItemView::Initiative(row) = item {
        row.project_ids.clear();
    } else if let ItemView::Deliverable { view, .. } = item {
        view.deliverable.status = WorkStatus::Open;
    }
}

#[cfg(test)]
#[path = "mac_vocabulary_downgrade_v8_test.rs"]
mod tests;
