//! Any mix of whole and damaged sessions in one log: a start closes exactly what can be read,
//! and the next start finds the rest unchanged.
use super::{closed, damage, stored_rows, with_open_work};
use crate::{
    UnreadableLogRow,
    session_log_test_support::{AT_MS, opened_store},
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;

/// One session's drawn damage, and the model's answer: what it still closes and which table the
/// report names. Written from the rule, not from the repair.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Drawn {
    Whole,
    Item,
    Draft,
    Turn,
    Wait,
    History,
}

const DRAWN: [Drawn; 6] = [
    Drawn::Whole,
    Drawn::Item,
    Drawn::Draft,
    Drawn::Turn,
    Drawn::Wait,
    Drawn::History,
];

impl Drawn {
    const fn label(self) -> &'static str {
        match self {
            Self::Whole => "whole session",
            Self::Item => "unreadable item",
            Self::Draft => "unreadable draft",
            Self::Turn => "unreadable turn",
            Self::Wait => "unreadable wait",
            Self::History => "unreadable history",
        }
    }

    const fn statement(self) -> Option<&'static str> {
        match self {
            Self::Whole => None,
            Self::Item => Some(
                "UPDATE session_events SET body = '' WHERE history_id = $H AND event_number = 2",
            ),
            Self::Draft => {
                Some("UPDATE session_drafts SET part_key = 'title' WHERE history_id = $H")
            }
            Self::Turn => Some("UPDATE session_turns SET turn_id = X'00ff' WHERE history_id = $H"),
            Self::Wait => Some("UPDATE approval_waits SET turn_id = '' WHERE history_id = $H"),
            Self::History => {
                Some("UPDATE session_histories SET newest_event_number = 0 WHERE history_id = $H")
            }
        }
    }

    /// Whether this session's wait, item and turn close.
    const fn closes(self) -> [bool; 3] {
        match self {
            Self::Whole => [true, true, true],
            Self::Item | Self::Draft => [true, false, true],
            Self::Turn => [true, true, false],
            Self::Wait => [false, true, true],
            Self::History => [false, false, false],
        }
    }

    const fn table(self) -> Option<&'static str> {
        match self {
            Self::Whole => None,
            Self::Item => Some("session_items"),
            Self::Draft => Some("session_drafts"),
            Self::Turn => Some("session_turns"),
            Self::Wait => Some("approval_waits"),
            Self::History => Some("session_histories"),
        }
    }
}

#[test]
fn any_mix_of_damaged_sessions_closes_exactly_what_can_be_read() {
    let mut reach = ReachTracker::new(&[
        "whole session",
        "unreadable item",
        "unreadable draft",
        "unreadable turn",
        "unreadable wait",
        "unreadable history",
        "whole beside damaged",
    ]);
    hegel::Hegel::new(|case| {
        let drawn: Vec<Drawn> = case.draw(
            gs::vecs(gs::sampled_from(DRAWN.to_vec()))
                .min_size(1)
                .max_size(6),
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(check_mix(&drawn));
        for kind in &drawn {
            reach.mark(kind.label());
        }
        if drawn.contains(&Drawn::Whole) && drawn.iter().any(|kind| *kind != Drawn::Whole) {
            reach.mark("whole beside damaged");
        }
    })
    .settings(hegel::Settings::new().test_cases(60))
    .run();
    reach.assert_all_reached();
}

async fn check_mix(drawn: &[Drawn]) {
    let (_folder, mut store) = opened_store().await;
    for (index, kind) in drawn.iter().enumerate() {
        let name = format!("session-{index}");
        with_open_work(&mut store, &name).await;
        if let Some(statement) = kind.statement() {
            damage(&mut store, &name, statement).await;
        }
    }

    let first = store.repair_open_work(AT_MS + 1).await.expect("start");
    let after = stored_rows(&mut store).await;
    let second = store.repair_open_work(AT_MS + 2).await.expect("next start");

    let mut expected_rows: Vec<(String, &'static str)> = Vec::new();
    let mut totals = [0_u64; 3];
    for (index, kind) in drawn.iter().enumerate() {
        let name = format!("session-{index}");
        for (total, closes) in totals.iter_mut().zip(kind.closes()) {
            *total += u64::from(closes);
        }
        if *kind != Drawn::History {
            let wanted: Vec<_> = (4..)
                .zip(
                    ["approvalWaitClosed", "itemInterrupted", "turnInterrupted"]
                        .into_iter()
                        .zip(kind.closes())
                        .filter(|(_, closes)| *closes)
                        .map(|(event, _)| event.to_owned()),
                )
                .collect();
            assert_eq!(closed(&mut store, &name).await, wanted, "{drawn:?}");
        }
        expected_rows.extend(kind.table().map(|table| (name, table)));
    }
    let mut named_rows: Vec<(String, &'static str)> = first
        .unreadable
        .iter()
        .map(|UnreadableLogRow { session, table, .. }| {
            let session = session.as_ref().expect("a readable header");
            (session.as_str().to_owned(), *table)
        })
        .collect();
    named_rows.sort();
    expected_rows.sort();
    assert_eq!(named_rows, expected_rows, "{drawn:?}");
    assert_eq!([first.waits, first.items, first.turns], totals, "{drawn:?}");
    assert_eq!(second.unreadable, first.unreadable, "{drawn:?}");
    assert_eq!(stored_rows(&mut store).await, after, "{drawn:?}");
}
