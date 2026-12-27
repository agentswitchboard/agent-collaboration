use super::HelperTurnNotifier;
use crate::helper_turn_notifier::{
    HelperParentLookup, HelperParentResolution, HelperTurnFact, HelperTurnNoticePorts,
    HelperTurnNoticeWrite, HelperTurnOutcome, NotifierFuture, helper_turn_request_id,
};
use session_event_model::{InputId, StopReason};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;
use workspace_model::SessionRef;

const START_MS: i64 = 1_763_380_800_500;

fn session(id: &str) -> SessionRef {
    SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
        session_id: id.parse().unwrap(),
    }
}

struct MockPorts {
    parent: HelperParentResolution,
    title: Option<String>,
    sent: Mutex<Vec<(HelperTurnNoticeWrite, bool)>>,
    notified: Notify,
}

impl HelperTurnNoticePorts for MockPorts {
    fn resolve_parent<'call>(
        &'call self,
        _session_id: &'call str,
        _stopping: bool,
    ) -> NotifierFuture<'call, HelperParentResolution> {
        let parent = self.parent.clone();
        Box::pin(async move { parent })
    }

    fn helper_title<'call>(
        &'call self,
        _session_id: &'call str,
    ) -> NotifierFuture<'call, Option<String>> {
        let title = self.title.clone();
        Box::pin(async move { title })
    }

    fn send_notice<'call>(
        &'call self,
        write: HelperTurnNoticeWrite,
        stopping: bool,
    ) -> NotifierFuture<'call, Result<(), String>> {
        self.sent.lock().unwrap().push((write, stopping));
        self.notified.notify_waiters();
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn worker_sends_one_notice_for_real_and_restarted_turns_and_skips_quiet_turns() {
    let ports = Arc::new(MockPorts {
        parent: HelperParentResolution::Resolved {
            helper: session("helper-a"),
            parent: HelperParentLookup::Session(session("lead-a")),
        },
        title: Some("Investigator".to_owned()),
        sent: Mutex::new(Vec::new()),
        notified: Notify::new(),
    });
    let (notifier, task) = HelperTurnNotifier::pair(ports.clone());
    let worker = tokio::spawn(task.run());

    let warm = InputId::new("warm-1".to_owned()).unwrap();
    notifier.register_quiet_input(warm.clone());
    notifier.observe_fact(HelperTurnFact::TurnStarted {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-quiet".to_owned(),
        input_id: Some(warm),
        started_at_ms: START_MS,
    });
    notifier.observe_fact(HelperTurnFact::TurnEnded {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-quiet".to_owned(),
        outcome: HelperTurnOutcome::Ended {
            stop_reason: StopReason::EndTurn,
            local_cause: None,
        },
        at_ms: START_MS + 100,
    });
    notifier.observe_restart_interrupted(
        "helper-a".to_owned(),
        "turn-cut".to_owned(),
        START_MS + 10,
    );

    notifier.stop_for_router_shutdown();
    worker.await.unwrap();

    let sent = ports.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    let (write, _) = &sent[0];
    assert_eq!(write.helper, session("helper-a"));
    assert_eq!(write.parent, session("lead-a"));
    assert!(
        write
            .body
            .as_str()
            .contains("was cut off because the Router stopped")
    );
    assert!(write.body.as_str().contains("\"Investigator\""));
}

#[tokio::test]
async fn router_stop_works_off_queued_turns_notifies_open_non_quiet_turns_and_ignores_later_facts()
{
    let ports = Arc::new(MockPorts {
        parent: HelperParentResolution::Resolved {
            helper: session("helper-a"),
            parent: HelperParentLookup::Session(session("lead-a")),
        },
        title: None,
        sent: Mutex::new(Vec::new()),
        notified: Notify::new(),
    });
    let (notifier, task) = HelperTurnNotifier::pair(ports.clone());
    // Keep an extra clone alive so stop_for_router_shutdown — not sender drop — ends the worker.
    let _retained_clone = notifier.clone();
    let stop_token = notifier.stop_waiting_token();
    let worker = tokio::spawn(task.run());

    // Quiet open turn: must NOT be notified on clean stop.
    let quiet_id = InputId::new("warm-open".to_owned()).unwrap();
    notifier.register_quiet_input(quiet_id.clone());
    notifier.observe_fact(HelperTurnFact::TurnStarted {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-quiet-open".to_owned(),
        input_id: Some(quiet_id),
        started_at_ms: START_MS,
    });

    // Real open turn: MUST be notified on clean stop with started_at_ms request_id and stopping=true.
    notifier.observe_fact(HelperTurnFact::TurnStarted {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-open".to_owned(),
        input_id: Some(InputId::new("work-open".to_owned()).unwrap()),
        started_at_ms: START_MS + 50,
    });

    notifier.stop_for_router_shutdown();
    assert!(stop_token.is_cancelled());

    // Later facts after stop_for_router_shutdown are ignored.
    notifier.observe_fact(HelperTurnFact::TurnEnded {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-open".to_owned(),
        outcome: HelperTurnOutcome::Ended {
            stop_reason: StopReason::EndTurn,
            local_cause: None,
        },
        at_ms: START_MS + 500,
    });

    worker.await.unwrap();

    let sent = ports.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    let (write, stopping) = &sent[0];
    assert!(
        *stopping,
        "open turn drained during Router stop must set stopping=true"
    );
    assert_eq!(
        write.request_id,
        helper_turn_request_id(
            &session("helper-a"),
            &session("lead-a"),
            "turn-open",
            START_MS + 50,
        )
        .unwrap()
    );
    assert!(
        write
            .body
            .as_str()
            .contains("was cut off because the Router stopped"),
        "clean stop open turn must use Router-stopped wording: {}",
        write.body.as_str()
    );
}
