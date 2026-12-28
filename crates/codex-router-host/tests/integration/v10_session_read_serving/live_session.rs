//! Live sessions on a V10 stack (Lead decision G14 option A): created by the owner's operator
//! start through the runtime's own supervisor and registered with Central in the session
//! workspace, prompted, closed, explicitly reopened and loaded at `claude-local`.

use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationCreateRequest, ConversationLoadRequest,
    ConversationOperationFailureKind, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, ConversationPromptRequest,
    ConversationReopenRequest, EndpointRef, MessageContent, OperationId, PositiveSeconds,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess,
    SessionRef,
};
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};

use super::stack::V10Stack;

fn operation(id: &str) -> OperationId {
    OperationId::try_from(id.to_owned()).expect("operation id")
}

/// Waits for settlement on the supervisor's injected clock.
async fn settled(
    supervisor: &codex_router_host::ExternalProviderSupervisor,
    operation_id: OperationId,
) -> ConversationOperationSettlement {
    let waited = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: PositiveSeconds::try_from(30).expect("seconds"),
        })
        .await
        .expect("wait answered");
    let ConversationOperationWaitOutput::Available { settlement } = waited.output else {
        panic!("the operation did not settle: {:?}", waited.output);
    };
    settlement
}

/// Starts a session at `claude-local` as the owner's operator start in the session workspace;
/// answers its hub address.
pub(super) async fn create_live_session(stack: &V10Stack, operation_id: &str) -> SessionRef {
    create_live_session_with_model(stack, operation_id, None).await
}

pub(super) async fn create_live_session_with_model(
    stack: &V10Stack,
    operation_id: &str,
    model: Option<String>,
) -> SessionRef {
    create_on(
        &stack.supervisor(),
        &stack.session,
        stack.work_directory(),
        stack.owner(),
        operation_id,
        model,
    )
    .await
}

pub(super) async fn create_on(
    supervisor: &codex_router_host::ExternalProviderSupervisor,
    session: &SessionRef,
    directory: &std::path::Path,
    owner: collaboration_protocol::ProviderIdentity,
    operation_id: &str,
    model: Option<String>,
) -> SessionRef {
    create_for_endpoint(
        supervisor,
        session,
        directory,
        owner,
        operation_id,
        model,
        "claude-local",
    )
    .await
}

pub(super) async fn create_for_endpoint(
    supervisor: &codex_router_host::ExternalProviderSupervisor,
    session: &SessionRef,
    directory: &std::path::Path,
    owner: collaboration_protocol::ProviderIdentity,
    operation_id: &str,
    model: Option<String>,
    endpoint: &str,
) -> SessionRef {
    let request = ConversationCreateRequest {
        operation_id: operation(operation_id),
        endpoint: EndpointRef {
            service_id: session.endpoint.service_id.clone(),
            endpoint_id: endpoint.to_owned().try_into().expect("endpoint"),
        },
        generation: None,
        working_directory: ProviderWorkingDirectory::try_from(directory.display().to_string())
            .expect("working directory"),
        created_by: owner.clone(),
        approver: owner,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WorkspaceWrite,
        },
        // The agent picks its own default mode, as `--mode auto` asks.
        settings: Some(ProviderRequestedSettings {
            mode: Some("auto".to_owned()),
            model: model.clone(),
            effort: None,
            fast: None,
        }),
        work_roots: Vec::new(),
        target_machine_id: None,
        full_access_approval_id: None,
    };
    let admitted = supervisor
        .admit_fixture_start_for_test(
            request,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(
                    SESSION_WORKSPACE.parse().expect("workspace"),
                ),
            },
        )
        .unwrap_or_else(|refused| panic!("operator start refused: {}", refused.message()));
    supervisor
        .create_admitted_for_test(admitted)
        .await
        .expect("create submitted");
    match settled(supervisor, operation(operation_id)).await {
        ConversationOperationSettlement::Created {
            target,
            effective_settings,
        } => {
            if model.is_some() {
                let applied = effective_settings
                    .model
                    .as_deref()
                    .expect("provider confirmed a model");
                assert!(
                    applied.to_ascii_lowercase().contains("haiku"),
                    "provider did not select Haiku"
                );
            }
            target
        }
        other => panic!("the session was not created: {other:?}"),
    }
}

/// Prompts `target` with `text` as the owner and waits for the turn to settle.
pub(super) async fn prompt(stack: &V10Stack, target: &SessionRef, operation_id: &str, text: &str) {
    submit_prompt(
        &stack.supervisor(),
        stack.owner(),
        target,
        operation_id,
        text,
    )
    .await;
    let settlement = settled(&stack.supervisor(), operation(operation_id)).await;
    assert!(
        matches!(
            settlement,
            ConversationOperationSettlement::PromptCompleted { .. }
        ),
        "the prompt did not complete"
    );
}

pub(super) async fn submit_prompt(
    supervisor: &codex_router_host::ExternalProviderSupervisor,
    owner: collaboration_protocol::ProviderIdentity,
    target: &SessionRef,
    operation_id: &str,
    text: &str,
) {
    supervisor
        .prompt(ConversationPromptRequest {
            operation_id: operation(operation_id),
            input_id: None,
            target: target.clone(),
            generation: None,
            requested_by: owner.clone(),
            approver: owner,
            prompt: MessageContent::HumanUser {
                text: text.to_owned().try_into().expect("prompt text"),
            },
            delivery: collaboration_protocol::MessageDelivery::default(),
        })
        .await
        .expect("prompt submitted");
}

/// Closes `target` as the owner: its agent program stops; its history stays saved.
pub(super) async fn close(stack: &V10Stack, target: &SessionRef, operation_id: &str) {
    stack
        .supervisor()
        .close(ConversationCloseRequest {
            operation_id: operation(operation_id),
            target: target.clone(),
            generation: None,
            requested_by: stack.owner(),
            approver: stack.owner(),
        })
        .await
        .expect("close submitted");
    let settlement = settled(&stack.supervisor(), operation(operation_id)).await;
    assert!(
        matches!(settlement, ConversationOperationSettlement::Closed { .. }),
        "the session closed: {settlement:?}"
    );
}

/// The read address of the live session `target`.
fn live_address(stack: &V10Stack, target: &SessionRef) -> workspace_ids::SessionReadAddress {
    stack.address_of(&String::from(target.session_id.clone()))
}

/// What inspect reports of the readiness of `target` to the owner's `ticket`.
async fn readiness_of(stack: &V10Stack, ticket: &str, target: &SessionRef) -> serde_json::Value {
    let request = serde_json::to_value(switchboard_session_calls::InspectRequest {
        address: live_address(stack, target),
        read_version: switchboard_session_calls::ReadContractVersion::SERVED,
    })
    .expect("inspect request");
    stack
        .reader
        .call("session_read_inspect", &request, Some(ticket))
        .await
        .expect("inspect")
        .structured()["body"]["readiness"]
        .clone()
}

/// Load queries a case makes while a load finishes; each is one real HTTP exchange.
const LOAD_QUERY_ATTEMPTS: usize = 2_000;

/// The sessions Central has registered in this stack's organization.
async fn registered_sessions(stack: &V10Stack) -> usize {
    stack
        .central
        .host
        .list_registered_sessions_for_test(&stack.central.organization_id)
        .await
        .expect("registered sessions")
        .len()
}

/// V10 case 3 on a real session (G14 option A): created by the owner's operator start and
/// registered with Central, prompted once, then closed. Inspect reports it saved but not
/// loaded with the history it had; a ticket alone never loads it. After explicit Reopen the owner's load (their
/// ticket and local owner proof) starts loading it, its query answers the same, and it is then
/// live; a follow from the baseline sends that history once, as of the saved head. No read
/// creates a session.
///
/// The agent's reply to the earlier exchange was saved by the session's owner as it was told
/// (DEL-12), so the baseline holds it, whole, under the Router's own UUIDv7 id. The reload's
/// replay of the same reply is not saved again (R40).
#[tokio::test]
async fn a_closed_session_reads_saved_not_loaded_and_the_owners_load_makes_it_live() {
    use super::read_client::ticket_credential;
    use serde_json::{Value, json};
    use switchboard_session_calls::{
        FollowRequest, FollowStart, InspectRequest, ReadContractVersion,
    };

    let mut stack = V10Stack::start_live().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let target = create_live_session(&stack, "019f0000-0000-7000-8000-00000000f001").await;
    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f002",
        "the earlier exchange",
    )
    .await;
    let address = stack.address_of(&String::from(target.session_id.clone()));
    let address_json = serde_json::to_value(&address).expect("address");
    let inspect_request = serde_json::to_value(InspectRequest {
        address: address.clone(),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("inspect request");
    let readiness = |answer: Value| answer["body"]["readiness"].clone();
    let inspect = || async {
        stack
            .reader
            .call("session_read_inspect", &inspect_request, Some(&ticket))
            .await
            .expect("inspect")
            .structured()
    };

    let live = readiness(inspect().await);
    assert_eq!(live["kind"], "live", "{live}");
    let history_id = live["historyId"].clone();
    // Wait until the earlier exchange's reply AND following TurnEnded have committed in SQLite
    // before closing, so `saved_head` read after close reflects the settled turn (B1 serializes
    // saving batches so TurnEnded commits after ItemFinished).
    let mut drain_request = serde_json::to_value(FollowRequest {
        address: address.clone(),
        start: FollowStart::AfterPage {
            history_id: history_id
                .as_str()
                .expect("history id string")
                .parse()
                .expect("history id"),
            as_of: 0_u64.into(),
        },
        max_bytes: (1_u32 << 20).try_into().expect("bytes"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("drain follow request");
    drain_request["address"] = address_json.clone();
    let mut drain_follow = stack
        .reader
        .open_follow(&drain_request, &ticket)
        .await
        .expect("drain follow");
    let reply_event: u64 = loop {
        let message = drain_follow
            .next_message()
            .await
            .expect("drain frame")
            .expect("drain stream stays open");
        let frame = &message["params"]["frame"];
        if frame["kind"] == "event"
            && frame["record"]["payload"]["kind"] == "item"
            && frame["record"]["payload"]["item"]["body"]["body"]["text"]["text"] == "beforeafter"
        {
            break frame["position"]["event"]
                .as_str()
                .expect("reply event number")
                .parse()
                .expect("u64 event number");
        }
    };
    drop(drain_follow);
    let mut turn_ended_saved = false;
    for _ in 0..LOAD_QUERY_ATTEMPTS {
        let current_head: u64 = readiness(inspect().await)["savedHead"]
            .as_str()
            .expect("savedHead string")
            .parse()
            .expect("u64 savedHead");
        if current_head > reply_event {
            turn_ended_saved = true;
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        turn_ended_saved,
        "TurnEnded committed after reply_event={reply_event}"
    );

    close(&stack, &target, "019f0000-0000-7000-8000-00000000f003").await;
    let registered = registered_sessions(&stack).await;
    // A closed session's history no longer grows: its head is the one the baseline is as of.
    let saved = readiness(inspect().await);
    let saved_head = saved["savedHead"].clone();
    assert_eq!(
        saved,
        json!({"kind": "savedNotLoaded", "historyId": history_id, "savedHead": saved_head})
    );
    assert_ne!(saved_head, json!("0"), "the exchange was saved");

    let load = serde_json::to_value(switchboard_session_payloads::LoadRequest {
        address: address.clone(),
        operation_id: "019f0000-0000-7000-8000-00000000f004"
            .parse()
            .expect("operation"),
    })
    .expect("load request");
    let ticket_alone = stack
        .reader
        .call("session_read_load", &load, Some(&ticket))
        .await
        .expect("ticket-only load");
    assert_eq!(
        ticket_alone.structured(),
        json!({"kind": "ending", "ending": {"kind": "refused"}})
    );
    assert_eq!(
        readiness(inspect().await)["kind"],
        "savedNotLoaded",
        "a refused load starts nothing"
    );

    // D217: even the owner cannot implicitly reopen a saved Closed session by loading.
    let refused = stack
        .supervisor()
        .load(ConversationLoadRequest {
            operation_id: operation("019f0000-0000-7000-8000-00000000f005"),
            target: target.clone(),
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                stack.work_directory().display().to_string(),
            )
            .expect("saved work directory"),
            requested_by: stack.owner(),
            approver: stack.owner(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WorkspaceWrite,
            },
        })
        .await
        .expect_err("Closed must refuse fresh load");
    assert_eq!(
        refused.kind,
        ConversationOperationFailureKind::SessionClosed
    );
    assert_eq!(
        refused.effect,
        collaboration_protocol::ProviderOperationEffect::None
    );
    assert_eq!(readiness(inspect().await), saved);

    let reopen = operation("019f0000-0000-7000-8000-00000000f006");
    stack
        .supervisor()
        .reopen(ConversationReopenRequest {
            operation_id: reopen.clone(),
            target: target.clone(),
            generation: None,
            requested_by: stack.owner(),
            approver: stack.owner(),
        })
        .await
        .expect("owner submitted reopen");
    let result = settled(&stack.supervisor(), reopen).await;
    assert!(
        matches!(result, ConversationOperationSettlement::Reopened { target: ref reopened } if reopened == &target),
        "{result:?}"
    );
    assert_eq!(
        readiness(inspect().await),
        saved,
        "reopen itself never loads history"
    );

    let loading = json!({
        "kind": "ok", "address": address_json, "waitingPrompts": [],
        "body": {"operationId": "019f0000-0000-7000-8000-00000000f004", "state": "loading"},
    });
    let loaded = stack
        .reader
        .call_as_owner("session_read_load", &load, &ticket, &stack.owner_proof())
        .await
        .expect("load");
    assert_eq!(loaded.structured(), loading);
    // The load finishes on its own; its query reads where it is, until it is loaded.
    let mut loaded_answer = None;
    for _ in 0..LOAD_QUERY_ATTEMPTS {
        let queried = stack
            .reader
            .call_as_owner(
                "session_read_load_query",
                &load,
                &ticket,
                &stack.owner_proof(),
            )
            .await
            .expect("load query")
            .structured();
        let mut expected = loading.clone();
        if queried["body"]["state"] == "loaded" {
            expected["body"]["state"] = json!("loaded");
            assert_eq!(queried, expected);
            loaded_answer = Some(queried);
            break;
        }
        assert_eq!(queried, expected, "a load in progress answers loading");
        tokio::task::yield_now().await;
    }
    assert!(loaded_answer.is_some(), "the load finished");
    let reloaded = readiness(inspect().await);
    assert_eq!(reloaded["kind"], "live", "{reloaded}");
    assert_eq!(reloaded["historyId"], history_id);

    let mut follow = serde_json::to_value(FollowRequest {
        address,
        start: FollowStart::BaselineAsOf { as_of: None },
        max_bytes: (1_u32 << 20).try_into().expect("bytes"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("follow request");
    follow["address"] = address_json;
    let baseline = stack
        .reader
        .follow_events(&follow, &ticket, 1)
        .await
        .expect("follow");
    let items = baseline
        .first()
        .and_then(|frame| frame["params"]["frame"]["items"].as_array())
        .expect("baseline items");
    assert_eq!(
        baseline,
        vec![json!({
            "jsonrpc": "2.0",
            "method": "notifications/switchboard/session_follow_frame",
            "params": {"frame": {
                "kind": "baseline", "ordinal": 1, "historyId": history_id,
                "asOf": saved_head, "items": items,
            }},
        })]
    );
    let replies: Vec<&Value> = items
        .iter()
        .filter(|item| item["body"]["kind"] == "assistant")
        .collect();
    let [reply] = replies.as_slice() else {
        panic!("the reply once: the reload's replay of it was not saved again: {baseline:?}");
    };
    assert_eq!(
        reply["body"]["body"],
        json!({"kind": "message", "text": {"text": "beforeafter", "cut": false}}),
        "the agent's whole reply was saved: {baseline:?}"
    );
    let reply_id = reply["id"].as_str().expect("the reply's id");
    assert_eq!(
        uuid::Uuid::parse_str(reply_id).map(|id| id.get_version_num()),
        Ok(7),
        "the Router's own UUIDv7 id"
    );
    assert!(
        items
            .iter()
            .all(|item| item["body"]["kind"] == "assistant" || item["body"]["kind"] == "session"),
        "beside the reply, only the agent's notes about the session: {baseline:?}"
    );
    assert_eq!(
        registered_sessions(&stack).await,
        registered,
        "no read or load created a session"
    );
    stack.stop().await;
}

/// V10 case 2 on real positions (Verifier R1 F1): the run a live session was read in before a
/// restart, and a second real session's history, are each answered with one start-again and
/// no session record after the restart; no read creates a session. (Resuming with no record
/// repeated or lost needs item frames, which wait on G15.)
#[tokio::test]
async fn real_positions_from_a_run_before_a_restart_or_another_session_start_again() {
    use super::read_client::ticket_credential;
    use serde_json::{Value, json};
    use switchboard_session_calls::{FollowRequest, FollowStart, ReadContractVersion};

    let mut stack = V10Stack::start_live().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let first = create_live_session(&stack, "019f0000-0000-7000-8000-00000000f011").await;
    prompt(
        &stack,
        &first,
        "019f0000-0000-7000-8000-00000000f012",
        "first",
    )
    .await;
    let second = create_live_session(&stack, "019f0000-0000-7000-8000-00000000f013").await;
    prompt(
        &stack,
        &second,
        "019f0000-0000-7000-8000-00000000f014",
        "second",
    )
    .await;
    let before_restart = readiness_of(&stack, &ticket, &first).await;
    assert_eq!(before_restart["kind"], "live", "{before_restart}");
    let issued_run = before_restart["routerRunId"].clone();
    let second_history = readiness_of(&stack, &ticket, &second).await["historyId"].clone();
    let registered = registered_sessions(&stack).await;

    stack.restart().await;
    stack.inspect_when_ready(&ticket).await;
    let after_restart = readiness_of(&stack, &ticket, &first).await;
    assert_eq!(after_restart["kind"], "savedNotLoaded", "{after_restart}");

    let address = serde_json::to_value(live_address(&stack, &first)).expect("address");
    for (position, reason) in [
        (
            json!({"kind": "inMemoryRun", "routerRunId": issued_run, "event": "1"}),
            "runRestarted",
        ),
        (
            json!({"kind": "savedHistory", "historyId": second_history, "event": "1"}),
            "positionUnknown",
        ),
    ] {
        let mut request = serde_json::to_value(FollowRequest {
            address: live_address(&stack, &first),
            start: FollowStart::BaselineAsOf { as_of: None },
            max_bytes: (1_u32 << 20).try_into().expect("bytes"),
            read_version: ReadContractVersion::SERVED,
        })
        .expect("follow request");
        request["start"] = json!({"kind": "afterPosition", "position": position});
        let answered = stack
            .reader
            .follow_events(&request, &ticket, 1)
            .await
            .expect("follow");
        assert_eq!(
            answered
                .iter()
                .map(|message| message["result"]["structuredContent"].clone())
                .collect::<Vec<Value>>(),
            vec![json!({"kind": "end", "ordinal": 1, "end": {
                "kind": "ended",
                "ending": {"kind": "startAgain", "address": address, "reason": reason},
                "lastPosition": null,
            }})],
            "{reason}"
        );
    }
    assert_eq!(
        registered_sessions(&stack).await,
        registered,
        "no read created a session"
    );
    stack.stop().await;
}
