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

/// Binds a chat to its pane and answers, when it is not bound, why.
pub(super) async fn bind_rex_surface(
    binding: Option<crate::rex_composition::RexHostBinding>,
    peer: Option<(u32, i32)>,
    request: OperatorRequest,
    snapshot: HostSnapshot,
    response: mpsc::Sender<OperatorFrame>,
) {
    let (classification, message) = match bind_requested_pane(binding, peer, &request).await {
        Ok(()) => (
            TerminalClassification::Succeeded,
            "Rex surface bound".to_owned(),
        ),
        Err(reason) => (TerminalClassification::Unavailable, reason),
    };
    let terminal = HostTerminalResponse::new(request, classification, snapshot, message);
    let _sent = response.send(OperatorFrame::terminal(terminal)).await;
}

async fn bind_requested_pane(
    binding: Option<crate::rex_composition::RexHostBinding>,
    peer: Option<(u32, i32)>,
    request: &OperatorRequest,
) -> Result<(), String> {
    use switchboard_rex_delivery::{domain::RexInteractiveHarness, registrar::RexBindRequest};
    let binding = binding.ok_or("this Mac is not enrolled")?;
    let (peer_uid, peer_pid) = peer.ok_or("the Router could not tell which program asked")?;
    let OperatorRequest::BindRexSurface {
        session_id,
        harness,
        rex_server,
        rex_block,
    } = request
    else {
        return Err("another request was meant".into());
    };
    let harness = RexInteractiveHarness::parse(harness)
        .ok_or_else(|| format!("the Router does not know the program \"{harness}\""))?;
    let session = workspace_ids::SessionRef {
        machine_id: binding.machine,
        session_id: session_id
            .parse()
            .map_err(|_| "the chat's session id is not readable")?,
    };
    binding
        .registrar
        .bind(RexBindRequest {
            session,
            harness,
            server: rex_server,
            block: rex_block,
            peer_uid,
            peer_pid,
        })
        .await
        .map_err(|reason| reason.to_string())
}

/// More chats than one answer of 64 KiB safely holds.
const MOST_REPORTED_CHATS: usize = 100;

pub(super) fn list_rex_panes(
    binding: Option<&crate::rex_composition::RexHostBinding>,
    request: OperatorRequest,
    snapshot: HostSnapshot,
) -> HostTerminalResponse {
    use crate::operator_messages::{RexChatReport, RexPaneReport, RexPanesReport, RexTryReport};
    use switchboard_rex_delivery::binding_registry::RexChatState;
    let known = binding
        .map(|binding| binding.registrar.services.registry.report())
        .unwrap_or_default();
    let omitted = known.len().saturating_sub(MOST_REPORTED_CHATS);
    let chats = known
        .into_iter()
        .take(MOST_REPORTED_CHATS)
        .map(|(session, chat)| RexChatReport {
            session_id: session.session_id.to_string(),
            pane: match chat.state {
                RexChatState::Bound(_) => RexPaneReport::Bound,
                RexChatState::NotBound(reason) => RexPaneReport::NotBound {
                    reason: reason.to_string(),
                },
            },
            last_try: chat.last_try.map(|tried| RexTryReport {
                at: chrono::DateTime::from_timestamp_millis(tried.at_ms)
                    .unwrap_or_default()
                    .to_rfc3339(),
                outcome: tried.outcome.to_string(),
            }),
        })
        .collect();
    HostTerminalResponse::new(
        request,
        TerminalClassification::Succeeded,
        snapshot,
        "chats in Rex".into(),
    )
    .with_rex_panes(RexPanesReport {
        enabled: binding.is_some_and(|binding| binding.registrar.enabled),
        chats,
        omitted,
    })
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

pub(super) async fn harness_accounts_status(
    source: Option<crate::harness_accounts_composition::AccountStatusSource>,
    request: OperatorRequest,
    snapshot: HostSnapshot,
) -> HostTerminalResponse {
    let OperatorRequest::HarnessAccountsStatus {
        harness,
        profile_id,
    } = request
    else {
        return HostTerminalResponse::new(
            request,
            TerminalClassification::Failed,
            snapshot,
            "expected a harness account status request".into(),
        );
    };
    let report = match source {
        None => crate::HarnessAccountsStatusReport::default(),
        Some(source) => match source.report(harness, profile_id).await {
            Ok(report) => report,
            Err(_) => {
                return HostTerminalResponse::new(
                    request,
                    TerminalClassification::Unavailable,
                    snapshot,
                    "account status unavailable for this machine owner".into(),
                );
            }
        },
    };
    HostTerminalResponse::new(
        request,
        TerminalClassification::Succeeded,
        snapshot,
        "harness account status".into(),
    )
    .with_harness_accounts_status(report)
}
