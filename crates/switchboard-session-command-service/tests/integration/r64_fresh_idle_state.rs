//! R64: an explicit start acts only on the idle state it names, all of it (history, newest
//! event and last turn), compared with the session as it is when the start's turn comes under
//! its owner, and again after a restore, before anything is sent to the agent.

use switchboard_session_calls::{CommandEnding, CommandRequest, CommandResponse};
use switchboard_session_command_service::SessionCommandService;
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_payloads::CommandRefusalCode;
use switchboard_session_ports::{SessionCommandPort, VerifiedReadPrincipal};

use crate::support::command_rig::{Rig, TestSession, driver, person, start, turn, workspace};
use crate::support::made_up_agent::AgentCall;

fn refused_for(answer: &CommandEnding) -> Option<CommandRefusalCode> {
    match answer {
        CommandEnding::Refused { reason, .. } => Some(*reason),
        _ => None,
    }
}

fn starts(rig: &Rig) -> usize {
    rig.agent
        .calls()
        .iter()
        .filter(|call| matches!(call, AgentCall::Start { .. }))
        .count()
}

/// The log records that the session's agent started `name` (as the hub saves it).
async fn record_turn_started(rig: &Rig, session: &TestSession, name: &str) {
    rig.writer
        .commit_events(
            session.key.clone(),
            None,
            vec![rig.writer.new_event(SessionLogEventPayload::TurnStarted {
                turn_id: turn(name),
            })],
        )
        .await
        .expect("turn start saved");
}

fn submit_apart(
    service: &SessionCommandService,
    principal: VerifiedReadPrincipal,
    request: CommandRequest,
) -> tokio::task::JoinHandle<CommandResponse> {
    let service = service.clone();
    tokio::spawn(async move { service.submit_command(&principal, request).await })
}

/// Returns once the command spawned just before was admitted and waits for the session's
/// owner: admission's last await is its head read through the log's one connection, handed
/// over first come first served, so a read of our own queued behind it returns after it.
async fn admitted_and_waiting(rig: &Rig, session: &TestSession) {
    tokio::task::yield_now().await;
    rig.writer
        .head(&session.key)
        .await
        .expect("head")
        .expect("session");
}

#[tokio::test]
async fn an_explicit_start_naming_another_last_turn_is_refused_as_changed() {
    // Arrange: the session's history started one turn, which the start does not name.
    let rig = Rig::open().await;
    let session = rig.add_session("last-turn", Some(&workspace(1))).await;
    let sender = driver(person(1), &workspace(1));
    record_turn_started(&rig, &session, "turn-recorded").await;
    let seen = rig.idle_state(&session).await;
    let mut other_turn = seen.clone();
    other_turn.last_turn_id = Some("turn-never-seen".parse().expect("turn id"));
    let mut no_turn = seen.clone();
    no_turn.last_turn_id = None;

    // Act
    let named_other = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), start("a", other_turn)),
        )
        .await;
    let named_none = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), start("b", no_turn)),
        )
        .await;
    let fresh = rig.idle_state(&session).await;
    let named_right = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), start("c", fresh)),
        )
        .await;

    // Assert: same history and newest event, another last turn: changed, nothing sent.
    assert_eq!(
        seen.last_turn_id.as_ref().map(|t| t.as_str()),
        Some("turn-recorded")
    );
    assert_eq!(
        refused_for(&named_other),
        Some(CommandRefusalCode::SessionStateChanged)
    );
    assert_eq!(
        refused_for(&named_none),
        Some(CommandRefusalCode::SessionStateChanged)
    );
    assert!(
        matches!(named_right, CommandEnding::Started { .. }),
        "the whole idle state as it is starts: {named_right:?}"
    );
    assert_eq!(
        starts(&rig),
        1,
        "only the start naming it all reached the agent"
    );
}

#[tokio::test]
async fn an_explicit_start_that_waited_while_the_session_changed_is_refused_as_changed() {
    // Arrange: an earlier command holds the session's owner at its live-state read; the start
    // names the idle state as it was and is admitted while that command is in flight.
    let rig = Rig::open().await;
    let session = rig.add_session("waited", Some(&workspace(1))).await;
    let shared = workspace(1);
    let seen = rig.idle_state(&session).await;
    let hold = rig.agent.hold_next_live_state();
    let earlier = submit_apart(
        &rig.service,
        driver(person(1), &shared),
        rig.command(
            &session,
            &rig.new_request_id(),
            switchboard_session_calls::CommandAction::ForkSession { cut_item_id: None },
        ),
    );
    hold.arrived().await;
    let waiting = submit_apart(
        &rig.service,
        driver(person(2), &shared),
        rig.command(&session, &rig.new_request_id(), start("stale", seen)),
    );
    admitted_and_waiting(&rig, &session).await;

    // Act: the earlier command saves its answer, moving the session past the named state.
    hold.release();
    let earlier = earlier.await.expect("the earlier command ended");
    let answer = match waiting.await.expect("the start ended") {
        CommandResponse::Answered { ending, .. } => ending,
        other => panic!("the start was admitted, got {other:?}"),
    };

    // Assert
    assert!(
        matches!(
            earlier,
            CommandResponse::Answered {
                ending: CommandEnding::Refused {
                    reason: CommandRefusalCode::ForkUnsupported,
                    event_number: Some(_),
                    ..
                },
                ..
            }
        ),
        "the earlier command saved its answer first: {earlier:?}"
    );
    assert_eq!(
        refused_for(&answer),
        Some(CommandRefusalCode::SessionStateChanged),
        "{answer:?}"
    );
    assert_eq!(starts(&rig), 0, "nothing was started");
}

#[tokio::test]
async fn an_explicit_start_on_a_session_found_running_after_its_restore_sends_nothing() {
    // Arrange: the session is not loaded, and once restored it is running a turn.
    let rig = Rig::open().await;
    let session = rig.add_session("restored-busy", Some(&workspace(1))).await;
    let sender = driver(person(1), &workspace(1));
    let seen = rig.idle_state(&session).await;
    rig.agent.set_loaded(false);
    rig.agent.restore_begins_turn(turn("turn-under-way"));

    // Act
    let answer = rig
        .ending(
            &sender,
            rig.command(
                &session,
                &rig.new_request_id(),
                start("after restore", seen),
            ),
        )
        .await;

    // Assert: checked again after the restore, refused before anything is sent.
    assert_eq!(
        refused_for(&answer),
        Some(CommandRefusalCode::TurnRunning),
        "{answer:?}"
    );
    assert_eq!(
        rig.agent.calls(),
        vec![AgentCall::Restore],
        "no start reached the agent"
    );
}
