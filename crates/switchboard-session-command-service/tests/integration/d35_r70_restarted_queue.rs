//! D35 with R70: a prompt queued in an earlier Router run keeps the authority it was admitted
//! under in its receipt. After the restart, resume and send-now check that authority against
//! the feed session ready now before anything reaches the agent: a sender who may still drive
//! is delivered, even after ticket expiry. Changed or withdrawn rights hold the queue, and
//! while Central cannot be asked the queue pauses and nothing is sent.

use switchboard_session_calls::{
    CommandAction, CommandEnding, QueueChange, RequestStanding, RequestStatusOutcome,
};
use switchboard_session_log::WaitingState;
use switchboard_session_payloads::CommandRefusalCode;
use switchboard_session_ports::{
    TicketAuthorityFloors, VerifiedReadPrincipal,
    test_support::{
        FIXTURE_TICKET_KID, bound_workspace_ticket_reader, drive_grant, fixture_feed_epoch,
        ticket_binding,
    },
};
use workspace_ids::{PersonId, RequestId, TicketAuthoritySyncId, WorkspaceId};

use crate::support::command_rig::{
    Rig, START_MS, TestSession, person, queue, turn, version, workspace,
};

/// The feed session the restarted Router syncs; tickets admitted before the restart were
/// admitted under [`fixture_feed_epoch`].
fn restarted_feed_epoch() -> TicketAuthoritySyncId {
    "019f0000-0000-7000-8000-00000000fe03"
        .parse()
        .expect("feed epoch")
}

/// A person who may drive `workspace_id`, under a ticket admitted in feed session `feed_epoch`
/// that expires at `expires_at_ms`.
fn ticketed_driver(
    person_id: PersonId,
    workspace_id: &WorkspaceId,
    feed_epoch: TicketAuthoritySyncId,
    expires_at_ms: u64,
) -> VerifiedReadPrincipal {
    bound_workspace_ticket_reader(
        person_id,
        TicketAuthorityFloors {
            organization_revision: 1,
            person_revision: 1,
        },
        ticket_binding(
            FIXTURE_TICKET_KID.parse().expect("kid"),
            expires_at_ms,
            feed_epoch,
        ),
        vec![drive_grant(workspace_id.clone(), 1, 1)],
    )
    .expect("driver")
}

async fn queue_from(
    rig: &Rig,
    sender: &VerifiedReadPrincipal,
    session: &TestSession,
    words: &str,
) -> RequestId {
    let id = rig.new_request_id();
    let answer = rig
        .ending(sender, rig.command(session, &id, queue(words)))
        .await;
    assert!(matches!(answer, CommandEnding::Queued { .. }), "{answer:?}");
    id
}

/// The Router restarts while a turn runs; the turn ends at the agent while it is down, so the
/// restarted run never hears of it, and a new feed session becomes ready.
async fn restart_after_turn(rig: Rig) -> Rig {
    let rig = rig.restart().await;
    rig.agent
        .end_turn()
        .expect("the turn ended while the Router was down");
    crate::support::authority_feed::sync(
        &rig.feed,
        crate::support::authority_feed::snapshot(restarted_feed_epoch()),
    );
    rig
}

async fn entry_version(rig: &Rig, session: &TestSession, target: &RequestId) -> u32 {
    let waiting = rig.waiting(session).await;
    let entry = waiting
        .iter()
        .find(|entry| entry.request_id == *target)
        .expect("still waiting");
    assert_eq!(entry.state, WaitingState::Paused, "a restart pauses it");
    entry.version
}

fn send_now(target: &RequestId, entry_version: u32) -> CommandAction {
    CommandAction::SendQueuedNow {
        target_request_id: target.clone(),
        expected_version: version(entry_version),
    }
}

async fn refusal_of(
    rig: &Rig,
    session: &TestSession,
    id: &RequestId,
) -> Option<CommandRefusalCode> {
    rig.writer
        .receipt(&session.key, id.as_str())
        .await
        .expect("receipt")
        .expect("on record")
        .refusal
}

#[tokio::test]
async fn after_a_restart_send_now_and_resume_deliver_prompts_whose_sender_may_still_drive() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("restarted-valid", Some(&shared)).await;
    let before = ticketed_driver(
        person(1),
        &shared,
        fixture_feed_epoch(),
        rig.now_ms() + 60_000,
    );
    rig.agent.begin_turn(turn("turn-running"));
    let first = queue_from(&rig, &before, &session, "first").await;
    let second = queue_from(&rig, &before, &session, "second").await;

    let rig = restart_after_turn(rig).await;
    rig.clock
        .advance(std::time::Duration::from_secs(3600))
        .expect("hour");
    let after = ticketed_driver(person(1), &shared, restarted_feed_epoch(), u64::MAX);
    let first_version = entry_version(&rig, &session, &first).await;
    let released = rig
        .ending(
            &after,
            rig.command(
                &session,
                &rig.new_request_id(),
                send_now(&first, first_version),
            ),
        )
        .await;
    let second_after_send_now = rig.agent.prompt_calls_for(&second);
    rig.end_turn(&session).await;
    let resumed = rig
        .ending(
            &after,
            rig.command(&session, &rig.new_request_id(), CommandAction::ResumeQueue),
        )
        .await;

    assert!(
        matches!(
            released,
            CommandEnding::QueueChanged {
                change: QueueChange::Released,
                ..
            }
        ),
        "{released:?}"
    );
    assert_eq!(
        rig.agent.prompt_calls_for(&first),
        1,
        "send now delivers it"
    );
    assert_eq!(second_after_send_now, 0, "send now releases only its entry");
    assert!(
        matches!(
            resumed,
            CommandEnding::QueueChanged {
                change: QueueChange::Resumed,
                ..
            }
        ),
        "{resumed:?}"
    );
    assert_eq!(rig.agent.prompt_calls_for(&second), 1, "resume delivers it");
    for id in [&first, &second] {
        assert!(matches!(
            rig.outcome(&after, &session, id).await,
            RequestStatusOutcome::OnRecord {
                standing: RequestStanding::Placed,
                ..
            }
        ));
    }
    assert!(rig.waiting(&session).await.is_empty());
    assert_eq!(rig.waiting(&session).await, rig.rebuilt(&session).await);
}

#[tokio::test]
async fn after_a_restart_another_person_resuming_cannot_renew_a_changed_sender() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("restarted-revoked", Some(&shared)).await;
    rig.agent.begin_turn(turn("turn-running"));
    let revoked = queue_from(
        &rig,
        &ticketed_driver(person(2), &shared, fixture_feed_epoch(), u64::MAX),
        &session,
        "from the revoked sender",
    )
    .await;
    let kept = queue_from(
        &rig,
        &ticketed_driver(person(1), &shared, fixture_feed_epoch(), u64::MAX),
        &session,
        "from the sender who stays",
    )
    .await;

    let rig = restart_after_turn(rig).await;
    rig.gate.advance_person_revision(&person(2), 2);
    let staying = ticketed_driver(person(1), &shared, restarted_feed_epoch(), u64::MAX);
    rig.ending(
        &staying,
        rig.command(&session, &rig.new_request_id(), CommandAction::ResumeQueue),
    )
    .await;

    assert_eq!(rig.agent.prompt_calls_for(&revoked), 0, "never delivered");
    assert_eq!(refusal_of(&rig, &session, &revoked).await, None);
    assert_eq!(rig.agent.prompt_calls_for(&kept), 0);
    let parked = rig.waiting(&session).await;
    assert_eq!(parked.len(), 2);
    assert!(
        parked
            .iter()
            .all(|entry| entry.state == WaitingState::Paused)
    );
    assert_eq!(rig.waiting(&session).await, rig.rebuilt(&session).await);
}

#[tokio::test]
async fn after_a_restart_send_now_delivers_a_prompt_whose_senders_ticket_expired() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("restarted-expired", Some(&shared)).await;
    let expires_at_ms = u64::try_from(START_MS).expect("after 1970") + 60_000;
    rig.agent.begin_turn(turn("turn-running"));
    let expiring = queue_from(
        &rig,
        &ticketed_driver(person(2), &shared, fixture_feed_epoch(), expires_at_ms),
        &session,
        "under a short ticket",
    )
    .await;

    let rig = restart_after_turn(rig).await;
    rig.clock
        .advance(std::time::Duration::from_secs(120))
        .expect("advance");
    let other = ticketed_driver(person(1), &shared, restarted_feed_epoch(), u64::MAX);
    let entry = entry_version(&rig, &session, &expiring).await;
    let released = rig
        .ending(
            &other,
            rig.command(&session, &rig.new_request_id(), send_now(&expiring, entry)),
        )
        .await;

    assert!(
        matches!(
            released,
            CommandEnding::QueueChanged {
                change: QueueChange::Released,
                ..
            }
        ),
        "{released:?}"
    );
    assert_eq!(rig.agent.prompt_calls_for(&expiring), 1);
    assert_eq!(refusal_of(&rig, &session, &expiring).await, None);
    assert!(rig.waiting(&session).await.is_empty());
}

#[tokio::test]
async fn after_a_restart_a_prompt_pauses_while_central_cannot_be_asked_and_runs_once_it_can() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig
        .add_session("restarted-unreachable", Some(&shared))
        .await;
    let before = ticketed_driver(person(1), &shared, fixture_feed_epoch(), u64::MAX);
    rig.agent.begin_turn(turn("turn-running"));
    let first = queue_from(&rig, &before, &session, "first").await;
    let second = queue_from(&rig, &before, &session, "second").await;

    let rig = restart_after_turn(rig).await;
    let after = ticketed_driver(person(1), &shared, restarted_feed_epoch(), u64::MAX);
    rig.ending(
        &after,
        rig.command(&session, &rig.new_request_id(), CommandAction::ResumeQueue),
    )
    .await;
    // The feed's link drops while the first prompt's turn runs; the hub reports its end.
    rig.gate.authority_lost();
    rig.end_turn(&session).await;
    let while_unreachable = rig.waiting(&session).await;
    let second_calls_while_unreachable = rig.agent.prompt_calls_for(&second);
    crate::support::authority_feed::sync(
        &rig.feed,
        crate::support::authority_feed::snapshot(restarted_feed_epoch()),
    );
    rig.ending(
        &after,
        rig.command(&session, &rig.new_request_id(), CommandAction::ResumeQueue),
    )
    .await;

    assert_eq!(rig.agent.prompt_calls_for(&first), 1);
    assert_eq!(second_calls_while_unreachable, 0, "nothing is sent");
    assert_eq!(
        while_unreachable
            .iter()
            .map(|entry| (entry.request_id.clone(), entry.state))
            .collect::<Vec<_>>(),
        vec![(second.clone(), WaitingState::Paused)],
        "the queue pauses rather than refusing"
    );
    assert_eq!(refusal_of(&rig, &session, &second).await, None);
    assert_eq!(
        rig.agent.prompt_calls_for(&second),
        1,
        "it runs once Central can be asked"
    );
    assert!(rig.waiting(&session).await.is_empty());
}
