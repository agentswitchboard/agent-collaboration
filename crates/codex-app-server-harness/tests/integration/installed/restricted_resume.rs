//! Reopen the same on-disk thread in a different real app-server process.
use super::{
    Binding, Events, Frames, GateLookup, NativeChild, Provider, find_reply, id, launch, model,
    native_inputs, prepare_home, receipt, record_wire,
};
use crate::fixture::Policy;
use codex_app_server_harness::{
    CodexConfigFuture, CodexThreadConfigurator, CodexThreadLaunchConfig,
};
use futures_util::{SinkExt, StreamExt};
use router_clock::ManualClock;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use switchboard_harness_contracts::{
    ConnectionEpoch, HarnessProvider, HarnessSessionId, LoadAttempt, OpenAccess, OpenRequest,
    OpenSetup, OpeningFact, OwnerAddress, OwnerIncarnation, RestoreVia, RunAttempt,
    SessionGeneration, SessionWorkRoots,
};
use tokio::net::{UnixListener, UnixStream};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

const PROFILE: &str = "router-write-restricted";

// The managed child owns network access. Its default sandbox deliberately differs
// from the saved grant, so losing the grant is observable on cold resume.
const CHILD_CONFIG: &[&str] = &[
    "-c",
    "sandbox_mode=\"workspace-write\"",
    "-c",
    "permissions.router-write-restricted.extends=\":read-only\"",
    "-c",
    "permissions.router-write-restricted.network.enabled=true",
];

struct RestrictedProfile;

impl CodexThreadConfigurator for RestrictedProfile {
    fn configure<'a>(&'a self, setup: &'a OpenSetup) -> CodexConfigFuture<'a> {
        Box::pin(async move {
            assert_eq!(setup.requested_access, Some(OpenAccess::WriteRestricted));
            Ok(CodexThreadLaunchConfig {
                config: serde_json::Map::from_iter([
                    ("default_permissions".into(), json!(PROFILE)),
                    (
                        format!("permissions.{PROFILE}.extends"),
                        json!(":read-only"),
                    ),
                    (format!("permissions.{PROFILE}.filesystem"), json!({})),
                ]),
                approvals_reviewer: "auto_review".into(),
            })
        })
    }
}

fn assert_restricted(result: &Value, reviewer: &str) {
    assert_eq!(result["sandbox"]["type"], "readOnly");
    assert_eq!(result["sandbox"]["networkAccess"], true);
    assert_eq!(result["activePermissionProfile"]["id"], PROFILE);
    assert_eq!(result["approvalPolicy"], "on-request");
    assert_eq!(result["approvalsReviewer"], reviewer);
}

async fn next_frame(peer: &mut WebSocketStream<UnixStream>) -> Value {
    let frame = peer.next().await.unwrap().unwrap();
    serde_json::from_str(frame.to_text().unwrap()).unwrap()
}

async fn call(
    peer: &mut WebSocketStream<UnixStream>,
    sequence: u64,
    method: &str,
    params: Value,
) -> Value {
    let request_id = id(sequence).to_string();
    let request = json!({"id":request_id, "method":method, "params":params});
    peer.send(Message::Text(request.to_string().into()))
        .await
        .unwrap();
    loop {
        let frame = next_frame(peer).await;
        if frame["id"] == request_id {
            assert!(
                frame.get("error").is_none(),
                "{method} failed: {:?}",
                frame["error"]
            );
            return frame["result"].clone();
        }
    }
}

async fn seed_legacy_thread(socket: &Path, cwd: &Path) -> String {
    let stream = UnixStream::connect(socket).await.unwrap();
    let (mut peer, _) = tokio_tungstenite::client_async("ws://localhost/", stream)
        .await
        .unwrap();
    call(
        &mut peer,
        71,
        "initialize",
        json!({
            "clientInfo":{"name":"codex_router","version":"0.1.281"},
            "capabilities":{"experimentalApi":true}
        }),
    )
    .await;
    peer.send(Message::Text(
        json!({"method":"initialized"}).to_string().into(),
    ))
    .await
    .unwrap();
    let created = call(
        &mut peer,
        72,
        "thread/start",
        json!({
            "cwd":cwd, "approvalPolicy":"on-request", "approvalsReviewer":"user",
            "permissions":PROFILE, "ephemeral":false
        }),
    )
    .await;
    assert_restricted(&created, "user");
    let thread = created["thread"]["id"].as_str().unwrap().to_owned();
    // A fresh thread without a first turn has no persisted rollout to load.
    let input = json!([{"type":"text","text":"M5C-contract legacy","text_elements":[]}]);
    let started = call(
        &mut peer,
        73,
        "turn/start",
        json!({"threadId":thread,"input":input}),
    )
    .await;
    loop {
        let frame = next_frame(&mut peer).await;
        if frame["method"] == "turn/completed" {
            assert_eq!(frame["params"]["threadId"], thread);
            assert_eq!(frame["params"]["turn"]["id"], started["turn"]["id"]);
            assert_eq!(frame["params"]["turn"]["status"], "completed");
            break;
        }
    }
    call(
        &mut peer,
        74,
        "thread/unsubscribe",
        json!({"threadId":thread}),
    )
    .await;
    thread
}

async fn restore_thread(relay: &Path, cwd: &Path, thread: &str, frames: &Frames) {
    let socket_path = relay.to_owned();
    let clock = Arc::new(ManualClock::new("2026-12-30T00:00:00Z".parse().unwrap()));
    let mut inputs = native_inputs(
        Arc::new(GateLookup(move || {
            Some(NativeChild {
                epoch: id(80),
                socket_path: socket_path.clone(),
                retirement: CancellationToken::new(),
            })
        })),
        Arc::new(|_, _| false),
        clock,
        std::iter::empty(),
    );
    inputs.thread_configurator = Some(Arc::new(RestrictedProfile));
    let tasks = TaskTracker::new();
    let provider = Provider::new(inputs, Arc::new(Policy), Arc::new(|_| None), tasks.clone());
    let owner = OwnerAddress {
        incarnation: OwnerIncarnation(id(81)),
        connection_epoch: ConnectionEpoch(id(82)),
    };
    let mut binding: Box<Binding> = provider.bind(owner, Arc::new(Events));
    let run = RunAttempt {
        generation: SessionGeneration::from_number(1),
        attempt: LoadAttempt(id(83)),
    };
    let (reply, opening) = receipt();
    binding
        .open(
            OpenRequest::Restore {
                recreate_if_empty: false,
                owner,
                run,
                via: RestoreVia::Load,
                session: HarnessSessionId(thread.to_owned()),
                setup: OpenSetup {
                    cwd: cwd.into(),
                    requested_access: Some(OpenAccess::WriteRestricted),
                    work_roots: SessionWorkRoots {
                        router_auto: true,
                        ..Default::default()
                    },
                    scratch_folder: None,
                    mcp_session_auth: None,
                },
                requested_model: None,
                requested_effort: None,
                requested_mode: Some("auto".into()),
            },
            reply,
            Arc::new(Events),
            Box::pin(std::future::pending()),
        )
        .unwrap();
    assert!(
        matches!(opening.await.unwrap(), OpeningFact::Restored{run:observed,..} if observed==run)
    );
    binding.retire(run.generation);
    drop(binding);
    tasks.close();
    tasks.wait().await;

    let frames = frames.lock().unwrap();
    let (params, response) = find_reply(&frames, "thread/resume");
    assert_eq!(params["threadId"], thread);
    assert_eq!(params["permissions"], PROFILE);
    assert_eq!(params["config"]["default_permissions"], PROFILE);
    assert!(params.get("sandbox").is_none());
    assert_eq!(params["approvalsReviewer"], "auto_review");
    assert_eq!(response["result"]["thread"]["id"], thread);
    assert_restricted(&response["result"], "auto_review");
    eprintln!(
        "cold resume: router-write-restricted, readOnly, networkAccess=true, reviewer user -> auto_review"
    );
}

#[tokio::test]
#[ignore = "requires codex-cli 0.179.0 and a permitted private Unix socket"]
async fn installed_cold_resume_keeps_restricted_access_and_upgrades_the_reviewer() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let provider = model(prepare_home(root.path()).await);
    tokio::pin!(provider);
    let cwd = root.path().join("work");
    let endpoint = root.path().join("s");
    let before = endpoint.join("legacy");
    let mut first = launch(root.path(), &before, CHILD_CONFIG).await;
    let thread = tokio::select! {
        status = first.wait() => panic!("legacy app-server exited early: {status:?}"),
        () = &mut provider => panic!("standin exited"),
        thread = seed_legacy_thread(&before,&cwd) => thread,
    };
    first.kill().await.unwrap();

    let after = endpoint.join("restarted");
    let mut second = launch(root.path(), &after, CHILD_CONFIG).await;
    let relay = endpoint.join("observed");
    let wire = UnixListener::bind(&relay).unwrap();
    let frames = Frames::default();
    tokio::select! {
        status = second.wait() => panic!("restarted app-server exited early: {status:?}"),
        () = &mut provider => panic!("standin exited"),
        () = record_wire(wire,&after,frames.clone()) => panic!("wire recorder exited"),
        () = restore_thread(&relay,&cwd,&thread,&frames) => {}
    }
    second.kill().await.unwrap();
}
