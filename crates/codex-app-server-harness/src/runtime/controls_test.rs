use super::CodexRuntimeControls;
use crate::{
    ByteStream, ConnectFuture, ConnectionInputs, SocketConnector,
    runtime::{GateLookup, NativeChild},
};
use futures_util::{SinkExt, StreamExt};
use router_clock::ManualClock;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use switchboard_harness_contracts::{
    ForkOpening, ForkReply, HarnessSessionId, OpenAccess, OpenSetup, SessionWorkRoots,
};
use switchboard_session_payloads::side_question::{
    SideQuestionFailureReason as Reason, SideQuestionReply as Reply,
};
use tokio::io::DuplexStream;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const PARENT: &str = "01900000-0000-7000-8000-000000000101";
const CHILD: &str = "01900000-0000-7000-8000-000000000102";
const TURN: &str = "01900000-0000-7000-8000-000000000103";

fn command_request(id: u64, thread: &str) -> Value {
    json!({"id":id,"method":"item/commandExecution/requestApproval","params":{
        "threadId":thread,"turnId":TURN,"itemId":format!("item-{id}"),
        "command":"echo fixture","cwd":"/project","startedAtMs":1
    }})
}

fn opening() -> ForkOpening {
    ForkOpening {
        parent: HarnessSessionId(PARENT.into()),
        mode: "default".into(),
        cut_message_id: None,
        setup: OpenSetup {
            requested_access: Some(OpenAccess::WorkspaceWrite),
            cwd: "/project".into(),
            work_roots: SessionWorkRoots {
                roots: vec!["/work".into()],
                router_auto: false,
            },
            scratch_folder: None,
            mcp_session_auth: None,
        },
    }
}

struct Pipes(Mutex<Vec<DuplexStream>>);
impl SocketConnector for Pipes {
    fn connect<'a>(&'a self, _: &'a Path) -> ConnectFuture<'a> {
        Box::pin(async move {
            let stream: Box<dyn ByteStream> = Box::new(self.0.lock().unwrap().pop().unwrap());
            Ok(stream)
        })
    }
}

fn fixture<const N: usize>() -> (CodexRuntimeControls, Arc<ManualClock>, [DuplexStream; N]) {
    let clock = Arc::new(ManualClock::new("2026-12-30T12:00:00Z".parse().unwrap()));
    let mut clients = Vec::new();
    let servers = std::array::from_fn(|_| {
        let (client, server) = tokio::io::duplex(65536);
        clients.push(client);
        server
    });
    clients.reverse();
    let next = AtomicU64::new(10);
    let inputs = ConnectionInputs {
        thread_configurator: None,
        clock: clock.clone(),
        legacy_turn_owned: None,
        workspace: None,
        person: None,
        mcp_servers: Vec::new(),
        next_id: Arc::new(move || {
            Uuid::from_u128(
                0x01900000000070008000000000000000
                    | u128::from(next.fetch_add(1, Ordering::Relaxed)),
            )
        }),
        lookup: Arc::new(GateLookup(|| {
            Some(NativeChild {
                epoch: Uuid::from_u128(0x01900000000070008000000000000001),
                socket_path: "/socket".into(),
                retirement: CancellationToken::new(),
            })
        })),
        connector: Arc::new(Pipes(Mutex::new(clients))),
    };
    (CodexRuntimeControls::new(inputs), clock, servers)
}

struct Peer(WebSocketStream<DuplexStream>);
impl Peer {
    async fn open(stream: DuplexStream) -> Self {
        let mut peer = Self(tokio_tungstenite::accept_async(stream).await.unwrap());
        peer.answer("initialize", json!({})).await;
        peer.read("initialized").await;
        peer
    }
    async fn read(&mut self, method: &str) -> Value {
        let frame = self.0.next().await.unwrap().unwrap();
        let value: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert_eq!(
            value["method"].as_str().unwrap_or_default(),
            method,
            "{value}"
        );
        value
    }
    async fn send(&mut self, value: Value) {
        self.0
            .send(Message::Text(value.to_string().into()))
            .await
            .unwrap();
    }
    async fn answer(&mut self, method: &str, result: Value) -> Value {
        let call = self.read(method).await;
        self.send(json!({"id":call["id"],"result":result})).await;
        call["params"].clone()
    }
}

#[tokio::test]
async fn whole_fork_uses_bounded_work_roots_and_discards_only_the_child_on_a_new_socket() {
    let (controls, _, [create, archive]) = fixture();
    let mut cut = opening();
    cut.cut_message_id = Some("message-id".into());
    assert!(matches!(
        controls.fork_session(cut).await,
        ForkReply::Unsupported
    ));
    let (result, ()) = tokio::join!(controls.fork_session(opening()), async {
        let mut peer = Peer::open(create).await;
        let params = peer
            .answer("thread/fork", json!({"thread":{"id":CHILD}}))
            .await;
        assert_eq!(
            params,
            json!({
                "threadId":PARENT,"cwd":"/project","excludeTurns":true,"ephemeral":false,
                "approvalPolicy":"on-request","approvalsReviewer":"auto_review","sandbox":"workspace-write",
                "config":{"sandbox_workspace_write":{"writable_roots":["/work"]}}
            })
        );
    });
    assert!(matches!(result,ForkReply::Created(id) if id.0==CHILD));
    let (discarded, ()) = tokio::join!(controls.discard_fork(CHILD.into()), async {
        let mut peer = Peer::open(archive).await;
        assert_eq!(
            peer.answer("thread/archive", json!({})).await,
            json!({"threadId":CHILD})
        );
    });
    assert!(discarded);
}

#[tokio::test]
async fn a_refused_fork_does_not_create_a_session_or_settle_the_parent_as_its_own_child() {
    let (controls, _, [refused, invalid]) = fixture();
    let (reply, ()) = tokio::join!(controls.fork_session(opening()), async {
        let mut peer = Peer::open(refused).await;
        let call = peer.read("thread/fork").await;
        peer.send(json!({"id":call["id"],"error":{"code":-32600,"message":"no rollout"}}))
            .await;
    });
    assert!(matches!(reply, ForkReply::Refused));
    let (reply, ()) = tokio::join!(controls.fork_session(opening()), async {
        let mut peer = Peer::open(invalid).await;
        peer.answer("thread/fork", json!({"thread":{"id":PARENT}}))
            .await;
    });
    assert!(matches!(reply, ForkReply::Lost));
}

#[derive(Clone, Copy, PartialEq)]
enum Ending {
    Answer,
    Broadcast,
    Cancel,
    Timeout,
    NoCustody,
    Writable,
    Prompting,
    Persistent,
    ArchiveFailed,
}

async fn question(ending: Ending) -> Reply {
    let (controls, clock, [stream]) = fixture();
    let cancel = CancellationToken::new();
    let budget = Duration::from_secs(30);
    let created = CancellationToken::new();
    let deleted = CancellationToken::new();
    let record = created.clone();
    let release = deleted.clone();
    let run = controls.run_ephemeral_side_question(
        opening(),
        "what changed?".into(),
        budget,
        cancel.clone(),
        Box::new(move |child| {
            Box::pin(async move {
                assert_eq!(child, CHILD);
                record.cancel();
                ending != Ending::NoCustody
            })
        }),
        Box::new(move |child| {
            Box::pin(async move {
                assert_eq!(child, CHILD);
                release.cancel();
                true
            })
        }),
    );
    let (reply, ()) = tokio::join!(run, async {
        let mut peer = Peer::open(stream).await;
        let fork = peer.read("thread/fork").await;
        if ending == Ending::Broadcast {
            // Before the fork reply there is no owned thread, even for this future id.
            peer.send(command_request(10, CHILD)).await;
        }
        let result = json!({
            "thread":{"id":CHILD,"ephemeral":ending != Ending::Persistent},
            "model":"fixture",
            "sandbox":{"type":if ending == Ending::Writable {"workspaceWrite"} else {"readOnly"}},
            "approvalPolicy":if ending == Ending::Prompting {"on-request"} else {"never"},
        });
        peer.send(json!({"id":fork["id"],"result":result})).await;
        assert_eq!(
            fork["params"],
            json!({
                "threadId":PARENT,"cwd":"/project","excludeTurns":true,"ephemeral":true,
                "approvalPolicy":"never","sandbox":"read-only"
            })
        );
        if !matches!(
            ending,
            Ending::NoCustody | Ending::Writable | Ending::Prompting | Ending::Persistent
        ) {
            peer.answer(
                "collaborationMode/list",
                json!({"data":[{"mode":"plan","name":"Plan"}]}),
            )
            .await;
            let call = peer.read("turn/start").await;
            assert!(created.is_cancelled());
            assert_eq!(call["params"]["threadId"], CHILD);
            assert_eq!(call["params"]["input"][0]["text"], "what changed?");
            assert_eq!(call["params"]["collaborationMode"]["mode"], "plan");
            assert_eq!(
                call["params"]["collaborationMode"]["settings"]["model"],
                "fixture"
            );
            if ending == Ending::Broadcast {
                // The first response must be for our own child, never a broadcast.
                peer.send(command_request(11, PARENT)).await;
                peer.send(
                    json!({"id":12,"method":"account/chatgptAuthTokens/refresh","params":{}}),
                )
                .await;
            }
            peer.send(command_request(1, CHILD)).await;
            assert_eq!(
                peer.read("").await,
                json!({"id":1,"result":{"decision":"decline"}})
            );
            peer.send(json!({"id":call["id"],"result":{"turn":{"id":TURN}}}))
                .await;
            // This second callback proves the active id has reached the reader.
            peer.send(json!({"id":2,"method":"item/permissions/requestApproval","params":{"threadId":CHILD,"turnId":TURN}})).await;
            assert_eq!(
                peer.read("").await,
                json!({"id":2,"result":{"permissions":{},"scope":"turn"}})
            );
            match ending {
                Ending::Cancel | Ending::Timeout => {
                    if ending == Ending::Cancel {
                        cancel.cancel();
                    } else {
                        clock.advance(budget).unwrap();
                    }
                    assert_eq!(
                        peer.answer("turn/interrupt", json!({})).await,
                        json!({"threadId":CHILD,"turnId":TURN})
                    );
                }
                _ => {
                    for (id, text) in [(CHILD, "answer"), (PARENT, "unrelated")] {
                        peer.send(json!({"method":"item/completed","params":{"threadId":id,"turnId":TURN,"item":{"type":"agentMessage","text":text}}})).await;
                    }
                    peer.send(json!({"method":"turn/completed","params":{"threadId":CHILD,"turn":{"id":TURN,"status":"completed","items":[]}}})).await;
                }
            }
        }
        let unsubscribe = peer.read("thread/unsubscribe").await;
        assert!(created.is_cancelled());
        assert_eq!(unsubscribe["params"], json!({"threadId":CHILD}));
        peer.send(json!({"id":unsubscribe["id"],"result":{}})).await;
        let archive = peer.read("thread/archive").await;
        assert_eq!(archive["params"], json!({"threadId":CHILD}));
        assert!(!deleted.is_cancelled());
        if ending == Ending::Persistent {
            peer.send(json!({"id":archive["id"],"result":{}})).await;
        } else if ending == Ending::ArchiveFailed {
            peer.send(json!({"id":archive["id"],"error":{"code":-32600,"message":format!("no rollout found for thread id {PARENT}")}}))
                .await;
        } else {
            peer.send(json!({"id":archive["id"],"error":{"code":-32600,"message":format!("no rollout found for thread id {CHILD}")}})).await;
        }
    });
    assert_eq!(deleted.is_cancelled(), ending != Ending::ArchiveFailed);
    reply
}

#[tokio::test]
async fn side_question_ignores_parent_and_server_wide_requests_and_declines_its_own() {
    assert_eq!(
        question(Ending::Broadcast).await,
        Reply::Answered {
            text: "answer".into()
        }
    );
}

#[tokio::test]
async fn side_question_confines_the_answer_and_rejects_callbacks_even_before_turn_start_returns() {
    assert_eq!(
        question(Ending::Answer).await,
        Reply::Answered {
            text: "answer".into()
        }
    );
}

#[tokio::test]
async fn cancelling_a_side_question_interrupts_and_releases_only_the_ephemeral_child() {
    assert_eq!(
        question(Ending::Cancel).await,
        Reply::Failed {
            reason: Reason::Cancelled
        }
    );
}

#[tokio::test]
async fn elapsed_side_question_budget_interrupts_and_cleans_up() {
    assert_eq!(
        question(Ending::Timeout).await,
        Reply::Failed {
            reason: Reason::TimedOut
        }
    );
}

#[tokio::test]
async fn refusing_custody_prevents_turn_start_and_disposes_the_fork() {
    assert_eq!(
        question(Ending::NoCustody).await,
        Reply::Failed {
            reason: Reason::EndedUnknown
        }
    );
}

#[tokio::test]
async fn archive_failure_keeps_the_child_in_custody_for_recovery() {
    assert_eq!(
        question(Ending::ArchiveFailed).await,
        Reply::Failed {
            reason: Reason::EndedUnknown
        }
    );
}

#[tokio::test]
async fn side_question_never_prompts_a_writable_approval_seeking_or_persistent_child() {
    for ending in [Ending::Writable, Ending::Prompting, Ending::Persistent] {
        assert_eq!(
            question(ending).await,
            Reply::Failed {
                reason: Reason::ProviderFailed,
            }
        );
    }
}
