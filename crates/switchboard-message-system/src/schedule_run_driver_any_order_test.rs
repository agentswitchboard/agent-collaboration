#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Whatever the order in which runs begin and end, the disk fails and recovers, the link comes
//! and goes and the Router stops: no outcome is lost as long as one of the two works when the
//! Router stops, and Central never hears a run's end before its start.

use hegel::generators as gs;
use reach_test_support::ReachTracker;

use super::unsaved::{DiskState, LINK_UP, Mac, UNIT_IS_CUT_OFF, hour_long};
use super::*;

#[derive(Clone, Copy, Debug)]
enum Move {
    Offer,
    EndOldestTurn,
    Disk(DiskState),
    /// The link takes this many reports and is gone then.
    Link(usize),
    /// Central takes this long for each answer from now on.
    CentralAnswersIn(Duration),
    Pass(u64),
}

/// The one of the two that still works when the Router stops.
#[derive(Clone, Copy, Debug)]
enum WorksAtTheStop {
    Disk,
    Link,
}

fn draw_disk(case: &hegel::TestCase) -> DiskState {
    [
        DiskState::Works,
        DiskState::RefusesWrites,
        DiskState::Dead,
        DiskState::Locked,
    ][case.draw(gs::integers::<usize>().max_value(3))]
}

fn draw_move(case: &hegel::TestCase) -> Move {
    match case.draw(gs::integers::<u8>().max_value(10)) {
        0..=2 => Move::Offer,
        3..=4 => Move::EndOldestTurn,
        5..=6 => Move::Disk(draw_disk(case)),
        7..=8 => Move::Link([0, 1, 2, LINK_UP][case.draw(gs::integers::<usize>().max_value(3))]),
        9 => Move::CentralAnswersIn(Duration::from_millis(
            case.draw(gs::integers::<u64>().max_value(1_200)),
        )),
        _ => Move::Pass(case.draw(gs::integers::<u64>().min_value(1).max_value(7))),
    }
}

/// `settled` says of each move whether everything it set off is over before the next one, or
/// before the stop, begins.
async fn run_history(moves: Vec<(Move, bool)>, works: WorksAtTheStop, reach: &mut ReachTracker) {
    let mac = Mac::running().await;
    let mut starts = Vec::new();
    for (step, settled) in &moves {
        match *step {
            Move::Offer => {
                let start = hour_long(u16::try_from(starts.len() + 1).unwrap());
                mac.offer(&start).await;
                starts.push(start);
            }
            Move::EndOldestTurn => mac.session.finish.notify_one(),
            Move::Disk(state) => mac.disk.is(state),
            Move::Link(reports) => mac.link_takes(reports),
            Move::CentralAnswersIn(time) => mac.central.answers_in(time),
            Move::Pass(seconds) => mac.pass_seconds(seconds).await,
        }
        if *settled {
            mac.settle().await;
        }
    }
    match works {
        WorksAtTheStop::Disk => {
            mac.disk.is(DiskState::Works);
            mac.link_takes(0);
        }
        WorksAtTheStop::Link => mac.link_takes(LINK_UP),
    }
    let session = mac.session.clone();
    let stopped = mac.stop().await;
    let reported = session.reported.lock().unwrap().clone();

    assert!(
        stopped.took < UNIT_IS_CUT_OFF,
        "{:?}: {moves:?}",
        stopped.took
    );
    for start in &starts {
        let known = stopped.central.knows(start);
        let saved = stopped.saved(start).await;
        assert_ne!(
            known.first(),
            Some(&ScheduleRunOutcome::TurnFinished {}),
            "an end before its start: {moves:?}"
        );
        for (_, outcome) in reported
            .iter()
            .filter(|(run_id, _)| *run_id == start.run_id)
        {
            assert!(
                known.contains(outcome) || saved.contains(outcome),
                "{outcome:?} is lost, {works:?} works at the stop: {moves:?}"
            );
            reach.mark(match (known.contains(outcome), saved.contains(outcome)) {
                (true, true) => "known and still to report",
                (true, false) => "known",
                (false, _) => "saved for the next Router",
            });
        }
        if known.len() == 1 && saved == [ScheduleRunOutcome::TurnFinished {}] {
            reach.mark("Central knows the start, the disk has the end");
        }
    }
    if moves.last().is_some_and(|(_, settled)| !settled) {
        reach.mark("stopped in the middle of something");
    }
    reach.mark(match works {
        WorksAtTheStop::Disk => "stopped with the disk",
        WorksAtTheStop::Link => "stopped with the link",
    });
}

#[test]
fn no_outcome_is_lost_in_any_order() {
    let mut reach = ReachTracker::new(&[
        "known",
        "known and still to report",
        "saved for the next Router",
        "Central knows the start, the disk has the end",
        "stopped in the middle of something",
        "stopped with the disk",
        "stopped with the link",
    ]);
    hegel::Hegel::new(|case| {
        let length = case.draw(gs::integers::<usize>().min_value(1).max_value(20));
        let moves = (0..length)
            .map(|_| (draw_move(&case), case.draw(gs::booleans())))
            .collect();
        let works = if case.draw(gs::booleans()) {
            WorksAtTheStop::Disk
        } else {
            WorksAtTheStop::Link
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_history(moves, works, &mut reach));
    })
    .settings(hegel::Settings::new().test_cases(200))
    .run();
    reach.assert_all_reached();
}
