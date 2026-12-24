use super::{
    Action, CommandResponse, Ending, PromptPart, PromptSettings, SESSION_WORKSPACE, Scenario,
    SessionCommandPort, TicketAuthorityFloors, daily_driver_fixture::frames, drive_grant,
    faults::Case, run, workspace_ticket_reader,
};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use serde_json::json;
use std::{path::Path, time::Duration};
use switchboard_session_log::{SessionLogEventPayload, TurnEndOutcome};
use tokio::net::UnixListener;

#[tokio::test]
async fn a_failed_compaction_turn_keeps_its_started_receipt() {
    Box::pin(run(Scenario::CompactFailure)).await
}
#[tokio::test]
async fn a_held_side_question_does_not_block_parent_output() {
    use std::io::{Read, Seek};
    let mut trace = tempfile::tempfile().unwrap();
    let output = trace.try_clone().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || output.try_clone().unwrap())
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    tracing::info!("capture started");
    Box::pin(run(Scenario::SideStreaming)).await;
    drop(guard);
    trace.rewind().unwrap();
    let mut captured = String::new();
    trace.read_to_string(&mut captured).unwrap();
    assert!(captured.contains("capture started"));
    assert!(!captured.contains("hidden question") && !captured.contains("hidden answer"));
}
#[tokio::test]
async fn timeout_closes_the_private_session_at_the_agent() {
    Box::pin(run(Scenario::SideTimeout)).await
}
#[tokio::test]
async fn shutdown_closes_the_private_session_at_the_agent() {
    Box::pin(run(Scenario::SideShutdown)).await
}
#[tokio::test]
async fn eviction_closes_the_oldest_idle_session_at_the_agent() {
    Box::pin(run(Scenario::SideEviction)).await
}
#[tokio::test]
async fn archive_closes_the_private_session_at_the_agent() {
    Box::pin(run(Scenario::SideArchive)).await
}

fn private_prompt(script: AcpFixtureScript, id: &str) -> AcpFixtureScript {
    script.expect_request("new","session/new",json!({}))
        .respond("new",json!({"sessionId":id,"modes":{"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"}]}}))
        .expect_request("plan","session/set_mode",json!({"modeId":"plan","sessionId":id}))
        .respond("plan",json!({}))
        .expect_request("ask","session/prompt",json!({"sessionId":id}))
}

fn chunk(id: &str, text: &str) -> serde_json::Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":id,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}})
}

pub(super) fn script(
    mut setup: AcpFixtureScript,
    scenario: Scenario,
    path: &Path,
) -> AcpFixtureScript {
    let socket = path.with_extension("sock");
    if matches!(scenario, Scenario::CompactFailure) {
        return setup
            .expect_recorded_request(
                "compact",
                "session/prompt",
                json!({"sessionId":"main-session"}),
                path,
            )
            .wait_for_socket_signal(&socket)
            .respond_error("compact", -32603);
    }
    if matches!(scenario, Scenario::SideEviction) {
        for number in 0..8 {
            let id = format!("side-{number}");
            setup = private_prompt(setup, &id)
                .send(chunk(&id, "ok"))
                .respond("ask", json!({"stopReason":"end_turn"}));
        }
        return setup
            .expect_messages_unordered(vec![
                json!({"method":"session/close","params":{"sessionId":"side-0"}}),
                json!({"method":"session/new"}),
            ])
            .wait_for_socket_signal(&socket);
    }
    if matches!(scenario, Scenario::SideStreaming) {
        setup = setup.expect_request(
            "main",
            "session/prompt",
            json!({"sessionId":"main-session"}),
        );
    }
    setup = private_prompt(setup, "side");
    if matches!(scenario, Scenario::SideStreaming) {
        setup = setup
            .send(chunk("main-session", "visible parent output"))
            .respond("main", json!({"stopReason":"end_turn"}))
            .wait_for_socket_signal(&socket);
    }
    if matches!(scenario, Scenario::SideTimeout) {
        setup = setup
            .wait_for_socket_signal(&socket)
            .expect_message(json!({"jsonrpc":"2.0","method":"$/cancel_request"}));
    } else {
        setup = setup
            .send(chunk("side", "hidden answer"))
            .respond("ask", json!({"stopReason":"end_turn"}));
    }
    if matches!(scenario, Scenario::SideArchive) {
        setup = setup
            .expect_request(
                "archive",
                "session/close",
                json!({"sessionId":"main-session"}),
            )
            .respond("archive", json!({}));
    }
    setup
        .expect_recorded_request("close", "session/close", json!({"sessionId":"side"}), path)
        .wait_for_socket_signal(&socket)
        .respond("close", json!({}))
}

async fn records(case: &Case<'_>) -> Vec<switchboard_session_log::StoredSessionLogEvent> {
    let head = case.writer.head(case.key).await.unwrap().unwrap();
    case.writer
        .events_after(&head.history_id, 0, 256)
        .await
        .unwrap()
}

async fn compact_failure(case: &Case<'_>, socket: UnixListener) {
    let request = (case.command)(Action::CompactSession);
    let answer = case
        .service
        .submit_command(case.driver, request.clone())
        .await;
    let CommandResponse::Answered {
        ending: Ending::CompactionStarted { ref turn_id, .. },
        ..
    } = answer
    else {
        panic!("{answer:?}")
    };
    drop(socket.accept().await.unwrap());
    assert_eq!(
        frames(case.path)[1]["params"]["prompt"][0]["text"],
        "/compact"
    );
    for _ in 0..1000 {
        if let Some(outcome) =
            records(case)
                .await
                .into_iter()
                .find_map(|event| match event.record.payload {
                    SessionLogEventPayload::TurnEnded {
                        turn_id: id,
                        outcome,
                    } if &id == turn_id => Some(outcome),
                    _ => None,
                })
        {
            assert_eq!(outcome, TurnEndOutcome::Lost);
            assert_eq!(
                case.service.submit_command(case.driver, request).await,
                answer
            );
            return;
        }
    }
    panic!("no end of compaction turn")
}
pub(super) async fn check(case: &Case<'_>, scenario: Scenario) {
    let socket = UnixListener::bind(case.path.with_extension("sock")).unwrap();
    let ask = || Action::SideChat {
        question: "hidden question".into(),
        side_chat_id: None,
    };
    if matches!(scenario, Scenario::CompactFailure) {
        return compact_failure(case, socket).await;
    }
    if matches!(scenario, Scenario::SideEviction) {
        for n in 0..8 {
            let person = format!("019abcde-f001-7a23-8b45-6789abcdef3{n}")
                .parse()
                .unwrap();
            let driver = workspace_ticket_reader(
                person,
                TicketAuthorityFloors {
                    organization_revision: 1,
                    person_revision: 1,
                },
                vec![drive_grant(SESSION_WORKSPACE.parse().unwrap(), 1, 1)],
            )
            .unwrap();
            assert!(matches!(
                case.service
                    .submit_command(&driver, (case.command)(ask()))
                    .await,
                CommandResponse::Answered {
                    ending: Ending::SideChatAnswered { .. },
                    ..
                }
            ));
        }
        tokio::select! {
            reply=case.send(ask())=>panic!("ninth turn answered before eviction: {reply:?}"),
            peer=socket.accept()=>drop(peer.unwrap()),
        }
        return;
    }
    if matches!(scenario, Scenario::SideStreaming) {
        assert!(matches!(
            case.send(Action::AutoPrompt {
                parts: vec![PromptPart::Text {
                    text: "main".into()
                }],
                settings: PromptSettings::unchanged()
            })
            .await,
            Ending::Started { .. }
        ));
    }
    let (answer, ()) = tokio::join!(case.send(ask()), async {
        if matches!(scenario, Scenario::SideStreaming | Scenario::SideTimeout) {
            let (peer, _) = socket.accept().await.unwrap();
            if matches!(scenario, Scenario::SideTimeout) {
                case.clock.advance(Duration::from_secs(60)).unwrap();
            } else {
                let mut found = false;
                for _ in 0..1000 {
                    if format!("{:?}", records(case).await).contains("visible parent output") {
                        found = true;
                        break;
                    }
                }
                assert!(found, "parent output was blocked by the side question");
            }
            drop(peer);
        }
    });
    if matches!(scenario, Scenario::SideTimeout) {
        assert!(matches!(answer, Ending::MayHaveHappened { .. }));
    } else {
        assert!(matches!(answer, Ending::SideChatAnswered { .. }));
        if matches!(scenario, Scenario::SideArchive) {
            assert!(matches!(
                case.send(Action::ArchiveSession).await,
                Ending::Archived { .. }
            ));
        } else {
            case.service.shutdown_side_chats();
        }
    }
    drop(socket.accept().await.unwrap());
    let captured = frames(case.path);
    assert_eq!(captured.last().unwrap()["method"], "session/close");
    let log = format!("{:?}", records(case).await);
    assert!(!log.contains("hidden question") && !log.contains("hidden answer"));
}
