use super::*;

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
