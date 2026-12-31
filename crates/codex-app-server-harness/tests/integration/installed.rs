//! The real Unix listener, with a private home and a scripted Responses provider.
#![cfg(unix)]
mod restricted_resume;

use super::fixture::{Events, Provider, id, prompt, provider, receipt};
use codex_app_server_harness::UnixConnector;
use codex_app_server_harness::runtime::{
    CodexRuntimeControls, GateLookup, NativeChild, native_inputs,
};
use futures_util::{SinkExt, StreamExt};
use provider_session_machines::harness_lifecycle::SessionHarnessPayloads;
use router_clock::{ManualClock, RuntimeClock};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use switchboard_harness_contracts::{
    AcceptedRunSettings, ActivationSetup, AuthorizationTarget, ConnectionEpoch, CreateAttempt,
    CreateRegistration, CreatedSetupFact, DispatchAuthorization, DispatchResult, ExactTurn,
    ForkOpening, ForkReply, HarnessContent, HarnessProvider, HarnessSessionId, InputId,
    OpenRequest, OpenSetup, OpeningFact, OwnerAddress, OwnerHarnessBinding, OwnerIncarnation,
    PromptContent, RequestedProviderSettings, SessionGeneration, SessionWorkRoots, StopReason,
    TransportRun, TurnId, TurnMembership, WireOutcome, WorkReply,
};
use switchboard_session_payloads::side_question::SideQuestionReply;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

async fn model(listener: TcpListener) {
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        let responds = line.starts_with("POST /v1/responses ");
        let mut length = 0;
        loop {
            line.clear();
            assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
            if line.trim().is_empty() {
                break;
            }
            if let Some(bytes) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = bytes.trim().parse::<usize>().unwrap()
            }
        }
        assert!(length <= 16 * 1024 * 1024);
        let mut body = vec![0; length];
        socket.read_exact(&mut body).await.unwrap();
        if !responds {
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
            continue;
        }
        let body: Value = serde_json::from_slice(&body).unwrap();
        let input = body["input"].to_string();
        assert!(input.contains("M5C-contract"));
        if input.contains("M5C-contract prime") && !input.contains("M5C-contract side") {
            assert_eq!(body["model"], "gpt-5.5");
            assert_eq!(body["reasoning"]["effort"], "medium");
            assert!(input.contains("Plan Mode"));
            assert!(input.contains("input_image"));
        }
        let answer = if input.contains("M5C-contract side") {
            "M5C-side-reply"
        } else {
            "M5C-reply"
        };
        let item = json!({
            "id":id(12), "type":"message", "status":"completed", "role":"assistant",
            "content":[{"type":"output_text","text":answer}]
        });
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        for event in [
            json!({"type":"response.created","response":{"id":id(13),"status":"in_progress","output":[]}}),
            json!({"type":"response.output_item.done","output_index":0,"item":item}),
            json!({"type":"response.completed","response":{"id":id(13),"status":"completed","output":[item],"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}}),
        ] {
            let kind = event["type"].as_str().unwrap();
            socket
                .write_all(format!("event: {kind}\ndata: {event}\n\n").as_bytes())
                .await
                .unwrap();
        }
        socket.shutdown().await.unwrap();
    }
}

async fn prepare_home(root: &Path) -> TcpListener {
    let home = root.join("codex");
    let cwd = root.join("work");
    for dir in [&home, &cwd, &root.join("s"), &root.join("tmp")] {
        std::fs::create_dir(dir).unwrap()
    }
    let skill = home.join("skills/m5c-test");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: m5c-test\ndescription: Fixture skill.\n---\nRead fixture context.\n",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let config = format!(
        r#"model = "gpt-5.5"
model_provider = "standin"
approval_policy = "on-request"
sandbox_mode = "workspace-write"
[model_providers.standin]
name = "Scripted"
base_url = "http://{addr}/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
[projects.{cwd:?}]
trust_level = "trusted"
"#
    );
    std::fs::write(home.join("config.toml"), config).unwrap();
    listener
}

async fn launch(root: &Path, path: &Path, overrides: &[&str]) -> tokio::process::Child {
    let temp = root.join("tmp");
    let home = root.join("codex");
    let cwd = root.join("work");
    let mut command = Command::new("codex");
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", root)
        .env("CODEX_HOME", &home)
        .env("TMPDIR", &temp)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let version = command.as_std().get_program().to_os_string();
    let output = Command::new(&version)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", root)
        .env("CODEX_HOME", &home)
        .env("TMPDIR", &temp)
        .arg("--version")
        .output()
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "codex-cli 0.179.0"
    );
    let mut child = command
        .args(overrides)
        .args([
            "app-server",
            "--listen",
            &format!("unix://{}", path.display()),
        ])
        .spawn()
        .unwrap();
    while !path.exists() {
        assert!(child.try_wait().unwrap().is_none());
        tokio::task::yield_now().await;
    }
    child
}

#[tokio::test]
#[ignore = "requires codex-cli 0.179.0 and a permitted private Unix socket"]
async fn installed_program_uses_the_scripted_provider() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let listener = prepare_home(root.path()).await;
    let cwd = root.path().join("work");
    let endpoint = root.path().join("s");
    let path = endpoint.join("rpc");
    let mut child = launch(root.path(), &path, &[]).await;
    let clock: Arc<dyn RuntimeClock> =
        Arc::new(ManualClock::new("2026-12-30T00:00:00Z".parse().unwrap()));
    let tasks = TaskTracker::new();
    let relay = endpoint.join("observed");
    let listener_socket = tokio::net::UnixListener::bind(&relay).unwrap();
    let frames = Arc::new(Mutex::new(Vec::new()));
    let client = provider(
        Arc::new(UnixConnector),
        path.clone(),
        clock.clone(),
        tasks.clone(),
    );
    let observed = provider(
        Arc::new(UnixConnector),
        relay.clone(),
        clock.clone(),
        tasks.clone(),
    );
    let controls = CodexRuntimeControls::new(native_inputs(
        Arc::new(GateLookup(move || {
            Some(NativeChild {
                epoch: id(11),
                socket_path: relay.clone(),
                retirement: CancellationToken::new(),
            })
        })),
        Arc::new(|_, _| false),
        clock,
        std::iter::empty(),
    ));
    tokio::select! {
        status = child.wait() => panic!("Codex app-server exited early: {status:?}"),
        () = model(listener) => panic!("standin exited"),
        () = record_wire(listener_socket,&path,frames.clone()) => panic!("wire recorder exited"),
        () = async {
            prompt(&client,cwd.clone()).await;
            drive_installed(&observed,&controls,&cwd,&frames).await;
            tasks.close();
            tasks.wait().await;
        } => {}
    }
    child.kill().await.unwrap();
}

type Frames = Arc<Mutex<Vec<Value>>>;

// Forward unchanged frames in both directions. A successful RPC acknowledgement alone
// cannot establish that compaction finished, or that a side fork was ephemeral.
async fn record_wire(listener: tokio::net::UnixListener, path: &Path, frames: Frames) {
    let mut peers = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            Some(joined) = peers.join_next() => joined.unwrap(),
            accepted = listener.accept() => {
                let (client, _) = accepted.unwrap();
                let upstream = tokio::net::UnixStream::connect(path).await.unwrap();
                peers.spawn(forward_frames(client, upstream, frames.clone()));
            }
        }
    }
}

async fn forward_frames(
    client: tokio::net::UnixStream,
    upstream: tokio::net::UnixStream,
    log: Frames,
) {
    let mut client = tokio_tungstenite::accept_async(client).await.unwrap();
    let (mut server, _) = tokio_tungstenite::client_async("ws://localhost/", upstream)
        .await
        .unwrap();
    loop {
        let (frame, writer) = tokio::select! {
            frame = client.next() => (frame, &mut server),
            frame = server.next() => (frame, &mut client),
        };
        let Some(Ok(frame)) = frame else { break };
        if let Message::Text(text) = &frame {
            log.lock()
                .unwrap()
                .push(serde_json::from_str(text).unwrap());
        }
        if writer.send(frame).await.is_err() {
            break;
        }
    }
}

type Binding = dyn OwnerHarnessBinding<SessionHarnessPayloads<()>>;
async fn dispatch(
    binding: &mut Binding,
    run: TransportRun,
    sequence: u64,
    content: HarnessContent<'_>,
) -> String {
    let turn = TurnId(id(50 + sequence));
    binding.set_scope(TurnMembership::Provisional {
        run: run.generation,
        turn,
    });
    let lease = binding
        .install_approval_lease_before_offer(ExactTurn { run, turn }, ())
        .unwrap();
    let auth = DispatchAuthorization {
        incarnation: run.incarnation,
        run: run.generation,
        input_id: InputId::new(id(60 + sequence).to_string()).unwrap(),
        authorization_seq: sequence,
        target: AuthorizationTarget::NewTurn,
    };
    let (reply, finished) = receipt();
    binding
        .offer_prompt(auth.clone(), turn, content, reply)
        .unwrap();
    assert_eq!(
        binding.hand_over(&auth, &mut || true),
        Ok(DispatchResult::Taken(auth.clone()))
    );
    let WorkReply::Dispatch(DispatchResult::PromptFinished {
        authorization,
        outcome: WireOutcome::Confirmed(done),
    }) = finished.await.unwrap()
    else {
        panic!("Codex did not confirm the turn");
    };
    assert_eq!(authorization, auth);
    assert_eq!(done.stop_reason, StopReason::EndTurn);
    drop(lease);
    binding.set_scope(TurnMembership::End {
        run: run.generation,
        turn,
    });
    done.response
}

async fn drive_installed(
    provider: &Provider,
    controls: &CodexRuntimeControls,
    cwd: &Path,
    frames: &Frames,
) {
    let owner = OwnerAddress {
        incarnation: OwnerIncarnation(id(40)),
        connection_epoch: ConnectionEpoch(id(41)),
    };
    let mut binding: Box<Binding> = provider.bind(owner, Arc::new(Events));
    let attempt = CreateAttempt(id(42));
    let setup = OpenSetup {
        cwd: cwd.into(),
        requested_access: Some(switchboard_harness_contracts::OpenAccess::WorkspaceWrite),
        work_roots: SessionWorkRoots::default(),
        scratch_folder: None,
        mcp_session_auth: None,
    };
    let (reply, created) = receipt();
    binding
        .open(
            OpenRequest::Create {
                owner,
                attempt,
                registration: CreateRegistration::Standalone,
                setup: setup.clone(),
                requested: RequestedProviderSettings {
                    model: Some("gpt-5.5".into()),
                    effort: Some("medium".into()),
                    mode: Some("plan".into()),
                    ..Default::default()
                },
            },
            reply,
            Arc::new(Events),
            Box::pin(std::future::pending()),
        )
        .unwrap();
    let OpeningFact::Created { session, .. } = created.await.unwrap() else {
        panic!("Codex did not create the requested session")
    };
    let (reply, configured) = receipt();
    binding
        .configure_created(attempt, reply, Box::pin(std::future::pending()))
        .unwrap();
    let CreatedSetupFact::Configured { report, .. } = configured.await.unwrap() else {
        panic!("Codex did not return settings")
    };
    assert_eq!(report.effective_settings.model.as_deref(), Some("gpt-5.5"));
    assert_eq!(report.effective_settings.effort.as_deref(), Some("medium"));
    assert_eq!(report.effective_settings.mode.as_deref(), Some("plan"));
    for mode in ["default", "plan"] {
        assert!(
            report
                .catalogue
                .modes
                .iter()
                .any(|choice| choice.value == mode)
        );
    }
    let run = TransportRun {
        incarnation: owner.incarnation,
        generation: SessionGeneration::from_number(1),
    };
    binding
        .activate(
            ActivationSetup::Created {
                attempt,
                generation: run.generation,
            },
            AcceptedRunSettings {
                catalogue: report.catalogue,
                router_auto_requested: false,
            },
            Arc::new(Events),
            Box::pin(std::future::pending()),
        )
        .unwrap();

    let image = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let input = [
        PromptContent::text("M5C-contract prime".to_owned()).unwrap(),
        PromptContent::image("image/png".into(), image.into(), None).unwrap(),
    ];
    let answer = dispatch(&mut *binding, run, 1, HarnessContent::Input(&input)).await;
    assert_eq!(answer, "M5C-reply");
    verify_discovery(&frames.lock().unwrap(), image);
    let open = || ForkOpening {
        cut_message_id: None,
        parent: session.clone(),
        setup: setup.clone(),
        mode: "plan".into(),
    };
    let ForkReply::Created(child) = controls.fork_session(open()).await else {
        panic!("Codex did not fork")
    };
    assert_ne!(child, session);
    assert!(controls.discard_fork(child.0.clone()).await);
    {
        let frames = frames.lock().unwrap();
        let (params, fork) = find_reply(&frames, "thread/fork");
        assert_eq!(params["threadId"], session.0);
        assert_eq!(fork["result"]["thread"]["id"], child.0);
        assert_eq!(fork["result"]["thread"]["ephemeral"], false);
        assert!(fork["result"]["thread"]["path"].is_string());
        let (params, archived) = find_reply(&frames, "thread/archive");
        assert_eq!(params["threadId"], child.0);
        assert_eq!(archived["result"], json!({}));
    }
    let (forked, got_fork) = tokio::sync::oneshot::channel();
    let (deleted, got_delete) = tokio::sync::oneshot::channel();
    let side_start = frames.lock().unwrap().len();
    let side = controls
        .run_ephemeral_side_question(
            open(),
            "M5C-contract side".into(),
            Duration::from_secs(30),
            CancellationToken::new(),
            Box::new(move |child| Box::pin(async move { forked.send(child).is_ok() })),
            Box::new(move |child| Box::pin(async move { deleted.send(child).is_ok() })),
        )
        .await;
    assert_eq!(
        side,
        SideQuestionReply::Answered {
            text: "M5C-side-reply".into()
        }
    );
    let ephemeral = got_fork.await.unwrap();
    assert_ne!(ephemeral, session.0);
    assert_eq!(got_delete.await.unwrap(), ephemeral);
    verify_side(&frames.lock().unwrap()[side_start..], &ephemeral);
    let before = frames.lock().unwrap().len();
    dispatch(&mut *binding, run, 2, HarnessContent::Compaction(&[])).await;
    verify_compaction(&frames.lock().unwrap()[before..], &session);
    binding.retire(run.generation);
}

fn find_reply<'a>(frames: &'a [Value], method: &str) -> (&'a Value, &'a Value) {
    let request = frames
        .iter()
        .find(|frame| frame["method"] == method)
        .unwrap();
    let reply = frames
        .iter()
        .find(|frame| frame["id"] == request["id"] && frame.get("method").is_none())
        .unwrap();
    (&request["params"], reply)
}

fn verify_discovery(frames: &[Value], image: &str) {
    let (_, models) = find_reply(frames, "model/list");
    assert!(
        models["result"]["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "gpt-5.5")
    );
    let (_, modes) = find_reply(frames, "collaborationMode/list");
    assert!(
        modes["result"]["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["mode"] == "plan")
    );
    let (_, skills) = find_reply(frames, "skills/list");
    assert!(
        skills["result"]["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["skills"]
                .as_array()
                .unwrap()
                .iter()
                .any(|skill| skill["name"] == "m5c-test" && skill["enabled"] == true))
    );
    let (turn, _) = find_reply(frames, "turn/start");
    assert_eq!(turn["approvalsReviewer"], "auto_review");
    assert_eq!(turn["model"], "gpt-5.5");
    assert_eq!(turn["effort"], "medium");
    assert_eq!(turn["collaborationMode"]["mode"], "plan");
    assert_eq!(
        turn["collaborationMode"]["settings"]["reasoning_effort"],
        "medium"
    );
    assert_eq!(
        turn["input"][1]["url"],
        format!("data:image/png;base64,{image}")
    );
    eprintln!(
        "live model/list + collaborationMode/list + skills/list, plan with medium effort and PNG confirmed"
    );
}

fn verify_side(frames: &[Value], id: &str) {
    let fork = frames
        .iter()
        .find(|f| f["result"]["thread"]["id"] == id)
        .unwrap();
    assert_eq!(fork["result"]["thread"]["ephemeral"], true);
    assert!(fork["result"]["thread"]["path"].is_null());
    assert_eq!(fork["result"]["sandbox"]["type"], "readOnly");
    assert_eq!(fork["result"]["approvalPolicy"], "never");
    let methods = frames
        .iter()
        .filter(|f| f["params"]["threadId"] == id && f.get("id").is_some())
        .map(|f| f["method"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        methods,
        ["turn/start", "thread/unsubscribe", "thread/archive"]
    );
    let (_, archived) = find_reply(frames, "thread/archive");
    assert!(
        archived["result"] == json!({})
            || (archived["error"]["code"] == -32600
                && archived["error"]["message"]
                    .as_str()
                    .is_some_and(|msg| msg.contains("no rollout")))
    );
    eprintln!(
        "live whole fork archived, ephemeral fork readOnly/never answered separately, cleanup archive error code {:?}",
        archived["error"]["code"].as_i64()
    );
}

fn verify_compaction(frames: &[Value], session: &HarnessSessionId) {
    let (params, reply) = find_reply(frames, "thread/compact/start");
    assert_eq!(params["threadId"], session.0);
    assert_eq!(reply["result"], json!({}));
    let mut order = Vec::new();
    let mut started = None;
    for frame in frames {
        if frame == reply {
            order.push("acknowledged");
        }
        let params = &frame["params"];
        if params["threadId"] != session.0 {
            continue;
        }
        match frame["method"].as_str() {
            Some("turn/started") => {
                started = Some(params["turn"]["id"].as_str().unwrap());
                order.push("started");
            }
            Some("item/completed") if params["item"]["type"] == "contextCompaction" => {
                assert_eq!(started, params["turnId"].as_str());
                order.push("contextCompaction");
            }
            Some("turn/completed") => {
                assert_eq!(started, params["turn"]["id"].as_str());
                assert_eq!(params["turn"]["status"], "completed");
                order.push("completed");
            }
            _ => {}
        }
    }
    assert_eq!(
        order,
        ["acknowledged", "started", "contextCompaction", "completed"]
    );
    eprintln!(
        "live compact acknowledged with empty object, then turn/started, contextCompaction, turn/completed before settlement"
    );
}
