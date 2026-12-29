use super::*;
#[tokio::test]
async fn router_opened_prompts_only_answer_their_own_turn_and_continue() {
    for status in ["missing", "notLoaded", "idle"] {
        let f = Fixture::new();
        let mut peer = f.approvals();
        let (task, mut server) = f.started(status).await;
        let mut unrelated = approval();
        unrelated["params"]["turnId"] = json!(OTHER);
        unrelated["id"] = json!(1);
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
    changed["params"]["command"] = json!("different");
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
    let cases = ["dead", "reusable", "read lost", "aborted", "stale"];
    for case in cases {
        let healthy = case == "reusable";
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
            f.check(f.spawn(), 0, &[BUSY]).await;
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
                server.reply(&read, thread("idle")).await;
            } else {
                server.0.close(None).await.unwrap();
            }
        }
        f.check(task, 1, &[BUSY]).await;
        assert_eq!(f.runner.holder.contains(THREAD), healthy);
        if healthy {
            let retry = f.spawn();
            let start = server.request("turn/start").await;
            server.reply(&start, json!({"turn":{"id":TURN}})).await;
            server.send(completion("completed")).await;
            retry.await.unwrap();
            assert!(!f.runner.holder.contains(THREAD));
            f.reports
                .check(2, &[BUSY, accepted(), Outcome::TurnFinished {}]);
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
