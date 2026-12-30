use super::taken_notice_outcome;
use crate::{session_owner_calls::InputAcceptance, session_owner_notice::NoticePlacement};
use provider_session_machines::{
    session_owner::{PromptRecordingHold, RecordingWait, RevokeReason},
    session_turn_machine::TurnId,
};
use switchboard_message_custody::handover::{NoticeUncertainty, NoticeWriteOutcome};

fn steer() -> NoticePlacement {
    NoticePlacement::Steer(TurnId(uuid::Uuid::from_u128(
        0x019f_0000_0000_7000_8000_0000_0000_0001,
    )))
}

fn taken_at() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp_millis(5_000).unwrap()
}

/// The outcome of one taken steer the provider answered with `accepted`.
fn steer_outcome(accepted: Result<InputAcceptance, ()>) -> NoticeWriteOutcome {
    taken_notice_outcome(steer(), &accepted, taken_at())
}

#[test]
fn a_taken_steer_the_provider_refused_is_a_steer_refusal_not_a_lost_write() {
    assert_eq!(
        steer_outcome(Ok(InputAcceptance::Unsent {
            reason: Some(RevokeReason::ProviderSteerRefused),
        })),
        NoticeWriteOutcome::SteerRefused
    );
}

#[test]
fn a_steer_not_taken_for_now_stays_retryable_and_an_unknown_answer_uncertain() {
    for reason in [
        RevokeReason::ProviderSteerNeedsPrompt,
        RevokeReason::ProviderWaitsForAnswer,
        RevokeReason::RecordingBehind(RecordingWait {
            hold: PromptRecordingHold::FileBusy,
            since_ms: None,
            behind_for: None,
        }),
    ] {
        assert_eq!(
            steer_outcome(Ok(InputAcceptance::Unsent {
                reason: Some(reason),
            })),
            NoticeWriteOutcome::SteerNotInjected
        );
    }
    for unknown in [
        Ok(InputAcceptance::Unknown),
        Ok(InputAcceptance::Unsent { reason: None }),
        Err(()),
    ] {
        assert_eq!(
            steer_outcome(unknown),
            NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost)
        );
    }
    assert_eq!(
        steer_outcome(Ok(InputAcceptance::Steered {
            joined_operation: None
        })),
        NoticeWriteOutcome::Written {
            taken_at: taken_at()
        }
    );
}

#[test]
fn a_taken_direct_prompt_is_written_whatever_the_owner_answered() {
    assert_eq!(
        taken_notice_outcome(
            NoticePlacement::Direct,
            &Ok::<_, ()>(InputAcceptance::Unsent {
                reason: Some(RevokeReason::ProviderSteerRefused),
            }),
            taken_at(),
        ),
        NoticeWriteOutcome::Written {
            taken_at: taken_at()
        }
    );
}
