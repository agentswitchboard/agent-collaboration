#![cfg(test)]

use super::{
    AgentSessionClient, GatedApprovalPolicy, TestProviderBehavior, WirePayloads, WirePeer,
    allow_options, permission_frame,
};
use acp_client_runtime::{
    EphemeralForkCustody, EventSinkClosed, HistoryReplayFuture, SessionEventSink,
};
use futures_util::FutureExt as _;
use router_clock::ManualClock;
use serde_json::{Value, json};
use session_event_model::{SessionEvent, SkillView, TypedItemFact};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use switchboard_harness_contracts::{ForkOpening, HarnessSessionId, OpenSetup};
use switchboard_session_payloads::side_question::{
    SideQuestionFailureReason as Failure, SideQuestionRefusalReason as Refusal,
    SideQuestionReply as Reply,
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct CountPublications(AtomicUsize);
impl SessionEventSink for CountPublications {
    fn publish_skill_view(&self, _: &str, _: SkillView) -> Result<(), EventSinkClosed> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn begin_history_replay(&self, _: &str) -> HistoryReplayFuture<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn publish_typed_item(&self, _: &str, _: TypedItemFact) -> Result<(), EventSinkClosed> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn publish(&self, _: &str, _: SessionEvent) -> Result<(), EventSinkClosed> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}
const TIMEOUT: Duration = Duration::from_secs(60);
const TIMED_OUT: Reply = Reply::Failed {
    reason: Failure::TimedOut,
};
const CANCELLED: Reply = Reply::Failed {
    reason: Failure::Cancelled,
};
const PROVIDER_FAILED: Reply = Reply::Failed {
    reason: Failure::ProviderFailed,
};
const REFUSED: Reply = Reply::Refused {
    reason: Refusal::NotOfferedByAgent,
};

struct Fixture {
    client: AgentSessionClient<WirePayloads>,
    peer: WirePeer,
    clock: Arc<ManualClock>,
    sink: Arc<CountPublications>,
}

async fn initialize(sessions: Value) -> Fixture {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (stream, agent) = tokio::io::duplex(64 * 1024);
    let mut peer = WirePeer::new(agent);
    let sink = Arc::new(CountPublications::default());
    let init = AgentSessionClient::<WirePayloads>::initialize_in_process(
        stream,
        tokio::spawn(std::future::pending()),
        Arc::new(GatedApprovalPolicy::new()),
        sink.clone(),
        Arc::new(TestProviderBehavior),
        clock.clone(),
    );
    let (client, ()) = tokio::join!(init, async {
        let request = peer.read().await.unwrap();
        respond(
            &mut peer,
            &request,
            json!({
                "protocolVersion":1, "agentCapabilities":{"sessionCapabilities":sessions},
                "agentInfo":{"name":"fixture","version":"1"}
            }),
        )
        .await;
    });
    Fixture {
        client: client.unwrap(),
        peer,
        clock,
        sink,
    }
}

async fn fixture() -> Fixture {
    initialize(json!({"fork":{}, "delete":{}})).await
}

fn opening() -> ForkOpening {
    ForkOpening {
        parent: HarnessSessionId("parent".into()),
        cut_message_id: None,
        mode: "plan".into(),
        setup: OpenSetup {
            cwd: "/work".into(),
            requested_access: None,
            scratch_folder: None,
            work_roots: Default::default(),
            mcp_session_auth: None,
        },
    }
}

fn child_in(current: &str) -> Value {
    json!({"sessionId":"child","modes":{
        "currentModeId":current,
        "availableModes":[{"id":"default","name":"Default"},{"id":"plan","name":"Plan"},
                          {"id":"bypassPermissions","name":"Full access"}]
    }})
}

fn custody(
    recorded: bool,
) -> (
    EphemeralForkCustody,
    tokio::sync::mpsc::UnboundedReceiver<&'static str>,
) {
    let (fork, events) = tokio::sync::mpsc::unbounded_channel();
    let delete = fork.clone();
    let hooks = EphemeralForkCustody {
        on_forked: Box::new(move |id| {
            Box::pin(async move {
                assert_eq!(id, "child");
                fork.send("record").unwrap();
                recorded
            })
        }),
        on_deleted: Box::new(move |id| {
            Box::pin(async move {
                assert_eq!(id, "child");
                delete.send("clear").unwrap();
                true
            })
        }),
    };
    (hooks, events)
}

async fn respond(peer: &mut WirePeer, request: &Value, result: Value) {
    peer.send(json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
        .await
        .unwrap();
}

async fn reject(peer: &mut WirePeer, request: &Value) {
    peer.send(
        json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32603,"message":"failed"}}),
    )
    .await
    .unwrap();
}

async fn child_request(peer: &mut WirePeer, method: &str) -> Value {
    let mut request = peer.read().await.unwrap();
    if request["method"] == "$/cancel_request" {
        request = peer.read().await.unwrap();
    }
    assert_eq!(request["method"], method);
    assert_eq!(request["params"]["sessionId"], "child");
    request
}

async fn fork_request(peer: &mut WirePeer) -> Value {
    let fork = peer.read().await.unwrap();
    assert_eq!(fork["method"], "session/fork");
    assert_eq!(fork["params"]["sessionId"], "parent");
    let params = &fork["params"];
    assert!(params.get("mcpServers").is_none());
    let decoded: agent_client_protocol::schema::v1::ForkSessionRequest =
        serde_json::from_value(params.clone()).unwrap();
    assert!(decoded.mcp_servers.is_empty());
    fork
}

async fn assert_permission_declined(peer: &mut WirePeer) {
    peer.send(permission_frame(
        903,
        "child",
        "tool",
        "Tool",
        allow_options(),
    ))
    .await
    .unwrap();
    let declined = peer.read().await.unwrap();
    assert_eq!(declined["id"], 903);
    assert_eq!(declined["result"]["outcome"]["outcome"], "cancelled");
}

#[tokio::test]
async fn both_fork_and_delete_are_required_before_forking() {
    for sessions in [
        json!({}),
        json!({"delete":{}}),
        json!({"fork":{},"close":{}}),
        json!({"fork":{},"delete":null}),
    ] {
        let Fixture {
            client, mut peer, ..
        } = initialize(sessions).await;
        let answer = client.run_ephemeral_side_question(
            opening(),
            "why?".into(),
            TIMEOUT,
            CancellationToken::new(),
            None,
        );
        assert_eq!(answer.now_or_never(), Some(REFUSED));
        assert_eq!(peer.sync("no-fork").await.unwrap()["id"], "no-fork");
    }
}

#[tokio::test]
async fn inline_question_intercepts_callbacks_and_always_deletes_the_disposable_child() {
    for expected in [
        Reply::Answered {
            text: "one two".into(),
        },
        CANCELLED,
        TIMED_OUT,
        PROVIDER_FAILED,
    ] {
        let Fixture {
            client,
            mut peer,
            clock,
            sink,
        } = fixture().await;
        let (hooks, mut events) = custody(true);
        let cancel = CancellationToken::new();
        let mut question = Box::pin(client.run_ephemeral_side_question(
            opening(),
            "why?".into(),
            TIMEOUT,
            cancel.clone(),
            Some(hooks),
        ));
        assert!(question.as_mut().now_or_never().is_none());
        let fork = fork_request(&mut peer).await;
        respond(&mut peer, &fork, child_in("bypassPermissions")).await;
        let mode = child_request(&mut peer, "session/set_mode").await;
        assert_eq!(events.try_recv().unwrap(), "record");
        assert_eq!(mode["params"]["modeId"], "plan");
        respond(&mut peer, &mode, json!({})).await;
        let prompt = child_request(&mut peer, "session/prompt").await;
        let blocks = prompt["params"]["prompt"].as_array().unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0]["type"], "text");
        assert_eq!(blocks[0]["text"], "why?");
        for (kind, text) in [
            ("agent_message_chunk", "one "),
            ("agent_thought_chunk", "hidden"),
            ("agent_message_chunk", "two"),
        ] {
            peer.send(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"child","update":{"sessionUpdate":kind,"content":{"type":"text","text":text}}}})).await.unwrap();
        }
        assert_permission_declined(&mut peer).await;
        match &expected {
            Reply::Answered { .. } => {
                respond(&mut peer, &prompt, json!({"stopReason":"end_turn"})).await
            }
            Reply::Failed {
                reason: Failure::ProviderFailed,
            } => reject(&mut peer, &prompt).await,
            _ => {
                if expected == TIMED_OUT {
                    clock.advance(TIMEOUT).unwrap();
                } else {
                    cancel.cancel();
                }
                child_request(&mut peer, "session/cancel").await;
            }
        }
        let delete = child_request(&mut peer, "session/delete").await;
        assert!(events.try_recv().is_err());
        respond(&mut peer, &delete, json!({})).await;
        assert_eq!(question.await, expected);
        assert_eq!(events.recv().await, Some("clear"));
        assert_eq!(sink.0.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn missing_plan_failed_mode_change_or_failed_custody_delete_without_prompting() {
    let mut no_plan = child_in("bypassPermissions");
    no_plan["modes"]["availableModes"] = json!([{"id":"bypassPermissions","name":"Full access"}]);
    for (response, recorded, expected) in [
        (json!({"sessionId":"child"}), true, REFUSED),
        (no_plan, true, REFUSED),
        (child_in("bypassPermissions"), true, PROVIDER_FAILED),
        (child_in("bypassPermissions"), false, PROVIDER_FAILED),
    ] {
        let Fixture {
            client, mut peer, ..
        } = fixture().await;
        let (hooks, mut events) = custody(recorded);
        let mut question = Box::pin(client.run_ephemeral_side_question(
            opening(),
            "why?".into(),
            TIMEOUT,
            CancellationToken::new(),
            Some(hooks),
        ));
        assert!(question.as_mut().now_or_never().is_none());
        let fork = fork_request(&mut peer).await;
        respond(&mut peer, &fork, response).await;
        if recorded && expected == PROVIDER_FAILED {
            let mode = child_request(&mut peer, "session/set_mode").await;
            assert_eq!(mode["params"]["modeId"], "plan");
            reject(&mut peer, &mode).await;
        }
        let delete = child_request(&mut peer, "session/delete").await;
        assert_eq!(events.try_recv().unwrap(), "record");
        respond(&mut peer, &delete, json!({})).await;
        assert_eq!(question.await, expected);
        assert_eq!(events.try_recv().unwrap(), "clear");
        assert_eq!(peer.sync("no-prompt").await.unwrap()["id"], "no-prompt");
    }
}

#[tokio::test]
async fn stalled_fork_releases_caller_and_late_child_is_recorded_then_deleted() {
    for expected in [TIMED_OUT, CANCELLED] {
        let Fixture {
            client,
            mut peer,
            clock,
            ..
        } = fixture().await;
        let (hooks, mut events) = custody(true);
        let cancel = CancellationToken::new();
        let mut question = Box::pin(client.run_ephemeral_side_question(
            opening(),
            "why?".into(),
            TIMEOUT,
            cancel.clone(),
            Some(hooks),
        ));
        assert!(question.as_mut().now_or_never().is_none());
        let fork = fork_request(&mut peer).await;
        if expected == TIMED_OUT {
            clock.advance(TIMEOUT).unwrap();
        } else {
            cancel.cancel();
        }
        assert_eq!(question.now_or_never(), Some(expected));
        assert!(events.try_recv().is_err());
        respond(&mut peer, &fork, child_in("bypassPermissions")).await;
        child_request(&mut peer, "session/cancel").await;
        let delete = child_request(&mut peer, "session/delete").await;
        assert_eq!(events.try_recv().unwrap(), "record");
        respond(&mut peer, &delete, json!({})).await;
        assert_eq!(events.recv().await, Some("clear"));
    }
}

#[tokio::test]
async fn mode_and_delete_share_the_fork_deadline_and_late_callbacks_stay_private() {
    for stall_mode in [true, false] {
        let Fixture {
            client,
            mut peer,
            clock,
            sink,
        } = fixture().await;
        let (hooks, mut events) = custody(true);
        let mut question = Box::pin(client.run_ephemeral_side_question(
            opening(),
            "why?".into(),
            TIMEOUT,
            CancellationToken::new(),
            Some(hooks),
        ));
        assert!(question.as_mut().now_or_never().is_none());
        let fork = fork_request(&mut peer).await;
        clock.advance(Duration::from_secs(59)).unwrap();
        respond(
            &mut peer,
            &fork,
            child_in(if stall_mode {
                "bypassPermissions"
            } else {
                "plan"
            }),
        )
        .await;
        let held_delete = if stall_mode {
            child_request(&mut peer, "session/set_mode").await;
            None
        } else {
            let prompt = child_request(&mut peer, "session/prompt").await;
            respond(&mut peer, &prompt, json!({"stopReason":"end_turn"})).await;
            Some(child_request(&mut peer, "session/delete").await)
        };
        assert_eq!(events.try_recv().unwrap(), "record");
        assert!(question.as_mut().now_or_never().is_none());
        clock.advance(Duration::from_secs(1)).unwrap();
        assert_eq!(question.now_or_never(), Some(TIMED_OUT));
        child_request(&mut peer, "session/cancel").await;
        let delete = match held_delete {
            Some(request) => request,
            None => child_request(&mut peer, "session/delete").await,
        };
        assert_permission_declined(&mut peer).await;
        assert_eq!(sink.0.load(Ordering::SeqCst), 0);
        assert!(events.try_recv().is_err());
        if stall_mode {
            reject(&mut peer, &delete).await;
            assert_eq!(events.recv().await, None);
        } else {
            respond(&mut peer, &delete, json!({})).await;
            assert_eq!(events.recv().await, Some("clear"));
        }
    }
}

#[tokio::test]
async fn recovery_deletion_requires_a_successful_agent_reply() {
    let Fixture {
        client, mut peer, ..
    } = fixture().await;
    for accepted in [true, false] {
        let (deleted, ()) = tokio::join!(client.delete_session_transcript("child".into()), async {
            let request = child_request(&mut peer, "session/delete").await;
            if accepted {
                respond(&mut peer, &request, json!({})).await;
            } else {
                reject(&mut peer, &request).await;
            }
        });
        assert_eq!(deleted, accepted);
    }
}
