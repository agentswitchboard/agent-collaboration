use super::{
    CommandRefusalCode as Code, InputAcceptance, OwnerTurnId, Taken, taken, unsent_reason,
};
use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind as Kind,
    ConversationOperationFailureStage, ProviderOperationEffect as Effect,
};
use provider_session_machines::session_owner::{PromptRecordingHold, RevokeReason};

#[test]
fn late_recording_refusal_keeps_its_command_reason() {
    let reason = RevokeReason::RecordingBehind(PromptRecordingHold::OverdueRecords);

    let refusal = unsent_reason(Some(reason));

    assert_eq!(refusal, Taken::NotNow(Code::RecordingBehind));
    assert_eq!(
        unsent_reason(Some(RevokeReason::EnqueueExpired)),
        Taken::NotNow(Code::SessionStateChanged)
    );
    assert_eq!(unsent_reason(None), Taken::NotNow(Code::TurnRunning));
}

fn named() -> OwnerTurnId {
    OwnerTurnId(uuid::Uuid::parse_str("019f0000-0000-7000-8000-000000000101").unwrap())
}

#[test]
fn the_owner_can_return_unsent_input_but_never_uncertain_input() {
    let turn = named();
    let unsent = |reason| taken(turn, Ok(Some(InputAcceptance::Unsent { reason })));
    assert_eq!(unsent(None), Taken::NotNow(Code::TurnRunning));
    for reason in [RevokeReason::RestoreDidNotActivate, RevokeReason::NotLoaded] {
        assert_eq!(
            unsent(Some(reason)),
            Taken::NotNow(Code::HistoryNotRestored)
        );
    }
    for reason in [
        RevokeReason::EarlierOutcomeUnknown { operation: turn.0 },
        RevokeReason::EarlierSendInFlight { operation: turn.0 },
        RevokeReason::QueueClosed,
        RevokeReason::Closed,
        RevokeReason::QueueConnectionLost,
        RevokeReason::ConnectionLost,
        RevokeReason::SettingsUnresolved,
        RevokeReason::DeliveryEvidenceUnavailable,
        RevokeReason::RunReplaced,
        RevokeReason::NamedSteerRunReplaced,
        RevokeReason::EnqueueExpired,
    ] {
        assert_eq!(
            unsent(Some(reason)),
            Taken::NotNow(Code::SessionStateChanged)
        );
    }
    for reason in [RevokeReason::Cancelled, RevokeReason::QueueCancelled] {
        assert_eq!(
            unsent(Some(reason)),
            Taken::Refused(Code::SessionStateChanged)
        );
    }
    assert_eq!(
        unsent(Some(RevokeReason::SkillSelectionChanged)),
        Taken::Refused(Code::ContentUnsupported)
    );
    for answer in [
        None,
        Some(InputAcceptance::Unknown),
        Some(InputAcceptance::Queued),
        Some(InputAcceptance::QueuePlanChanged),
    ] {
        assert_eq!(taken(turn, Ok(answer)), Taken::Lost);
    }
}

#[test]
fn only_a_failure_without_effect_can_be_handed_back() {
    for (kind, expected) in [
        (Kind::Busy, Taken::NotNow(Code::TurnRunning)),
        (Kind::Unavailable, Taken::NotNow(Code::SessionStateChanged)),
        (
            Kind::StaleGeneration,
            Taken::NotNow(Code::SessionStateChanged),
        ),
        (
            Kind::SettingsUnresolved,
            Taken::NotNow(Code::SessionStateChanged),
        ),
        (
            Kind::ProviderSessionNotFound,
            Taken::NotNow(Code::HistoryNotRestored),
        ),
        (
            Kind::InvalidRequest,
            Taken::Refused(Code::ContentUnsupported),
        ),
        (
            Kind::InvalidSetting,
            Taken::Refused(Code::ContentUnsupported),
        ),
        (
            Kind::UnsupportedCapability,
            Taken::Refused(Code::ContentUnsupported),
        ),
        (Kind::CannotSteer, Taken::Refused(Code::SteerUnsupported)),
        (Kind::NoActiveTurn, Taken::Refused(Code::NoRunningTurn)),
        (
            Kind::PermissionRejected,
            Taken::Refused(Code::PermissionWithdrawn),
        ),
    ] {
        let mut failure = ConversationOperationFailure {
            kind,
            stage: ConversationOperationFailureStage::Admission,
            effect: Effect::None,
            message: "scripted".to_owned().try_into().unwrap(),
            operation_id: None,
            invalid_setting: None,
            provider_code: None,
            target: None,
            endpoint: None,
            availability: None,
        };
        assert_eq!(taken(named(), Err(failure.clone())), expected);
        for effect in [Effect::Unknown, Effect::Applied] {
            failure.effect = effect;
            assert_eq!(taken(named(), Err(failure.clone())), Taken::Lost);
        }
    }
}
