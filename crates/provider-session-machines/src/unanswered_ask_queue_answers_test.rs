//! Finding 5 queue proofs: notes carrying a person's answer are never collapsed
//! into `more`, are ordered ahead of ordinary notes, and split across follow-up
//! prompts when they grow beyond one prompt's byte budget.

use super::{
    AttemptEnding, MAX_LISTED_NOTES, MessagePlacement, NoteKept, RunView, UnansweredAskNote,
    UnansweredAskNotes, WatcherStep,
};
use crate::session_turn_machine::TurnId;

const SESSION: &str = "session";
const RUN: u8 = 1;

#[derive(Clone, Debug, Eq, PartialEq)]
struct SizedNote {
    id: u32,
    has_answer: bool,
    bytes: usize,
}

impl UnansweredAskNote for SizedNote {
    fn carries_answer(&self) -> bool {
        self.has_answer
    }

    fn encoded_bytes(&self) -> usize {
        self.bytes
    }
}

fn running() -> RunView {
    RunView {
        turn: Some(TurnId(uuid::Uuid::from_u128(1))),
        last_ended: None,
        takes_message: true,
    }
}

#[test]
fn answer_notes_are_never_only_counted_and_always_precede_ordinary_notes() {
    let mut notes: UnansweredAskNotes<&'static str, u8, SizedNote> = UnansweredAskNotes::default();

    // First queue more than MAX_LISTED_NOTES ordinary notes so `more` overflows.
    let ordinary_count = u32::try_from(MAX_LISTED_NOTES + 3).expect("small note count");
    for id in 1..=ordinary_count {
        let _ = notes.ask_ended(
            &SESSION,
            RUN,
            SizedNote {
                id,
                has_answer: false,
                bytes: 40,
            },
        );
    }
    // Then queue 10 answer-carrying notes (more than MAX_LISTED_NOTES).
    for id in 101..=110 {
        assert_eq!(
            notes.ask_ended(
                &SESSION,
                RUN,
                SizedNote {
                    id,
                    has_answer: true,
                    bytes: 80,
                },
            ),
            NoteKept::Watched
        );
    }

    let WatcherStep::Send { batch, placement } = notes.next_step(&SESSION, RUN, running()) else {
        panic!("expected Send");
    };
    assert_eq!(
        placement,
        MessagePlacement::IntoTurn(TurnId(uuid::Uuid::from_u128(1)))
    );
    // All 10 answer notes come first in arrival order, followed by MAX_LISTED_NOTES ordinary notes.
    let ids: Vec<u32> = batch.listed().iter().map(|n| n.id).collect();
    assert_eq!(
        &ids[..10],
        &[101, 102, 103, 104, 105, 106, 107, 108, 109, 110]
    );
    assert_eq!(&ids[10..], &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(batch.more(), 3);
}

#[test]
fn oversized_answer_batches_split_into_consecutive_prompts_and_preserve_order_on_retry() {
    // Envelope is 512 bytes, so max_batch_bytes = 712 leaves a 200-byte payload budget.
    let mut notes: UnansweredAskNotes<&'static str, u8, SizedNote> =
        UnansweredAskNotes::with_max_batch_bytes(712);

    for id in 1..=3 {
        let _ = notes.ask_ended(
            &SESSION,
            RUN,
            SizedNote {
                id,
                has_answer: true,
                bytes: 120,
            },
        );
    }
    let _ = notes.ask_ended(
        &SESSION,
        RUN,
        SizedNote {
            id: 90,
            has_answer: false,
            bytes: 120,
        },
    );

    // First send takes only note 1 (120 <= 200; adding note 2 would be 240 > 200).
    let WatcherStep::Send { batch: first, .. } = notes.next_step(&SESSION, RUN, running()) else {
        panic!("expected first chunk");
    };
    assert_eq!(
        first.listed().iter().map(|n| n.id).collect::<Vec<_>>(),
        vec![1]
    );
    assert_eq!(first.more(), 0);

    // Simulate refusal of chunk 1 while another answer note (4) arrives in the meantime.
    let _ = notes.ask_ended(
        &SESSION,
        RUN,
        SizedNote {
            id: 4,
            has_answer: true,
            bytes: 120,
        },
    );
    notes.settle(&SESSION, RUN, first, AttemptEnding::NotTaken);

    // Reopen gate via turn end and drain every chunk; all 4 answer notes must arrive in order
    // before ordinary note 90, with nothing dropped.
    let next_turn = RunView {
        turn: Some(TurnId(uuid::Uuid::from_u128(2))),
        last_ended: Some(TurnId(uuid::Uuid::from_u128(1))),
        takes_message: true,
    };
    let mut delivered = Vec::new();
    while let WatcherStep::Send { batch, .. } = notes.next_step(&SESSION, RUN, next_turn) {
        delivered.extend(batch.listed().iter().map(|n| n.id));
        notes.settle(&SESSION, RUN, batch, AttemptEnding::PerhapsTaken);
    }
    assert_eq!(delivered, vec![1, 2, 3, 4, 90]);
    assert_eq!(notes.next_step(&SESSION, RUN, next_turn), WatcherStep::Stop);
}
