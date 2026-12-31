//! Target presence and load-policy behavior through the session delivery routes.

use agent_automation::RouteEffectEvidence;
use collaboration_contracts::AttemptEvidenceSink;
use collaboration_contracts::DeliveryContractError;
use collaboration_contracts::DeliveryFuture;
use collaboration_contracts::DeliveryPrecondition;
use collaboration_contracts::LoadPolicy;
use collaboration_contracts::RoutePresence;
use collaboration_contracts::SessionDeliveryRoute;
use collaboration_contracts::SessionMessageDelivery;
use collaboration_contracts::layer_zero::DeliveryRequest;
use collaboration_contracts::layer_zero::PreparedPush;
use collaboration_protocol::{
    CodexGeneration, DeliveryCorrelationId, DeliveryOutcome, EndpointDescription, MessageDelivery,
    MessageText, PushId, SessionRef, UuidIdentity,
};
use collaboration_runtime::CodexAppServerDeliveryRoute;
use collaboration_runtime::EndpointDirectory;
use collaboration_runtime::NativeControlBackend;
use collaboration_runtime::NativeGenerationGate;
use collaboration_runtime::SessionDeliveryRouter;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio_tungstenite::tungstenite::Message;

struct RecordingEvidenceSink(Mutex<Vec<RouteEffectEvidence<SessionRef, CodexGeneration>>>);

impl AttemptEvidenceSink for RecordingEvidenceSink {
    fn record(
        &self,
        evidence: RouteEffectEvidence<SessionRef, CodexGeneration>,
    ) -> DeliveryFuture<'_, ()> {
        let result = self
            .0
            .lock()
            .map(|mut records| records.push(evidence))
            .map_err(|_| DeliveryContractError::EvidencePersistence);
        Box::pin(async move { result })
    }
}

struct CodexRouteFixture {
    _root: tempfile::TempDir,
    target: SessionRef,
    listener: tokio::net::UnixListener,
    route: CodexAppServerDeliveryRoute,
}

fn codex_route_fixture(
    activate_backend: bool,
) -> Result<CodexRouteFixture, Box<dyn std::error::Error + Send + Sync>> {
    route_with_capabilities(activate_backend, true, false)
}

fn route_with_capabilities(
    activate_backend: bool,
    supports_queue: bool,
    supports_unsubscribe: bool,
) -> Result<CodexRouteFixture, Box<dyn std::error::Error + Send + Sync>> {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")?;
    let socket_path = root.path().join("native.sock");
    let listener = tokio::net::UnixListener::bind(&socket_path)?;
    let service_id = UuidIdentity::try_from("00000000-0000-4000-8000-000000000001".to_owned())?;
    let target: SessionRef = serde_json::from_value(json!({
        "endpoint":{"serviceId":service_id,"endpointId":"codex-local"},
        "sessionId":"thread-one"
    }))?;
    let generation: CodexGeneration =
        serde_json::from_value(json!({"serviceEpoch":service_id,"generation":1}))?;
    let mut definitions = serde_json::Map::new();
    for name in [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadTurnsList",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
        "ThreadQueueAdd",
        "ThreadUnsubscribe",
    ] {
        if (name == "ThreadQueueAdd" && !supports_queue)
            || (name == "ThreadUnsubscribe" && !supports_unsubscribe)
        {
            continue;
        }
        definitions.insert(format!("{name}Params"), json!({"type":"object"}));
        definitions.insert(format!("{name}Response"), json!({"type":"object"}));
    }
    let bundle = codex_native_integration::NativeSchemaBundle::from_documents(BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".to_owned(),
        serde_json::to_vec(&json!({"definitions":{"v2":definitions}}))?,
    )]))?;
    let schemas = Arc::new(codex_native_integration::NativePayloadSchemas::from_bundle(
        &bundle,
    )?);
    let description: EndpointDescription = serde_json::from_value(json!({
        "endpoint":target.endpoint,"label":"Fixture",
        "availability":{"state":"available","observedAt":"2026-09-24T00:00:00Z"},
        "channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"native.sock","schemaDigest":schemas.schema_digest(),"generation":generation}]
    }))?;
    let directory = EndpointDirectory::new(service_id.clone());
    directory.publish(description)?;
    let gate = NativeGenerationGate::default();
    if activate_backend {
        gate.activate(generation, socket_path, Some(schemas))?;
    }
    let route = CodexAppServerDeliveryRoute::new(
        service_id,
        directory,
        NativeControlBackend {
            endpoint: target.endpoint.clone(),
            gate,
            codex_home: root.path().to_owned(),
        },
        Arc::new(collaboration_runtime::UnmaterializedThreadHolder::new()),
    );
    Ok(CodexRouteFixture {
        _root: root,
        target,
        listener,
        route,
    })
}

async fn receive_native_frame(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let frame = socket.next().await.ok_or("native socket closed early")??;
    Ok(serde_json::from_str(frame.to_text()?)?)
}

async fn send_native_result(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    id: &Value,
    result: Value,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    socket
        .send(Message::Text(
            json!({"id":id,"result":result}).to_string().into(),
        ))
        .await?;
    Ok(())
}

fn required_json_field<'a>(
    value: &'a Value,
    field: &str,
) -> Result<&'a Value, Box<dyn std::error::Error + Send + Sync>> {
    value
        .get(field)
        .ok_or_else(|| format!("native frame is missing `{field}`").into())
}

async fn expect_native_connection_closed_without_followup(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match socket.next().await {
        None | Some(Err(_)) | Some(Ok(Message::Close(_))) => Ok(()),
        Some(Ok(frame)) => Err(format!("unexpected native follow-up frame: {frame:?}").into()),
    }
}

async fn serve_thread_read_statuses(
    listener: tokio::net::UnixListener,
    statuses: Vec<Option<&'static str>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for status in statuses {
        let (stream, _) = listener.accept().await?;
        let mut socket = tokio_tungstenite::accept_async(stream).await?;
        let initialize = receive_native_frame(&mut socket).await?;
        let initialize_id = required_json_field(&initialize, "id")?;
        send_native_result(&mut socket, initialize_id, json!({})).await?;
        let _initialized = receive_native_frame(&mut socket).await?;
        let read = receive_native_frame(&mut socket).await?;
        if read.get("method").and_then(Value::as_str) != Some("thread/read") {
            return Err("presence used a non-read native operation".into());
        }
        let read_id = required_json_field(&read, "id")?;
        if let Some(status) = status {
            send_native_result(
                &mut socket,
                read_id,
                json!({"thread":{"id":"thread-one","status":{"type":status}}}),
            )
            .await?;
        } else {
            socket
                .send(Message::Text(
                    json!({"id":read_id,"error":{"code":-32600,"message":"thread not loaded: thread-one"}})
                        .to_string()
                        .into(),
                ))
                .await?;
        }
        expect_native_connection_closed_without_followup(&mut socket).await?;
    }
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract assertions panic on a wrong result; Result propagates fixture failures."
)]
async fn codex_presence_reads_status_and_never_mutates_the_thread()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let fixture = codex_route_fixture(true)?;
    let server = tokio::spawn(serve_thread_read_statuses(
        fixture.listener,
        vec![Some("idle"), Some("active"), Some("notLoaded"), None],
    ));

    assert_eq!(
        fixture.route.presence(&fixture.target).await?,
        RoutePresence::Running
    );
    assert_eq!(
        fixture.route.presence(&fixture.target).await?,
        RoutePresence::Running
    );
    assert_eq!(
        fixture.route.presence(&fixture.target).await?,
        RoutePresence::Wakeable
    );
    assert_eq!(
        fixture.route.presence(&fixture.target).await?,
        RoutePresence::NotFound {
            reason: "Codex thread is missing".to_owned(),
        }
    );
    server.await??;

    let wrong_endpoint: SessionRef = serde_json::from_value(json!({
        "endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"cursor-local"},
        "sessionId":"thread-one"
    }))?;
    assert_eq!(
        fixture.route.presence(&wrong_endpoint).await?,
        RoutePresence::NotMine
    );
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract assertions panic on a wrong result; Result propagates fixture failures."
)]
async fn codex_presence_reports_unreachable_when_the_backend_gate_is_down()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let fixture = codex_route_fixture(false)?;
    assert!(matches!(
        fixture.route.presence(&fixture.target).await?,
        RoutePresence::Unreachable { .. }
    ));
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract assertions panic on a wrong result; Result propagates fixture failures."
)]
async fn loaded_only_refuses_not_loaded_codex_thread_without_resuming_it()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let fixture = codex_route_fixture(true)?;
    let sink = RecordingEvidenceSink(Mutex::new(Vec::new()));
    let server = tokio::spawn(async move {
        let (stream, _) = fixture.listener.accept().await?;
        let mut socket = tokio_tungstenite::accept_async(stream).await?;
        let initialize = receive_native_frame(&mut socket).await?;
        let initialize_id = required_json_field(&initialize, "id")?;
        send_native_result(&mut socket, initialize_id, json!({})).await?;
        let _initialized = receive_native_frame(&mut socket).await?;
        let read = receive_native_frame(&mut socket).await?;
        if read.get("method").and_then(Value::as_str) != Some("thread/read") {
            return Err::<(), Box<dyn std::error::Error + Send + Sync>>(
                "loaded-only did not inspect thread status".into(),
            );
        }
        let read_id = required_json_field(&read, "id")?;
        send_native_result(
            &mut socket,
            read_id,
            json!({"thread":{"id":"thread-one","status":{"type":"notLoaded"}}}),
        )
        .await?;
        expect_native_connection_closed_without_followup(&mut socket).await?;
        Ok(())
    });

    let target = fixture.target;
    let push_id = PushId::try_from("019f0000-0000-7000-8000-000000000901".to_owned())?;
    let correlation = DeliveryCorrelationId::try_from(push_id.as_str().to_owned())?;
    let line = MessageText::try_from(format!(
        "✉️ sender · \"held notification\" · router://{}/push/{}",
        String::from(target.endpoint.service_id.clone()),
        push_id.as_str()
    ))?;
    let receipt = fixture
        .route
        .deliver(
            DeliveryRequest {
                payload: PreparedPush {
                    push_id,
                    line,
                    load_policy: LoadPolicy::LoadedOnly,
                },
                target,
                mode: MessageDelivery::Auto,
                precondition: DeliveryPrecondition::Unpinned,
                correlation,
                attempt: "019f0000-0000-7000-8000-000000000902"
                    .to_owned()
                    .try_into()?,
            },
            &sink,
        )
        .await?;
    server.await??;
    assert!(matches!(
        receipt.receipt().outcome.clone(),
        DeliveryOutcome::NotSubmitted {
            retryable: false,
            ref reason,
        } if reason == "notLoaded"
    ));
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract assertions panic on a wrong result; Result propagates fixture failures."
)]
async fn may_load_refuses_unverifiable_permissions_without_resuming()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let fixture = codex_route_fixture(true)?;
    let target = fixture.target.clone();
    let router = SessionDeliveryRouter::new(vec![Arc::new(fixture.route)]);
    let server = tokio::spawn(async move {
        let (stream, _) = fixture.listener.accept().await?;
        let mut socket = tokio_tungstenite::accept_async(stream).await?;
        let initialize = receive_native_frame(&mut socket).await?;
        let initialize_id = required_json_field(&initialize, "id")?;
        send_native_result(&mut socket, initialize_id, json!({})).await?;
        let _initialized = receive_native_frame(&mut socket).await?;
        let read = receive_native_frame(&mut socket).await?;
        if read.get("method").and_then(Value::as_str) != Some("thread/read") {
            return Err::<(), Box<dyn std::error::Error + Send + Sync>>(
                "native delivery did not inspect thread status".into(),
            );
        }
        let read_id = required_json_field(&read, "id")?;
        send_native_result(
            &mut socket,
            read_id,
            json!({"thread":{"id":"thread-one","status":{"type":"notLoaded"}}}),
        )
        .await?;
        expect_native_connection_closed_without_followup(&mut socket).await?;
        Ok(())
    });

    let push_id = PushId::try_from("019f0000-0000-7000-8000-000000000901".to_owned())?;
    let correlation = DeliveryCorrelationId::try_from(push_id.as_str().to_owned())?;
    let line = MessageText::try_from(format!(
        "✉️ sender · \"hello\" · router://{}/push/{}",
        String::from(target.endpoint.service_id.clone()),
        push_id.as_str()
    ))?;
    let receipt = router
        .deliver(
            DeliveryRequest {
                payload: PreparedPush {
                    push_id,
                    line,
                    load_policy: LoadPolicy::MayLoad,
                },
                target,
                mode: MessageDelivery::Auto,
                precondition: DeliveryPrecondition::Unpinned,
                correlation,
                attempt: "019f0000-0000-7000-8000-000000000902"
                    .to_owned()
                    .try_into()?,
            },
            &RecordingEvidenceSink(Mutex::new(Vec::new())),
        )
        .await?;
    server.await??;
    assert!(matches!(
        receipt.receipt().outcome.clone(),
        DeliveryOutcome::NotSubmitted { retryable: false, ref reason } if reason.contains("permissions")
    ));
    Ok(())
}

#[tokio::test]
async fn explicit_queue_without_native_queue_support_never_steers_and_checks_saved_permissions() {
    use collaboration_contracts::UnsentCause;
    use collaboration_protocol::DeliveryRejectionReason::{
        NotResumable, QueueUnsupported, SettingsUnresolved,
    };
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    for (status, case, refusal) in [
        ("active", "busy", Some(QueueUnsupported)),
        ("idle", "idle", None),
        ("notLoaded", "sleeping", None),
        ("notLoaded", "archive", Some(NotResumable)),
        ("notLoaded", "missing", Some(SettingsUnresolved)),
        ("notLoaded", "unreadable", Some(SettingsUnresolved)),
        ("notLoaded", "approval", Some(SettingsUnresolved)),
        ("notLoaded", "sandbox", Some(SettingsUnresolved)),
        ("notLoaded", "readback", Some(SettingsUnresolved)),
    ] {
        let fixture = route_with_capabilities(true, false, false).unwrap();
        let db = fixture._root.path().join("state_5.sqlite");
        if case == "unreadable" {
            std::fs::write(db, b"not sqlite").unwrap();
        } else {
            let mut writer = SqliteConnection::connect_with(
                &SqliteConnectOptions::new()
                    .filename(db)
                    .create_if_missing(true),
            )
            .await
            .unwrap();
            sqlx::raw_sql("CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER, approval_mode TEXT, sandbox_policy TEXT, cwd TEXT)").execute(&mut writer).await.unwrap();
            if case != "missing" {
                sqlx::query("INSERT INTO threads VALUES('thread-one',?,?,?,'/work')")
                    .bind(i64::from(case == "archive"))
                    .bind(if case == "approval" {
                        "future"
                    } else {
                        "untrusted"
                    })
                    .bind(if case == "sandbox" {
                        r#"{"type":"read-only","unexpected":true}"#
                    } else {
                        r#"{"type":"read-only"}"#
                    })
                    .execute(&mut writer)
                    .await
                    .unwrap();
            }
            writer.close().await.unwrap();
        }
        let server = async {
            let (stream, _) = fixture.listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let init = receive_native_frame(&mut socket).await.unwrap();
            send_native_result(&mut socket, &init["id"], json!({}))
                .await
                .unwrap();
            let _ = receive_native_frame(&mut socket).await.unwrap();
            let read = receive_native_frame(&mut socket).await.unwrap();
            assert_eq!(read["method"], "thread/read");
            send_native_result(
                &mut socket,
                &read["id"],
                json!({"thread":{"id":"thread-one","status":{"type":status}}}),
            )
            .await
            .unwrap();
            if refusal.is_none() || case == "readback" {
                let resume = receive_native_frame(&mut socket).await.unwrap();
                assert_eq!(resume["method"], "thread/resume");
                if status == "notLoaded" {
                    assert_eq!(
                        resume["params"],
                        json!({"threadId":"thread-one","approvalPolicy":"untrusted","sandbox":"read-only","cwd":"/work"})
                    );
                }
                let approval = if case == "readback" {
                    "never"
                } else {
                    "untrusted"
                };
                send_native_result(&mut socket,&resume["id"],json!({"approvalPolicy":approval,"sandbox":{"type":"readOnly","networkAccess":false},"cwd":"/work","thread":{"id":"thread-one","status":{"type":"idle"},"turns":[]}})).await.unwrap();
                if refusal.is_none() {
                    let start = receive_native_frame(&mut socket).await.unwrap();
                    assert_eq!(start["method"], "turn/start");
                    assert_eq!(start["params"]["clientUserMessageId"], CORRELATION);
                    assert!(start["params"].get("approvalsReviewer").is_none());
                    send_native_result(
                        &mut socket,
                        &start["id"],
                        json!({"turn":{"id":"new-turn"}}),
                    )
                    .await
                    .unwrap();
                }
            }
            expect_native_connection_closed_without_followup(&mut socket)
                .await
                .unwrap();
        };
        const CORRELATION: &str = "019f0000-0000-7000-8000-000000000903";
        let call = fixture.route.deliver_host_text(
            fixture.target,
            "wake".to_owned().try_into().unwrap(),
            MessageDelivery::Queue,
            CORRELATION.to_owned().try_into().unwrap(),
            CORRELATION.to_owned().try_into().unwrap(),
        );
        let (result, ()) = tokio::join!(call, server);
        let result = result.unwrap();
        assert_eq!(
            result.unsent_cause(),
            refusal.map(UnsentCause::for_rejection),
            "{case}"
        );
        if refusal.is_none() {
            assert!(matches!(
                result.receipt().outcome,
                DeliveryOutcome::StartedOrSteered
            ));
        } else {
            assert!(matches!(
                result.receipt().outcome,
                DeliveryOutcome::NotSubmitted { .. }
            ));
        }
        let expected_warning = match case {
            "archive" => Some("Codex thread is archived"),
            "readback" => Some("Codex did not restore the saved permissions"),
            "missing" | "unreadable" | "approval" | "sandbox" => {
                Some("Saved Codex permissions could not be verified")
            }
            _ => None,
        };
        let log = fixture._root.path().join("delivery.log");
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(std::fs::File::create(&log).unwrap())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            collaboration_runtime::codex_write_verdict(&Ok(result))
        });
        let warning = std::fs::read_to_string(log).unwrap();
        if let Some(reason) = expected_warning {
            assert_eq!(warning.lines().count(), 1, "{case}");
            assert!(
                warning.contains("WARN") && warning.contains(reason),
                "{case}: {warning}"
            );
            assert!(!warning.contains("/work") && !warning.contains("unexpected"));
        } else {
            assert!(warning.is_empty(), "{case}: {warning}");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unsubscribe {
    Unsupported,
    Rejected,
    Unloaded,
    StillLoaded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResumeAttempt {
    Mismatch,
    Quarantined(&'static str),
    Restored,
}

type ProbeError = Box<dyn std::error::Error + Send + Sync>;

async fn expect_rpc(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    method: &str,
) -> Result<Value, ProbeError> {
    let rpc = receive_native_frame(socket).await?;
    if required_json_field(&rpc, "method")? != method {
        return Err(format!("expected {method}, received {rpc}").into());
    }
    Ok(rpc)
}

async fn exercise_resume_attempt(
    fixture: &CodexRouteFixture,
    unsubscribe: Unsubscribe,
    attempt: ResumeAttempt,
) -> Result<(), ProbeError> {
    use collaboration_contracts::UnsentCause;
    use collaboration_protocol::DeliveryRejectionReason;

    let server = async {
        let (stream, _) = fixture.listener.accept().await?;
        let mut socket = tokio_tungstenite::accept_async(stream).await?;
        let init = expect_rpc(&mut socket, "initialize").await?;
        send_native_result(&mut socket, required_json_field(&init, "id")?, json!({})).await?;
        expect_rpc(&mut socket, "initialized").await?;
        let read = expect_rpc(&mut socket, "thread/read").await?;
        let status = match attempt {
            ResumeAttempt::Quarantined(status) => status,
            ResumeAttempt::Mismatch | ResumeAttempt::Restored => "notLoaded",
        };
        send_native_result(
            &mut socket,
            required_json_field(&read, "id")?,
            json!({"thread":{"id":"thread-one","status":{"type":status}}}),
        )
        .await?;
        if status == "notLoaded" {
            let resume = expect_rpc(&mut socket, "thread/resume").await?;
            let expected = json!({"threadId":"thread-one","approvalPolicy":"untrusted","sandbox":"read-only","cwd":"/work"});
            if required_json_field(&resume, "params")? != &expected {
                return Err(format!("resume lost the saved settings: {resume}").into());
            }
            let sandbox = if attempt == ResumeAttempt::Mismatch {
                json!({"type":"dangerFullAccess"})
            } else {
                json!({"type":"readOnly","networkAccess":false})
            };
            let reply = json!({"approvalPolicy":"untrusted","sandbox":sandbox,"cwd":"/work",
                "thread":{"id":"thread-one","status":{"type":"idle"},"turns":[]}});
            send_native_result(&mut socket, required_json_field(&resume, "id")?, reply).await?;
            if attempt == ResumeAttempt::Restored {
                let start = expect_rpc(&mut socket, "turn/start").await?;
                send_native_result(
                    &mut socket,
                    required_json_field(&start, "id")?,
                    json!({"turn":{"id":"restored-turn"}}),
                )
                .await?;
            } else if unsubscribe != Unsubscribe::Unsupported {
                let cleanup = expect_rpc(&mut socket, "thread/unsubscribe").await?;
                if required_json_field(&cleanup, "params")? != &json!({"threadId":"thread-one"}) {
                    return Err(format!("wrong unsubscribe payload: {cleanup}").into());
                }
                let id = required_json_field(&cleanup, "id")?;
                if unsubscribe == Unsubscribe::Rejected {
                    let error =
                        json!({"id":id,"error":{"code":-32600,"message":"cannot unsubscribe"}});
                    socket.send(Message::Text(error.to_string().into())).await?;
                } else {
                    send_native_result(&mut socket, id, json!({"status":"unsubscribed"})).await?;
                }
            }
        }
        expect_native_connection_closed_without_followup(&mut socket).await
    };
    let id = "019f0000-0000-7000-8000-000000000907";
    let deliver = fixture.route.deliver_host_text(
        fixture.target.clone(),
        "retry".to_owned().try_into()?,
        MessageDelivery::Auto,
        id.to_owned().try_into()?,
        id.to_owned().try_into()?,
    );
    let (result, served) = tokio::join!(deliver, server);
    served?;
    let result = result?;
    let outcome = &result.receipt().outcome;
    let expected = if attempt == ResumeAttempt::Restored {
        matches!(outcome, DeliveryOutcome::StartedOrSteered)
    } else {
        result.unsent_cause()
            == Some(UnsentCause::for_rejection(
                DeliveryRejectionReason::SettingsUnresolved,
            ))
            && matches!(outcome,DeliveryOutcome::NotSubmitted{reason,..} if reason=="Codex did not restore the saved permissions")
    };
    if !expected {
        return Err(format!("wrong result for {unsubscribe:?} / {attempt:?}: {result:?}").into());
    }
    Ok(())
}

async fn check_mismatched_retries(unsubscribe: Unsubscribe) -> Result<(), ProbeError> {
    use ResumeAttempt::{Mismatch, Quarantined, Restored};
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let fixture = route_with_capabilities(true, true, unsubscribe != Unsubscribe::Unsupported)?;
    let mut writer = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(fixture._root.path().join("state_5.sqlite"))
            .create_if_missing(true),
    )
    .await?;
    sqlx::raw_sql(r#"CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER, approval_mode TEXT, sandbox_policy TEXT, cwd TEXT);
        INSERT INTO threads VALUES('thread-one',0,'untrusted','{"type":"read-only"}','/work');"#).execute(&mut writer).await?;
    writer.close().await?;
    exercise_resume_attempt(&fixture, unsubscribe, Mismatch).await?;
    if unsubscribe == Unsubscribe::Unloaded {
        exercise_resume_attempt(&fixture, unsubscribe, Mismatch).await?;
    }
    for retry in [Quarantined("idle"), Quarantined("active"), Restored] {
        exercise_resume_attempt(&fixture, unsubscribe, retry).await?;
    }
    Ok(())
}

#[tokio::test]
async fn may_load_rechecks_after_unsubscribe_and_another_mismatch() -> Result<(), ProbeError> {
    check_mismatched_retries(Unsubscribe::Unloaded).await
}

#[tokio::test]
async fn may_load_quarantines_mismatches_until_observed_unloaded() -> Result<(), ProbeError> {
    for case in [
        Unsubscribe::Unsupported,
        Unsubscribe::Rejected,
        Unsubscribe::StillLoaded,
    ] {
        check_mismatched_retries(case).await?;
    }
    Ok(())
}
