use super::{
    BoardNoticeEffect, BoardNoticeEvent, BoardNoticeMachine, BoardNoticeStep,
    board_notice_changes_for,
};
use crate::handover::{HandoverError, NoticePreTakeRefusal, NoticeUncertainty, NoticeWriteOutcome};
use hegel::generators as gs;
use state_machine_core::{
    StateMachine, StateTag, TransitionError, check_state_machine_transitions,
};
use switchboard_machine_core_store::{BoardNoticeHandoff, BoardNoticeHandoffRow, NoticeAttemptId};
use workspace_model::Timestamp;

fn at(millis: i64) -> Timestamp {
    Timestamp::from_timestamp_millis(millis).unwrap()
}

fn attempt(sequence: u8) -> NoticeAttemptId {
    NoticeAttemptId::mint(at(1_000 + i64::from(sequence)))
}

fn outcomes() -> [NoticeWriteOutcome; 7] {
    [
        NoticeWriteOutcome::Written {
            taken_at: at(5_000),
        },
        NoticeWriteOutcome::SteerNotInjected,
        NoticeWriteOutcome::SteerRefused,
        NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RejectedBeforeTake),
        NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer),
        NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
        NoticeWriteOutcome::NotKnown(NoticeUncertainty::UnitRetiredBeforeOutcome),
    ]
}

fn events(active: NoticeAttemptId, stale: NoticeAttemptId) -> Vec<BoardNoticeEvent> {
    let mut events = vec![
        BoardNoticeEvent::Claim { attempt: active },
        BoardNoticeEvent::RecoverWriting,
        BoardNoticeEvent::Expire,
    ];
    for outcome in outcomes() {
        for attempt in [active, stale] {
            events.push(BoardNoticeEvent::WriteFinished { attempt, outcome });
        }
    }
    events
}

#[test]
fn the_declared_board_notice_handover_table_matches_the_reducer() {
    let current = attempt(1);
    let cases = [
        BoardNoticeHandoff::Waiting,
        BoardNoticeHandoff::Expired,
        BoardNoticeHandoff::Writing { attempt: current },
        BoardNoticeHandoff::NotKnown,
        BoardNoticeHandoff::Handed,
    ]
    .into_iter()
    .flat_map(|phase| {
        events(current, attempt(2))
            .into_iter()
            .map(move |event| (BoardNoticeStep(phase), event))
    });
    check_state_machine_transitions::<BoardNoticeMachine>(cases).unwrap();
}

#[test]
fn only_a_write_the_session_took_hands_the_notice_and_an_uncertain_one_is_never_retried() {
    // Arrange
    let active = attempt(1);
    let writing = BoardNoticeStep(BoardNoticeHandoff::Writing { attempt: active });

    // Act
    let settled: Vec<_> = outcomes()
        .into_iter()
        .map(|outcome| {
            BoardNoticeMachine::transition(
                &writing,
                BoardNoticeEvent::WriteFinished {
                    attempt: active,
                    outcome,
                },
            )
            .unwrap()
            .0
            .0
        })
        .collect();

    // Assert: a busy or refusing session keeps the notice for a later mark.
    assert_eq!(
        settled,
        [
            BoardNoticeHandoff::Handed,
            BoardNoticeHandoff::Waiting,
            BoardNoticeHandoff::Waiting,
            BoardNoticeHandoff::Waiting,
            BoardNoticeHandoff::Waiting,
            BoardNoticeHandoff::NotKnown,
            BoardNoticeHandoff::NotKnown,
        ]
    );
}

#[test]
fn a_recovered_write_is_not_known_and_cannot_be_claimed_again() {
    // Arrange
    let active = attempt(1);
    let writing = BoardNoticeStep(BoardNoticeHandoff::Writing { attempt: active });

    // Act
    let (recovered, _) =
        BoardNoticeMachine::transition(&writing, BoardNoticeEvent::RecoverWriting).unwrap();
    let reclaimed = BoardNoticeMachine::transition(
        &recovered,
        BoardNoticeEvent::Claim {
            attempt: attempt(2),
        },
    );
    let late = BoardNoticeMachine::transition(
        &recovered,
        BoardNoticeEvent::WriteFinished {
            attempt: active,
            outcome: NoticeWriteOutcome::Written {
                taken_at: at(5_000),
            },
        },
    );

    // Assert
    assert_eq!(recovered.0, BoardNoticeHandoff::NotKnown);
    assert!(matches!(reclaimed, Err(TransitionError::NotAllowed { .. })));
    assert!(matches!(late, Err(TransitionError::Stale)));
}

fn row(index: u8, handoff: BoardNoticeHandoff) -> BoardNoticeHandoffRow {
    BoardNoticeHandoffRow {
        message_id: format!("019f0000-0000-7000-8000-{index:012x}")
            .parse()
            .unwrap(),
        target: workspace_ids::SessionRef {
            machine_id: "019f0000-0000-7000-8000-0000000000aa".parse().unwrap(),
            session_id: "reader".to_owned().try_into().unwrap(),
        },
        items: vec![],
        handoff,
    }
}

#[test]
fn one_row_the_event_does_not_apply_to_fails_the_whole_session_batch() {
    // Arrange
    let rows = [
        row(1, BoardNoticeHandoff::Waiting),
        row(2, BoardNoticeHandoff::NotKnown),
    ];
    let claim = attempt(1);

    // Act
    let claimed = board_notice_changes_for(&rows, BoardNoticeEvent::Claim { attempt: claim });
    let waiting_only =
        board_notice_changes_for(&rows[..1], BoardNoticeEvent::Claim { attempt: claim }).unwrap();

    // Assert
    assert!(matches!(claimed, Err(HandoverError::Transition)));
    assert!(waiting_only.1, "a claim of a waiting notice is offered");
    assert_eq!(
        waiting_only.0[0].next,
        BoardNoticeHandoff::Writing { attempt: claim }
    );
}

#[hegel::test(test_cases = 200)]
fn any_event_history_offers_only_waiting_notices_and_never_leaves_a_terminal_step(
    case: hegel::TestCase,
) {
    // Arrange
    let length = case.draw(gs::integers::<usize>().min_value(1).max_value(20));
    let mut step = BoardNoticeStep(BoardNoticeHandoff::Waiting);
    let mut claimed: Option<NoticeAttemptId> = None;
    let mut handed_by_write = false;

    for turn in 0..length {
        let sequence = u8::try_from(turn % 200).unwrap();
        let event = match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
            0 => BoardNoticeEvent::Claim {
                attempt: attempt(sequence),
            },
            1 => BoardNoticeEvent::RecoverWriting,
            _ => BoardNoticeEvent::WriteFinished {
                attempt: if case.draw(gs::booleans()) {
                    claimed.unwrap_or_else(|| attempt(sequence))
                } else {
                    attempt(sequence.wrapping_add(100))
                },
                outcome: outcomes()[case.draw(gs::integers::<usize>().min_value(0).max_value(6))],
            },
        };
        let before = step;

        // Act
        let result = BoardNoticeMachine::transition(&step, event);

        // Assert
        match result {
            Ok((next, effects)) => {
                assert!(!before.is_terminal(), "{before:?} moved on {event:?}");
                let offers = effects.contains(&BoardNoticeEffect::OfferBoardNotice);
                assert_eq!(
                    offers,
                    before.0 == BoardNoticeHandoff::Waiting,
                    "only a waiting notice is offered"
                );
                if let BoardNoticeHandoff::Writing { attempt } = next.0 {
                    claimed = Some(attempt);
                }
                if next.0 == BoardNoticeHandoff::Handed {
                    assert!(
                        matches!(
                            event,
                            BoardNoticeEvent::WriteFinished {
                                outcome: NoticeWriteOutcome::Written { .. },
                                ..
                            }
                        ),
                        "only a taken write hands the notice"
                    );
                    handed_by_write = true;
                }
                step = next;
            }
            Err(_) => {
                assert_eq!(step, before, "a refused event changes nothing");
            }
        }
    }
    if step.0 == BoardNoticeHandoff::Handed {
        assert!(handed_by_write);
    }
}
