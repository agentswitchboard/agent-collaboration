use super::*;
#[test]
fn every_refusal_is_non_granting_and_unknown_methods_are_not_admitted() {
    for (method, result) in [
        (Command::METHOD, json!({"decision":"decline"})),
        (FileChange::METHOD, json!({"decision":"decline"})),
        (Input::METHOD, json!({"answers":{}})),
        (
            Permissions::METHOD,
            json!({"permissions":{},"scope":"turn"}),
        ),
        (Elicitation::METHOD, json!({"action":"decline"})),
    ] {
        assert_eq!(refusal(method), result);
        assert!(method_of(method, &json!({})).is_none());
    }
    assert!(
        method_of(
            "unknown/requestApproval",
            &json!({"threadId":"a","turnId":"b"})
        )
        .is_none()
    );
}
#[test]
fn a_command_without_a_one_time_choice_cannot_get_an_implicit_grant() {
    let params =
        json!({"command":"echo fixture","availableDecisions":["acceptForSession","decline"]});
    assert!(crate::permission_translation::translate(Command::METHOD, &params, &[]).is_err());
}
