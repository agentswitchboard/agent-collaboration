use super::{
    AgentTurn, CommandRefusalCode as Code, InputAcceptance, LastLiveTurn, LocalCause, OwnerTurnId,
    SessionTurn, StopOutcome, StopReason, Taken, TurnEnding, TurnOutcome, agent_turn, command_turn,
    ending_of, refused_stop, taken, unsent_reason,
};
use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind as Kind,
    ConversationOperationFailureStage, ProviderOperationEffect as Effect,
};
use provider_session_machines::session_owner::{PromptRecordingHold, RecordingWait, RevokeReason};

#[test]
fn late_recording_refusal_keeps_its_command_reason() {
    let reason = RevokeReason::RecordingBehind(RecordingWait {
        hold: PromptRecordingHold::OverdueRecords,
        since_ms: None,
        behind_for: None,
    });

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
        (Kind::AuthenticationRequired, Taken::AgentSignInRequired),
        (Kind::Busy, Taken::NotNow(Code::TurnRunning)),
        (Kind::SessionClosed, Taken::NotNow(Code::SessionClosed)),
        (Kind::SessionArchived, Taken::NotNow(Code::SessionArchived)),
        (
            Kind::NotAuthorized,
            Taken::Refused(Code::PermissionWithdrawn),
        ),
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

#[test]
fn a_turn_that_was_being_stopped_counts_as_cancelled_however_it_ended() {
    let ended = |stop_reason, local_cause| TurnOutcome::Ended {
        stop_reason,
        local_cause,
    };
    let lost = |reason| TurnOutcome::Lost { reason };
    use TurnEnding::{Cancelled, Failed, Finished};
    use session_event_model::TurnLostReason as Lost;
    for (outcome, by_itself, after_a_stop) in [
        (ended(StopReason::Cancelled, None), Cancelled, Cancelled),
        (ended(StopReason::EndTurn, None), Finished, Cancelled),
        (
            ended(StopReason::Unknown("other".to_owned()), None),
            Finished,
            Cancelled,
        ),
        (lost(Lost::ProviderTurnFailed), Failed, Cancelled),
        (lost(Lost::EndNotObservable), Failed, Cancelled),
        (lost(Lost::ProviderRetired), Failed, Cancelled),
        // The Router cancels a turn for its own output limit too, and nobody asked for that.
        (
            ended(StopReason::Cancelled, Some(LocalCause::OutputOverflow)),
            Failed,
            Failed,
        ),
    ] {
        for (cancel_requested, expected) in [(false, by_itself), (true, after_a_stop)] {
            let last = LastLiveTurn {
                turn_usage: None,
                operation: named().0,
                generation: provider_session_machines::SessionGeneration::from_number(1),
                turn: named(),
                input: session_event_model::InputId::generate(),
                outcome: outcome.clone(),
                cancel_requested,
                observed_at_ms: 1,
            };
            assert_eq!(ending_of(&last), expected, "{last:?}");
        }
    }
}

#[test]
fn a_refused_stop_is_under_way_only_while_the_owner_cancels_that_very_turn() {
    let other = OwnerTurnId(uuid::Uuid::parse_str("019f0000-0000-7000-8000-000000000102").unwrap());
    for (now, expected) in [
        (
            Some(SessionTurn::Cancelling { turn: named() }),
            StopOutcome::AlreadyStopping,
        ),
        (
            Some(SessionTurn::Cancelling { turn: other }),
            StopOutcome::TurnAlreadyEnded,
        ),
        (
            Some(SessionTurn::Running { turn: named() }),
            StopOutcome::TurnAlreadyEnded,
        ),
        (Some(SessionTurn::Idle), StopOutcome::TurnAlreadyEnded),
        (None, StopOutcome::TurnAlreadyEnded),
    ] {
        assert_eq!(refused_stop(now, named()), expected, "{now:?}");
    }
}

#[test]
fn a_turn_the_owner_is_cancelling_reads_as_stopping() {
    let turn = command_turn(named()).unwrap();
    assert_eq!(agent_turn(SessionTurn::Idle), AgentTurn::Idle);
    assert_eq!(
        agent_turn(SessionTurn::Running { turn: named() }),
        AgentTurn::Running(turn.clone())
    );
    assert_eq!(
        agent_turn(SessionTurn::Cancelling { turn: named() }),
        AgentTurn::Stopping(turn)
    );
}
