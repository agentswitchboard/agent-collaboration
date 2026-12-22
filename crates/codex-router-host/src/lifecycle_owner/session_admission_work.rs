//! The operator socket's `AdmitSession` work, run off the lifecycle loop.

use tokio::sync::mpsc;

use super::{HostSnapshot, OperatorRequest, TerminalClassification};
use crate::{HostTerminalResponse, OperatorFrame};

/// Admits one interactive session and answers the operator with exactly one terminal frame.
pub(super) async fn admit_interactive_session(
    admission: std::sync::Arc<switchboard_session_registration::InteractiveSessionAdmissionService>,
    input: switchboard_session_registration::InteractiveAdmissionInput,
    request: OperatorRequest,
    snapshot: HostSnapshot,
    response: mpsc::Sender<OperatorFrame>,
) {
    use switchboard_session_registration::{
        InteractiveAdmissionOutcome, PendingSessionAdmissionSummary,
    };
    let OperatorRequest::AdmitSession { selection, .. } = &request else {
        return;
    };
    let terminal = match admission.admit_selected(input, selection).await {
        // Nothing was stored and no token issued: the owner approves first.
        Ok(InteractiveAdmissionOutcome::PendingApproval(pending)) => {
            let pending = PendingSessionAdmissionSummary::from(pending);
            let message = format!(
                "session {} waits for its Mac owner's approval {}: ask the Mac owner to approve the Switchboard card, then resume this chat with `codex-router session admit --approval-id {} --wait --json`",
                pending.session_id, pending.approval_id, pending.approval_id
            );
            HostTerminalResponse::new(
                request,
                TerminalClassification::Succeeded,
                snapshot,
                message,
            )
            .with_pending_session_admission(pending)
        }
        Ok(InteractiveAdmissionOutcome::Admitted(admitted)) => {
            let admitted = crate::AdmittedSessionSummary::from(admitted);
            let message = if admitted.already_admitted {
                format!("session {} was already admitted", admitted.session_id)
            } else {
                format!("admitted session {}", admitted.session_id)
            };
            HostTerminalResponse::new(
                request,
                TerminalClassification::Succeeded,
                snapshot,
                message,
            )
            .with_admitted_session(admitted)
        }
        Err(switchboard_session_registration::InteractiveAdmissionRefusal::Admission(
            switchboard_session_registration::InteractiveAdmissionFailure::RaiseUncertain,
        )) => HostTerminalResponse::new(
            request,
            TerminalClassification::Failed,
            snapshot,
            "admission raise answer lost".into(),
        )
        .with_workspace_reply(switchboard_session_registration::WorkspaceReply::RaiseUncertain {}),
        Err(refusal) => HostTerminalResponse::new(
            request,
            TerminalClassification::Failed,
            snapshot,
            refusal.to_string(),
        ),
    };
    let _sent = response.send(OperatorFrame::terminal(terminal)).await;
}

pub(super) async fn bind_rex_surface(
    binding: Option<crate::rex_composition::RexHostBinding>,
    peer: Option<(u32, i32)>,
    request: OperatorRequest,
    snapshot: HostSnapshot,
    response: mpsc::Sender<OperatorFrame>,
) {
    use switchboard_rex_delivery::{domain::RexInteractiveHarness, registrar::RexBindRequest};
    let Some(binding) = binding else {
        let terminal = HostTerminalResponse::new(
            request,
            TerminalClassification::Failed,
            snapshot,
            "Rex binding unavailable".into(),
        );
        let _sent = response.send(OperatorFrame::terminal(terminal)).await;
        return;
    };
    let bound = async {
        let (peer_uid, peer_pid) = peer?;
        let OperatorRequest::BindRexSurface {
            session_id,
            harness,
            rex_server,
            rex_block,
        } = &request
        else {
            return None;
        };
        let harness = match harness.as_str() {
            "antigravity" => RexInteractiveHarness::Antigravity,
            "claude" => RexInteractiveHarness::Claude,
            "codex" => RexInteractiveHarness::Codex,
            "cursor" => RexInteractiveHarness::Cursor,
            _ => return None,
        };
        binding
            .registrar
            .bind(RexBindRequest {
                session: workspace_ids::SessionRef {
                    machine_id: binding.machine,
                    session_id: session_id.parse().ok()?,
                },
                harness,
                server: rex_server,
                block: rex_block,
                peer_uid,
                peer_pid,
            })
            .await
            .ok()
    }
    .await;
    let (classification, message) = if bound.is_some() {
        (TerminalClassification::Succeeded, "Rex surface bound")
    } else {
        (
            TerminalClassification::Unavailable,
            "Rex binding unavailable",
        )
    };
    let terminal = HostTerminalResponse::new(request, classification, snapshot, message.into());
    let _sent = response.send(OperatorFrame::terminal(terminal)).await;
}

#[cfg(test)]
#[path = "session_admission_work_test.rs"]
mod tests;

pub(super) async fn answer_workspace(
    admission: std::sync::Arc<switchboard_session_registration::InteractiveSessionAdmissionService>,
    request: OperatorRequest,
    snapshot: HostSnapshot,
    response: mpsc::Sender<OperatorFrame>,
) {
    let OperatorRequest::SessionWorkspace { action } = &request else {
        return;
    };
    let terminal = match admission.workspace_action(action.clone()).await {
        Ok(reply) => HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot,
            "workspace".into(),
        )
        .with_workspace_reply(reply),
        Err(message) => {
            HostTerminalResponse::new(request, TerminalClassification::Failed, snapshot, message)
        }
    };
    let _sent = response.send(OperatorFrame::terminal(terminal)).await;
}
