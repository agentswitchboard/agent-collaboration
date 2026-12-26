//! R70 and D43 at effect, R68 and D46 at the stop's own save. A command admitted while its
//! sender may drive, then held behind an earlier command on the same session's owner while that
//! permission is withdrawn, is refused `PermissionWithdrawn` when its turn comes: nothing
//! reaches the agent and no title, fork, stop or queue changes. A fork, a prompt (sent at once
//! or from the queue) or a stop withdrawn once its claim is saved, a staged prompt withdrawn once
//! its body is read, and a stop withdrawn once its own save failed are stopped by the check made
//! after that await. A stop whose own claim save is the first to find the disk unwritable is
//! sent once, unrecorded, and never sent again.

use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, CommandAction, CommandEnding, CommandRequest,
    CommandResponse, FinalizeStageRequest, PromptSettings, ReadContractVersion, StageResponse,
    StagedVerb,
};
use switchboard_session_command_service::{
    CommandStep, CommandStepProbe, ForkOutcome, SessionCommandService, sha256_hex,
};
use switchboard_session_events::RecordingHealth;
use switchboard_session_log::{CommandEndOutcome, CommandEvent, SessionLogEventPayload};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode};
use switchboard_session_ports::{SessionCommandPort, VerifiedReadPrincipal};
use switchboard_session_read_service::RevocationGate;
use workspace_ids::{PersonId, RequestId, WorkspaceId};

use crate::support::command_rig::{
    Rig, TestSession, auto, driver, interrupt, person, queue, turn, version, workspace,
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

/// Withdraws a sender's drive the moment the command owner reaches `step`, once armed: the
/// checks before that step have passed, so only the check made after it can stop the command.
struct WithdrawAt {
    step: CommandStep,
    armed: OnceLock<(Arc<RevocationGate>, PersonId, WorkspaceId)>,
    withdrawn: AtomicBool,
}

impl WithdrawAt {
    fn new(step: CommandStep) -> Arc<Self> {
        Arc::new(Self {
            step,
            armed: OnceLock::new(),
            withdrawn: AtomicBool::new(false),
        })
    }

    fn arm(&self, gate: &Arc<RevocationGate>, person_id: PersonId, workspace_id: WorkspaceId) {
        let _ = self.armed.set((Arc::clone(gate), person_id, workspace_id));
    }

    fn withdrew(&self) -> bool {
        self.withdrawn.load(Ordering::SeqCst)
    }
}

impl CommandStepProbe for WithdrawAt {
    fn reached(&self, step: CommandStep) {
        if step == self.step
            && let Some((gate, person_id, workspace_id)) = self.armed.get()
            && !self.withdrawn.swap(true, Ordering::SeqCst)
        {
            gate.advance_workspace_auth_epoch(person_id, workspace_id, 2);
        }
    }
}

/// The command events the log saved under `request_id`, in order.
async fn saved_commands(
    rig: &Rig,
    session: &TestSession,
    request_id: &RequestId,
) -> Vec<CommandEvent> {
    rig.writer
        .request_events(&session.key, request_id.as_str())
        .await
        .expect("request events")
        .into_iter()
        .filter_map(|event| match event.record.payload {
            SessionLogEventPayload::Command { command } => Some(command),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_fork_whose_sender_is_withdrawn_once_its_claim_is_saved_never_reaches_the_agent() {
    // Arrange: drive is withdrawn right after the fork's claim save, past admission and the
    // check before the claim.
    let probe = WithdrawAt::new(CommandStep::ClaimFlushed);
    let rig = Rig::open_with_steps(Arc::clone(&probe) as Arc<dyn CommandStepProbe>).await;
    let shared = workspace(1);
    let session = rig.add_session("fork-after-claim", Some(&shared)).await;
    rig.agent.script_fork(ForkOutcome::Forked {
        child_session_id: "never-forked".parse().expect("child"),
    });
    probe.arm(&rig.gate, person(2), shared.clone());
    let request_id = rig.new_request_id();

    // Act
    let answer = rig
        .ending(
            &driver(person(2), &shared),
            rig.command(
                &session,
                &request_id,
                CommandAction::ForkSession { cut_item_id: None },
            ),
        )
        .await;

    // Assert: withdrawn at the claim, refused by the check before the agent call alone.
    assert!(
        probe.withdrew(),
        "the claim was saved and drive withdrawn after it"
    );
    assert!(is_withdrawn(&answer), "{answer:?}");
    assert_eq!(rig.agent.forks(), 0, "the agent was never asked to fork");
    assert!(rig.central.registrations().is_empty(), "nothing registered");
    let commands = saved_commands(&rig, &session, &request_id).await;
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, CommandEvent::Claimed { .. })),
        "the claim was saved first: {commands:?}"
    );
    assert!(
        matches!(
            commands.last(),
            Some(CommandEvent::Ended {
                outcome: CommandEndOutcome::FailedBeforeEffect {
                    reason: CommandRefusalCode::PermissionWithdrawn
                }
            })
        ),
        "the claimed fork ends failed before effect: {commands:?}"
    );
}

#[tokio::test]
async fn a_staged_prompt_whose_sender_is_withdrawn_while_its_body_is_read_is_never_claimed_or_sent()
{
    // Arrange: drive is withdrawn once the staged body was read whole, past admission and the
    // check before the read.
    let probe = WithdrawAt::new(CommandStep::PromptBodyRead);
    let rig = Rig::open_with_steps(Arc::clone(&probe) as Arc<dyn CommandStepProbe>).await;
    let shared = workspace(1);
    let session = rig.add_session("prompt-after-read", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    let body = "a staged body the agent must never be handed";
    let request_id = rig.new_request_id();
    let begun = rig
        .service
        .begin_stage(
            &sender,
            BeginStageRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::FIRST,
                request_id: request_id.clone(),
                display_alias: None,
                sender_sequence: None,
                expires_at_ms: rig.now_ms() + 3_600_000,
                verb: StagedVerb::Auto,
                settings: PromptSettings::unchanged(),
                encoded_len: NonZeroU64::new(u64::try_from(body.len()).expect("len"))
                    .expect("positive"),
                sha256_hex: sha256_hex(body.as_bytes()),
                media_type: "text/plain".into(),
                name: "paste.txt".into(),
                is_text: true,
            },
        )
        .await;
    let StageResponse::Staging { stage_id, .. } = begun else {
        panic!("begin answers staging, got {begun:?}");
    };
    let appended = rig
        .service
        .append_stage_piece(
            &sender,
            AppendStagePieceRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::FIRST,
                stage_id: stage_id.clone(),
                offset: 0,
                piece: body.to_owned(),
            },
        )
        .await;
    assert!(
        matches!(appended, StageResponse::Staging { .. }),
        "{appended:?}"
    );
    probe.arm(&rig.gate, person(2), shared.clone());

    // Act
    let finalized = rig
        .service
        .finalize_stage(
            &sender,
            FinalizeStageRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::FIRST,
                stage_id,
            },
        )
        .await;

    // Assert: refused by the check after the read alone; nothing claimed, nothing sent.
    let CommandResponse::Answered { ending, .. } = finalized else {
        panic!("finalize answered {finalized:?}");
    };
    assert!(
        probe.withdrew(),
        "the body was read and drive withdrawn after it"
    );
    assert!(is_withdrawn(&ending), "{ending:?}");
    let commands = saved_commands(&rig, &session, &request_id).await;
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, CommandEvent::Claimed { .. })),
        "no claim was saved: {commands:?}"
    );
    assert_eq!(
        rig.agent.prompt_calls_for(&request_id),
        0,
        "the agent was never handed it"
    );
    assert!(rig.agent.calls().is_empty(), "nothing reached the agent");
}

/// The claim is saved and the command ends failed before effect, `PermissionWithdrawn`.
fn claimed_then_failed_withdrawn(commands: &[CommandEvent]) -> bool {
    commands
        .iter()
        .any(|command| matches!(command, CommandEvent::Claimed { .. }))
        && matches!(
            commands.last(),
            Some(CommandEvent::Ended {
                outcome: CommandEndOutcome::FailedBeforeEffect {
                    reason: CommandRefusalCode::PermissionWithdrawn
                }
            })
        )
}

/// A rig whose owner withdraws person 2's drive at `step`, and a session it may drive.
async fn rig_withdrawing_at(step: CommandStep, name: &str) -> (Rig, Arc<WithdrawAt>, TestSession) {
    let probe = WithdrawAt::new(step);
    let rig = Rig::open_with_steps(Arc::clone(&probe) as Arc<dyn CommandStepProbe>).await;
    let session = rig.add_session(name, Some(&workspace(1))).await;
    (rig, probe, session)
}

#[tokio::test]
async fn a_prompt_whose_sender_is_withdrawn_once_its_claim_is_saved_is_never_sent() {
    // Arrange: drive is withdrawn right after the prompt's claim save.
    let (rig, probe, session) =
        rig_withdrawing_at(CommandStep::ClaimFlushed, "prompt-after-claim").await;
    probe.arm(&rig.gate, person(2), workspace(1));
    let request_id = rig.new_request_id();

    // Act
    let answer = rig
        .ending(
            &driver(person(2), &workspace(1)),
            rig.command(&session, &request_id, auto("never sent")),
        )
        .await;

    // Assert: refused by the check before the agent call alone; claimed, then failed.
    assert!(
        probe.withdrew(),
        "the claim was saved and drive withdrawn after it"
    );
    assert!(is_withdrawn(&answer), "{answer:?}");
    assert!(rig.agent.calls().is_empty(), "nothing reached the agent");
    let commands = saved_commands(&rig, &session, &request_id).await;
    assert!(claimed_then_failed_withdrawn(&commands), "{commands:?}");
}

#[tokio::test]
async fn a_queued_prompt_whose_sender_is_withdrawn_once_its_claim_is_saved_is_handed_back_paused() {
    // Arrange: person 2's prompt waits behind a running turn.
    let (rig, probe, session) =
        rig_withdrawing_at(CommandStep::ClaimFlushed, "queued-after-claim").await;
    rig.agent.begin_turn(turn("turn-running"));
    let request_id = rig.new_request_id();
    let queued = rig
        .ending(
            &driver(person(2), &workspace(1)),
            rig.command(&session, &request_id, queue("waits, then never sent")),
        )
        .await;
    assert!(matches!(queued, CommandEnding::Queued { .. }), "{queued:?}");
    probe.arm(&rig.gate, person(2), workspace(1));

    // Act: the turn ends and the owner runs the waiting prompt.
    rig.end_turn(&session).await;

    // Assert: claimed, then handed back and paused without reaching the agent.
    assert!(
        probe.withdrew(),
        "the claim was saved and drive withdrawn after it"
    );
    assert_eq!(rig.agent.prompt_calls_for(&request_id), 0, "never sent");
    let receipt = rig
        .writer
        .receipt(&session.key, request_id.as_str())
        .await
        .expect("receipt")
        .expect("on record");
    assert_eq!(receipt.state, CommandReceiptState::Paused);
    assert!(
        matches!(rig.waiting(&session).await.as_slice(), [entry] if entry.request_id == request_id)
    );
    let commands = saved_commands(&rig, &session, &request_id).await;
    assert!(
        matches!(
            commands.as_slice(),
            [
                ..,
                CommandEvent::Claimed { .. },
                CommandEvent::HandedBack { .. },
                CommandEvent::QueuePaused { .. }
            ]
        ),
        "{commands:?}"
    );
}

#[tokio::test]
async fn a_stop_whose_sender_is_withdrawn_once_its_claim_is_saved_is_never_sent_or_fenced() {
    // Arrange: a turn runs; drive is withdrawn right after the stop's claim save.
    let (rig, probe, session) =
        rig_withdrawing_at(CommandStep::ClaimFlushed, "stop-after-claim").await;
    let running = turn("turn-left-running");
    rig.agent.begin_turn(running.clone());
    probe.arm(&rig.gate, person(2), workspace(1));
    let request_id = rig.new_request_id();

    // Act: the withdrawn stop, then the turn ends and person 1 starts the next.
    let answer = rig
        .ending(
            &driver(person(2), &workspace(1)),
            rig.command(&session, &request_id, interrupt(&running)),
        )
        .await;
    let commands = saved_commands(&rig, &session, &request_id).await;
    let interrupts = rig.agent.interrupts();
    rig.end_turn(&session).await;
    let next = rig
        .ending(
            &driver(person(1), &workspace(1)),
            rig.command(&session, &rig.new_request_id(), auto("next turn")),
        )
        .await;

    // Assert: no stop sent, no fence left behind; claimed, then failed.
    assert!(
        probe.withdrew(),
        "the claim was saved and drive withdrawn after it"
    );
    assert!(is_withdrawn(&answer), "{answer:?}");
    assert_eq!(interrupts, 0, "no stop was sent");
    assert!(claimed_then_failed_withdrawn(&commands), "{commands:?}");
    assert!(
        matches!(next, CommandEnding::Started { .. }),
        "no stop fence holds the next turn: {next:?}"
    );
}

#[tokio::test]
async fn a_stop_whose_own_save_fails_after_its_sender_is_withdrawn_is_never_sent_once() {
    // Arrange: a healthy writer; the stop's own claim save meets a locked file, and drive is
    // withdrawn once that save has failed, before D46's send-once.
    let (rig, probe, session) =
        rig_withdrawing_at(CommandStep::StopClaimSaveFailed, "stop-save-failed").await;
    let running = turn("turn-busy-file");
    rig.agent.begin_turn(running.clone());
    assert_eq!(
        rig.writer.recording_health(&session.key),
        RecordingHealth::Current
    );
    probe.arm(&rig.gate, person(2), workspace(1));
    let stop_id = rig.new_request_id();
    let holder = lock_the_file(&rig.path).await;

    // Act
    let answer = rig
        .ending(
            &driver(person(2), &workspace(1)),
            rig.command(&session, &stop_id, interrupt(&running)),
        )
        .await;
    let interrupts = rig.agent.interrupts();
    unlock_the_file(holder).await;
    // The idle writer finds the file free again on its own clock; recording is current.
    while rig.writer.recording_health(&session.key) != RecordingHealth::Current {
        rig.clock
            .advance(std::time::Duration::from_millis(250))
            .expect("advance");
        tokio::task::yield_now().await;
    }
    // Person 1 reuses the stop's id once the turn ended: no stop holds it, no fence blocks it.
    rig.end_turn(&session).await;
    let reused = rig
        .ending(
            &driver(person(1), &workspace(1)),
            rig.command(&session, &stop_id, auto("after the refused stop")),
        )
        .await;

    // Assert
    assert!(
        probe.withdrew(),
        "the save failed and drive was withdrawn after it"
    );
    assert!(
        matches!(
            answer,
            CommandEnding::Refused {
                reason: CommandRefusalCode::PermissionWithdrawn,
                event_number: None,
                ..
            }
        ),
        "refused unrecorded: {answer:?}"
    );
    assert_eq!(interrupts, 0, "no stop was sent");
    assert!(
        matches!(reused, CommandEnding::Started { .. }),
        "no unrecorded stop holds the id and no fence holds the next turn: {reused:?}"
    );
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
