use super::{
    BUSY, Fixture, HeldBindingCheckout, InternalFault, ManagedPromptOutcome, Message, OTHER,
    Outcome, Reports, ScheduledPromptTier, StreamExt, TEXT, THREAD, TURN,
    UnmaterializedBindingStore, accepted, approval, completion, json, schemas, thread,
};
#[tokio::test]
async fn router_opened_prompts_only_answer_their_own_turn_and_continue() {
    for status in ["missing", "notLoaded", "idle"] {
        let f = Fixture::new();
        let mut peer = f.approvals();
        let (task, mut server) = f.started(status).await;
        let mut unrelated = approval();
        *unrelated.pointer_mut("/params/turnId").unwrap() = json!(OTHER);
        *unrelated.get_mut("id").unwrap() = json!(1);
        server.send(unrelated).await;
        server.send(approval()).await;
        let ask = peer.asks.recv().await.unwrap();
        assert!(f.clock.active_waits().is_empty());
        peer.decide(&ask, 1);
        assert_eq!(
            server.receive().await,
            json!({"id":0,"result":{"decision":"accept"}})
        );
        server.send(completion("completed")).await;
        f.terminal(task, Outcome::TurnFinished {}).await;
    }
}

/// Codex asks every client to refresh a sign-in, and an error from the Router would end it.
#[tokio::test]
async fn a_sign_in_refresh_during_a_scheduled_turn_is_left_to_the_other_clients() {
    let f = Fixture::new();
    let mut peer = f.approvals();
    let (task, mut server) = f.started("idle").await;
    server
        .send(json!({"id":5,"method":"account/chatgptAuthTokens/refresh","params":{"reason":"unauthorized"}}))
        .await;
    server.send(completion("completed")).await;
    f.terminal(task, Outcome::TurnFinished {}).await;
    assert!(peer.asks.try_recv().is_err());
    assert!(
        !matches!(server.0.next().await, Some(Ok(Message::Text(_)))),
        "nothing was written back"
    );
}

#[tokio::test]
async fn scheduled_observer_does_not_answer_the_original_prompt_owners_request() {
    let f = Fixture::new();
    let mut peer = f.approvals();
    let registry = f.runner.holder.approvals();
    let generation = f
        .runner
        .backend
        .gate
        .acquire()
        .unwrap()
        .generation()
        .clone();
    let mut owner = registry.accept_turn(&generation, THREAD, TURN).unwrap();
    assert!(owner.handle_callback(&approval()).is_none());
    let ask = peer.asks.recv().await.unwrap();
    let (task, mut server) = f.started("idle").await;
    server.send(approval()).await;
    let mut changed = approval();
    *changed.pointer_mut("/params/command").unwrap() = json!("different");
    server.send(changed).await;
    server.unanswered("Codex request content changed").await;
    assert!(peer.asks.try_recv().is_err());
    peer.decide(&ask, 1);
    let reply = owner.try_reply().unwrap();
    assert_eq!(reply.id, json!(0));
    assert_eq!(reply.result, Ok(json!({"decision":"accept"})));
    server.send(completion("completed")).await;
    f.terminal(task, Outcome::TurnFinished {}).await;
}

#[tokio::test]
async fn held_unavailable_connection_is_finished_and_healthy_rejection_restored() {
    const FAULT: Outcome = Outcome::StartFailed {
        reason: InternalFault,
    };
    let cases = ["dead", "idle", "active", "read lost", "aborted", "stale"];
    for case in cases {
        let healthy = matches!(case, "idle" | "active");
        let f = Fixture::new();
        let mut server = f.held().await;
        let HeldBindingCheckout::Ready(mut binding) = f.runner.holder.checkout(THREAD) else {
            panic!("missing binding")
        };
        let busy = Reports::default();
        f.runner.try_execute(THREAD, TEXT, &busy).await;
        busy.check(0, &[BUSY]);
        if case == "dead" {
            server.0.close(None).await.unwrap();
            assert!(binding.connection_mut().next_message().await.is_err());
        }
        f.runner.holder.restore(*binding);
        if case == "stale" {
            let gate = &f.runner.backend.gate;
            let gen2 =
                serde_json::from_value(json!({"serviceEpoch":OTHER,"generation":2})).unwrap();
            gate.retire().unwrap();
            gate.activate(gen2, f.root.path().join("n"), Some(schemas()))
                .unwrap();
            f.check(f.spawn(), 0, &[FAULT]).await;
            assert!(!f.runner.holder.contains(THREAD));
            continue;
        }
        let task = f.spawn();
        if case == "aborted" {
            server.accept_turn(&f.reports).await;
            f.reports.accepted.notified().await;
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            assert!(!f.runner.holder.contains(THREAD));
            continue;
        }
        if case != "dead" {
            let start = server.request("turn/start").await;
            server.reject(&start, "busy").await;
            let read = server.read().await;
            if healthy {
                server.reply(&read, thread(case)).await;
            } else {
                server.0.close(None).await.unwrap();
            }
        }
        let expected = if case == "active" { BUSY } else { FAULT };
        f.check(task, 1, std::slice::from_ref(&expected)).await;
        assert_eq!(f.runner.holder.contains(THREAD), healthy);
        if healthy {
            let retry = f.spawn();
            let start = server.request("turn/start").await;
            server.reply(&start, json!({"turn":{"id":TURN}})).await;
            server.send(completion("completed")).await;
            retry.await.unwrap();
            assert!(!f.runner.holder.contains(THREAD));
            f.reports
                .check(2, &[expected, accepted(), Outcome::TurnFinished {}]);
        }
    }
}

#[tokio::test]
async fn managed_turn_on_a_fresh_or_resumed_thread_returns_the_matching_final_answer() {
    for held in [true, false] {
        let f = Fixture::new();
        let existing = if held { Some(f.held().await) } else { None };
        let runner = f.runner.clone();
        let task =
            tokio::spawn(
                async move { runner.run_managed_prompt(THREAD, TEXT, Some("high")).await },
            );
        let mut server = if let Some(server) = existing {
            server
        } else {
            let mut server = f.server().await;
            let resume = server.resume("idle").await;
            server.reply(&resume, thread("idle")).await;
            server
        };
        let start = server.request("turn/start").await;
        assert_eq!(start["params"]["effort"], "high");
        assert_eq!(start["params"]["input"][0]["text"], TEXT);
        server.reply(&start, json!({"turn":{"id":TURN}})).await;
        for (id, text) in [(TURN, "the answer  "), (OTHER, "unrelated")] {
            server.send(json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":id,"item":{"id":"msg","type":"agentMessage","phase":"final_answer","text":text}}})).await;
        }
        server.send(completion("completed")).await;
        let ManagedPromptOutcome::Completed(Some(text)) = task.await.unwrap() else {
            panic!("missing final answer")
        };
        assert_eq!(text.as_str(), "the answer  ");
    }
}

#[tokio::test]
async fn host_delivery_resumes_only_idle_threads_and_answers_mcp_before_draining() {
    for held in [false, true] {
        let mut fixture = Fixture::new();
        let holder = super::Arc::new(super::UnmaterializedThreadHolder::with_managed_access(
            super::Arc::new(super::RouterThread::default()),
        ));
        super::Arc::get_mut(&mut fixture.runner).unwrap().holder = holder.clone();
        let mut peer = fixture.approvals();
        let backend = fixture.runner.backend.clone();
        let service = backend.endpoint.service_id.clone();
        let directory = crate::EndpointDirectory::new(service.clone());
        let admission = backend.gate.acquire().unwrap();
        directory.publish(serde_json::from_value(json!({
        "endpoint":backend.endpoint,"label":"fixture",
        "availability":{"state":"available","observedAt":"2026-10-11T00:00:00Z"},
        "channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"n",
        "schemaDigest":admission.schemas().unwrap().schema_digest(),"generation":admission.generation()}]
    })).unwrap()).unwrap();
        let target = collaboration_protocol::SessionRef {
            endpoint: backend.endpoint.clone(),
            session_id: THREAD.to_owned().try_into().unwrap(),
        };
        let route =
            crate::CodexAppServerDeliveryRoute::new(service, directory, backend, holder.clone());
        let existing = if held {
            Some(fixture.held().await)
        } else {
            None
        };
        let delivery = tokio::spawn(async move {
            route
                .deliver_host_text(
                    target,
                    TEXT.to_owned().try_into().unwrap(),
                    collaboration_protocol::MessageDelivery::Auto,
                    OTHER.to_owned().try_into().unwrap(),
                    agent_automation::AttemptId::generate(),
                )
                .await
        });
        let mut server = if let Some(server) = existing {
            server
        } else {
            let mut server = fixture.server().await;
            let read = server.read().await;
            server.reply(&read, thread("idle")).await;
            let resume = server.request("thread/resume").await;
            assert_eq!(resume["params"]["threadId"], THREAD);
            assert_eq!(resume["params"]["permissions"], "router-workspace-write");
            assert_eq!(
                resume["params"]["config"]["mcp_servers"]["router-session"]["command"],
                "/bin/bridge"
            );
            assert_eq!(
                resume["params"]["config"]["permissions.router-workspace-write.filesystem"]["/scratch/thread"],
                "write"
            );
            server.reply(&resume, thread("idle")).await;
            server
        };
        let start = server.request("turn/start").await;
        server.reply(&start, json!({"turn":{"id":TURN}})).await;
        let result = delivery.await.unwrap().unwrap();
        let expected = if held {
            collaboration_protocol::DeliveryOutcome::Started
        } else {
            collaboration_protocol::DeliveryOutcome::StartedOrSteered
        };
        assert_eq!(result.receipt().outcome, expected);
        let Some(collaboration_protocol::DeliveryClientReceipt::CodexAppServer(receipt)) =
            &result.receipt().client
        else {
            panic!("accepted delivery needs a native receipt")
        };
        assert_eq!(
            receipt.resume_effect,
            if held {
                collaboration_protocol::AcceptedResumeEffect::NotRequested
            } else {
                collaboration_protocol::AcceptedResumeEffect::Accepted
            }
        );
        server
            .send(
                json!({"id":0,"method":"mcpServer/elicitation/request","params":{
                    "threadId":THREAD,"turnId":TURN,"serverName":"router-session","mode":"form",
                    "message":"Allow tool?", "requestedSchema":{"type":"object","properties":{}},
                    "_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":"wake_list"}
                }}),
            )
            .await;
        let ask = peer.asks.recv().await.unwrap();
        peer.decide(&ask, 1);
        assert_eq!(
            server.receive().await,
            json!({"id":0,"result":{"action":"accept"}})
        );
        server.send(completion("completed")).await;
        holder.drain_host_tasks().await;
        assert!(
            holder
                .approvals()
                .accept_turn(admission.generation(), THREAD, TURN)
                .is_some()
        );
    }
}

#[tokio::test]
async fn restart_reads_the_exact_turn_and_retries_only_until_the_deadline() {
    use router_clock::RuntimeClock as _;
    use std::time::Duration;
    for (first, expected) in [
        ("completed", Outcome::TurnFinished {}),
        ("failed", super::failed("Scheduled Codex turn failed")),
        (
            "absent",
            super::failed("Scheduled Codex turn missing after restart"),
        ),
        ("inProgress", Outcome::TurnFinished {}),
        ("disconnect", Outcome::TurnFinished {}),
        (
            "expires",
            super::failed("could not verify scheduled Codex turn before deadline after restart"),
        ),
    ] {
        let fixture = Fixture::new();
        let runner = fixture.runner.clone();
        let reports = fixture.reports.clone();
        let end = fixture.clock.utc_now().timestamp_millis() + 10000;
        let job = tokio::spawn(async move {
            runner
                .recover_codex(THREAD, TURN, Some(end), reports.as_ref())
                .await
        });
        let mut server = fixture.server().await;
        let read = server.request("thread/read").await;
        assert_eq!(
            read["params"],
            json!({"threadId":THREAD,"includeTurns":true})
        );
        if matches!(first, "disconnect" | "expires") {
            server.0.close(None).await.unwrap();
        } else {
            let mut turns = vec![json!({"id":OTHER,"status":"completed"})];
            if first != "absent" {
                turns.push(json!({"id":TURN,"status":first}));
            }
            server
                .reply(&read, json!({"thread":{"id":THREAD,"turns":turns}}))
                .await;
        }
        if first == "inProgress" {
            let resume = server.request("thread/resume").await;
            server
                .reply(
                    &resume,
                    json!({"thread":{"id":THREAD,"turns":[{"id":TURN,"status":"inProgress"}]}}),
                )
                .await;
            server.send(completion("completed")).await;
        }
        if matches!(first, "disconnect" | "expires") {
            let pause = Duration::from_secs(5);
            fixture
                .clock
                .not_due_check_now(fixture.clock.monotonic_now().after(pause))
                .await;
            fixture.reports.check(0, &[]);
            fixture
                .clock
                .advance(if first == "expires" {
                    pause + pause
                } else {
                    pause
                })
                .unwrap();
            if first != "expires" {
                let mut retry = fixture.server().await;
                let read = retry.request("thread/read").await;
                retry
                    .reply(
                        &read,
                        json!({"thread":{"id":THREAD,"turns":[{"id":TURN,"status":"completed"}]}}),
                    )
                    .await;
            }
        }
        fixture.check(job, 0, &[expected]).await;
    }
}
