use super::{CommandRefusalCode, unsent_reason};
use provider_session_machines::session_owner::{PromptRecordingHold, RevokeReason};

#[test]
fn late_recording_refusal_keeps_its_command_reason() {
    let reason = RevokeReason::RecordingBehind(PromptRecordingHold::OverdueRecords);

    let refusal = unsent_reason(Some(reason));

    assert_eq!(refusal, CommandRefusalCode::RecordingBehind);
    assert_eq!(
        unsent_reason(Some(RevokeReason::EnqueueExpired)),
        CommandRefusalCode::TurnRunning
    );
    assert_eq!(unsent_reason(None), CommandRefusalCode::TurnRunning);
}
