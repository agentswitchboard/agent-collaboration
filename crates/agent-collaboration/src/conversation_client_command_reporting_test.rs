//! What the CLI prints, and how it exits, for a steer that started a new turn.
use super::{ConversationOperationResult, operation_result_exit, write_operation_outcome};
use serde_json::{Value, json};

/// Oracle: DESIGN-AND-PLAN §2.3: the CLI exits 0, prints the typed result, and says in words that
/// the agent is still running. `--json` keeps stderr empty.
#[test]
fn a_steer_that_started_a_turn_is_reported_as_still_running() {
    // Arrange
    let turn = "019f0000-0000-7000-8000-00000000000a";
    let target = json!({
        "endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000001","endpointId":"claude-local"},
        "sessionId":"steered-session"
    });
    let outcome: ConversationOperationResult = serde_json::from_value(json!({
        "kind":"completed","target":target,
        "operationId":"019f0000-0000-7000-8000-000000000002",
        "settlement":{"target":target,"stopReason":null,
            "detail":{"kind":"providerSteerStartedTurn","turnId":turn}}
    }))
    .expect("outcome");
    let words = format!(
        "Steer started a new turn ({turn}); the agent is still running. Read its progress and reply with events_observe (items between turnStarted and turnEnded for this turnId).\n"
    );

    for (json_output, expected_guidance) in [(false, words.as_str()), (true, "")] {
        // Act
        let (mut output, mut guidance) = (Vec::new(), Vec::new());
        write_operation_outcome(&outcome, json_output, &mut output, &mut guidance)
            .expect("written");

        // Assert
        let printed: Value = serde_json::from_slice(&output).expect("printed JSON");
        assert_eq!(
            printed["settlement"]["detail"],
            json!({"kind":"providerSteerStartedTurn","turnId":turn})
        );
        assert_eq!(String::from_utf8_lossy(&guidance), expected_guidance);
    }
    assert_eq!(operation_result_exit(&outcome), 0);
}
