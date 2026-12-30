use super::*;
impl Fixture {
    fn with_thread_owner(managed: bool) -> Self {
        let mut fixture = Self::new();
        if managed {
            Arc::get_mut(&mut fixture.runner).unwrap().holder = Arc::new(
                UnmaterializedThreadHolder::with_managed_access(Arc::new(RouterThread::default())),
            );
        }
        fixture
    }

    fn message_route(&self) -> crate::CodexAppServerDeliveryRoute {
        let backend = self.runner.backend.clone();
        let service = backend.endpoint.service_id.clone();
        let directory = crate::EndpointDirectory::new(service.clone());
        let admission = backend.gate.acquire().unwrap();
        directory.publish(serde_json::from_value(json!({
            "endpoint":backend.endpoint,"label":"fixture",
            "availability":{"state":"available","observedAt":"2026-10-11T00:00:00Z"},
            "channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"n",
                "schemaDigest":admission.schemas().unwrap().schema_digest(),"generation":admission.generation()}]
        })).unwrap()).unwrap();
        crate::CodexAppServerDeliveryRoute::new(
            service,
            directory,
            backend,
            self.runner.holder.clone(),
        )
    }
}

/// A saved thread from the old Router starts with "user". A loaded Codex
/// ignores the resume override until the next turn.
async fn check_reviewer_on_input(
    fixture: &Fixture,
    managed: bool,
    held: Option<Server>,
    loaded: bool,
) {
    let mut reviewer = json!("user");
    let mut server = if let Some(server) = held {
        server
    } else {
        let mut server = fixture.server().await;
        let read = server.read().await;
        server
            .reply(&read, thread(if loaded { "idle" } else { "notLoaded" }))
            .await;
        let resume = server.request("thread/resume").await;
        let field = resume["params"].get("approvalsReviewer");
        assert_eq!(field, managed.then_some(&json!("auto_review")), "resume");
        if !loaded && let Some(value) = field {
            reviewer = value.clone();
        }
        let mut response = thread("idle");
        response["approvalsReviewer"] = reviewer.clone();
        server.reply(&resume, response).await;
        server
    };
    let start = server.request("turn/start").await;
    assert_eq!(start["params"]["threadId"], THREAD);
    let field = start["params"].get("approvalsReviewer");
    assert_eq!(
        field,
        managed.then_some(&json!("auto_review")),
        "turn/start"
    );
    if let Some(value) = field {
        reviewer = value.clone();
    }
    assert_eq!(reviewer, if managed { "auto_review" } else { "user" });
    server.reply(&start, json!({"turn":{"id":TURN}})).await;
    server.send(completion("completed")).await;
}

#[tokio::test]
async fn scheduled_input_upgrades_only_router_threads_including_held_and_loaded() {
    for (managed, held, loaded) in [
        (false, false, false),
        (false, false, true),
        (true, false, false),
        (true, false, true),
        (true, true, true),
    ] {
        let fixture = Fixture::with_thread_owner(managed);
        let existing = if held {
            Some(fixture.held().await)
        } else {
            None
        };
        let task = fixture.spawn();
        check_reviewer_on_input(&fixture, managed, existing, loaded).await;
        fixture.terminal(task, Outcome::finished()).await;
    }
}

#[tokio::test]
async fn message_input_upgrades_only_router_threads_including_held_and_loaded() {
    for (managed, held) in [(false, false), (true, false), (true, true)] {
        let fixture = Fixture::with_thread_owner(managed);
        let existing = if held {
            Some(fixture.held().await)
        } else {
            None
        };
        let route = fixture.message_route();
        let delivery = route.deliver_host_text(
            collaboration_protocol::SessionRef {
                endpoint: fixture.runner.backend.endpoint.clone(),
                session_id: THREAD.to_owned().try_into().unwrap(),
            },
            TEXT.to_owned().try_into().unwrap(),
            collaboration_protocol::MessageDelivery::Auto,
            OTHER.to_owned().try_into().unwrap(),
            agent_automation::AttemptId::generate(),
        );
        let (result, ()) = tokio::join!(
            delivery,
            check_reviewer_on_input(&fixture, managed, existing, true)
        );
        assert!(matches!(
            result.unwrap().receipt().outcome,
            collaboration_protocol::DeliveryOutcome::Started
                | collaboration_protocol::DeliveryOutcome::StartedOrSteered
        ));
        fixture.runner.holder.drain_host_tasks().await;
    }
}

#[tokio::test]
async fn recovery_resumes_only_router_threads_with_auto_review_without_new_input() {
    for managed in [false, true] {
        let fixture = Fixture::with_thread_owner(managed);
        let recovery = fixture
            .runner
            .recover_codex(THREAD, TURN, None, fixture.reports.as_ref());
        let peer = async {
            let mut server = fixture.server().await;
            let read = server.request("thread/read").await;
            server.reply(&read, json!({"thread":{"id":THREAD,"turns":[{"id":TURN,"status":"inProgress"}]},"approvalsReviewer":"user"})).await;
            let resume = server.request("thread/resume").await;
            assert_eq!(resume["params"]["threadId"], THREAD);
            let field = resume["params"].get("approvalsReviewer");
            assert_eq!(field, managed.then_some(&json!("auto_review")));
            let reviewer = field.cloned().unwrap_or_else(|| json!("user"));
            server.reply(&resume, json!({"thread":{"id":THREAD,"turns":[{"id":TURN,"status":"completed"}]},"approvalsReviewer":reviewer})).await;
            server
        };
        let (_, mut server) = tokio::join!(recovery, peer);
        fixture.reports.check(0, &[Outcome::finished()]);
        assert!(!matches!(server.0.next().await, Some(Ok(Message::Text(_)))));
    }
}
