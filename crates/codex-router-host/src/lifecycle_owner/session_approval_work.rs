//! The operator socket's session approval work (`initiative/D119` P1, D122),
//! run off the lifecycle loop: raise the Mac owner's `session_full_access`
//! approval for one exact create or elevation, or read one approval so the
//! CLI can show its Switchboard link and wait for the decision. The Host only
//! assembles the request; the registration service calls Central.

use std::sync::Arc;

use switchboard_session_registration::{
    FullAccessApprovalInput, FullAccessTargetInput, InteractiveHarness,
    InteractiveSessionAdmissionService,
};
use tokio::sync::mpsc;

use super::{HostSnapshot, OperatorRequest, TerminalClassification};
use crate::{FullAccessTargetRequest, HostTerminalResponse, OperatorFrame};

/// The full-access approval input `request` names, or why it names none.
fn full_access_input(
    workspace_id: &str,
    harness: &str,
    target: &FullAccessTargetRequest,
    note: Option<&String>,
) -> Result<FullAccessApprovalInput, String> {
    if collaboration_protocol::CustomAgentId::from_endpoint_id(harness).is_some() {
        return Err("one-time full-access approvals are not offered for custom agents".to_owned());
    }
    let harness = InteractiveHarness::parse(harness).map_err(|refused| refused.to_string())?;
    let Some(provider) = harness.provider_kind() else {
        return Err(format!(
            "{} sessions are not started by the Router; full access by approval covers Router-started agents",
            harness.as_str()
        ));
    };
    let Some(mode) = collaboration_contracts::full_access_mode(provider) else {
        return Err(format!("{} has no full-access mode", harness.as_str()));
    };
    let target = match target {
        FullAccessTargetRequest::Create { operation_id } => FullAccessTargetInput::Create {
            endpoint_id: provider.canonical_endpoint_id().to_owned(),
            operation_id: operation_id.clone(),
            mode: mode.to_owned(),
        },
        FullAccessTargetRequest::Elevate {
            central_session_id,
            session_id,
        } => FullAccessTargetInput::Elevate {
            central_session_id: central_session_id.clone(),
            agent_session_id: session_id.clone(),
            mode: mode.to_owned(),
        },
    };
    Ok(FullAccessApprovalInput {
        workspace_id: workspace_id.to_owned(),
        target,
        note: note.cloned(),
    })
}

/// Raises or reads one session approval and answers the operator with exactly
/// one terminal frame.
pub(super) async fn answer_session_approval(
    approvals: Arc<InteractiveSessionAdmissionService>,
    request: OperatorRequest,
    snapshot: HostSnapshot,
    response: mpsc::Sender<OperatorFrame>,
) {
    let answered = match &request {
        OperatorRequest::CheckSessionApproval { approval_id } => approvals
            .check_session_approval(approval_id)
            .await
            .map_err(|refused| refused.to_string()),
        OperatorRequest::RequestFullAccess {
            workspace_id,
            harness,
            target,
            note,
        } => match full_access_input(workspace_id, harness, target, note.as_ref()) {
            Ok(input) => approvals
                .request_full_access(&input)
                .await
                .map_err(|refused| refused.to_string()),
            Err(refused) => Err(refused),
        },
        _ => Err("not a session approval request".to_owned()),
    };
    let terminal = match answered {
        Ok(approval) => HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot,
            format!(
                "session approval {} is {:?}",
                approval.approval_id, approval.standing
            ),
        )
        .with_session_approval(approval),
        Err(refused) => {
            HostTerminalResponse::new(request, TerminalClassification::Failed, snapshot, refused)
        }
    };
    let _sent = response.send(OperatorFrame::terminal(terminal)).await;
}

#[cfg(test)]
#[path = "session_approval_work_test.rs"]
mod tests;
