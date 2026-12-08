//! Typed item facts pass the owner's run, turn and restore admission exactly like the flat
//! events beside them: retired live or replay work never reaches a publication batch.

use super::*;
use session_event_model::{ItemCorrelation, ItemFamily, SourceItemKey, TypedItemFact};

fn finished(name: &str) -> TypedItemFact {
    TypedItemFact::Completed {
        correlation: ItemCorrelation {
            family: ItemFamily::ToolCall,
            source_key: SourceItemKey::AgentNamed(name.to_owned()),
        },
    }
}

fn committed_facts(effects: &[OwnerEffect]) -> Vec<PublicationFact> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            OwnerEffect::Publish(PublicationBatch::Commit { facts, .. }) => Some(facts.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

/// Each publication batch the effects commit, with its facts.
fn committed_batches(effects: &[OwnerEffect]) -> Vec<Vec<PublicationFact>> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            OwnerEffect::Publish(PublicationBatch::Commit { facts, .. }) => Some(facts.clone()),
            _ => None,
        })
        .collect()
}

fn flat_replayed(name: &str) -> session_event_model::SessionEvent {
    session_event_model::SessionEvent::ItemCompleted {
        item_id: name.to_owned(),
    }
}

#[test]
fn a_loads_replay_is_released_with_its_activation_in_harness_order() {
    // Arrange: events and typed items interleaved, as a load's turns produce them.
    let mut state = fresh();
    let run = open_wire(&mut state, 1);
    apply(
        &mut state,
        OwnerEvent::Replay {
            run,
            history: vec![
                SessionObservation::Event(flat_replayed("turn-one")),
                SessionObservation::Item(finished("first")),
                SessionObservation::Event(flat_replayed("turn-two")),
                SessionObservation::Item(finished("second")),
            ],
        },
    );
    apply(&mut state, restore_reply(run));

    // Act
    let activation = finish_preparation(&mut state, run);

    // Assert: the boundary, then the history exactly in the order the harness made it.
    let facts = committed_facts(&activation);
    let boundary = facts
        .iter()
        .position(|fact| matches!(fact, PublicationFact::ReplayBoundary(exact) if *exact == run))
        .expect("the replay boundary is published");
    let replayed = facts
        .iter()
        .skip(boundary + 1)
        .filter(|fact| {
            matches!(
                fact,
                PublicationFact::Replay { .. } | PublicationFact::ReplayItem { .. }
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        replayed,
        vec![
            PublicationFact::Replay {
                run,
                event: flat_replayed("turn-one")
            },
            PublicationFact::ReplayItem {
                run,
                fact: finished("first")
            },
            PublicationFact::Replay {
                run,
                event: flat_replayed("turn-two")
            },
            PublicationFact::ReplayItem {
                run,
                fact: finished("second")
            },
        ]
    );
}

#[test]
fn a_retired_restores_typed_replay_is_never_published() {
    // Arrange: the first restore's replay arrives, then the restore expires unanswered.
    let mut state = fresh();
    let retired_run = open_wire(&mut state, 1);
    apply(
        &mut state,
        OwnerEvent::Replay {
            run: retired_run,
            history: vec![SessionObservation::Item(finished("retired"))],
        },
    );
    deadline(&mut state, OwnerDeadline::RestoreWire(retired_run));

    // Act: a late replay for the retired attempt, then a new restore goes live.
    assert_late(
        &state,
        OwnerEvent::Replay {
            run: retired_run,
            history: vec![SessionObservation::Item(finished("late"))],
        },
    );
    let newer = open_wire(&mut state, 2);
    apply(&mut state, restore_reply(newer));
    let activation = finish_preparation(&mut state, newer);

    // Assert
    assert!(
        !committed_facts(&activation)
            .iter()
            .any(|fact| matches!(fact, PublicationFact::ReplayItem { .. })),
        "nothing from the retired restore reaches the newer activation"
    );
}

#[test]
fn a_live_typed_item_is_admitted_only_for_the_current_run_and_turn() {
    // Arrange: an ended run and a newer live run with a running turn.
    let mut state = fresh();
    let ended = restore_live(&mut state, 1);
    let close = start_close(&mut state, ended.generation, 2);
    apply(&mut state, close_reply(close, WireOutcome::Confirmed(())));
    let live = restore_live(&mut state, 3);
    let prompt = input(live.generation, 4);
    send_prompt(&mut state, &prompt);

    // Act / Assert: the ended run and a stale turn are refused.
    assert_late(
        &state,
        OwnerEvent::StreamItem {
            run: ended.generation,
            expected_turn: None,
            fact: finished("ended"),
        },
    );
    assert_late(
        &state,
        OwnerEvent::StreamItem {
            run: live.generation,
            expected_turn: Some(TurnId(uuid(99_999))),
            fact: finished("stale-turn"),
        },
    );
    // The current run and turn are committed for publication.
    let admitted = apply(
        &mut state,
        OwnerEvent::StreamItem {
            run: live.generation,
            expected_turn: Some(prompt.turn),
            fact: finished("current"),
        },
    );
    assert_eq!(
        committed_facts(&admitted),
        vec![PublicationFact::StreamItem {
            run: live.generation,
            fact: finished("current"),
        }]
    );
}

/// A reader's flush (one harness update's events and typed item changes) is one batch, in
/// the order the harness made them. A build that publishes each fact alone makes four
/// batches here; one that reorders them fails the order.
#[test]
fn a_stream_flush_is_published_as_one_batch_in_harness_order() {
    // Arrange: a live run with a running turn.
    let mut state = fresh();
    let live = restore_live(&mut state, 1);
    let prompt = input(live.generation, 2);
    send_prompt(&mut state, &prompt);

    // Act
    let admitted = apply(
        &mut state,
        OwnerEvent::StreamFlush {
            run: live.generation,
            expected_turn: Some(prompt.turn),
            observations: vec![
                SessionObservation::Event(flat_replayed("note-started")),
                SessionObservation::Item(finished("note")),
                SessionObservation::Event(flat_replayed("note-completed")),
                SessionObservation::Item(finished("tool")),
            ],
        },
    );

    // Assert
    assert_eq!(
        committed_batches(&admitted),
        vec![vec![
            PublicationFact::Stream {
                run: live.generation,
                event: flat_replayed("note-started"),
            },
            PublicationFact::StreamItem {
                run: live.generation,
                fact: finished("note"),
            },
            PublicationFact::Stream {
                run: live.generation,
                event: flat_replayed("note-completed"),
            },
            PublicationFact::StreamItem {
                run: live.generation,
                fact: finished("tool"),
            },
        ]]
    );
}

/// An event in a flush that the owner does not take (a turn start the reader may not
/// report, or a resolution for an interaction never requested) leaves out only itself:
/// the rest of the flush is still published, as it was when each event went alone.
#[test]
fn an_event_the_owner_does_not_take_leaves_out_only_itself() {
    // Arrange
    let mut state = fresh();
    let live = restore_live(&mut state, 1);
    let prompt = input(live.generation, 2);
    send_prompt(&mut state, &prompt);

    // Act
    let admitted = apply(
        &mut state,
        OwnerEvent::StreamFlush {
            run: live.generation,
            expected_turn: Some(prompt.turn),
            observations: vec![
                SessionObservation::Event(session_event_model::SessionEvent::TurnStarted {
                    turn_id: "reader-turn".to_owned(),
                    input_id: session_event_model::InputId::generate(),
                }),
                SessionObservation::Item(finished("kept")),
                SessionObservation::Event(session_event_model::SessionEvent::InteractionResolved {
                    request_id: "never-requested".to_owned(),
                }),
                SessionObservation::Event(flat_replayed("kept-event")),
            ],
        },
    );

    // Assert
    assert_eq!(
        committed_batches(&admitted),
        vec![vec![
            PublicationFact::StreamItem {
                run: live.generation,
                fact: finished("kept"),
            },
            PublicationFact::Stream {
                run: live.generation,
                event: flat_replayed("kept-event"),
            },
        ]]
    );
}

/// A flush is admitted against the run and turn once: from an ended run or a stale turn,
/// none of it is published.
#[test]
fn a_stream_flush_from_an_ended_run_or_stale_turn_is_refused_whole() {
    // Arrange: an ended run and a newer live run with a running turn.
    let mut state = fresh();
    let ended = restore_live(&mut state, 1);
    let close = start_close(&mut state, ended.generation, 2);
    apply(&mut state, close_reply(close, WireOutcome::Confirmed(())));
    let live = restore_live(&mut state, 3);
    let prompt = input(live.generation, 4);
    send_prompt(&mut state, &prompt);
    let flush = |run, expected_turn| OwnerEvent::StreamFlush {
        run,
        expected_turn,
        observations: vec![
            SessionObservation::Event(flat_replayed("late-event")),
            SessionObservation::Item(finished("late-item")),
        ],
    };

    // Act / Assert
    assert_late(&state, flush(ended.generation, None));
    assert_late(&state, flush(live.generation, Some(TurnId(uuid(99_999)))));
}
