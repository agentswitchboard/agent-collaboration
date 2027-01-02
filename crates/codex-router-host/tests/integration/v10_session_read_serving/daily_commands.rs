//! Central ticket through /mcp/session and the enrolled Host's live ACP binding.
use super::{
    live_session::{create_live_session, prompt},
    read_client::ticket_credential,
    stack::V10Stack,
};
use serde_json::Value;
use switchboard_session_calls::{
    CommandAction as Action, CommandRequest, PromptPart, PromptSettings, ReadContractVersion,
};

fn request_id(number: u32) -> String {
    format!("019f0000-0000-7000-8000-{number:012x}")
}

async fn submit(
    stack: &V10Stack,
    ticket: &str,
    session: &str,
    number: u32,
    action: Action,
) -> Value {
    let body = serde_json::to_value(CommandRequest {
        side_lease_id: None,
        address: stack.address_of(session),
        read_version: ReadContractVersion::SERVED,
        request_id: request_id(number).parse().expect("request"),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: u64::MAX,
        action,
    })
    .expect("command");
    let response = stack
        .reader
        .call("session_command_submit", &body, Some(ticket))
        .await
        .expect("submit");
    let reply = response.structured();
    if reply.is_null() {
        let envelope = serde_json::from_str::<Value>(&response.body).unwrap_or_default();
        panic!(
            "command {number}, HTTP {}, RPC error {}",
            response.status, envelope["error"]
        );
    }
    assert_eq!(reply["kind"], "answered", "{reply}");
    reply["ending"].clone()
}

async fn count(stack: &V10Stack) -> usize {
    stack
        .central
        .host
        .list_registered_sessions_for_test(&stack.central.organization_id)
        .await
        .expect("Central inventory")
        .len()
}

async fn live() -> (V10Stack, String, String) {
    with_live_session(V10Stack::start_daily().await).await
}

async fn with_live_session(mut stack: V10Stack) -> (V10Stack, String, String) {
    let ticket = ticket_credential(&stack.owner_ticket().await);
    // Owner enrollment enables the broker. Ticketed direct calls use the control socket.
    assert_eq!(stack.inspect(Some(&ticket)).await.status, 401);
    stack.reader = super::read_client::DirectReader::unix_socket(
        &stack.work_directory().join("c/control.sock"),
    );
    assert_eq!(stack.inspect_when_ready(&ticket).await.status, 200);
    let target = create_live_session(&stack, "019f0000-0000-7000-8000-00000000df10").await;
    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000df11",
        "first exchange",
    )
    .await;
    (stack, ticket, String::from(target.session_id))
}
fn auto() -> Action {
    Action::AutoPrompt {
        parts: vec![PromptPart::Text {
            text: "after load".into(),
        }],
        settings: PromptSettings::unchanged(),
    }
}

#[tokio::test]
async fn fork_adds_one_central_session_and_its_first_prompt_loads_it() {
    let (mut stack, ticket, parent) = Box::pin(live()).await;
    let before = count(&stack).await;
    let fork = Action::ForkSession { cut_item_id: None };
    let answer = submit(&stack, &ticket, &parent, 1, fork.clone()).await;
    assert_eq!(answer["kind"], "forked", "{answer}");
    assert_eq!(submit(&stack, &ticket, &parent, 1, fork).await, answer);
    assert_eq!(count(&stack).await, before + 1);
    let child = answer["child"]["sessionId"].as_str().expect("child");
    assert_ne!(parent, child);
    let placed = submit(&stack, &ticket, child, 2, auto()).await;
    assert_eq!(placed["kind"], "started", "{placed}");
    stack.stop().await;
}

#[tokio::test]
async fn close_is_reloadable_and_archive_replays_across_host_restart() {
    let (mut stack, ticket, parent) = Box::pin(live()).await;
    let before = count(&stack).await;
    let close = submit(&stack, &ticket, &parent, 3, Action::CloseSession).await;
    assert_eq!(close["kind"], "closed", "{close}");
    assert_eq!(count(&stack).await, before);
    let blocked = submit(&stack, &ticket, &parent, 6, auto()).await;
    assert_eq!(blocked["reason"], "sessionClosed", "{blocked}");
    let reopened = submit(&stack, &ticket, &parent, 7, Action::ReopenSession).await;
    assert_eq!(reopened["kind"], "reopened", "{reopened}");
    let placed = submit(&stack, &ticket, &parent, 4, auto()).await;
    assert_eq!(placed["kind"], "started", "{placed}");
    let archive = submit(&stack, &ticket, &parent, 5, Action::ArchiveSession).await;
    assert_eq!(archive["kind"], "archived", "{archive}");
    stack.restart().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    assert_eq!(
        submit(&stack, &ticket, &parent, 5, Action::ArchiveSession).await,
        archive
    );
    let page = serde_json::to_value(switchboard_session_calls::PageRequest {
        side_lease_id: None,
        address: stack.address_of(&parent),
        selector: switchboard_session_calls::PageSelector::Newest,
        limit: 20.try_into().expect("items"),
        max_bytes: (1_u32 << 20).try_into().expect("bytes"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("page");
    let allowed = stack
        .reader
        .call("session_read_page", &page, Some(&ticket))
        .await
        .expect("page")
        .structured();
    assert!(
        allowed["body"]["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "{allowed}"
    );
    let proof = format!("LocalOwner {}", stack.owner_proof());
    let refused = stack
        .reader
        .call("session_read_page", &page, Some(&proof))
        .await
        .expect("owner without a workspace ticket")
        .structured();
    assert_eq!(refused["ending"]["kind"], "refused", "{refused}");
    let before = agent_methods(&stack);
    let denied = submit(&stack, &ticket, &parent, 8, auto()).await;
    assert_eq!(denied["reason"], "sessionArchived", "{denied}");
    assert_eq!(before, agent_methods(&stack));
    stack.stop().await;
}

#[tokio::test]
async fn acp_peer_without_compaction_or_embedded_context_refuses_both() {
    use serde_json::json;

    let stack = Box::pin(V10Stack::start_daily_acp("agent-receipt")).await;
    let (mut stack, ticket, session) = Box::pin(with_live_session(stack)).await;
    let before = count(&stack).await;
    let compact = submit(&stack, &ticket, &session, 12, Action::CompactSession).await;
    assert_eq!(compact["reason"], "compactUnsupported", "{compact}");
    let piece = "JVBERi0=";
    let stage = stack.reader.call("session_command_stage_begin", &json!({
        "address":stack.address_of(&session),"readVersion":2,"requestId":request_id(52),
        "expiresAtMs":u64::MAX,"verb":{"kind":"attachment"},"settings":{},
        "encodedLen":piece.len(),"sha256Hex":switchboard_session_command_service::sha256_hex(piece.as_bytes()),
        "mediaType":"application/pdf","name":"book.pdf","isText":false
    }),Some(&ticket)).await.expect("stage unsupported PDF").structured();
    assert_eq!(
        stage["response"]["ending"]["reason"], "contentUnsupported",
        "{stage}"
    );
    assert_eq!(count(&stack).await, before);
    stack.stop().await;
}

#[tokio::test]
async fn claude_sdk_starts_native_compaction() {
    let (mut stack, ticket, parent) = Box::pin(live()).await;
    let before = count(&stack).await;
    let compact = submit(&stack, &ticket, &parent, 12, Action::CompactSession).await;
    assert_eq!(compact["kind"], "compactionStarted", "{compact}");
    assert_eq!(count(&stack).await, before);
    stack.stop().await;
}

#[tokio::test]
async fn a_stalled_fork_releases_the_parent_then_registers_and_replays_once() {
    let (mut stack, ticket, parent) = Box::pin(live()).await;
    let before = count(&stack).await;
    let running = submit(
        &stack,
        &ticket,
        &parent,
        10,
        Action::AutoPrompt {
            parts: vec![PromptPart::Text {
                text: "hold".into(),
            }],
            settings: PromptSettings::unchanged(),
        },
    )
    .await;
    assert_eq!(running["kind"], "started", "{running}");
    let turn = running["turnId"]
        .as_str()
        .expect("turn")
        .parse()
        .expect("turn ID");
    let (held, release) = stack
        .supervisor()
        .hold_before_initial_register_for_test()
        .expect("registrar");
    let fork = submit(
        &stack,
        &ticket,
        &parent,
        8,
        Action::ForkSession { cut_item_id: None },
    );
    let (answer, ()) = tokio::join!(fork, async {
        held.await.expect("child has launched");
        let stopped = submit(
            &stack,
            &ticket,
            &parent,
            11,
            Action::InterruptTurn {
                target_turn_id: turn,
            },
        )
        .await;
        assert_eq!(stopped["kind"], "stopRequested", "{stopped}");
        let renamed = submit(
            &stack,
            &ticket,
            &parent,
            9,
            Action::RenameSession {
                title: "during fork".into(),
            },
        )
        .await;
        assert_eq!(renamed["kind"], "renamed", "{renamed}");
        stack
            .clock
            .advance(std::time::Duration::from_secs(60))
            .expect("deadline");
    });
    assert_eq!(answer["kind"], "mayHaveHappened", "{answer}");
    let ticket = ticket_credential(&stack.owner_ticket().await);
    let mut follow = stack
        .reader
        .open_follow(
            &serde_json::json!({
                "address": stack.address_of(&parent), "readVersion": 2,
                "start":{"kind":"baselineAsOf"}, "maxBytes":1 << 20
            }),
            &ticket,
        )
        .await
        .expect("follow the held fork");
    use switchboard_session_calls::FollowFrame;
    use switchboard_session_payloads::{CommandReceiptState, SessionEventPayload};
    assert!(matches!(
        super::live_session_items::next_checked_frame(&mut follow).await,
        FollowFrame::Baseline { .. }
    ));
    let fork_id = request_id(8);
    release.send(()).expect("registered task is still owned");
    loop {
        match super::live_session_items::next_checked_frame(&mut follow).await {
            FollowFrame::Event { record, .. } if record.request_id == fork_id => {
                let SessionEventPayload::ReceiptStatus { status } = record.payload else {
                    continue;
                };
                assert_eq!(status.state, CommandReceiptState::Ended);
                break;
            }
            FollowFrame::End { end, .. } => panic!("follow ended before the fork settled: {end:?}"),
            _ => {}
        }
    }
    drop(follow);
    let fork = Action::ForkSession { cut_item_id: None };
    let saved = submit(&stack, &ticket, &parent, 8, fork.clone()).await;
    assert_eq!(saved["kind"], "forked", "{saved}");
    assert_eq!(submit(&stack, &ticket, &parent, 8, fork).await, saved);
    let child = saved["child"]["sessionId"].as_str().expect("child");
    let methods = agent_methods(&stack);
    assert_eq!(
        methods
            .iter()
            .filter(|f| f["method"] == "forkSession")
            .count(),
        1
    );
    assert!(
        !methods
            .iter()
            .any(|f| f["method"] == "deleteSession" && f["sessionId"] == child)
    );
    assert_eq!(count(&stack).await, before + 1);
    stack.stop().await;
}

fn agent_methods(stack: &V10Stack) -> Vec<Value> {
    let receipt = stack
        .work_directory()
        .parent()
        .expect("root")
        .join("daily-commands");
    read_agent_frames(&receipt)
}

fn read_agent_frames(receipt: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(receipt)
        .expect("agent frames")
        .lines()
        .map(|row| serde_json::from_str(row).expect("frame"))
        .collect()
}

#[tokio::test]
async fn client_choices_on_the_owner_ticket_and_settings_load_the_fork() {
    use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
    use serde_json::json;
    let (mut stack, ticket, parent) = Box::pin(live()).await;
    let child = submit(
        &stack,
        &ticket,
        &parent,
        21,
        Action::ForkSession { cut_item_id: None },
    )
    .await;
    let address = stack.address_of(child["child"]["sessionId"].as_str().unwrap());
    let call = async |name: &str, args: Value| {
        stack
            .reader
            .call(name, &args, Some(&ticket))
            .await
            .unwrap()
            .structured()
    };
    let inspect = json!({"readVersion":2,"address":address});
    let view = call("session_capabilities", inspect.clone()).await;
    assert_eq!(view["agentProgram"], "claude", "{view}");
    assert_eq!(view["state"], "notLoaded");
    assert_eq!(view["models"], json!([]));
    assert_eq!(view["can"]["changeSettings"]["yes"], true);
    let options = call(
        "session_start_options",
        json!({"readVersion":2,"workspaceId":SESSION_WORKSPACE}),
    )
    .await;
    assert!(
        options["folders"]
            .as_array()
            .unwrap()
            .contains(&view["workingDirectory"])
    );
    assert!(
        options["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["agentProgram"] == "claude")
    );
    let refusal = call(
        "session_settings_change",
        json!({"readVersion":2,"address":address,"model":"never","effort":"high","mode":"bypassPermissions"}),
    )
    .await;
    assert_eq!(refusal["refused"]["reason"], "needsApproval");
    assert_eq!(refusal["applied"], json!({}));
    let applied = call(
        "session_settings_change",
        json!({"readVersion":2,"address":address,"mode":"auto"}),
    )
    .await;
    assert!(applied.get("refused").is_none(), "{applied}");
    assert!(applied["applied"]["mode"].is_string(), "{applied}");
    let loaded = call("session_capabilities", inspect).await;
    assert_eq!(loaded["state"], "loaded");
    if loaded["current"]["mode"].is_string() {
        assert_eq!(loaded["current"]["mode"], applied["applied"]["mode"]);
    }
    stack.stop().await;
}

#[tokio::test]
async fn restored_cursor_repopulates_start_options_and_distinguishes_commands() {
    use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
    use serde_json::json;
    let mut stack = V10Stack::start_client_offers().await;
    let target = super::live_session::create_for_endpoint(
        &stack.supervisor(),
        &stack.session,
        stack.work_directory(),
        stack.owner(),
        "019f0000-0000-7000-8000-00000000df40",
        None,
        "cursor-local",
    )
    .await;
    for restored in [false, true] {
        if restored {
            stack.restart().await;
        }
        let ticket = ticket_credential(&stack.owner_ticket().await);
        stack.reader = super::read_client::DirectReader::unix_socket(
            &stack.work_directory().join("c/control.sock"),
        );
        stack.inspect_when_ready(&ticket).await;
        if restored {
            let started = submit(
                &stack,
                &ticket,
                &String::from(target.session_id.clone()),
                42,
                auto(),
            )
            .await;
            assert_eq!(started["kind"], "started", "{started}");
        } else {
            prompt(
                &stack,
                &target,
                "019f0000-0000-7000-8000-00000000df41",
                "read choices",
            )
            .await;
        }
        let address = stack.address_of(&String::from(target.session_id.clone()));
        let view = stack
            .reader
            .call(
                "session_capabilities",
                &json!({"address":address,"readVersion":2}),
                Some(&ticket),
            )
            .await
            .unwrap()
            .structured();
        assert_eq!(view["commands"][0]["name"], "run", "{view}");
        assert_eq!(view["skills"][0]["name"], "review", "{view}");
        let options = stack
            .reader
            .call(
                "session_start_options",
                &json!({"workspaceId":SESSION_WORKSPACE,"readVersion":2}),
                Some(&ticket),
            )
            .await
            .unwrap()
            .structured();
        let cursor = options["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["agentProgram"] == "cursor")
            .unwrap();
        assert_eq!(cursor["catalogue"], "lastSeen");
        assert_eq!(cursor["models"][0]["id"], "old");
        assert_eq!(cursor["models"][0]["efforts"], json!(["low"]));
        assert_eq!(cursor["models"][1]["efforts"], json!([]));
    }
    stack.stop().await;
}

#[path = "session_fixtures/daily_attachment_and_mode.rs"]
mod daily_attachment_and_mode;
