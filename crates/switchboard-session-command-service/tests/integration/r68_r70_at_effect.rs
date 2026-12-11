//! R70 and D43 at effect, R68 and D46 at the stop's own save. A command admitted while its
//! sender may drive, then held behind an earlier command on the same session's owner while that
//! permission is withdrawn, is refused `PermissionWithdrawn` when its turn comes: nothing
//! reaches the agent and no title, fork, stop or queue changes. A stop whose own claim save is
//! the first to find the disk unwritable is sent once, unrecorded, and never sent again.

use switchboard_session_calls::{CommandAction, CommandEnding, CommandRequest, CommandResponse};
use switchboard_session_command_service::{ForkOutcome, SessionCommandService};
use switchboard_session_events::RecordingHealth;
use switchboard_session_payloads::CommandRefusalCode;
use switchboard_session_ports::{SessionCommandPort, VerifiedReadPrincipal};
use workspace_ids::RequestId;

use crate::support::command_rig::{
    Rig, TestSession, driver, interrupt, person, queue, turn, version, workspace,
};
use crate::support::file_lock::{lock_the_file, unlock_the_file};
use crate::support::made_up_agent::AgentCall;

/// Submits `request` from a task of its own, as a second caller would.
fn submit_apart(
    service: &SessionCommandService,
    principal: VerifiedReadPrincipal,
    request: CommandRequest,
) -> tokio::task::JoinHandle<CommandResponse> {
    let service = service.clone();
    tokio::spawn(async move { service.submit_command(&principal, request).await })
}

/// The earlier command every case waits behind: a fork the agent cannot make, held in flight
/// at its live-state read, under the session's owner.
fn blocking_fork() -> CommandAction {
    CommandAction::ForkSession { cut_item_id: None }
}

/// Returns once the command spawned just before has been admitted and is waiting for the
/// session's owner. Admission's last await is its read of the session's head through the
/// log's one connection, whose lock is handed over first come first served; everything after
/// that read up to the owner's lock runs without awaiting. A read of our own queued behind it
/// therefore returns only after that command reached the owner's lock.
async fn admitted_and_waiting(rig: &Rig, session: &TestSession) {
    tokio::task::yield_now().await;
    rig.writer
        .head(&session.key)
        .await
        .expect("head")
        .expect("session");
}

/// `action` from person 2, admitted while person 2 may drive, held behind an earlier fork on
/// the same session's owner while person 2's permission is withdrawn, then let through.
async fn withdrawn_while_waiting(
    rig: &Rig,
    session: &TestSession,
    action: CommandAction,
) -> CommandEnding {
    let shared = workspace(1);
    let hold = rig.agent.hold_next_live_state();
    let blocker = submit_apart(
        &rig.service,
        driver(person(1), &shared),
        rig.command(session, &rig.new_request_id(), blocking_fork()),
    );
    hold.arrived().await;
    let waiting = submit_apart(
        &rig.service,
        driver(person(2), &shared),
        rig.command(session, &rig.new_request_id(), action),
    );
    admitted_and_waiting(rig, session).await;

    rig.gate
        .advance_workspace_auth_epoch(&person(2), &shared, 2);
    hold.release();

    let blocked = blocker.await.expect("the earlier fork ended");
    assert!(
        matches!(
            blocked,
            CommandResponse::Answered {
                ending: CommandEnding::Refused {
                    reason: CommandRefusalCode::ForkUnsupported,
                    ..
                },
                ..
            }
        ),
        "the earlier command ran first: {blocked:?}"
    );
    match waiting.await.expect("the waiting command ended") {
        CommandResponse::Answered { ending, .. } => ending,
        other => panic!("the waiting command was admitted, got {other:?}"),
    }
}

fn is_withdrawn(ending: &CommandEnding) -> bool {
    matches!(
        ending,
        CommandEnding::Refused {
            reason: CommandRefusalCode::PermissionWithdrawn,
            ..
        }
    )
}

/// The only agent call is the earlier fork's.
fn only_the_blocking_fork_reached_the_agent(rig: &Rig) {
    assert_eq!(rig.agent.calls(), vec![AgentCall::Fork { cut: None }]);
}

async fn queued_entry(rig: &Rig, session: &TestSession) -> RequestId {
    let id = rig.new_request_id();
    let answer = rig
        .ending(
            &driver(person(1), &workspace(1)),
            rig.command(session, &id, queue("waits its turn")),
        )
        .await;
    assert!(matches!(answer, CommandEnding::Queued { .. }), "{answer:?}");
    id
}

#[tokio::test]
async fn a_rename_whose_sender_was_withdrawn_while_it_waited_saves_no_title() {
    let rig = Rig::open().await;
    let session = rig.add_session("rename-waits", Some(&workspace(1))).await;

    let answer = withdrawn_while_waiting(
        &rig,
        &session,
        CommandAction::RenameSession {
            title: "Never renamed".to_owned(),
        },
    )
    .await;

    assert!(is_withdrawn(&answer), "{answer:?}");
    assert_eq!(
        rig.writer.latest_title(&session.key).await.expect("title"),
        None
    );
    assert_eq!(rig.central.title_of(&session.key), None);
    only_the_blocking_fork_reached_the_agent(&rig);
}

#[tokio::test]
async fn a_fork_whose_sender_was_withdrawn_while_it_waited_never_reaches_the_agent() {
    let rig = Rig::open().await;
    let session = rig.add_session("fork-waits", Some(&workspace(1))).await;
    rig.agent.script_fork(ForkOutcome::Unsupported);
    rig.agent.script_fork(ForkOutcome::Forked {
        child_session_id: "never-forked".parse().expect("child"),
    });

    let answer = withdrawn_while_waiting(
        &rig,
        &session,
        CommandAction::ForkSession { cut_item_id: None },
    )
    .await;

    assert!(is_withdrawn(&answer), "{answer:?}");
    assert_eq!(rig.agent.forks(), 1, "only the earlier fork was asked");
    assert!(rig.central.registrations().is_empty(), "nothing registered");
    only_the_blocking_fork_reached_the_agent(&rig);
}

#[tokio::test]
async fn an_interrupt_whose_sender_was_withdrawn_while_it_waited_sends_no_stop() {
    let rig = Rig::open().await;
    let session = rig.add_session("stop-waits", Some(&workspace(1))).await;
    let running = turn("turn-left-running");
    rig.agent.begin_turn(running.clone());

    let answer = withdrawn_while_waiting(&rig, &session, interrupt(&running)).await;

    assert!(is_withdrawn(&answer), "{answer:?}");
    assert_eq!(rig.agent.interrupts(), 0, "no stop was sent");
    assert_eq!(rig.agent.running(), Some(running));
    only_the_blocking_fork_reached_the_agent(&rig);
}

#[tokio::test]
async fn queue_changes_whose_sender_was_withdrawn_while_they_waited_change_nothing() {
    for (case, change) in [
        ("delete", "delete-waits"),
        ("pull", "pull-waits"),
        ("send", "send-waits"),
        ("resume", "resume-waits"),
    ] {
        let rig = Rig::open().await;
        let session = rig.add_session(change, Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("turn-running"));
        let target = queued_entry(&rig, &session).await;
        let before = rig.waiting(&session).await;
        let target_request_id = target.clone();
        let expected_version = version(1);
        let action = match case {
            "delete" => CommandAction::DeleteQueued {
                target_request_id,
                expected_version,
            },
            "pull" => CommandAction::PullBackQueued {
                target_request_id,
                expected_version,
            },
            "send" => CommandAction::SendQueuedNow {
                target_request_id,
                expected_version,
            },
            _ => CommandAction::ResumeQueue,
        };

        let answer = withdrawn_while_waiting(&rig, &session, action).await;

        assert!(is_withdrawn(&answer), "{case}: {answer:?}");
        assert_eq!(
            rig.waiting(&session).await,
            before,
            "{case}: the waiting list is unchanged"
        );
        assert_eq!(rig.waiting(&session).await, rig.rebuilt(&session).await);
        only_the_blocking_fork_reached_the_agent(&rig);
    }
}

#[tokio::test]
async fn a_stop_whose_own_claim_save_finds_the_disk_unwritable_is_sent_once_and_never_again() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("claim-busy", Some(&workspace(1))).await;
    let running = turn("turn-claim-busy");
    rig.agent.begin_turn(running.clone());
    assert_eq!(
        rig.writer.recording_health(&session.key),
        RecordingHealth::Current,
        "no earlier save failed: the stop's own claim is the first to meet the locked file"
    );
    let stop_id = rig.new_request_id();
    let stop_request = rig.command(&session, &stop_id, interrupt(&running));
    let holder = lock_the_file(&rig.path).await;

    let stopped = rig.ending(&sender, stop_request.clone()).await;
    let status = rig.outcome(&sender, &session, &stop_id).await;
    let repeated = rig.ending(&sender, stop_request).await;
    let reused = rig
        .ending(
            &sender,
            rig.command(&session, &stop_id, interrupt(&turn("turn-other"))),
        )
        .await;
    unlock_the_file(holder).await;

    assert_eq!(
        stopped,
        CommandEnding::StopRequestedRecordingUnavailable {
            turn_id: running.clone()
        }
    );
    assert_eq!(
        status,
        switchboard_session_calls::RequestStatusOutcome::StopMayHaveBeenSent
    );
    assert_eq!(
        repeated, stopped,
        "the repeat gets the same answer and is never sent again"
    );
    assert!(
        matches!(
            reused,
            CommandEnding::Refused {
                reason: CommandRefusalCode::RequestIdConflict,
                event_number: None,
                ..
            }
        ),
        "another request under the stop's id is a conflict: {reused:?}"
    );
    assert_eq!(
        rig.agent.calls(),
        vec![AgentCall::Interrupt {
            turn_id: running.clone(),
            running_at_call: Some(running),
        }],
        "the stop was sent exactly once and nothing else reached the agent"
    );
    assert!(
        rig.writer
            .receipt(&session.key, stop_id.as_str())
            .await
            .expect("receipt")
            .is_none(),
        "nothing records the stop as accepted"
    );
}
