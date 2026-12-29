use super::feed_repaired_turns;
use collaboration_runtime::helper_turn_notifier::{
    HelperParentLookup, HelperParentResolution, HelperTurnNoticePorts, HelperTurnNoticeWrite,
    HelperTurnNotifier, NotifierFuture, helper_turn_request_id,
};
use std::sync::{Arc, Mutex};
use switchboard_session_events::{RepairedTurn, SessionLogKey};
use workspace_ids::SessionRef;

struct RecordingPorts {
    sent: Mutex<Vec<HelperTurnNoticeWrite>>,
}

impl HelperTurnNoticePorts for RecordingPorts {
    fn resolve_parent<'call>(
        &'call self,
        session_id: &'call str,
        _stopping: bool,
    ) -> NotifierFuture<'call, HelperParentResolution> {
        let helper = SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
            session_id: session_id.parse().unwrap(),
        };
        let parent = SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
            session_id: "lead-1".parse().unwrap(),
        };
        let observe_target = collaboration_protocol::SessionRef {
            endpoint: collaboration_protocol::EndpointRef {
                service_id: "019f0000-0000-7000-8000-000000000099"
                    .to_owned()
                    .try_into()
                    .unwrap(),
                endpoint_id: "claude-local".to_owned().try_into().unwrap(),
            },
            session_id: session_id.to_owned().try_into().unwrap(),
        };
        Box::pin(async move {
            HelperParentResolution::Resolved {
                helper,
                observe_target,
                parent: HelperParentLookup::Session(parent),
            }
        })
    }

    fn helper_title<'call>(
        &'call self,
        _session_id: &'call str,
    ) -> NotifierFuture<'call, Option<String>> {
        Box::pin(async { None })
    }

    fn send_notice<'call>(
        &'call self,
        write: HelperTurnNoticeWrite,
        _stopping: bool,
    ) -> NotifierFuture<'call, Result<(), String>> {
        self.sent.lock().unwrap().push(write);
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn feed_repaired_turns_notifies_only_newest_repaired_turn_per_session() {
    let ports = Arc::new(RecordingPorts {
        sent: Mutex::new(Vec::new()),
    });
    let (notifier, task) = HelperTurnNotifier::pair(ports.clone());
    let worker = tokio::spawn(task.run());

    let key = SessionLogKey::for_hub_session("svc-1", "claude-local", "helper-1");
    let turns = vec![
        RepairedTurn {
            session: key.clone(),
            turn_id: "turn-old".parse().unwrap(),
            agent_turn_id: None,
            started_at_ms: 1_763_380_800_000,
        },
        RepairedTurn {
            session: key,
            turn_id: "turn-newest".parse().unwrap(),
            agent_turn_id: None,
            started_at_ms: 1_763_380_810_000,
        },
    ];

    feed_repaired_turns(&notifier, &turns);
    notifier.stop_for_router_shutdown();
    worker.await.unwrap();

    let sent = ports.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    let helper = SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
        session_id: "helper-1".parse().unwrap(),
    };
    let parent = SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
        session_id: "lead-1".parse().unwrap(),
    };
    assert_eq!(
        sent[0].request_id,
        helper_turn_request_id(&helper, &parent, "turn-newest", 1_763_380_810_000).unwrap()
    );
}
