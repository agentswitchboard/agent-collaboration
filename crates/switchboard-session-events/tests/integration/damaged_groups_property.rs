//! Any mix of good and failing requests waiting together: exactly the failing ones fail, and
//! each session's saved events keep their order without a gap.

use crate::damaged_rows_stand::{LogFile, RunningWriter, input, submit};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use switchboard_session_events::{
    NewTurnAdmission, RecordingBehindReason, SessionLogCommitFailure,
};
use switchboard_session_log::SessionLogKey;

/// What one session's stored rows do to its saves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Row {
    Whole,
    WrongType,
    InvalidNumber,
    /// Every other turn breaks a constraint after its event is already in the save.
    RefusesOddTurns,
}

impl Row {
    const fn label(self) -> &'static str {
        match self {
            Self::Whole => "whole",
            Self::WrongType => "wrong type",
            Self::InvalidNumber => "invalid number",
            Self::RefusesOddTurns => "refused turn",
        }
    }

    const fn damage(self) -> Option<&'static str> {
        match self {
            Self::Whole => None,
            Self::WrongType => Some(
                "UPDATE session_histories SET newest_event_number = X'ff' WHERE history_id = $H",
            ),
            Self::InvalidNumber => {
                Some("UPDATE session_histories SET newest_event_number = -1 WHERE history_id = $H")
            }
            Self::RefusesOddTurns => Some(
                "CREATE TRIGGER IF NOT EXISTS refuse_odd BEFORE INSERT ON session_turns \
                 WHEN NEW.turn_id LIKE 'odd-%' BEGIN SELECT RAISE(ABORT, 'refused'); END",
            ),
        }
    }

    const fn saves(self, odd: bool) -> bool {
        match self {
            Self::Whole => true,
            Self::WrongType | Self::InvalidNumber => false,
            Self::RefusesOddTurns => !odd,
        }
    }
}

#[test]
fn exactly_the_failing_requests_of_a_group_fail() {
    let mut reach = ReachTracker::new(&[
        "whole",
        "wrong type",
        "invalid number",
        "refused turn",
        "one session both saves and fails",
        "a good request after a failing one",
    ]);
    hegel::Hegel::new(|case| {
        let rows: Vec<Row> = case.draw(
            gs::vecs(gs::sampled_from(vec![
                Row::Whole,
                Row::WrongType,
                Row::InvalidNumber,
                Row::RefusesOddTurns,
            ]))
            .min_size(1)
            .max_size(4),
        );
        let requests: Vec<usize> = case.draw(
            gs::vecs(
                gs::integers::<usize>()
                    .min_value(0)
                    .max_value(rows.len() - 1),
            )
            .min_size(1)
            .max_size(10),
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let saved = runtime.block_on(check_group(&rows, &requests));
        for (&session, _) in requests.iter().zip(&saved) {
            reach.mark(rows[session].label());
        }
        if (0..rows.len()).any(|session| {
            let of_session = |wanted: bool| {
                requests
                    .iter()
                    .zip(&saved)
                    .any(|(&owner, &done)| owner == session && done == wanted)
            };
            of_session(true) && of_session(false)
        }) {
            reach.mark("one session both saves and fails");
        }
        if saved.windows(2).any(|pair| pair == [false, true]) {
            reach.mark("a good request after a failing one");
        }
    })
    .settings(hegel::Settings::new().test_cases(60))
    .run();
    reach.assert_all_reached();
}

/// Queues every request before the writer runs, and returns which were saved.
async fn check_group(rows: &[Row], requests: &[usize]) -> Vec<bool> {
    let file = LogFile::new();
    let (writer, task) = file.started().await;
    let name = |session: usize| format!("session-{session}");
    for (session, row) in rows.iter().enumerate() {
        writer
            .ensure_session(&input(&name(session)))
            .await
            .expect("session");
        if let Some(damage) = row.damage() {
            file.damage(&name(session), damage).await;
        }
    }
    let mut numbers = vec![0_u64; rows.len()];
    let mut expected = Vec::new();
    let mut answers = Vec::new();
    for (index, &session) in requests.iter().enumerate() {
        // The trigger is the file's, so an odd turn is only sent where it is meant to fail.
        let row = *rows.get(session).expect("drawn session");
        let number = numbers.get_mut(session).expect("drawn session");
        let odd = row == Row::RefusesOddTurns && index % 2 == 1;
        let turn = format!("{}-{index}", if odd { "odd" } else { "even" });
        answers.push(submit(&writer, &name(session), &turn));
        expected.push(if row.saves(odd) {
            *number += 1;
            Ok(Some(*number))
        } else {
            Err(SessionLogCommitFailure::NotSaved(
                RecordingBehindReason::Damaged,
            ))
        });
    }
    let running = RunningWriter::spawn(task);
    for (answer, wanted) in answers.into_iter().zip(&expected) {
        let answer = answer.await.expect("the writer answers every request");
        assert_eq!(
            &answer.map(|saved| saved.durable_end()),
            wanted,
            "{rows:?} {requests:?}"
        );
    }
    for session in 0..rows.len() {
        assert_eq!(
            writer.admit_new_turn(&SessionLogKey::new(name(session))),
            NewTurnAdmission::Admitted,
            "nothing is left waiting: {rows:?} {requests:?}"
        );
    }
    running.finish(writer).await;
    expected.iter().map(Result::is_ok).collect()
}
