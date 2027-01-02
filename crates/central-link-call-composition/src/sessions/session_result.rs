use super::{SessionApplyFailure, SessionApplyFault, SessionCallOutcome, SessionServiceError};
pub(super) fn session_reply<Reply>(
    outcome: Result<SessionCallOutcome<Reply>, SessionServiceError>,
) -> Result<Reply, SessionApplyFailure> {
    match outcome? {
        SessionCallOutcome::Answered(reply) => Ok(reply),
        SessionCallOutcome::Revoked => Err(SessionApplyFailure::Terminal(
            SessionApplyFault::InconsistentEnrollment,
        )),
    }
}
