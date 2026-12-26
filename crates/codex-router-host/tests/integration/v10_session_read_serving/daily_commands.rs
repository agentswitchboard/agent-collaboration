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

async fn submit(
    stack: &V10Stack,
    ticket: &str,
    session: &str,
    number: u32,
    action: Action,
) -> Value {
    let body = serde_json::to_value(CommandRequest {
        address: stack.address_of(session),
        read_version: ReadContractVersion::SERVED,
        request_id: format!("019f0000-0000-7000-8000-{number:012x}")
            .parse()
            .expect("request"),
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
    let mut stack = V10Stack::start_daily().await;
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
async fn claude_without_a_skill_source_refuses_compact() {
    let (mut stack, ticket, parent) = Box::pin(live()).await;
    let before = count(&stack).await;
    let compact = submit(&stack, &ticket, &parent, 12, Action::CompactSession).await;
    assert_eq!(
        compact["reason"], "compactUnsupported",
        "unqualified Claude fixture has no skill source: {compact}"
    );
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
    release.send(()).expect("registered task is still owned");
    let ticket = ticket_credential(&stack.owner_ticket().await);
    let fork = Action::ForkSession { cut_item_id: None };
    let mut saved = answer;
    for _ in 0..100_000 {
        saved = submit(&stack, &ticket, &parent, 8, fork.clone()).await;
        if saved["kind"] == "forked" {
            break;
        }
        assert_eq!(saved["kind"], "mayHaveHappened");
        tokio::task::yield_now().await;
    }
    assert_eq!(saved["kind"], "forked", "{saved}");
    assert_eq!(submit(&stack, &ticket, &parent, 8, fork).await, saved);
    let child = saved["child"]["sessionId"].as_str().expect("child");
    let methods = agent_methods(&stack);
    assert_eq!(
        methods
            .iter()
            .filter(|f| f["method"] == "session/fork")
            .count(),
        1
    );
    assert!(
        !methods
            .iter()
            .any(|f| f["method"] == "session/close" && f["sessionId"] == child)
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
        json!({"readVersion":2,"address":address,"model":"never","mode":"bypassPermissions"}),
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
    assert_eq!(loaded["current"]["mode"], applied["applied"]["mode"]);
    stack.stop().await;
}
