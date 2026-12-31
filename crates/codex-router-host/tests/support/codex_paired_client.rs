//! The same scripted child has a terminal connection and a supervisor connection.
//! The custody probe stands in for Central. The parent-turn integration test uses the real link.
use super::{Host, Peer, SERVICE, THREAD, TURN};
use crate::external_provider_supervisor::harness_connection::HostApprovalAttachment;
use approval_request_protocol::{DecidedBy, HolderEnding, OfferedOptionId};
use collaboration_protocol::{ProviderIdentity, SessionRef};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalCustodyPort, ApprovalHarnessPort, MacWaitCause, MacWaitEnded,
    ProviderAskEnding, ReplyHandleUnavailable, ReplyHandoverKind, ReplyKind, ReplySubmissionKind,
    WaitingRequestId, approval_value_builders,
};
use switchboard_session_events::{
    ApprovalWaitRecord, RecordingBudget, SessionLogWriter, session_log_input,
};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

pub(super) async fn seed_interrupted_approval(
    path: &Path,
    target: &SessionRef,
    clock: Arc<router_clock::ManualClock>,
) {
    let (log, task) = SessionLogWriter::open(path, clock, RecordingBudget::default())
        .await
        .unwrap();
    log.run_startup_recovery().await.unwrap();
    let stop = CancellationToken::new();
    let worker = tokio::spawn(task.run(stop.clone()));
    let input = session_log_input(&ProviderIdentity::session_to_board(target).unwrap());
    let key = input.session_key.clone();
    log.force_wait_open(
        input,
        ApprovalWaitRecord {
            private_ref: "019f0000-0000-7000-8000-00000000cd01".into(),
            turn_id: Some(TURN.parse().unwrap()),
            item_id: None,
        },
        SERVICE.to_owned(),
    )
    .await
    .unwrap();
    let head = log.head(&key).await.unwrap().unwrap();
    assert_eq!(
        log.open_waits_at(&head.history_id, head.newest_event_number)
            .await
            .unwrap()
            .len(),
        1
    );
    stop.cancel();
    worker.await.unwrap();
}

struct Probe {
    raised: mpsc::UnboundedSender<WaitingRequestId>,
    ended: mpsc::UnboundedSender<MacWaitEnded>,
}

impl ApprovalCustodyPort for Probe {
    fn admit_ask(&self, ask: ApprovalAsk) {
        self.raised.send(ask.waiting_request().clone()).unwrap();
    }
    fn wait_ended(&self, end: MacWaitEnded) {
        self.ended.send(end).unwrap();
    }
    fn reply_handle_unavailable(&self, _: ReplyHandleUnavailable) {
        panic!("lost reply handle");
    }
}

fn accept(
    harness: &codex_app_server_harness::CodexApprovalHarness,
    wait: WaitingRequestId,
) -> ReplySubmissionKind {
    let (_, builder, _) = approval_value_builders();
    let kind = ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
        ending: HolderEnding::Decided {
            answer: OfferedOptionId::new(1).unwrap(),
            by: DecidedBy::Person {
                person_id: SERVICE.parse().unwrap(),
            },
        },
    });
    harness
        .submit_started_reply(builder.started_reply_submission(wait, kind))
        .kind()
}

fn callback(id: u64) -> Value {
    json!({"id":id,"method":"item/commandExecution/requestApproval","params":{
        "kind":"command","itemId":format!("tool-{id}"),"threadId":THREAD,"turnId":TURN,
        "command":"echo fixture","startedAtMs":1,"cwd":"/fixture"}})
}

#[tokio::test]
async fn restart_reissues_wait_and_each_client_can_win_once_on_the_same_turn() {
    let host = Host::starting(true).await;
    let head = host.log.head(&host.key).await.unwrap().unwrap();
    assert!(
        host.log
            .open_waits_at(&head.history_id, head.newest_event_number)
            .await
            .unwrap()
            .is_empty()
    );
    let core = crate::compose_approval_core(
        host.clock.clone(),
        host.supervisor.approval_session_record(),
        host.log.clone(),
        crate::ApprovalLogEffects::default(),
    );
    let mut attachment = core.codex_harness;
    let harness = attachment.harness.clone();
    let (raised, mut requests) = mpsc::unbounded_channel();
    let (ended, mut endings) = mpsc::unbounded_channel();
    attachment.custody = Arc::new(Probe { raised, ended });
    host.supervisor.attach_approval_custody(
        HostApprovalAttachment {
            acp: core.acp_attachment,
            claude_sdk: Some(core.claude_sdk_attachment),
            codex: Some(attachment),
        },
        core.session_binding_port,
        core.owner_values,
    );

    let socket = host.listener.local_addr().unwrap();
    let terminal = tokio::net::UnixStream::connect(socket.as_pathname().unwrap())
        .await
        .unwrap();
    let (terminal, server) = tokio::join!(
        tokio_tungstenite::client_async("ws://localhost/", terminal),
        async {
            tokio_tungstenite::accept_async(host.listener.accept().await.unwrap().0)
                .await
                .unwrap()
        }
    );
    let (mut terminal, _) = terminal.unwrap();
    let mut second = Peer(server);
    let owner = host.supervisor.session_owner_for(&host.target).unwrap();
    let restored =
        owner.restore_for_delivery("019f0000-0000-7000-8000-00000000cd02".parse().unwrap());
    let wire = async {
        let mut app = Peer(
            tokio_tungstenite::accept_async(host.listener.accept().await.unwrap().0)
                .await
                .unwrap(),
        );
        app.answer("initialize", json!({})).await;
        app.read("initialized").await;
        app.catalogue().await;
        app.answer("thread/resume", json!({"thread":{"id":THREAD}}))
            .await;
        app.send(callback(1)).await;
        app.answer(
            "thread/turns/list",
            json!({"data":[{"id":TURN,"status":"inProgress"}],"nextCursor":null}),
        )
        .await;
        app.answer("thread/items/list", json!({"data":[],"nextCursor":null}))
            .await;
        app.answer("account/read", json!({"account":null})).await;
        app.answer("skills/list", json!({"data":[]})).await;
        app
    };
    let (restored, mut app) = tokio::join!(restored, wire);
    restored.unwrap();
    second.send(callback(1)).await;
    let first = requests.recv().await.unwrap();
    assert!(harness.owns_wait(&first));
    let message = terminal.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap(),
        callback(1)
    );
    terminal
        .send(Message::Text(
            json!({"id":1,"result":{"decision":"accept"}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    assert_eq!(
        second.receive().await,
        json!({"id":1,"result":{"decision":"accept"}})
    );
    let resolved = |id: u64| json!({"method":"serverRequest/resolved","params":{"threadId":THREAD,"requestId":id}});
    app.send(resolved(1)).await;
    assert_eq!(
        endings.recv().await.unwrap().into_parts(),
        (first.clone(), MacWaitCause::AgentAskWithdrawn)
    );
    app.send(callback(2)).await;
    second.send(callback(2)).await;
    let next = requests.recv().await.unwrap();
    assert_ne!(first, next);
    assert_eq!(
        accept(&harness, first),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );
    assert_eq!(
        accept(&harness, next.clone()),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(
        app.receive().await,
        json!({"id":2,"result":{"decision":"accept"}})
    );
    app.send(resolved(2)).await;
    second.send(resolved(2)).await;
    for frame in [callback(2), resolved(2)] {
        let message = terminal.next().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap(),
            frame
        );
    }
    assert_eq!(endings.recv().await.unwrap().into_parts().0, next);
    app.send(json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed","items":[]}}})).await;
    app.send(json!({"method":"unknown/request","id":"end","params":{"threadId":THREAD}}))
        .await;
    assert_eq!(app.receive().await["id"], "end");
    assert!(requests.try_recv().is_err());
    host.supervisor.shutdown().await.unwrap();
}
