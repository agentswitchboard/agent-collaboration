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
    let terminal = match admission.admit(input).await {
        Ok(admitted) => {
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
        Err(refusal) => HostTerminalResponse::new(
            request,
            TerminalClassification::Failed,
            snapshot,
            refusal.to_string(),
        ),
    };
    let _sent = response.send(OperatorFrame::terminal(terminal)).await;
}

#[cfg(test)]
#[path = "session_admission_work_test.rs"]
mod tests;
