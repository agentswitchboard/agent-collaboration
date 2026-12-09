//! Live Central checkpoints for a signed-in person's private nudge to one
//! agent session (`workspaces-boards-and-nudge/DEL-BN-1`, R1, R2).
//!
//! Both checkpoints read the person's live workspace membership, the
//! session's registered home workspace and its machine's live
//! `login_machine_allowances` row, and leave the decision to
//! `workspace_rules::person_direct_send_rules`.
use crate::workspace_collaboration_store::{
    read_machine_workspace_allowance, read_session_home_workspace,
};
use crate::workspace_governance_store::workspace_access::holds_workspace_permission;
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use workspace_ids::{MachineId, PersonId, SessionRef, WorkspaceId};
use workspace_model::workspace_membership::WorkspacePermission;
use workspace_rules::person_direct_send_rules::{
    PersonDirectSendCheck, PersonDirectSendDecision, PersonMailDeliveryCheck,
    PersonMailDeliveryDecision, admit_person_direct_send, admit_person_mail_delivery,
};

/// Whether `person`'s live membership in `workspace` grants `useBoard` now.
/// A nudge reads this first, before any retained answer is replayed, so a
/// person who lost the Board learns nothing from a retry (R1).
pub(crate) async fn person_uses_board_held<Host: CentralStore>(
    host: &Host,
    organization: &str,
    person: &PersonId,
    workspace: &WorkspaceId,
) -> Result<bool, StoreFailure> {
    holds_workspace_permission(
        host,
        organization,
        workspace,
        person,
        WorkspacePermission::UseBoard,
    )
    .await
}

/// Checkpoint 1: may a person whose live `useBoard` in `workspace` is
/// `sender_uses_board` nudge `recipient` there? A person without it is
/// refused before the session or its machine is read.
pub(crate) async fn admit_person_direct_send_to_session_held<Host: CentralStore>(
    host: &Host,
    sender_uses_board: bool,
    workspace: &WorkspaceId,
    recipient: &SessionRef,
) -> Result<PersonDirectSendDecision, StoreFailure> {
    if !sender_uses_board {
        return Ok(PersonDirectSendDecision::NotPermitted);
    }
    let recipient_home_workspace_id = read_session_home_workspace(host, recipient).await?;
    let recipient_allowance =
        read_machine_workspace_allowance(host, &recipient.machine_id, workspace).await?;
    Ok(admit_person_direct_send(&PersonDirectSendCheck {
        nudge_workspace_id: workspace.clone(),
        sender_uses_board,
        recipient_home_workspace_id,
        recipient_allowance,
    }))
}

/// Checkpoint 3: may a person's direct message be offered now to a session
/// whose home is `recipient_workspace` on `recipient_machine`?
pub(crate) async fn admit_person_mail_delivery_held<Host: CentralStore>(
    host: &Host,
    organization: &str,
    person: &PersonId,
    recipient_workspace: &WorkspaceId,
    recipient_machine: &MachineId,
) -> Result<bool, StoreFailure> {
    let sender_uses_board =
        person_uses_board_held(host, organization, person, recipient_workspace).await?;
    let recipient_allowance =
        read_machine_workspace_allowance(host, recipient_machine, recipient_workspace).await?;
    Ok(matches!(
        admit_person_mail_delivery(&PersonMailDeliveryCheck {
            sender_uses_board,
            recipient_allowance,
        }),
        PersonMailDeliveryDecision::Deliver
    ))
}
