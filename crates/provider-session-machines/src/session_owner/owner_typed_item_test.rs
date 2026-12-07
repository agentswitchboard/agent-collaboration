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

fn flat_replayed() -> session_event_model::SessionEvent {
    session_event_model::SessionEvent::ItemCompleted {
        item_id: "replayed".to_owned(),
    }
}

#[test]
fn a_loads_typed_replay_is_released_with_its_activation_after_the_flat_replay() {
    // Arrange
    let mut state = fresh();
    let run = open_wire(&mut state, 1);
    apply(
        &mut state,
        OwnerEvent::Replay {
            run,
            events: vec![flat_replayed()],
            items: vec![finished("first"), finished("second")],
        },
    );
    apply(&mut state, restore_reply(run));

    // Act
    let activation = finish_preparation(&mut state, run);

    // Assert: boundary, flat replay, then the typed replay in its order.
    let facts = committed_facts(&activation);
    let position = |wanted: &dyn Fn(&PublicationFact) -> bool| {
        facts.iter().position(wanted).expect("fact is published")
    };
    let boundary =
        position(&|fact| matches!(fact, PublicationFact::ReplayBoundary(exact) if *exact == run));
    let flat = position(
        &|fact| matches!(fact, PublicationFact::Replay { run: exact, .. } if *exact == run),
    );
    let first = position(
        &|fact| matches!(fact, PublicationFact::ReplayItem { run: exact, fact } if *exact == run && *fact == finished("first")),
    );
    let second = position(
        &|fact| matches!(fact, PublicationFact::ReplayItem { fact, .. } if *fact == finished("second")),
    );
    assert!(boundary < flat && flat < first && first < second);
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
            events: Vec::new(),
            items: vec![finished("retired")],
        },
    );
    deadline(&mut state, OwnerDeadline::RestoreWire(retired_run));

    // Act: a late replay for the retired attempt, then a new restore goes live.
    assert_late(
        &state,
        OwnerEvent::Replay {
            run: retired_run,
            events: Vec::new(),
            items: vec![finished("late")],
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
