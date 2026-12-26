//! V39 (R75, R76): a rename and a fork, the owner killed at each step. The title event is in
//! the log or not, never half a rename, and the published copy is retried until Central's list
//! matches; a fork killed before the new session is registered is unknown and never retried.

use switchboard_session_calls::{
    CommandAction, CommandEnding, RequestStanding, RequestStatusOutcome,
};

use crate::child_runs::{ask, kill_child, resend};

#[tokio::test]
async fn a_rename_killed_before_it_is_saved_leaves_no_title() {
    let run = kill_child("rename", "BeforeSubmit");
    let (rig, session) = run.reopen().await;
    assert_eq!(
        rig.writer.latest_title(&session.key).await.expect("title"),
        None
    );
}

#[tokio::test]
async fn a_rename_killed_after_its_title_event_stands_and_its_publish_is_retried() {
    let run = kill_child("rename", "TitleFlushed");
    assert!(run.effects().is_empty(), "killed before the publish");
    let (rig, session) = run.reopen().await;
    let title = rig
        .writer
        .latest_title(&session.key)
        .await
        .expect("title")
        .expect("the title event is whole in the log");
    assert_eq!(title.title, "Release prep");
    assert!(title.needs_publish());
    rig.service.publish_pending_titles().await;
    assert_eq!(
        rig.central.title_of(&session.key).as_deref(),
        Some("Release prep")
    );
    let rename = CommandAction::RenameSession {
        title: "Release prep".into(),
    };
    let ending = resend(&rig, &session, rename).await;
    assert!(
        matches!(ending, CommandEnding::Renamed { .. }),
        "{ending:?}"
    );
}

#[tokio::test]
async fn a_fork_killed_before_its_registration_is_unknown_and_never_retried() {
    for (kill_at, effects) in [
        ("ClaimFlushed", vec![]),
        ("ForkAnswered", vec!["fork".to_owned()]),
        (
            "ForkRegistered",
            vec!["fork".to_owned(), "register".to_owned()],
        ),
    ] {
        let run = kill_child("fork", kill_at);
        assert_eq!(run.effects(), effects, "{kill_at}");
        let (rig, session) = run.reopen().await;
        let outcome = ask(&rig, &session).await;
        assert!(
            matches!(
                outcome,
                RequestStatusOutcome::OnRecord {
                    standing: RequestStanding::MayHaveHappened,
                    ..
                }
            ),
            "{kill_at}: {outcome:?}"
        );
        let ending = resend(
            &rig,
            &session,
            CommandAction::ForkSession { cut_item_id: None },
        )
        .await;
        assert!(
            matches!(ending, CommandEnding::MayHaveHappened { .. }),
            "{kill_at}: {ending:?}"
        );
        assert_eq!(rig.agent.forks(), 0, "{kill_at}: never retried on its own");
        assert!(rig.central.registrations().is_empty(), "{kill_at}");
    }
}

#[tokio::test]
async fn a_kill_inside_the_fork_receipt_transaction_never_reaches_the_agent() {
    let run = kill_child("fork", "ClaimSave:EventInserted");
    assert!(run.effects().is_empty());
    let (rig, session) = run.reopen().await;
    assert!(matches!(
        ask(&rig, &session).await,
        RequestStatusOutcome::NotAdmitted { .. }
    ));
    assert_eq!(rig.agent.forks(), 0);
}
