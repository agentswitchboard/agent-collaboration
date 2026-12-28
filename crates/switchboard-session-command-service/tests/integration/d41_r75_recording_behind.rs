//! D41 and R75 while recording is behind. Another connection holds the log's write lock, so a
//! save fails busy and the writer reports recording behind until its next save succeeds. The
//! lock is then released, so a save would succeed again: only the command owner's own rule keeps
//! a new turn from starting and a waiting prompt from running. A rename whose title event cannot
//! be saved is never answered as renamed.

use sqlx::Connection as _;
use switchboard_session_calls::{CommandAction, CommandEnding};
use switchboard_session_events::{RecordingBehindReason, RecordingHealth, SessionLogCommitFailure};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_payloads::{
    AssistantBody, BoundedText, CommandRefusalCode, FirstSeenAtMs, GroupPlace, Item, ItemBody,
    ItemOrder,
};

use crate::support::command_rig::{Rig, TestSession, auto, driver, person, queue, turn, workspace};

/// Holds the log file's write lock from a connection of its own until dropped or rolled back.
pub(super) async fn lock_the_file(rig: &Rig) -> sqlx::SqliteConnection {
    let mut holder = sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
        .await
        .expect("second connection");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .expect("the other connection takes the write lock");
    holder
}

pub(super) async fn unlock_the_file(mut holder: sqlx::SqliteConnection) {
    sqlx::query("ROLLBACK")
        .execute(&mut holder)
        .await
        .expect("lock released");
    holder.close().await.expect("close");
}

fn agent_reply() -> SessionLogEventPayload {
    SessionLogEventPayload::ItemFinished {
        item: Item {
            id: "item-busy".parse().expect("item"),
            turn: Some(turn("turn-running")),
            order: ItemOrder::from(1),
            first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
            body: ItemBody::Assistant {
                group: GroupPlace {
                    id: "group-1".parse().expect("group"),
                    order: ItemOrder::from(1),
                },
                body: AssistantBody::Message {
                    text: BoundedText::whole("a reply saved while the file is busy".to_owned()),
                },
            },
        },
    }
}

/// One save fails busy behind the other connection's lock; the lock is then released, and the
/// writer still reports recording behind, since nothing has saved since.
async fn fall_behind(rig: &Rig, session: &TestSession) {
    let holder = lock_the_file(rig).await;
    let refused = rig
        .writer
        .commit_events(
            session.key.clone(),
            None,
            vec![rig.writer.new_event(agent_reply())],
        )
        .await;
    unlock_the_file(holder).await;
    assert_eq!(
        refused.map(|_| ()),
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Busy
        ))
    );
    assert_eq!(
        rig.writer.recording_health(&session.key),
        RecordingHealth::Behind(RecordingBehindReason::Busy)
    );
}

#[tokio::test]
async fn while_recording_is_behind_no_waiting_prompt_runs_and_no_new_turn_starts() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("behind", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("turn-running"));
    let waiting = rig.new_request_id();
    let queued = rig
        .ending(&sender, rig.command(&session, &waiting, queue("waits")))
        .await;
    assert!(matches!(queued, CommandEnding::Queued { .. }), "{queued:?}");

    fall_behind(&rig, &session).await;
    let ended = rig.agent.end_turn().expect("a turn was running");
    rig.service.turn_ended(&session.key, &ended).await;
    let waiting_calls_while_behind = rig.agent.prompt_calls_for(&waiting);
    let fresh = rig.new_request_id();
    let refused = rig
        .ending(&sender, rig.command(&session, &fresh, auto("new turn")))
        .await;
    let fresh_calls = rig.agent.prompt_calls_for(&fresh);
    // The refusal's own save succeeded, so recording is current again: the held prompt runs
    // at the next turn end.
    rig.service.turn_ended(&session.key, &ended).await;

    assert_eq!(
        waiting_calls_while_behind, 0,
        "a waiting prompt is not run while recording is behind (D41)"
    );
    assert!(
        matches!(
            refused,
            CommandEnding::Refused {
                reason: CommandRefusalCode::RecordingBehind,
                ..
            }
        ),
        "no new turn starts while recording is behind (D41): {refused:?}"
    );
    assert_eq!(fresh_calls, 0, "the refused prompt never reached the agent");
    assert_eq!(
        rig.agent.prompt_calls_for(&waiting),
        1,
        "the waiting prompt was held, not lost"
    );
}

#[tokio::test]
async fn a_rename_whose_title_cannot_be_saved_is_never_answered_as_renamed() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("rename-busy", Some(&workspace(1))).await;
    let holder = lock_the_file(&rig).await;

    let answer = rig
        .ending(
            &sender,
            rig.command(
                &session,
                &rig.new_request_id(),
                CommandAction::RenameSession {
                    title: "Never saved".to_owned(),
                },
            ),
        )
        .await;
    unlock_the_file(holder).await;

    assert!(
        matches!(
            answer,
            CommandEnding::Refused {
                reason: CommandRefusalCode::RecordingBehind,
                ..
            }
        ),
        "R75: a rename is answered only once its title event is saved: {answer:?}"
    );
    assert_eq!(
        rig.writer.latest_title(&session.key).await.expect("title"),
        None
    );
    assert_eq!(rig.central.title_of(&session.key), None);
}
