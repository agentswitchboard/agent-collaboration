use super::{ProviderSessionLoadOutcome, RestorePhase, load_result};
use collaboration_protocol::ConversationOperationFailureKind;

#[test]
fn a_closed_session_can_be_reopened_before_trying_to_restore_it() {
    let result = load_result(ProviderSessionLoadOutcome::ClosedWhileLoading {
        phase: RestorePhase::Preflight,
    });
    let failure = result.expect_err("closed before dispatch");
    assert_eq!(failure.kind, ConversationOperationFailureKind::Unavailable);
    assert_eq!(
        failure.reason,
        "This session is closed, so it cannot be restored. Reopen it if it is still needed, or start a new session."
    );
}
