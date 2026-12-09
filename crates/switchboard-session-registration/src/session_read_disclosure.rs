//! Which approval a logged wait was for, as the Mac may say it (`mac-cutover/DEL-15`, Lead
//! decision G9).
//!
//! Who may answer an approval lives in Central; the Mac's custody keeps only its private
//! reference. The Mac therefore cannot prove that any reader is a destination of a logged
//! wait, and names the request to no one: historical waits are read without their request id.
//! Live actionable approvals are read from Central over the person link, not here.

use switchboard_session_read_service::ApprovalWaitDisclosure;
use switchboard_session_read_service::VerifiedReadPrincipal;
use workspace_ids::ApprovalRequestId;

/// The Mac's disclosure of logged approval waits: none.
#[derive(Clone, Copy, Debug, Default)]
pub struct MacApprovalWaitDisclosure;

impl ApprovalWaitDisclosure for MacApprovalWaitDisclosure {
    fn destination_request(
        &self,
        _principal: &VerifiedReadPrincipal,
        _private_ref: &str,
    ) -> Option<ApprovalRequestId> {
        None
    }
}
