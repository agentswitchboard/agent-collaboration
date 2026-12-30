use super::*;
use central_link_protocol::session_remote_ops_rpc::RemoteSessionStanding;

const NOW: ClockInstant = ClockInstant::ZERO;
fn request(index: u32) -> PromptSession {
    PromptSession {
        caller_central_session_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
        target_session_id: "worker".parse().unwrap(),
        target_standing: RemoteSessionStanding::Active,
        operation_id: format!("019f0000-0000-7000-8000-{index:012x}")
            .parse()
            .unwrap(),
        payload: RemotePromptPayload::Inline {
            text: "hello".to_owned().try_into().unwrap(),
        },
        effort: None,
        delivery: RemotePromptDelivery::Auto,
    }
}

#[test]
fn loading_repeat_never_runs_twice_and_load_failure_settles_even_after_close() {
    let mut prompts = TargetPrompts::default();
    let mut call = request(1);
    assert_eq!(prompts.repeat(&call, NOW), Ok(None));
    prompts.start(&call, false);
    assert_eq!(
        prompts.repeat(&call, NOW),
        Ok(Some(ExecutePromptSessionReply::Accepted {
            operation_id: call.operation_id.clone()
        }))
    );
    let mut other = call.clone();
    other.effort = Some("high".to_owned());
    assert_eq!(
        prompts.repeat(&other, NOW),
        Err(Refusal::OperationConflict {})
    );
    let failure = RemotePromptOutcome::Failed {
        message: "load failed".into(),
    };
    assert_eq!(
        prompts.settle(
            &call.operation_id,
            RetainedAnswer::Failed("load failed".into())
        ),
        Some(failure.clone())
    );
    call.target_standing = RemoteSessionStanding::Closed;
    assert_eq!(
        prompts.repeat(&call, NOW),
        Ok(Some(ExecutePromptSessionReply::Settled {
            outcome: failure
        }))
    );
}

#[test]
fn evict_delivered_answers_first() {
    let mut prompts = TargetPrompts::default();
    for index in 1..=257 {
        let call = request(index);
        prompts.start(&call, true);
        prompts
            .settle(&call.operation_id, RetainedAnswer::Unknown)
            .unwrap();
        if index > 1 {
            prompts.delivered(&call.operation_id);
        }
    }
    assert_eq!(prompts.settled.len(), 256);
    assert!(prompts.entries.contains_key(&request(1).operation_id));
    assert!(!prompts.entries.contains_key(&request(2).operation_id));
    assert!(!prompts.was_evicted(&request(1).operation_id));
    assert!(prompts.was_evicted(&request(2).operation_id));
    assert!(prompts.entries.contains_key(&request(257).operation_id));
}

#[test]
fn eviction_memory_survives_disconnect_and_forgets_the_oldest_id_at_capacity() {
    let mut prompts = TargetPrompts::default();
    for index in 1..=256 + 4096 + 1 {
        let call = request(index);
        prompts.start(&call, true);
        prompts
            .settle(&call.operation_id, RetainedAnswer::Unknown)
            .unwrap();
        prompts.delivered(&call.operation_id);
    }
    prompts.disconnect();
    assert_eq!(prompts.eviction_order.len(), 4096);
    assert_eq!(prompts.evicted.len(), 4096);
    assert!(!prompts.was_evicted(&request(1).operation_id));
    assert!(prompts.was_evicted(&request(2).operation_id));
    assert!(prompts.was_evicted(&request(4097).operation_id));
    assert!(!prompts.was_evicted(&request(4098).operation_id));
}

#[test]
fn staging_checks_digest_caller_and_expiration_then_reassembles_utf8() {
    let mut prompts = TargetPrompts::default();
    let mut call = request(2);
    let text = format!(
        "{}🦁{}",
        "a".repeat(REMOTE_PROMPT_PART_MAX_BYTES - 1),
        "é".repeat(77)
    );
    let sha512 = digest(&text);
    let total_bytes = u32::try_from(text.len()).unwrap();
    let (chunk, offset) = part_at(&text, 0).unwrap();
    let offset = offset.unwrap();
    assert_eq!(offset as usize, REMOTE_PROMPT_PART_MAX_BYTES - 1);
    let first = StagePromptPart {
        operation_id: call.operation_id.clone(),
        caller_central_session_id: call.caller_central_session_id.clone(),
        offset: 0,
        chunk,
        total_bytes,
        sha512: sha512.clone(),
    };
    let last = StagePromptPart {
        offset,
        chunk: part_at(&text, offset as usize).unwrap().0,
        ..first.clone()
    };
    call.payload = RemotePromptPayload::Staged {
        total_bytes,
        sha512,
    };
    let other = "019f0000-0000-7000-8000-000000000002"
        .parse::<CentralSessionId>()
        .unwrap();
    prompts.stage(first.clone(), NOW).unwrap();
    assert_eq!(
        prompts.stage(
            StagePromptPart {
                caller_central_session_id: other.clone(),
                ..last.clone()
            },
            NOW
        ),
        Err(Refusal::OperationConflict {})
    );
    assert_eq!(
        prompts.stage(last.clone(), NOW.after(STAGE_ABANDON_TTL)),
        Err(Refusal::StagedPromptMissing {})
    );
    assert_eq!(
        prompts.validated_text(&call),
        Err(Refusal::StagedPromptMissing {})
    );
    prompts.stage(first.clone(), NOW).unwrap();
    prompts.disconnect();
    assert_eq!(
        prompts.validated_text(&call),
        Err(Refusal::StagedPromptMissing {})
    );
    prompts.stage(first.clone(), NOW).unwrap();
    prompts
        .stage(
            StagePromptPart {
                chunk: "b".repeat(last.chunk.as_str().len()).try_into().unwrap(),
                ..last.clone()
            },
            NOW,
        )
        .unwrap();
    assert_eq!(
        prompts.validated_text(&call),
        Err(Refusal::InvalidPayload {})
    );
    prompts.disconnect();
    prompts.stage(first, NOW).unwrap();
    prompts.stage(last, NOW).unwrap();
    assert_eq!(prompts.validated_text(&call).unwrap().as_str(), text);
    prompts.start(&call, false);
    prompts.dispatched(&call.operation_id);
    let Some(RemotePromptOutcome::Completed {
        first_chunk,
        next_offset: Some(next),
        ..
    }) = prompts.settle(
        &call.operation_id,
        RetainedAnswer::Completed {
            stop_reason: "endTurn".into(),
            text: text.clone(),
        },
    )
    else {
        panic!("expected a multipart outcome")
    };
    assert_eq!(next, offset);
    let mut read = ReadPromptPart {
        caller_central_session_id: other.clone(),
        operation_id: call.operation_id.clone(),
        offset,
    };
    assert_eq!(
        prompts.read(&read),
        ReadPromptPartReply::Refused {
            reason: Refusal::OperationConflict {}
        }
    );
    read.caller_central_session_id = call.caller_central_session_id.clone();
    let ReadPromptPartReply::Part {
        chunk,
        next_offset: None,
        ..
    } = prompts.read(&read)
    else {
        panic!("expected final part")
    };
    assert_eq!(format!("{}{}", first_chunk.as_str(), chunk.as_str()), text);
    call.caller_central_session_id = other;
    assert_eq!(
        prompts.repeat(&call, NOW),
        Err(Refusal::OperationConflict {})
    );
}

#[test]
fn pushed_outcome_requires_the_expected_target_and_acknowledges_late_delivery() {
    let mut waiters = CallerPromptWaiters::default();
    let id = request(3).operation_id;
    let target = SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000003".parse().unwrap(),
        session_id: "worker".parse().unwrap(),
    };
    let receiver = waiters.register(id.clone(), target.clone()).unwrap();
    let mut push = DeliverRemotePromptOutcome {
        operation_id: id.clone(),
        target: target.clone(),
        outcome: RemotePromptOutcome::OutcomeUnknown {},
    };
    push.target.session_id = "unrelated".parse().unwrap();
    assert_eq!(
        waiters.deliver(push.clone()),
        DeliverRemotePromptOutcomeReply::TargetMismatch {}
    );
    assert!(receiver.borrow().is_none());
    push.target = target;
    assert_eq!(
        waiters.deliver(push.clone()),
        DeliverRemotePromptOutcomeReply::Delivered {}
    );
    assert_eq!(*receiver.borrow(), Some(push.outcome.clone()));
    waiters.finish(&id, &receiver);
    assert_eq!(
        waiters.deliver(push),
        DeliverRemotePromptOutcomeReply::Delivered {}
    );
}

#[test]
fn steering_keeps_the_real_approver_on_immediate_and_repeated_delivery() {
    let mut prompts = TargetPrompts::default();
    let mut call = request(12);
    call.delivery = RemotePromptDelivery::Steer;
    prompts.start(&call, false);
    prompts.dispatched(&call.operation_id);
    let turn_approver = Some("central-session:019f0000-0000-7000-8000-000000000003".to_owned());
    let push = prompts
        .settle(
            &call.operation_id,
            RetainedAnswer::Steered(turn_approver.clone()),
        )
        .unwrap();
    assert_eq!(push, RemotePromptOutcome::Steered { turn_approver });
    assert_eq!(
        prompts.repeat(&call, NOW),
        Ok(Some(ExecutePromptSessionReply::Settled { outcome: push }))
    );
}

#[test]
fn undelivered_settlements_survive_until_delivery() {
    let mut prompts = TargetPrompts::default();
    for index in 1..=300 {
        let call = request(index);
        prompts.start(&call, true);
        prompts
            .settle(&call.operation_id, RetainedAnswer::Unknown)
            .unwrap();
    }
    for index in 1..=300 {
        let id = request(index).operation_id;
        assert!(prompts.contains(&id));
        prompts.delivered(&id);
    }
    assert_eq!(prompts.settled.len(), 256);
    assert!(prompts.was_evicted(&request(44).operation_id));
    assert!(prompts.contains(&request(45).operation_id));
}
