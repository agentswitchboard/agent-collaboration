//! V29 (R60, R61, R62, R67, R71, D35): the owner killed by SIGABRT inside one of the log's
//! saves, at the log's own fault point, the kill marker naming the save and the point. Cut
//! before its commit, a save leaves nothing; cut right after it, the save is whole. Each pair
//! pins the cut to the save it names: the after-commit half shows exactly that save's events.

use switchboard_session_calls::{
    CommandAction, CommandEnding, PromptPart, PromptSettings, QueueChange, RequestStanding,
    RequestStatusOutcome,
};
use switchboard_session_log::WaitingState;

use crate::child_runs::{
    ask, command_kinds, entries, first_request, kill_child, resend, resend_as, restart_pauses,
    second_request, standing,
};
use crate::support::command_rig::{count_events_of_request, count_rows, pulled_back_text, version};

fn auto_first() -> CommandAction {
    CommandAction::AutoPrompt {
        parts: prompt_text("first"),
        settings: PromptSettings::unchanged(),
    }
}

fn prompt_text(words: &str) -> Vec<PromptPart> {
    vec![PromptPart::Text { text: words.into() }]
}

/// The child's pull-back of its queued first request, at the version the queue answered.
fn pull_back_first(entry_version: u32) -> CommandAction {
    CommandAction::PullBackQueued {
        target_request_id: first_request(),
        expected_version: version(entry_version),
    }
}

/// How many items the log's view holds, read through a connection of its own.
async fn view_items(path: &std::path::Path) -> i64 {
    count_rows(path, "SELECT COUNT(*) FROM session_items").await
}

#[tokio::test]
async fn a_kill_inside_the_receipt_and_claim_save_leaves_neither_and_the_agent_never_hears() {
    let run = kill_child("auto", "ClaimSave:BeforeCommit");
    assert_eq!(
        count_events_of_request(&run.log_path(), &first_request()).await,
        0,
        "no receipt and no claim are in the file"
    );
    let (rig, session) = run.reopen().await;
    assert!(
        command_kinds(&rig, &session, first_request().as_str())
            .await
            .is_empty()
    );
    let outcome = ask(&rig, &session).await;
    assert!(
        matches!(outcome, RequestStatusOutcome::NotAdmitted { .. }),
        "{outcome:?}"
    );
    assert!(run.effects().is_empty(), "the agent never heard of it");
    assert_eq!(rig.agent.call_count(), 0);
}

#[tokio::test]
async fn the_receipt_and_claim_save_killed_right_after_its_commit_holds_both() {
    let run = kill_child("auto", "ClaimSave:AfterCommit");
    let (rig, session) = run.reopen().await;
    assert_eq!(
        command_kinds(&rig, &session, first_request().as_str()).await,
        ["commandReceived", "commandClaimed"],
        "the cut names the receipt and claim save, committed whole"
    );
    assert_eq!(
        standing(&ask(&rig, &session).await),
        Some(RequestStanding::MayHaveHappened)
    );
    assert!(
        run.effects().is_empty(),
        "killed before the agent was called"
    );
    assert_eq!(rig.agent.prompt_calls_for(&first_request()), 0);
}

#[tokio::test]
async fn a_kill_inside_the_placement_save_leaves_the_claim_alone_and_no_user_item() {
    let run = kill_child("auto", "PlacementSave:BeforeCommit");
    let path = run.log_path();
    assert_eq!(view_items(&path).await, 0, "no user item was saved");
    let (rig, session) = run.reopen().await;
    assert_eq!(
        command_kinds(&rig, &session, first_request().as_str()).await,
        ["commandReceived", "commandClaimed"],
        "the claim stands and no part of the placement save is in the log"
    );
    assert_eq!(view_items(&path).await, 0, "nor after the restart's repair");
    assert_eq!(
        standing(&ask(&rig, &session).await),
        Some(RequestStanding::MayHaveHappened),
        "claimed and never placed reads as may have happened"
    );
    let ending = resend(&rig, &session, auto_first()).await;
    assert!(
        matches!(ending, CommandEnding::MayHaveHappened { .. }),
        "{ending:?}"
    );
    assert_eq!(
        run.effects(),
        [format!("start {}", first_request())],
        "the agent took it once"
    );
    assert_eq!(
        rig.agent.prompt_calls_for(&first_request()),
        0,
        "and is never sent it again (R61)"
    );
}

#[tokio::test]
async fn the_placement_save_killed_right_after_its_commit_holds_the_placement_and_the_item() {
    let run = kill_child("auto", "PlacementSave:AfterCommit");
    let (rig, session) = run.reopen().await;
    assert_eq!(
        command_kinds(&rig, &session, first_request().as_str()).await,
        [
            "commandReceived",
            "commandClaimed",
            "commandPlaced",
            "not a command event"
        ],
        "the cut names the placement save: the placement and the user item, together"
    );
    assert_eq!(view_items(&run.log_path()).await, 1);
    assert_eq!(
        standing(&ask(&rig, &session).await),
        Some(RequestStanding::Placed)
    );
    assert_eq!(rig.agent.prompt_calls_for(&first_request()), 0);
}

#[tokio::test]
async fn a_restart_killed_inside_its_pause_repairs_once_on_the_next_start() {
    let run = kill_child("queue", "ReceiptFlushed");
    let path = run.log_path();
    run.kill_again("repair", "RestartRepair:RestartPauseBeforeCommit");
    assert_eq!(
        restart_pauses(&path).await,
        0,
        "the pause cut before its commit left nothing"
    );
    let (rig, session) = run.reopen().await;
    assert_eq!(restart_pauses(&path).await, 1, "the next start pauses once");
    let waiting = rig.waiting(&session).await;
    assert_eq!(entries(&waiting), [(first_request(), WaitingState::Paused)]);
    assert_eq!(
        rig.rebuilt(&session).await,
        waiting,
        "the waiting list equals what the events alone rebuild"
    );
    assert_eq!(
        standing(&ask(&rig, &session).await),
        Some(RequestStanding::Paused)
    );
    let rig = rig.restart().await;
    let session = rig.adopt_session("killed").await;
    assert_eq!(
        restart_pauses(&path).await,
        1,
        "a later start pauses nothing more"
    );
    assert_eq!(rig.waiting(&session).await, waiting);
    assert_eq!(rig.agent.call_count(), 0);
    assert!(run.effects().is_empty());
}

#[tokio::test]
async fn a_pull_back_killed_before_its_commit_leaves_the_entry_waiting() {
    let run = kill_child("pullback", "PullBackSave:BeforeCommit");
    let (rig, session) = run.reopen().await;
    assert!(
        command_kinds(&rig, &session, second_request().as_str())
            .await
            .is_empty(),
        "no part of the pull-back is in the log"
    );
    let waiting = rig.waiting(&session).await;
    assert_eq!(
        entries(&waiting),
        [(first_request(), WaitingState::Paused)],
        "the entry still waits, paused by the restart (D35)"
    );
    assert_eq!(rig.rebuilt(&session).await, waiting);
    let current = waiting.first().expect("entry").version;
    let ending = resend_as(&rig, &session, &second_request(), pull_back_first(current)).await;
    assert!(
        matches!(
            &ending,
            CommandEnding::QueueChanged { change: QueueChange::PulledBack { parts }, .. }
                if *parts == pulled_back_text("waits")
        ),
        "the entry can still be pulled back: {ending:?}"
    );
    assert!(rig.waiting(&session).await.is_empty());
    assert!(run.effects().is_empty());
}

#[tokio::test]
async fn a_pull_back_killed_after_its_commit_is_whole_and_a_repeat_returns_the_saved_parts() {
    let run = kill_child("pullback", "PullBackSave:AfterCommit");
    let (rig, session) = run.reopen().await;
    let pull = second_request();
    assert_eq!(
        command_kinds(&rig, &session, pull.as_str()).await,
        ["commandReceived", "commandEntryChanged", "commandEnded"],
        "the pull-back's receipt, change and ending are saved together"
    );
    assert!(rig.waiting(&session).await.is_empty(), "the entry left");
    assert_eq!(rig.rebuilt(&session).await, rig.waiting(&session).await);
    let saved_number = rig
        .writer
        .request_events(&session.key, pull.as_str())
        .await
        .expect("events")
        .last()
        .expect("the pull-back's ending")
        .event_number;
    for _ in 0..2 {
        let ending = resend_as(&rig, &session, &pull, pull_back_first(1)).await;
        assert_eq!(
            ending,
            CommandEnding::QueueChanged {
                event_number: saved_number,
                change: QueueChange::PulledBack {
                    parts: pulled_back_text("waits"),
                },
            },
            "a repeat gets exactly the saved parts and changes nothing"
        );
    }
    assert_eq!(
        command_kinds(&rig, &session, pull.as_str()).await.len(),
        3,
        "the repeats saved nothing more"
    );
    assert_eq!(rig.agent.call_count(), 0);
    assert!(run.effects().is_empty(), "the pulled-back prompt never ran");
}
