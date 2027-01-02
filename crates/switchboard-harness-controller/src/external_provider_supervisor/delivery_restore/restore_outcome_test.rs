use super::{ProviderSessionLoadOutcome, RestorePhase, load_result};
use collaboration_protocol::ConversationOperationFailureKind;

#[test]
fn recognized_live_elsewhere_preserves_the_terminal_ownership_outcome() {
    use provider_session_machines::session_owner::{ProviderWireFailure, ProviderWireFailureKind};

    let failure = ProviderWireFailure {
        kind: ProviderWireFailureKind::Recognized {
            explanation: "live elsewhere",
        },
        code: -32017,
        correlation_id: "01981f2b-d79c-7abc-8000-000000000001".parse().unwrap(),
    };
    assert_eq!(
        super::coded_load_outcome(failure),
        ProviderSessionLoadOutcome::LiveElsewhere
    );
}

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
