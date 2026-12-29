use super::{CommandEnding, CommandRefusalCode, prompt_identity, unrecorded};
#[test]
fn invalid_request_has_no_claim_or_uncertain_effect() {
    let reason = prompt_identity("invalid", 1).unwrap_err();
    assert!(matches!(
        unrecorded(reason),
        CommandEnding::Refused {
            reason: CommandRefusalCode::ContentUnsupported,
            event_number: None,
            ..
        }
    ));
}
