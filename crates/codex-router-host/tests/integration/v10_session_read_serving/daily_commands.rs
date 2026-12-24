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
    let (mut stack, ticket, parent) = live().await;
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
    let (mut stack, ticket, parent) = live().await;
    let before = count(&stack).await;
    let close = submit(&stack, &ticket, &parent, 3, Action::CloseSession).await;
    assert_eq!(close["kind"], "closed", "{close}");
    assert_eq!(count(&stack).await, before);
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
    let denied = submit(&stack, &ticket, &parent, 6, auto()).await;
    assert_eq!(denied["reason"], "sessionEnded", "{denied}");
    assert_eq!(before, agent_methods(&stack));
    stack.stop().await;
}

#[tokio::test]
async fn a_private_question_creates_no_central_session() {
    let (mut stack, ticket, parent) = live().await;
    let before = count(&stack).await;
    let compact = submit(&stack, &ticket, &parent, 12, Action::CompactSession).await;
    assert_eq!(
        compact["reason"], "compactUnsupported",
        "unqualified Claude fixture has no skill source: {compact}"
    );
    let question = Action::SideChat {
        question: "privatequestioncanary".into(),
        side_chat_id: None,
    };
    let local = local_sessions(&stack).await;
    let reply = submit(&stack, &ticket, &parent, 7, question.clone()).await;
    assert_eq!(reply["kind"], "sideChatAnswered", "{reply}");
    assert_eq!(reply["answerMarkdown"], "privateanswercanary");
    let follow = serde_json::to_value(switchboard_session_calls::FollowRequest {
        address: stack.address_of(&parent),
        start: switchboard_session_calls::FollowStart::BaselineAsOf { as_of: None },
        max_bytes: (1_u32 << 20).try_into().expect("bytes"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("follow");
    let baseline = stack
        .reader
        .follow_events(&follow, &ticket, 1)
        .await
        .expect("baseline");
    assert_eq!(baseline[0]["params"]["frame"]["kind"], "baseline");
    for marker in ["privatequestioncanary", "privateanswercanary"] {
        assert!(!format!("{baseline:?}").contains(marker));
        let search = serde_json::to_value(switchboard_session_calls::SearchRequest {
            machine_id: stack.machine.clone(),
            selector: switchboard_session_calls::SearchSelector::Words {
                words: marker.parse().expect("words"),
            },
            limit: 10.try_into().expect("limit"),
            read_version: ReadContractVersion::SERVED,
        })
        .expect("search");
        let answer = stack
            .reader
            .call("session_read_search", &search, Some(&ticket))
            .await
            .expect("search")
            .structured();
        assert_eq!(answer["body"]["hits"], serde_json::json!([]), "{answer}");
    }
    assert_eq!(count(&stack).await, before);
    stack.restart().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    assert_eq!(submit(&stack, &ticket, &parent, 7, question).await, reply);
    assert_eq!(local_sessions(&stack).await, local);
    assert_eq!(count(&stack).await, before);
    stack.stop().await;
}

#[tokio::test]
async fn a_stalled_fork_releases_the_parent_and_never_publishes_an_orphan() {
    let (mut stack, ticket, parent) = live().await;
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
            .advance(std::time::Duration::from_secs(10))
            .expect("deadline");
    });
    assert_eq!(answer["kind"], "mayHaveHappened", "{answer}");
    release.send(()).expect("registered task is still owned");
    for _ in 0..100_000 {
        if agent_methods(&stack)
            .iter()
            .any(|f| f["method"] == "session/close" && f["sessionId"] == "session-2")
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        agent_methods(&stack)
            .iter()
            .any(|f| f["method"] == "session/close" && f["sessionId"] == "session-2")
    );
    assert_eq!(count(&stack).await, before);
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

async fn local_sessions(stack: &V10Stack) -> std::collections::BTreeSet<String> {
    let mut store = switchboard_session_store::ProviderOperationStore::open(
        &stack.work_directory().join("c/provider-operations.sqlite"),
    )
    .await
    .expect("store");
    let ids = store.managed_session_ids().await.expect("session ids");
    store.close().await.expect("close");
    assert!(!ids.is_empty());
    ids
}
