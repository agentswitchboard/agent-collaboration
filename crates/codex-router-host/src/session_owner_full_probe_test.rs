//! An idle Full probe proves the log can take a lock. The next real write
//! still has to show whether the disk has room, without losing the answer.
use super::*;
use provider_session_machines::session_owner::{PromptRecordingHold, RevokeReason};
use router_clock::{ManualClock, RuntimeClock};
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, CommandEvent, CommandReceipt, PromptVerb, ReceiptAction,
    TurnEndOutcome,
};
use switchboard_session_payloads::{AssistantBody, BoundedText, ItemBody};

const FULL: RecordingHealth = RecordingHealth::Behind(RecordingBehindReason::Full);

#[tokio::test(flavor = "current_thread")]
async fn v25_idle_full_probe_readmits_one_prompt_then_holds_the_next_until_its_answer_is_saved() {
    within_steps(
        2_000_000,
        "Full on an idle command receipt then a prompt",
        exercise(),
    )
    .await;
}

pub(super) async fn full_receipt(log: &SessionLogWriter, key: &SessionLogKey, request: &str) {
    let receipt = log.new_command_event(
        request,
        SessionLogEventPayload::Command {
            command: CommandEvent::Received {
                receipt: CommandReceipt {
                    sender: fixed_turn(81).0.to_string().parse().unwrap(),
                    content_sha256: "0".repeat(64).parse().unwrap(),
                    action: ReceiptAction::Prompt {
                        prompt: AdmittedPrompt {
                            verb: PromptVerb::Start { auto: false },
                            model: None,
                            mode: None,
                            parts: vec![AdmittedPart::Text {
                                text: "x".repeat(64 * 1024),
                            }],
                            display_alias: None,
                            sender_sequence: None,
                            expires_at_ms: 10_000,
                        },
                    },
                },
            },
        },
    );
    assert_eq!(
        log.commit_events(key.clone(), None, vec![receipt]).await,
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Full
        ))
    );
    assert!(log.is_idle());
    assert_eq!(log.recording_health(key), FULL);
    assert!(log.receipt(key, request).await.unwrap().is_none());
}

// Keep the ordinary one-flush draft/finish pair, but force the page limit.
pub(in super::super) fn large_answer(input: &OwnerInput, text: &str) -> SessionLifecycleFact {
    use provider_session_machines::harness_lifecycle::SessionObservation;
    use session_event_model::{DraftItemBody, TypedItemFact};
    let mut answer = answer_item(input, 0);
    let SessionLifecycleFact::StreamFlush { observations, .. } = &mut answer else {
        panic!("expected a stream flush");
    };
    let SessionObservation::Item(TypedItemFact::Drafted { body, .. }) = &mut observations[0] else {
        panic!("expected a draft before the finish");
    };
    *body = DraftItemBody::Assistant(AssistantBody::Message {
        text: BoundedText::whole(text),
    });
    answer
}

pub(in super::super) async fn wait_for_pause(
    clock: &ManualClock,
    log: &SessionLogWriter,
    key: &SessionLogKey,
    retry_ms: Option<u64>,
) {
    let now = clock.monotonic_now();
    let probe = now.after(Duration::from_millis(50));
    let retry = retry_ms.map(|delay| now.after(Duration::from_millis(delay)));
    // A new failed force rearms the writer's own 50 ms probe. It is
    // independent of the retry and may be polled before that task wakes.
    within_steps(250_000, "writer probe and pending retry", async {
        loop {
            let waits = clock.active_waits();
            let count = |deadline| {
                waits
                    .iter()
                    .filter(|wait| wait.deadline == deadline && wait.first_polled_at.is_some())
                    .count()
            };
            if count(probe) > usize::from(retry == Some(probe))
                && retry.is_none_or(|deadline| count(deadline) > 0)
            {
                break;
            }
            let _head = log.head(key).await.unwrap();
            tokio::task::yield_now().await;
        }
    })
    .await;
}

async fn assert_full_refusal(setup: &mut ScriptedSession, owner: &SessionOwnerAddress) {
    let refused = setup.input(owner, fixed_turn(83)).await;
    let caller = start_delivery(owner, refused.clone(), prompt(&refused)).await;
    let InputAcceptance::Unsent {
        reason: Some(reason),
    } = caller.accepted.await.unwrap()
    else {
        panic!("new prompt was not refused while records were waiting");
    };
    let RevokeReason::RecordingBehind(wait) = reason else {
        panic!("{reason:?}");
    };
    assert_eq!(wait.hold, PromptRecordingHold::StorageFull);
    assert!(wait.since_ms.is_some());
    let terminal = caller.terminal.await.unwrap();
    assert!(
        matches!(terminal.reply, SessionOwnerReply::InputUnsent { input, reason: reported }
        if input == refused && reported == reason)
    );
    let detail = reason.display_detail();
    assert!(
        detail.contains("cannot save session records")
            && detail.contains("disk or session log is full")
            && detail.contains("Send the prompt again when saving has caught up"),
        "{detail}"
    );
    while let Ok(event) = setup.observations.try_recv() {
        assert!(
            !matches!(&event,
                ScriptObservation::PromptOffered(authorization) | ScriptObservation::PromptTaken(authorization)
                    if authorization.input_id == refused.input
            ),
            "refused prompt reached the harness: {event:?}"
        );
    }
}

async fn exercise() {
    let (mut setup, log, _) = load_with_session_log(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let _reader = attach_after_load(&setup).await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let session = switchboard_session_events::session_log_input(&board);
    log.ensure_session(&session).await.unwrap();
    let key = &session.session_key;
    let clock = setup.fixture.clock.clone();
    let request = fixed_turn(80).0.to_string();
    let _page_limit = held_by_test(());
    log.cap_file_pages_for_test(1).await.unwrap();
    full_receipt(&log, key, &request).await;
    wait_for_pause(&clock, &log, key, None).await;
    clock.advance(Duration::from_millis(49)).unwrap();
    assert_eq!(log.recording_health(key), FULL);
    clock.advance(Duration::from_millis(1)).unwrap();
    within_steps(250_000, "idle Full health cleared", async {
        while log.recording_health(key) != RecordingHealth::Current {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert_eq!(owner.save_status_for_test().unsaved, 0);
    assert_eq!(log.head(key).await.unwrap().unwrap().newest_event_number, 0);

    // The file is still capped. This session can start, but the answer
    // cannot be committed until the page cap is lifted.
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    let text = "a".repeat(64 * 1024);
    setup
        .script
        .run_events(incarnation)
        .unwrap()
        .send(large_answer(&input, &text))
        .await
        .unwrap();
    setup.script.finish_prompt(incarnation).unwrap();
    script::assert_prompt_end(&input, caller.terminal.await.unwrap());
    wait_for_pause(&clock, &log, key, Some(50)).await;
    assert_eq!(log.recording_health(key), FULL);
    clock.advance(Duration::from_millis(50)).unwrap();
    wait_for_pause(&clock, &log, key, Some(100)).await;
    // Cross another idle probe interval while the session's own retry
    // remains scheduled. The pending answer must keep the hold in force.
    clock.advance(Duration::from_millis(50)).unwrap();
    assert_eq!(log.recording_health(key), FULL);
    let saved = log.head(key).await.unwrap().unwrap().newest_event_number;
    assert!(saved <= 1, "the large answer fit despite the cap");
    let waiting = owner.save_status_for_test();
    assert_eq!(waiting.unsaved, 3 - usize::try_from(saved).unwrap());
    assert_eq!(waiting.lost, 0);
    assert_full_refusal(&mut setup, &owner).await;
    assert_eq!(owner.save_status_for_test(), waiting);

    log.cap_file_pages_for_test(u32::MAX).await.unwrap();
    clock.advance(Duration::from_millis(50)).unwrap();
    wait_for_settled_publications(&owner).await;
    assert_eq!(owner.save_status_for_test(), Default::default());
    assert_eq!(log.recording_health(key), RecordingHealth::Current);
    let cut = log.durable_cut(key, 0).await.unwrap().unwrap();
    let [start, answer, end] = cut.events.as_slice() else {
        panic!(
            "expected one complete turn, got {} records",
            cut.events.len()
        );
    };
    let turn = input.turn.0.to_string();
    assert!(
        matches!(&start.record.payload, SessionLogEventPayload::TurnStarted { turn_id }
        if turn_id.as_str() == turn)
    );
    assert!(
        matches!(&answer.record.payload, SessionLogEventPayload::ItemFinished { item }
        if item.turn.as_ref().is_some_and(|id| id.as_str() == turn)
            && matches!(&item.body, ItemBody::Assistant { body: AssistantBody::Message { text: saved }, .. }
                if saved.text() == text))
    );
    assert!(
        matches!(&end.record.payload, SessionLogEventPayload::TurnEnded { turn_id, outcome: TurnEndOutcome::Ended }
        if turn_id.as_str() == turn)
    );
    assert!(log.receipt(key, &request).await.unwrap().is_none());

    let (resumed, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    assert_eq!(
        setup.script.finish_prompt(incarnation).unwrap().input_id,
        resumed.input
    );
    script::assert_prompt_end(&resumed, caller.terminal.await.unwrap());
    setup.door.shutdown().await;
    let after = log.durable_cut(key, 0).await.unwrap().unwrap();
    assert_eq!(after.events.len(), 5);
    assert_eq!(&after.events[..3], cut.events.as_slice());
    let next = resumed.turn.0.to_string();
    assert!(matches!(&after.events[3].record.payload,
        SessionLogEventPayload::TurnStarted { turn_id } if turn_id.as_str() == next));
    assert!(matches!(&after.events[4].record.payload,
        SessionLogEventPayload::TurnEnded { turn_id, outcome: TurnEndOutcome::Ended }
        if turn_id.as_str() == next));
    assert_eq!(owner.save_status_for_test(), Default::default());
}
