//! An ordinary SQLite writer and a burst of revisions of one assistant message.
use super::*;
use provider_session_machines::harness_lifecycle::{SessionObservation, StreamTurn};
use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SourceItemKey, TypedItemFact,
};
use switchboard_session_log::TurnEndOutcome;
use switchboard_session_payloads::{AssistantBody, BoundedText, ItemBody};

#[derive(Debug, Default)]
struct BurstLoss {
    owner: bool,
    text: bool,
    turn_end: bool,
    prompt: bool,
    next_prompt: bool,
}

#[tokio::test]
async fn final_text_bursts_keep_the_owner_text_result_and_next_prompt() {
    let mut losses = 0;
    let immediate = [8, 16, 24, 28, 32, 40, 48, 64, 128, 256]
        .into_iter()
        .map(|n| (n, 0));
    let spread = [32, 64, 128]
        .into_iter()
        .flat_map(|n| [5, 10, 20].map(|ms| (n, ms)));
    for (pieces, span_ms) in immediate.chain(spread) {
        let loss = within_steps(
            2_000_000,
            &format!("burst of {pieces} pieces over {span_ms} ms"),
            run_burst(pieces, span_ms),
        )
        .await;
        let failed = loss.owner || loss.text || loss.turn_end || loss.prompt || loss.next_prompt;
        losses += usize::from(failed);
        eprintln!(
            "N={pieces} span_ms={span_ms} losses={} {loss:?}",
            usize::from(failed)
        );
    }
    assert_eq!(losses, 0, "burst sizes with losses");
}

async fn run_burst(pieces: usize, span_ms: u64) -> BurstLoss {
    let (mut setup, log, _) = load_with_session_log(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let events = setup.script.run_events(incarnation).unwrap();
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let mut live = attach_after_load(&setup).await;
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
    let text = send_text_revisions(&setup, &input, &events, pieces, span_ms).await;
    assert_eq!(
        setup.script.finish_prompt(incarnation).unwrap().input_id,
        input.input
    );
    let result = caller.terminal.await;
    let prompt_ok = matches!(result, Ok(OwnedSettlement { saved: true,
        reply: SessionOwnerReply::PromptCompleted { input: ref exact, ref completion }, .. })
        if exact == &input && completion.stop_reason == StopReason::EndTurn);
    let same_owner = || {
        owner.snapshots().has_changed().is_ok()
            && setup.door.existing(&setup.target).is_some_and(|current| {
                current.snapshots().borrow().owner.incarnation == incarnation
            })
    };
    let mut next_ok = false;
    if same_owner() {
        // Wait only after the terminal has been sent. A refused publication
        // can leave a gap on the old queue, which is counted from the log.
        let mut snapshots = owner.snapshots();
        within_steps(250_000, "burst publication or observed gap", async {
            loop {
                tokio::select! {
                    _ = snapshots.wait_for(|s| matches!(s.publication, PublicationStatus::Degraded { .. })) => break,
                    event = live.next_event() => if matches!(event, SessionEvent::TurnEnded { .. }) {break},
                }
            }
        }).await;
    }
    if same_owner() {
        let (next, next_caller) = setup.start_watcher_turn(&owner).await;
        if matches!(next_caller.accepted.await, Ok(InputAcceptance::Started)) {
            next_ok = setup
                .script
                .finish_prompt(incarnation)
                .is_some_and(|answer| answer.input_id == next.input);
            if next_ok {
                let _settled = next_caller.terminal.await;
            }
        }
    }
    let owner_lost = !same_owner();
    let operation = OperationId::try_from(input.operation.to_string()).unwrap();
    let row = setup
        .fixture
        .store
        .lock()
        .await
        .inspect(&operation)
        .await
        .unwrap()
        .unwrap();
    let prompt_saved = row.stage == ProviderOperationStage::Terminal
        && row.effect == ProviderOperationEffect::Applied
        && row.reconciliation_state == ProviderReconciliationState::Confirmed
        && row.terminal_stop_reason
            == Some(collaboration_protocol::ProviderPromptStopReason::EndTurn);

    // A refused batch can leave the original attachment permanently out of sequence.
    // Stop producing, drain the tracked publications and inspect the actual log.
    setup.door.shutdown().await;
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    let turn = input.turn.0.to_string();
    let mut messages = Vec::new();
    let mut ends = 0;
    for event in &cut.events {
        match &event.record.payload {
            SessionLogEventPayload::ItemFinished { item }
                if item.turn.as_ref().is_some_and(|id| id.as_str() == turn) =>
            {
                if let ItemBody::Assistant {
                    body: AssistantBody::Message { text },
                    ..
                } = &item.body
                {
                    messages.push(text.text());
                }
            }
            SessionLogEventPayload::TurnEnded {
                turn_id,
                outcome: TurnEndOutcome::Ended,
            } if turn_id.as_str() == turn => ends += 1,
            _ => {}
        }
    }
    BurstLoss {
        owner: owner_lost,
        text: messages != [text.as_str()],
        turn_end: ends != 1,
        prompt: !prompt_ok || !prompt_saved,
        next_prompt: !next_ok,
    }
}

async fn send_text_revisions(
    setup: &ScriptedSession,
    input: &OwnerInput,
    events: &provider_session_machines::harness_lifecycle::SessionLifecyclePort,
    pieces: usize,
    span_ms: u64,
) -> String {
    let correlation = ItemCorrelation {
        family: ItemFamily::AgentMessage,
        source_key: SourceItemKey::AgentNamed("one-answer".into()),
    };
    // Each draft carries the whole text so far. The turn's end closes it.
    let mut text = String::new();
    let mut elapsed_ns = 0;
    for index in 0..pieces {
        if index > 0 && span_ms > 0 {
            let due_ns = span_ms * 1_000_000 * u64::try_from(index).unwrap()
                / u64::try_from(pieces - 1).unwrap();
            setup
                .fixture
                .clock
                .advance(std::time::Duration::from_nanos(due_ns - elapsed_ns))
                .unwrap();
            elapsed_ns = due_ns;
            tokio::task::yield_now().await;
        }
        use std::fmt::Write;
        write!(text, "piece-{index:03} ").unwrap();
        events
            .send(SessionLifecycleFact::StreamFlush {
                run: input.generation,
                turn: StreamTurn::Observed(Some(input.turn)),
                observations: vec![SessionObservation::Item(TypedItemFact::Drafted {
                    correlation: correlation.clone(),
                    body: DraftItemBody::Assistant(AssistantBody::Message {
                        text: BoundedText::whole(&text),
                    }),
                })],
            })
            .await
            .expect("burst admission");
    }
    text
}

#[tokio::test]
async fn stopping_immediately_after_the_prompt_answer_saves_the_entire_turn() {
    // Two backlog sizes: a longer one can also wait for inbox room while the Router stops.
    for pieces in [64, 256] {
        within_steps(
            2_000_000,
            &format!("shutdown with {pieces} text revisions"),
            stop_right_after_the_answer(pieces),
        )
        .await;
    }
}

async fn stop_right_after_the_answer(pieces: usize) {
    let (mut setup, log, _) = load_with_session_log(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let events = setup.script.run_events(incarnation).unwrap();
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let mut live = attach_after_load(&setup).await;
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
    let text = send_text_revisions(&setup, &input, &events, pieces, 0).await;
    assert_eq!(
        setup.script.finish_prompt(incarnation).unwrap().input_id,
        input.input
    );
    let answer = caller.terminal.await.unwrap();
    setup.door.shutdown().await;
    script::assert_prompt_end(&input, answer);
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    let turn = input.turn.0.to_string();
    let mut messages = Vec::new();
    let mut ends = Vec::new();
    for event in &cut.events {
        match &event.record.payload {
            SessionLogEventPayload::ItemFinished { item }
                if item.turn.as_ref().is_some_and(|id| id.as_str() == turn) =>
            {
                if let ItemBody::Assistant {
                    body: AssistantBody::Message { text },
                    ..
                } = &item.body
                {
                    messages.push(text.text());
                }
            }
            SessionLogEventPayload::TurnEnded { turn_id, outcome } => {
                ends.push((turn_id.as_str(), *outcome));
            }
            _ => {}
        }
    }
    assert_eq!(
        (messages, ends),
        (
            vec![text.as_str()],
            vec![(turn.as_str(), TurnEndOutcome::Ended)]
        ),
        "{pieces} text revisions"
    );
}
