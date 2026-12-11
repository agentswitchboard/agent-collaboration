//! V31 (R62, R63) across real kills: a request killed after its claim may have happened, and
//! "what happened to it?" asked more than a hundred times, by children killed by SIGABRT after
//! their questions and by the reopened Router between them, always reads "may have happened"
//! and never reaches the agent.

use switchboard_session_calls::{RequestStanding, RequestStatusOutcome};

use crate::child_runs::{ask, first_request, kill_child};

/// How many kills of an asking child the history holds.
const KILLED_ROUNDS: usize = 5;
/// How many questions each killed child asks before its kill.
const CHILD_QUESTIONS: usize = 20;
/// How many questions the reopened Router asks between two kills.
const REOPENED_QUESTIONS: usize = 4;

#[tokio::test]
async fn a_hundred_questions_about_a_claim_across_real_kills_never_reach_the_agent() {
    let run = kill_child("auto", "ClaimFlushed");
    assert!(
        run.effects().is_empty(),
        "killed before the agent was called"
    );
    let mut reopened_answers = Vec::new();
    for round in 1..=KILLED_ROUNDS {
        run.ask_in_child(CHILD_QUESTIONS);
        assert_eq!(
            run.answers().len(),
            round * CHILD_QUESTIONS,
            "round {round}"
        );
        let (rig, session) = run.reopen().await;
        for _ in 0..REOPENED_QUESTIONS {
            reopened_answers.push(ask(&rig, &session).await);
        }
        assert_eq!(
            rig.agent.call_count(),
            0,
            "round {round}: no question reached the agent"
        );
        assert_eq!(rig.agent.prompt_calls_for(&first_request()), 0);
        rig.close().await;
    }

    let child_answers = run.answers();
    assert_eq!(child_answers.len(), KILLED_ROUNDS * CHILD_QUESTIONS);
    assert!(
        child_answers
            .iter()
            .all(|answer| answer == &format!("{:?}", RequestStanding::MayHaveHappened)),
        "{child_answers:?}"
    );
    assert!(
        reopened_answers.iter().all(|outcome| matches!(
            outcome,
            RequestStatusOutcome::OnRecord {
                standing: RequestStanding::MayHaveHappened,
                ..
            }
        )),
        "{reopened_answers:?}"
    );
    assert!(
        child_answers.len() + reopened_answers.len() >= 100,
        "V31 asks at least a hundred times about the uncertain request"
    );
    assert!(
        run.effects().is_empty(),
        "no killed child's question reached its agent (R63)"
    );
}
