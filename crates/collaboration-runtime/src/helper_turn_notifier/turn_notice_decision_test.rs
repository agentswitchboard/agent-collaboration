use super::{
    HelperNoticeDecision, HelperTurnEndedCandidate, HelperTurnTracker, decide_notice,
    format_helper_turn_notice, helper_turn_request_id, outcome_phrase,
};
use crate::helper_turn_notifier::{HelperParentLookup, HelperTurnFact, HelperTurnOutcome};
use session_event_model::{InputId, LocalCause, StopReason, TurnLostReason};
use workspace_model::SessionRef;

const START_MS: i64 = 1_763_380_800_123;
const END_MS: i64 = START_MS + 4_500;

fn session(machine_tail: u16, id: &str) -> SessionRef {
    SessionRef {
        machine_id: format!("019f0000-0000-7000-8000-{machine_tail:012}")
            .parse()
            .unwrap(),
        session_id: id.parse().unwrap(),
    }
}

fn observe_target_on(endpoint_id: &str, id: &str) -> collaboration_protocol::SessionRef {
    collaboration_protocol::SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: "019f0000-0000-7000-8000-000000000099"
                .to_owned()
                .try_into()
                .unwrap(),
            endpoint_id: endpoint_id.to_owned().try_into().unwrap(),
        },
        session_id: id.to_owned().try_into().unwrap(),
    }
}

fn observe_target(id: &str) -> collaboration_protocol::SessionRef {
    observe_target_on("claude-local", id)
}

fn input(id: &str) -> InputId {
    InputId::new(id.to_owned()).unwrap()
}

fn normal_end() -> HelperTurnOutcome {
    HelperTurnOutcome::Ended {
        stop_reason: StopReason::EndTurn,
        local_cause: None,
    }
}

#[test]
fn every_outcome_gets_its_exact_words_and_single_paragraph_format() {
    let cases = [
        (normal_end(), "finished its turn"),
        (
            HelperTurnOutcome::Ended {
                stop_reason: StopReason::Cancelled,
                local_cause: None,
            },
            "was stopped",
        ),
        (
            HelperTurnOutcome::Ended {
                stop_reason: StopReason::Refusal,
                local_cause: None,
            },
            "refused to go on",
        ),
        (
            HelperTurnOutcome::Ended {
                stop_reason: StopReason::MaxTokens,
                local_cause: None,
            },
            "stopped at a limit",
        ),
        (
            HelperTurnOutcome::Ended {
                stop_reason: StopReason::MaxTurnRequests,
                local_cause: None,
            },
            "stopped at a limit",
        ),
        (
            HelperTurnOutcome::Ended {
                stop_reason: StopReason::Cancelled,
                local_cause: Some(LocalCause::OutputOverflow),
            },
            "stopped at a limit",
        ),
        (
            HelperTurnOutcome::Lost {
                reason: TurnLostReason::ProviderRetired,
            },
            "lost its turn: its program ended",
        ),
        (
            HelperTurnOutcome::Lost {
                reason: TurnLostReason::ProviderTurnFailed,
            },
            "lost its turn: its program reported a failure",
        ),
        (
            HelperTurnOutcome::Lost {
                reason: TurnLostReason::EndNotObservable,
            },
            "lost its turn: the Router could not see how it ended",
        ),
        (
            HelperTurnOutcome::Ended {
                stop_reason: StopReason::Unknown(StopReason::PROVIDER_IDLE.to_owned()),
                local_cause: None,
            },
            "finished its turn",
        ),
        (
            HelperTurnOutcome::Ended {
                stop_reason: StopReason::Unknown("custom_provider_code".to_owned()),
                local_cause: None,
            },
            "ended its turn, for a reason the Router does not know: \"custom_provider_code\"",
        ),
        (
            HelperTurnOutcome::ApprovalUnavailable,
            "ended its turn: it needed an answer or an approval that nobody could give",
        ),
        (
            HelperTurnOutcome::RouterStopped,
            "was cut off because the Router stopped",
        ),
    ];

    // 1. Provider helpers (Claude, Cursor, Antigravity): every non-RouterStopped end names
    //    `events_observe, target <Serde JSON> (it also needs timeoutSeconds, maxEvents and maxBytes)`;
    //    RouterStopped never names the tool and still carries `target <Serde JSON>` for loading/prompting.
    for endpoint_id in ["claude-local", "cursor-local", "antigravity-local"] {
        let target = observe_target_on(endpoint_id, "helper-1");
        let target_json = serde_json::to_string(&target).unwrap();
        for (outcome, expected_phrase) in &cases {
            assert_eq!(outcome_phrase(outcome), *expected_phrase);
            let with_title =
                format_helper_turn_notice(Some("Code Reviewer"), "helper-1", &target, outcome)
                    .unwrap();
            let expected = if matches!(outcome, HelperTurnOutcome::RouterStopped) {
                format!(
                    "Router notice: your helper \"Code Reviewer\" {expected_phrase}. To go on, load it if it is not loaded, and send it the next prompt, target {target_json}."
                )
            } else {
                format!(
                    "Router notice: your helper \"Code Reviewer\" {expected_phrase}. Read what it said with events_observe, target {target_json} (it also needs timeoutSeconds, maxEvents and maxBytes), or send it the next prompt."
                )
            };
            assert_eq!(with_title, expected, "endpoint={endpoint_id}");
            assert!(!with_title.contains('\n'));
            if matches!(outcome, HelperTurnOutcome::RouterStopped) {
                assert!(!with_title.contains("events_observe"));
            }
        }
        let stopped_no_title =
            format_helper_turn_notice(None, "helper-1", &target, &HelperTurnOutcome::RouterStopped)
                .unwrap();
        assert_eq!(
            stopped_no_title,
            format!(
                "Router notice: your helper was cut off because the Router stopped. To go on, load it if it is not loaded, and send it the next prompt, target {target_json}."
            )
        );
    }

    // 2. Codex helpers (`codex-local`): never name `events_observe`, always carry `target <Serde JSON>`,
    //    ask with the next prompt (loading first if not loaded) for ordinary ends and load-then-prompt
    //    on Router stop.
    let codex_target = observe_target_on("codex-local", "helper-1");
    let codex_target_json = serde_json::to_string(&codex_target).unwrap();
    for (outcome, expected_phrase) in &cases {
        let with_title =
            format_helper_turn_notice(Some("Code Reviewer"), "helper-1", &codex_target, outcome)
                .unwrap();
        let expected_tail = if matches!(outcome, HelperTurnOutcome::RouterStopped) {
            format!(
                "To go on, load it if it is not loaded, and send it the next prompt, target {codex_target_json}."
            )
        } else {
            format!(
                "Ask it for its result with the next prompt, target {codex_target_json}; load it first if it is not loaded."
            )
        };
        assert_eq!(
            with_title,
            format!(
                "Router notice: your helper \"Code Reviewer\" {expected_phrase}. {expected_tail}"
            )
        );
        assert!(!with_title.contains("events_observe"));
        assert!(!with_title.contains('\n'));

        let without_title =
            format_helper_turn_notice(None, "helper-1", &codex_target, outcome).unwrap();
        assert_eq!(
            without_title,
            format!("Router notice: your helper {expected_phrase}. {expected_tail}")
        );
        assert!(!without_title.contains("events_observe"));
    }

    let target = observe_target("helper-1");
    let target_json = serde_json::to_string(&target).unwrap();
    let without_title =
        format_helper_turn_notice(None, "helper-1", &target, &normal_end()).unwrap();
    assert_eq!(
        without_title,
        format!(
            "Router notice: your helper finished its turn. Read what it said with events_observe, target {target_json} (it also needs timeoutSeconds, maxEvents and maxBytes), or send it the next prompt."
        )
    );
    let blank_title =
        format_helper_turn_notice(Some("  \n\t "), "helper-1", &target, &normal_end()).unwrap();
    assert_eq!(blank_title, without_title);

    // When the message session id differs from the observe target's session id, it appears once
    // more in the prose as `(session <id>)` in all three forms.
    let differing = format_helper_turn_notice(
        Some("Code Reviewer"),
        "central-id-1",
        &target,
        &normal_end(),
    )
    .unwrap();
    assert_eq!(
        differing,
        format!(
            "Router notice: your helper \"Code Reviewer\" (session central-id-1) finished its turn. Read what it said with events_observe, target {target_json} (it also needs timeoutSeconds, maxEvents and maxBytes), or send it the next prompt."
        )
    );
    let differing_codex = format_helper_turn_notice(
        Some("Code Reviewer"),
        "central-id-1",
        &codex_target,
        &normal_end(),
    )
    .unwrap();
    assert_eq!(
        differing_codex,
        format!(
            "Router notice: your helper \"Code Reviewer\" (session central-id-1) finished its turn. Ask it for its result with the next prompt, target {codex_target_json}; load it first if it is not loaded."
        )
    );
    let differing_stopped = format_helper_turn_notice(
        None,
        "central-id-1",
        &target,
        &HelperTurnOutcome::RouterStopped,
    )
    .unwrap();
    assert_eq!(
        differing_stopped,
        format!(
            "Router notice: your helper (session central-id-1) was cut off because the Router stopped. To go on, load it if it is not loaded, and send it the next prompt, target {target_json}."
        )
    );
}

#[test]
fn quiet_start_sends_nothing_and_refused_quiet_start_is_dropped() {
    let mut tracker = HelperTurnTracker::new();
    let warm_id = input("warm-1");
    tracker.register_quiet_input(warm_id.clone());

    assert!(
        tracker
            .observe(HelperTurnFact::TurnStarted {
                session_id: "h1".to_owned(),
                turn_id: "t1".to_owned(),
                input_id: Some(warm_id),
                started_at_ms: START_MS,
            })
            .is_none()
    );
    assert!(
        tracker
            .observe(HelperTurnFact::TurnEnded {
                session_id: "h1".to_owned(),
                turn_id: "t1".to_owned(),
                outcome: normal_end(),
                at_ms: END_MS,
            })
            .is_none()
    );

    // A refused submit drops its quiet registration so an ordinary turn is unaffected.
    let refused_id = input("warm-refused");
    tracker.register_quiet_input(refused_id.clone());
    tracker.forget_quiet_input(&refused_id);
    assert!(
        tracker
            .observe(HelperTurnFact::TurnStarted {
                session_id: "h1".to_owned(),
                turn_id: "t2".to_owned(),
                input_id: Some(refused_id),
                started_at_ms: START_MS + 10,
            })
            .is_none()
    );
    let candidate = tracker.observe(HelperTurnFact::TurnEnded {
        session_id: "h1".to_owned(),
        turn_id: "t2".to_owned(),
        outcome: normal_end(),
        at_ms: END_MS + 10,
    });
    assert_eq!(
        candidate,
        Some(HelperTurnEndedCandidate {
            session_id: "h1".to_owned(),
            turn_id: "t2".to_owned(),
            outcome: normal_end(),
            started_at_ms: START_MS + 10,
        })
    );
}

#[test]
fn quiet_start_plus_joined_input_sends_one_notice() {
    let mut tracker = HelperTurnTracker::new();
    let quiet_id = input("outcomes-only-1");
    let work_id = input("real-steer-1");
    tracker.register_quiet_input(quiet_id.clone());

    assert!(
        tracker
            .observe(HelperTurnFact::TurnStarted {
                session_id: "h1".to_owned(),
                turn_id: "t1".to_owned(),
                input_id: Some(quiet_id.clone()),
                started_at_ms: START_MS,
            })
            .is_none()
    );
    // Echoing the same quiet input id keeps the turn quiet.
    assert!(
        tracker
            .observe(HelperTurnFact::InputAccepted {
                session_id: "h1".to_owned(),
                turn_id: "t1".to_owned(),
                input_id: quiet_id,
            })
            .is_none()
    );
    // A real steered input joins the turn and promotes it to notify on end.
    assert!(
        tracker
            .observe(HelperTurnFact::InputAccepted {
                session_id: "h1".to_owned(),
                turn_id: "t1".to_owned(),
                input_id: work_id,
            })
            .is_none()
    );

    let candidate = tracker.observe(HelperTurnFact::TurnEnded {
        session_id: "h1".to_owned(),
        turn_id: "t1".to_owned(),
        outcome: normal_end(),
        at_ms: END_MS,
    });
    assert_eq!(
        candidate,
        Some(HelperTurnEndedCandidate {
            session_id: "h1".to_owned(),
            turn_id: "t1".to_owned(),
            outcome: normal_end(),
            started_at_ms: START_MS,
        })
    );
}

#[test]
fn replay_sends_nothing_and_previous_turn_ended_sends_one() {
    let mut tracker = HelperTurnTracker::new();
    assert!(tracker.observe(HelperTurnFact::Replayed).is_none());

    // Start turn 1 with real work, then turn 2 starts while turn 1 is still settling.
    assert!(
        tracker
            .observe(HelperTurnFact::TurnStarted {
                session_id: "h1".to_owned(),
                turn_id: "t1".to_owned(),
                input_id: Some(input("work-1")),
                started_at_ms: START_MS,
            })
            .is_none()
    );
    assert!(
        tracker
            .observe(HelperTurnFact::TurnStarted {
                session_id: "h1".to_owned(),
                turn_id: "t2".to_owned(),
                input_id: Some(input("work-2")),
                started_at_ms: START_MS + 100,
            })
            .is_none()
    );
    let previous = tracker.observe(HelperTurnFact::PreviousTurnEnded {
        session_id: "h1".to_owned(),
        turn_id: "t1".to_owned(),
        outcome: normal_end(),
        at_ms: END_MS,
    });
    assert_eq!(
        previous,
        Some(HelperTurnEndedCandidate {
            session_id: "h1".to_owned(),
            turn_id: "t1".to_owned(),
            outcome: normal_end(),
            started_at_ms: START_MS,
        })
    );
}

#[test]
fn person_none_or_self_parent_sends_nothing_and_same_turn_gives_same_id() {
    let helper = session(1, "helper-1");
    let parent = session(1, "parent-1");
    let candidate = HelperTurnEndedCandidate {
        session_id: "helper-1".to_owned(),
        turn_id: "turn-42".to_owned(),
        outcome: normal_end(),
        started_at_ms: START_MS,
    };

    let target = observe_target("helper-1");
    assert_eq!(
        decide_notice(
            &candidate,
            &helper,
            &target,
            HelperParentLookup::NoneOrPerson,
            None
        ),
        HelperNoticeDecision::Skip
    );
    assert_eq!(
        decide_notice(
            &candidate,
            &helper,
            &target,
            HelperParentLookup::Session(helper.clone()),
            None
        ),
        HelperNoticeDecision::Skip
    );
    assert_eq!(
        decide_notice(
            &candidate,
            &helper,
            &target,
            HelperParentLookup::Unreadable("store offline".to_owned()),
            None
        ),
        HelperNoticeDecision::LogUnreadableParent {
            reason: "store offline".to_owned()
        }
    );

    let first = decide_notice(
        &candidate,
        &helper,
        &target,
        HelperParentLookup::Session(parent.clone()),
        Some("Worker"),
    );
    let second = decide_notice(
        &candidate,
        &helper,
        &target,
        HelperParentLookup::Session(parent.clone()),
        Some("Worker"),
    );
    assert_eq!(first, second);
    let HelperNoticeDecision::Send(write) = first else {
        panic!("expected Send decision");
    };
    assert_eq!(write.helper, helper);
    assert_eq!(write.parent, parent);
    assert_eq!(
        write.request_id,
        helper_turn_request_id(&helper, &parent, "turn-42", START_MS).unwrap()
    );
    let other_turn = helper_turn_request_id(&helper, &parent, "turn-43", START_MS).unwrap();
    assert_ne!(write.request_id, other_turn);
}

#[test]
fn clean_stop_repair_and_normal_end_share_exact_start_time_request_id_and_skip_quiet_open_turns() {
    let helper = session(1, "h1");
    let parent = session(1, "lead-1");

    // 1. Clean stop drains every open non-quiet turn (skipping quiet open turns) using started_at_ms.
    let mut stop_tracker = HelperTurnTracker::new();
    let warm = input("warm-open");
    stop_tracker.register_quiet_input(warm.clone());
    assert!(
        stop_tracker
            .observe(HelperTurnFact::TurnStarted {
                session_id: "h1".to_owned(),
                turn_id: "t-quiet".to_owned(),
                input_id: Some(warm),
                started_at_ms: START_MS,
            })
            .is_none()
    );
    assert!(
        stop_tracker
            .observe(HelperTurnFact::TurnStarted {
                session_id: "h1".to_owned(),
                turn_id: "t-open".to_owned(),
                input_id: Some(input("real-work")),
                started_at_ms: START_MS,
            })
            .is_none()
    );
    let stopped = stop_tracker.drain_open_for_router_stop();
    assert_eq!(
        stopped.candidates,
        vec![HelperTurnEndedCandidate {
            session_id: "h1".to_owned(),
            turn_id: "t-open".to_owned(),
            outcome: HelperTurnOutcome::RouterStopped,
            started_at_ms: START_MS,
        }]
    );
    assert!(stopped.stale_older_turns.is_empty());

    // 2. Startup repair on the same turn uses started_at_ms from TurnStarted.
    let mut repair_tracker = HelperTurnTracker::new();
    let repaired = repair_tracker
        .observe(HelperTurnFact::RestartInterrupted {
            session_id: "h1".to_owned(),
            turn_id: "t-open".to_owned(),
            started_at_ms: START_MS,
        })
        .expect("repair emits candidate");

    // 3. Normal turn end (at a later END_MS) still uses START_MS from its tracked TurnStarted.
    let mut normal_tracker = HelperTurnTracker::new();
    assert!(
        normal_tracker
            .observe(HelperTurnFact::TurnStarted {
                session_id: "h1".to_owned(),
                turn_id: "t-open".to_owned(),
                input_id: Some(input("real-work")),
                started_at_ms: START_MS,
            })
            .is_none()
    );
    let ended = normal_tracker
        .observe(HelperTurnFact::TurnEnded {
            session_id: "h1".to_owned(),
            turn_id: "t-open".to_owned(),
            outcome: normal_end(),
            at_ms: END_MS,
        })
        .expect("normal end emits candidate");

    let target = observe_target("h1");
    let ids: Vec<_> = [&stopped.candidates[0], &repaired, &ended]
        .into_iter()
        .map(|candidate| {
            let HelperNoticeDecision::Send(write) = decide_notice(
                candidate,
                &helper,
                &target,
                HelperParentLookup::Session(parent.clone()),
                None,
            ) else {
                panic!("expected Send decision");
            };
            write.request_id
        })
        .collect();
    assert_eq!(
        ids[0], ids[1],
        "clean stop and repair must share request_id"
    );
    assert_eq!(
        ids[1], ids[2],
        "repair and normal end must share request_id"
    );
}

#[test]
fn two_level_helpers_notify_each_parent_of_its_own_helper_only() {
    let lead_l = session(1, "lead-l");
    let helper_a = session(1, "helper-a");
    let helper_b = session(1, "helper-b");

    let candidate_b = HelperTurnEndedCandidate {
        session_id: "helper-b".to_owned(),
        turn_id: "turn-b".to_owned(),
        outcome: normal_end(),
        started_at_ms: START_MS,
    };
    let decision_b = decide_notice(
        &candidate_b,
        &helper_b,
        &observe_target("helper-b"),
        HelperParentLookup::Session(helper_a.clone()),
        Some("Sub-helper B"),
    );
    let HelperNoticeDecision::Send(write_b) = decision_b else {
        panic!("expected helper B's end to notify helper A");
    };
    assert_eq!(write_b.helper, helper_b);
    assert_eq!(write_b.parent, helper_a);
    assert_ne!(write_b.parent, lead_l);

    let candidate_a = HelperTurnEndedCandidate {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-a".to_owned(),
        outcome: normal_end(),
        started_at_ms: START_MS + 1,
    };
    let decision_a = decide_notice(
        &candidate_a,
        &helper_a,
        &observe_target("helper-a"),
        HelperParentLookup::Session(lead_l.clone()),
        Some("Helper A"),
    );
    let HelperNoticeDecision::Send(write_a) = decision_a else {
        panic!("expected helper A's end to notify lead L");
    };
    assert_eq!(write_a.helper, helper_a);
    assert_eq!(write_a.parent, lead_l);

    let candidate_l = HelperTurnEndedCandidate {
        session_id: "lead-l".to_owned(),
        turn_id: "turn-l".to_owned(),
        outcome: normal_end(),
        started_at_ms: START_MS + 2,
    };
    assert_eq!(
        decide_notice(
            &candidate_l,
            &lead_l,
            &observe_target("lead-l"),
            HelperParentLookup::NoneOrPerson,
            None
        ),
        HelperNoticeDecision::Skip
    );
}

#[test]
fn unknown_stop_reasons_cover_provider_idle_next_turn_and_unrecognized_code() {
    let helper = session(1, "helper-1");
    let parent = session(1, "parent-1");

    // 1. `provider_idle` is a normal end: "finished its turn".
    let idle_outcome = HelperTurnOutcome::Ended {
        stop_reason: StopReason::Unknown(StopReason::PROVIDER_IDLE.to_owned()),
        local_cause: None,
    };
    assert_eq!(outcome_phrase(&idle_outcome), "finished its turn");

    // 2. `provider_started_next_turn` sends nothing (helper works on; next turn is reported).
    let next_turn_outcome = HelperTurnOutcome::Ended {
        stop_reason: StopReason::Unknown(StopReason::PROVIDER_STARTED_NEXT_TURN.to_owned()),
        local_cause: None,
    };
    let mut tracker = HelperTurnTracker::new();
    assert!(
        tracker
            .observe(HelperTurnFact::TurnStarted {
                session_id: "helper-1".to_owned(),
                turn_id: "t1".to_owned(),
                input_id: Some(input("steer-1")),
                started_at_ms: START_MS,
            })
            .is_none()
    );
    assert!(
        tracker
            .observe(HelperTurnFact::TurnEnded {
                session_id: "helper-1".to_owned(),
                turn_id: "t1".to_owned(),
                outcome: next_turn_outcome.clone(),
                at_ms: END_MS,
            })
            .is_none()
    );
    let next_turn_candidate = HelperTurnEndedCandidate {
        session_id: "helper-1".to_owned(),
        turn_id: "t1".to_owned(),
        outcome: next_turn_outcome,
        started_at_ms: START_MS,
    };
    assert_eq!(
        decide_notice(
            &next_turn_candidate,
            &helper,
            &observe_target("helper-1"),
            HelperParentLookup::Session(parent),
            None,
        ),
        HelperNoticeDecision::Skip
    );

    // 3. Any unrecognized provider code is not a loss: exact plain-English unknown wording.
    let unknown_outcome = HelperTurnOutcome::Ended {
        stop_reason: StopReason::Unknown("custom_provider_code".to_owned()),
        local_cause: None,
    };
    assert_eq!(
        outcome_phrase(&unknown_outcome),
        "ended its turn, for a reason the Router does not know: \"custom_provider_code\""
    );
}

#[test]
fn clean_stop_reports_only_newest_open_turn_per_session_and_marks_older_turns_stale() {
    let mut tracker = HelperTurnTracker::new();
    for (turn_id, offset) in [("t1", 0), ("t2", 10), ("t3", 20)] {
        assert!(
            tracker
                .observe(HelperTurnFact::TurnStarted {
                    session_id: "h1".to_owned(),
                    turn_id: turn_id.to_owned(),
                    input_id: Some(input(turn_id)),
                    started_at_ms: START_MS + offset,
                })
                .is_none()
        );
    }
    let drain = tracker.drain_open_for_router_stop();
    assert_eq!(
        drain.candidates,
        vec![HelperTurnEndedCandidate {
            session_id: "h1".to_owned(),
            turn_id: "t3".to_owned(),
            outcome: HelperTurnOutcome::RouterStopped,
            started_at_ms: START_MS + 20,
        }]
    );
    assert_eq!(
        drain.stale_older_turns,
        vec![
            ("h1".to_owned(), "t1".to_owned()),
            ("h1".to_owned(), "t2".to_owned()),
        ]
    );
}

#[test]
fn provider_started_next_turn_propagates_non_quiet_to_next_turn_in_both_event_orders() {
    let superseded = HelperTurnOutcome::Ended {
        stop_reason: StopReason::Unknown(StopReason::PROVIDER_STARTED_NEXT_TURN.to_owned()),
        local_cause: None,
    };

    // Order A: TurnStarted(B, quiet) arrives BEFORE TurnEnded(A, provider_started_next_turn).
    {
        let mut tracker = HelperTurnTracker::new();
        let quiet_b = input("outcomes-only-b");
        tracker.register_quiet_input(quiet_b.clone());
        assert!(
            tracker
                .observe(HelperTurnFact::TurnStarted {
                    session_id: "h1".to_owned(),
                    turn_id: "turn-a".to_owned(),
                    input_id: Some(input("real-a")),
                    started_at_ms: START_MS,
                })
                .is_none()
        );
        assert!(
            tracker
                .observe(HelperTurnFact::TurnStarted {
                    session_id: "h1".to_owned(),
                    turn_id: "turn-b".to_owned(),
                    input_id: Some(quiet_b),
                    started_at_ms: START_MS + 10,
                })
                .is_none()
        );
        assert!(
            tracker
                .observe(HelperTurnFact::TurnEnded {
                    session_id: "h1".to_owned(),
                    turn_id: "turn-a".to_owned(),
                    outcome: superseded.clone(),
                    at_ms: START_MS + 15,
                })
                .is_none()
        );
        let ended_b = tracker.observe(HelperTurnFact::TurnEnded {
            session_id: "h1".to_owned(),
            turn_id: "turn-b".to_owned(),
            outcome: normal_end(),
            at_ms: END_MS,
        });
        assert_eq!(
            ended_b,
            Some(HelperTurnEndedCandidate {
                session_id: "h1".to_owned(),
                turn_id: "turn-b".to_owned(),
                outcome: normal_end(),
                started_at_ms: START_MS + 10,
            }),
            "Order A: quiet turn B replacing non-quiet turn A must notify when B ends"
        );
    }

    // Order B: TurnEnded(A, provider_started_next_turn) arrives BEFORE TurnStarted(B, quiet).
    {
        let mut tracker = HelperTurnTracker::new();
        let quiet_b = input("outcomes-only-b2");
        tracker.register_quiet_input(quiet_b.clone());
        assert!(
            tracker
                .observe(HelperTurnFact::TurnStarted {
                    session_id: "h1".to_owned(),
                    turn_id: "turn-a".to_owned(),
                    input_id: Some(input("real-a")),
                    started_at_ms: START_MS,
                })
                .is_none()
        );
        assert!(
            tracker
                .observe(HelperTurnFact::TurnEnded {
                    session_id: "h1".to_owned(),
                    turn_id: "turn-a".to_owned(),
                    outcome: superseded,
                    at_ms: START_MS + 10,
                })
                .is_none()
        );
        assert!(
            tracker
                .observe(HelperTurnFact::TurnStarted {
                    session_id: "h1".to_owned(),
                    turn_id: "turn-b".to_owned(),
                    input_id: Some(quiet_b),
                    started_at_ms: START_MS + 15,
                })
                .is_none()
        );
        let ended_b = tracker.observe(HelperTurnFact::TurnEnded {
            session_id: "h1".to_owned(),
            turn_id: "turn-b".to_owned(),
            outcome: normal_end(),
            at_ms: END_MS,
        });
        assert_eq!(
            ended_b,
            Some(HelperTurnEndedCandidate {
                session_id: "h1".to_owned(),
                turn_id: "turn-b".to_owned(),
                outcome: normal_end(),
                started_at_ms: START_MS + 15,
            }),
            "Order B: quiet turn B started after non-quiet A gave way must notify when B ends"
        );
    }
}

#[test]
fn clean_stop_takes_newest_non_quiet_open_turn_in_both_orders() {
    // Order 1: quiet turn older, non-quiet turn newer -> notifies newer non-quiet turn.
    {
        let mut tracker = HelperTurnTracker::new();
        let quiet = input("warm-1");
        tracker.register_quiet_input(quiet.clone());
        assert!(
            tracker
                .observe(HelperTurnFact::TurnStarted {
                    session_id: "h1".to_owned(),
                    turn_id: "t-quiet".to_owned(),
                    input_id: Some(quiet),
                    started_at_ms: START_MS,
                })
                .is_none()
        );
        assert!(
            tracker
                .observe(HelperTurnFact::TurnStarted {
                    session_id: "h1".to_owned(),
                    turn_id: "t-real".to_owned(),
                    input_id: Some(input("real-1")),
                    started_at_ms: START_MS + 10,
                })
                .is_none()
        );
        let drain = tracker.drain_open_for_router_stop();
        assert_eq!(
            drain.candidates,
            vec![HelperTurnEndedCandidate {
                session_id: "h1".to_owned(),
                turn_id: "t-real".to_owned(),
                outcome: HelperTurnOutcome::RouterStopped,
                started_at_ms: START_MS + 10,
            }]
        );
        assert!(drain.stale_older_turns.is_empty());
    }

    // Order 2: non-quiet turn older, quiet turn newer -> STILL notifies the non-quiet turn.
    {
        let mut tracker = HelperTurnTracker::new();
        let quiet = input("warm-2");
        tracker.register_quiet_input(quiet.clone());
        assert!(
            tracker
                .observe(HelperTurnFact::TurnStarted {
                    session_id: "h1".to_owned(),
                    turn_id: "t-real".to_owned(),
                    input_id: Some(input("real-2")),
                    started_at_ms: START_MS,
                })
                .is_none()
        );
        assert!(
            tracker
                .observe(HelperTurnFact::TurnStarted {
                    session_id: "h1".to_owned(),
                    turn_id: "t-quiet".to_owned(),
                    input_id: Some(quiet),
                    started_at_ms: START_MS + 10,
                })
                .is_none()
        );
        let drain = tracker.drain_open_for_router_stop();
        assert_eq!(
            drain.candidates,
            vec![HelperTurnEndedCandidate {
                session_id: "h1".to_owned(),
                turn_id: "t-real".to_owned(),
                outcome: HelperTurnOutcome::RouterStopped,
                started_at_ms: START_MS,
            }]
        );
        assert!(drain.stale_older_turns.is_empty());
    }
}
