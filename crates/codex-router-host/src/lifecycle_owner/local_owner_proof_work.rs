//! Answers the owner's `IssueLocalOwnerProof` over `host.sock` (`mac-cutover/G4`,
//! `initiative/D135`): reads this Mac's current enrollment, and when it names its owner,
//! issues a proof for that person on this machine. Construction and delegation only: the
//! proof is `fleet-signin`'s, the enrollment `switchboard-credentials-store`'s.

use std::path::PathBuf;
use std::sync::Arc;

use router_clock::RuntimeClock;
use switchboard_credentials_store::{
    MachineEnrollmentMetadataRow, StoredEnrollmentRowMetadata, read_machine_enrollment_row,
};
use switchboard_ticket_authority::LocalOwnerProofIssuer;
use tokio::sync::mpsc;

use super::request_admission::send_terminal_response;
use crate::{
    HostSnapshot, HostTerminalResponse, OperatorFrame, OperatorRequest, TerminalClassification,
};

const NOT_ENROLLED: &str =
    "this Mac is not enrolled with Central; enroll it with `codex-router central enroll`";
const NO_OWNER: &str = "this Mac's enrollment does not name its owner yet; it is recorded at the next credential refresh, or enroll again with `codex-router central enroll`";

pub(super) async fn issue_local_owner_proof(
    issuer: LocalOwnerProofIssuer,
    credentials: Option<PathBuf>,
    clock: Arc<dyn RuntimeClock>,
    snapshot: HostSnapshot,
    response: mpsc::Sender<OperatorFrame>,
) {
    let request = OperatorRequest::IssueLocalOwnerProof;
    let Some(credentials) = credentials else {
        send_terminal_response(
            response,
            request,
            TerminalClassification::Unavailable,
            snapshot,
            NOT_ENROLLED,
        );
        return;
    };
    let (machine_id, owner) = match read_machine_enrollment_row(&credentials).await {
        Ok(MachineEnrollmentMetadataRow::Found {
            machine_id,
            enrollment:
                StoredEnrollmentRowMetadata::Active {
                    owner_person_id, ..
                },
        }) => (machine_id, owner_person_id),
        Ok(_) => {
            send_terminal_response(
                response,
                request,
                TerminalClassification::Unavailable,
                snapshot,
                NOT_ENROLLED,
            );
            return;
        }
        Err(error) => {
            send_terminal_response(
                response,
                request,
                TerminalClassification::Unavailable,
                snapshot,
                format!("this Mac's enrollment could not be read: {error}"),
            );
            return;
        }
    };
    let Some(owner) = owner else {
        send_terminal_response(
            response,
            request,
            TerminalClassification::Unavailable,
            snapshot,
            NO_OWNER,
        );
        return;
    };
    let now_ms = u64::try_from(clock.utc_now().timestamp_millis()).unwrap_or_default();
    let terminal = match issuer.issue_proof(&machine_id, &owner, now_ms) {
        Ok(proof) => HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot,
            format!(
                "issued a local owner proof for this Mac's owner, valid until {}",
                proof.expires_at_ms
            ),
        )
        .with_local_owner_proof(proof),
        Err(error) => HostTerminalResponse::new(
            request,
            TerminalClassification::Unavailable,
            snapshot,
            format!("no local owner proof was issued: {error}"),
        ),
    };
    let _sent = response.try_send(OperatorFrame::terminal(terminal));
}

#[cfg(test)]
#[path = "local_owner_proof_work_test.rs"]
mod tests;
