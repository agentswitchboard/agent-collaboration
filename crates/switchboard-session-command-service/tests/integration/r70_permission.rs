//! R70: who may drive is checked at admission and again at effect. A queued prompt whose sender
//! may no longer drive is refused and never delivered, the next one runs; a queued prompt when
//! Central's authority cannot be asked pauses; a withdrawn sender's new command gets the one
//! generic refusal and nothing is written.

use switchboard_session_calls::{CommandResponse, RequestStanding, RequestStatusOutcome};
use switchboard_session_log::WaitingState;
use switchboard_session_payloads::CommandRefusalCode;

use crate::support::command_rig::{Rig, driver, person, queue, turn, workspace};

#[tokio::test]
async fn a_queued_prompt_whose_sender_was_withdrawn_is_refused_and_the_next_one_runs() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("withdrawn", Some(&shared)).await;
    let leaving = driver(person(2), &shared);
    let staying = driver(person(1), &shared);
    rig.agent.begin_turn(turn("turn-running"));
    let withdrawn_id = rig.new_request_id();
    let kept_id = rig.new_request_id();
    rig.ending(
        &leaving,
        rig.command(&session, &withdrawn_id, queue("from the leaver")),
    )
    .await;
    rig.ending(
        &staying,
        rig.command(&session, &kept_id, queue("from the stayer")),
    )
    .await;

    rig.gate
        .advance_workspace_auth_epoch(&person(2), &shared, 2);
    rig.end_turn(&session).await;

    assert_eq!(
        rig.agent.prompt_calls_for(&withdrawn_id),
        0,
        "never delivered"
    );
    assert_eq!(
        rig.agent.prompt_calls_for(&kept_id),
        1,
        "the next waiting prompt runs"
    );
    assert!(matches!(
        rig.outcome(&staying, &session, &kept_id).await,
        RequestStatusOutcome::OnRecord {
            standing: RequestStanding::Placed,
            ..
        }
    ));
    let refusal = rig
        .writer
        .receipt(&session.key, withdrawn_id.as_str())
        .await
        .expect("receipt")
        .expect("on record");
    assert_eq!(
        refusal.refusal,
        Some(CommandRefusalCode::PermissionWithdrawn)
    );
    assert!(rig.waiting(&session).await.is_empty());
    assert_eq!(rig.waiting(&session).await, rig.rebuilt(&session).await);
}

#[tokio::test]
async fn a_withdrawn_sender_gets_the_generic_refusal_for_anything_new_and_nothing_is_written() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("revoked", Some(&shared)).await;
    let leaving = driver(person(2), &shared);
    let id = rig.new_request_id();
    rig.gate
        .advance_workspace_auth_epoch(&person(2), &shared, 2);
    let rows = rig.event_rows().await;

    let command = rig
        .submit(&leaving, rig.command(&session, &id, queue("late")))
        .await;
    let status = rig.status(&leaving, &session, &id).await;

    assert_eq!(command, CommandResponse::Refused);
    assert_eq!(
        status,
        switchboard_session_calls::RequestStatusResponse::Refused
    );
    assert_eq!(
        rig.event_rows().await,
        rows,
        "nothing is written to the log"
    );
}

#[tokio::test]
async fn a_queued_prompt_pauses_when_the_authority_cannot_be_asked() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("unreachable", Some(&shared)).await;
    let sender = driver(person(1), &shared);
    rig.agent.begin_turn(turn("turn-running"));
    let id = rig.new_request_id();
    rig.ending(
        &sender,
        rig.command(&session, &id, queue("wait for central")),
    )
    .await;

    rig.gate.authority_lost();
    rig.end_turn(&session).await;

    assert_eq!(rig.agent.call_count(), 0, "nothing is sent");
    let waiting = rig.waiting(&session).await;
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        waiting.first().map(|entry| entry.state),
        Some(WaitingState::Paused)
    );
    assert_eq!(waiting, rig.rebuilt(&session).await);
    let receipt = rig
        .writer
        .receipt(&session.key, id.as_str())
        .await
        .expect("receipt")
        .expect("on record");
    assert_eq!(
        RequestStanding::from_receipt(receipt.state),
        RequestStanding::Paused
    );
}
