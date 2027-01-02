//! Native delivery preserves explicit delivery modes and recorded authority.
use super::*;

#[derive(Clone, Copy)]
enum QueueFallbackReply {
    Accepted,
    Idle,
    NotLoaded,
    MissingTurn,
    Rejected,
    Lost,
}

// Upstream schemas and replies are stand-ins; dispatch, validation and sockets stay real.
async fn queue_capability_probe(
    queue_supported: bool,
    delivery: MessageDelivery,
    reply: QueueFallbackReply,
) -> Result<NativeMessageOutcome, TestError> {
    let directory = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")?;
    let (backend, generation, endpoint) =
        backend_with_queue_support(directory.path(), queue_supported);
    let listener = tokio::net::UnixListener::bind(directory.path().join("native.sock"))?;
    let (finished_sender, finished_receiver) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let connection = tokio::select! {
            accepted = listener.accept() => Some(accepted?),
            _ = finished_receiver => None,
        };
        let Some((stream, _)) = connection else {
            return Ok::<_, TestError>(Vec::new());
        };
        let mut socket = tokio_tungstenite::accept_async(stream).await?;
        let mut requests = Vec::new();
        while let Some(Ok(Message::Text(text))) = socket.next().await {
            let request: Value = serde_json::from_str(&text)?;
            let method = request["method"].as_str().ok_or("missing native method")?;
            let result = match method {
                "initialize" => json!({}),
                "initialized" => continue,
                "thread/read" => {
                    let status = match reply {
                        QueueFallbackReply::Idle => "idle",
                        QueueFallbackReply::NotLoaded => "notLoaded",
                        _ => "active",
                    };
                    json!({"thread":{"id":THREAD,"status":{"type":status}}})
                }
                "thread/turns/list" => {
                    json!({"data":if matches!(reply, QueueFallbackReply::MissingTurn) {vec![]} else {vec![json!({"id":"active-native-turn","status":"inProgress"})]}})
                }
                "turn/start" => {
                    if request["params"]["threadId"] != THREAD
                        || request["params"]["clientUserMessageId"] != "queue-fallback-correlation"
                        || request["params"]["input"]
                            != json!([{"type":"text","text":"queue fallback exact body λ"}])
                    {
                        return Err("idle queue changed target, correlation or content".into());
                    }
                    json!({"turn":{"id":"new-native-turn"}})
                }
                "turn/steer" | "thread/queue/add" => {
                    if method
                        != if queue_supported {
                            "thread/queue/add"
                        } else {
                            "turn/steer"
                        }
                        || request["params"]["threadId"] != THREAD
                        || request["params"]["clientUserMessageId"] != "queue-fallback-correlation"
                        || request["params"]["input"]
                            != json!([{"type":"text","text":"queue fallback exact body λ"}])
                        || (!queue_supported
                            && request["params"]["expectedTurnId"] != "active-native-turn")
                    {
                        return Err("native queue fallback changed operation, target, correlation, turn or content".into());
                    }
                    if matches!(reply, QueueFallbackReply::Lost) {
                        requests.push(request);
                        break;
                    }
                    if matches!(reply, QueueFallbackReply::Rejected) {
                        socket.send(Message::Text(json!({"id":request["id"],"error":{"code":-32099,"message":"fixture arbitrary rejection"}}).to_string().into())).await?;
                        requests.push(request);
                        continue;
                    }
                    if queue_supported {
                        json!({"queuedSubmission":{"id":"native-queue-item"}})
                    } else {
                        json!({"turnId":"active-native-turn"})
                    }
                }
                _ => return Err("queue fallback resumed or started a turn".into()),
            };
            socket
                .send(Message::Text(
                    json!({"id":request["id"],"result":result})
                        .to_string()
                        .into(),
                ))
                .await?;
            requests.push(request);
        }
        Ok::<_, TestError>(requests)
    });
    let outcome = dispatch_message(NativeMessageRequest {
        params: NativeMessageParams {
            target: target(),
            generation,
            body: NativeMessageBody::PreparedPush(
                "queue fallback exact body λ".to_owned().try_into()?,
            ),
            delivery,
            client_user_message_id: Some("queue-fallback-correlation".to_owned().try_into()?),
        },
        id: json!("queue-fallback-request"),
        service_id: &backend.endpoint.service_id,
        backend: &backend,
        endpoints: &[endpoint],
        held_connection: None,
        attempt_deadline: None,
    })
    .await;
    let _ = finished_sender.send(());
    let requests = server.await??;
    let expected = match (delivery, queue_supported, reply) {
        (MessageDelivery::Queue, false, QueueFallbackReply::Idle) => {
            vec!["initialize", "thread/read", "turn/start"]
        }
        (_, _, QueueFallbackReply::Idle | QueueFallbackReply::NotLoaded)
        | (MessageDelivery::Queue, false, _) => vec!["initialize", "thread/read"],
        (MessageDelivery::Steer, _, QueueFallbackReply::MissingTurn) => {
            vec!["initialize", "thread/read", "thread/turns/list"]
        }
        (MessageDelivery::Queue, true, _) => vec!["initialize", "thread/read", "thread/queue/add"],
        _ => vec![
            "initialize",
            "thread/read",
            "thread/turns/list",
            "turn/steer",
        ],
    };
    let observed = requests
        .iter()
        .map(|request| request["method"].as_str().ok_or("missing native method"))
        .collect::<Result<Vec<_>, _>>()?;
    if observed != expected {
        return Err(format!("queue fallback must inspect once and never replay a mutation: expected {expected:?}, observed {observed:?}").into());
    }
    Ok(outcome)
}

#[tokio::test]
async fn missing_native_queue_schema_refuses_busy_and_starts_idle_without_steering() {
    let NativeMessageOutcome::Failed(failure) =
        queue_capability_probe(false, MessageDelivery::Queue, QueueFallbackReply::Accepted)
            .await
            .unwrap()
    else {
        panic!("busy queue was submitted")
    };
    let data = &failure.response["error"]["data"];
    assert_eq!(data["reason"], "queueUnsupported");
    assert!(data["message"].as_str().unwrap().contains("busy"));
    assert_eq!(
        data["effects"],
        json!({"resume":"notRequested","submission":"notDispatched"})
    );
    let NativeMessageOutcome::Accepted(receipt) =
        queue_capability_probe(false, MessageDelivery::Queue, QueueFallbackReply::Idle)
            .await
            .unwrap()
    else {
        panic!("idle queue refused")
    };
    assert!(
        matches!(receipt.acceptance,collaboration_protocol::NativeSendAcceptance::NativeInputAccepted{turn_id,..} if String::from(turn_id.clone())=="new-native-turn")
    );
}

#[tokio::test]
async fn explicit_steer_sends_exact_message_into_active_turn() {
    let NativeMessageOutcome::Accepted(receipt) =
        queue_capability_probe(false, MessageDelivery::Steer, QueueFallbackReply::Accepted)
            .await
            .unwrap()
    else {
        panic!("explicit steer was refused");
    };
    assert_eq!(
        String::from(receipt.client_user_message_id),
        "queue-fallback-correlation"
    );
    assert_eq!(
        receipt.resume_effect,
        collaboration_protocol::AcceptedResumeEffect::NotRequested
    );
    assert!(
        matches!(receipt.acceptance, collaboration_protocol::NativeSendAcceptance::SteerAccepted { turn_id, submission_id: None } if String::from(turn_id.clone()) == "active-native-turn")
    );
}

#[tokio::test]
async fn explicit_steer_preserves_active_turn_requirements() {
    for (reply, kind) in [
        (QueueFallbackReply::Idle, "noActiveTurn"),
        (QueueFallbackReply::NotLoaded, "noActiveTurn"),
        (QueueFallbackReply::MissingTurn, "localRejection"),
    ] {
        let NativeMessageOutcome::Failed(failure) =
            queue_capability_probe(false, MessageDelivery::Steer, reply)
                .await
                .unwrap()
        else {
            panic!("explicit steer must require an active turn");
        };
        assert_eq!(
            failure.response.pointer("/error/data/kind"),
            Some(&json!(kind))
        );
        assert_eq!(
            failure.response.pointer("/error/data/effects/submission"),
            Some(&json!("notDispatched"))
        );
        assert_eq!(
            failure.response.pointer("/error/data/effects/resume"),
            Some(&json!("notRequested"))
        );
        assert_eq!(
            failure.response.pointer("/error/data/stage"),
            Some(&json!("steer"))
        );
    }
}

#[tokio::test]
async fn native_queue_and_steer_failures_preserve_effects_without_replay() {
    for queue_supported in [false, true] {
        for (reply, kind, submission) in [
            (QueueFallbackReply::Rejected, "nativeRejected", "rejected"),
            (QueueFallbackReply::Lost, "outcomeUnknown", "unknown"),
        ] {
            let NativeMessageOutcome::Failed(failure) = queue_capability_probe(
                queue_supported,
                if queue_supported {
                    MessageDelivery::Queue
                } else {
                    MessageDelivery::Steer
                },
                reply,
            )
            .await
            .unwrap() else {
                panic!("native mutation failure must remain a failure");
            };
            assert_eq!(
                failure.response.pointer("/error/data/kind"),
                Some(&json!(kind))
            );
            assert_eq!(
                failure.response.pointer("/error/data/effects/submission"),
                Some(&json!(submission))
            );
            assert_eq!(
                failure.response.pointer("/error/data/effects/resume"),
                Some(&json!("notRequested"))
            );
            assert_eq!(
                failure.response.pointer("/error/data/clientUserMessageId"),
                Some(&json!("queue-fallback-correlation"))
            );
            assert_eq!(
                failure.response.pointer("/error/data/stage"),
                Some(&json!(if queue_supported { "queue" } else { "steer" }))
            );
        }
    }
}

#[tokio::test]
async fn policy_loaded_generic_preserves_each_mode_without_resume() {
    for mode in [
        MessageDelivery::Auto,
        MessageDelivery::Queue,
        MessageDelivery::Steer,
    ] {
        let fixture = NativeDeliveryFixture::create().unwrap();
        let server = policy_server(
            &fixture,
            LoadedDeliveryScenario {
                first_unloaded: true,
                mode,
            },
        )
        .unwrap();
        let clock = router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH);
        let first = router_clock::timeout(
            &clock,
            Duration::from_secs(5),
            dispatch_message(fixture.message_request()),
        )
        .await
        .unwrap();
        let mut request = fixture.message_request();
        request.params.delivery = mode;
        let second =
            router_clock::timeout(&clock, Duration::from_secs(5), dispatch_message(request))
                .await
                .unwrap();
        let requests = router_clock::timeout(&clock, Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(
            matches!(first, NativeMessageOutcome::Failed(failure) if failure.response["error"]["data"]["reason"] == "settingsUnresolved" && failure.response["error"]["data"]["effects"]["resume"]=="notRequested")
        );
        let NativeMessageOutcome::Accepted(receipt) = second else {
            panic!("generic loaded route refused");
        };
        assert_eq!(
            receipt.resume_effect,
            collaboration_protocol::AcceptedResumeEffect::NotRequested
        );
        assert!(
            requests[1]
                .iter()
                .all(|request| request["method"] != "thread/resume")
        );
        let method = match mode {
            MessageDelivery::Auto => "turn/start",
            MessageDelivery::Queue => "thread/queue/add",
            MessageDelivery::Steer => "turn/steer",
        };
        assert!(
            requests[1]
                .iter()
                .any(|request| request["method"] == method)
        );
    }
}
