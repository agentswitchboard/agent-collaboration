//! Real shipping `ManagedAcpNoticeAdapter` proofs for `ClaimedNotice::board` (`notices/DEL-01`,
//! R1/V1): exercises multi-workspace and single-workspace board notices through the real
//! `ExternalProviderSupervisor` -> `SessionOwnerDoor` -> ACP wire (`session/prompt` when Idle,
//! `_session/steering` when Running, and `SteerNotInjected` followed by direct retry when the
//! provider responds `promptRequired`).
use super::*;
use switchboard_machine_core_store::{BoardNoticeHandoff, BoardNoticeHandoffRow};
use workspace_model::{ChangeEvent, ChangePosition, ItemRef, central_mail::NoticeItem};

const WS_ONE: &str = "019f0000-0000-7000-8000-0000000000d1";
const WS_TWO: &str = "019f0000-0000-7000-8000-0000000000d2";
const FIRST_BOARD_TEXT: &str = "You have 3 new board changes in workspaces 019f0000-0000-7000-8000-0000000000d1, 019f0000-0000-7000-8000-0000000000d2. Read them with inbox_fetch.";
const SECOND_BOARD_TEXT: &str = "You have 2 new board changes in workspace 019f0000-0000-7000-8000-0000000000d1. Read them with inbox_fetch.";

fn notice_item(workspace: &str, index: u8) -> NoticeItem {
    NoticeItem {
        workspace_id: workspace.parse().unwrap(),
        thread_id: None,
        change_id: format!("019f0000-0000-7000-8010-{index:012x}")
            .parse()
            .unwrap(),
        position: ChangePosition::try_from(u64::from(index) + 1).unwrap(),
        item: ItemRef::Post(
            format!("019f0000-0000-7000-8011-{index:012x}")
                .parse()
                .unwrap(),
        ),
        actor: "019f0000-0000-7000-8000-0000000000d9".parse().unwrap(),
        event: ChangeEvent::Posted,
    }
}

fn board_row(
    target: &MailSessionRef,
    message_id: &str,
    items: Vec<NoticeItem>,
) -> BoardNoticeHandoffRow {
    BoardNoticeHandoffRow {
        message_id: message_id.parse().unwrap(),
        target: target.clone(),
        items,
        handoff: BoardNoticeHandoff::Waiting,
    }
}

fn first_board_notice(
    recipient: &MailSessionRef,
    clock: &ManualClock,
    authority: Arc<NoticeAuthority>,
) -> ClaimedNotice {
    let rows = vec![
        board_row(
            recipient,
            "019f0000-0000-7000-8000-0000000000a1",
            vec![notice_item(WS_ONE, 1), notice_item(WS_TWO, 2)],
        ),
        board_row(
            recipient,
            "019f0000-0000-7000-8000-0000000000a2",
            vec![notice_item(WS_TWO, 3)],
        ),
    ];
    let notice = ClaimedNotice::board(
        recipient.clone(),
        NoticeAttemptId::try_from("019f0000-0000-7000-8000-0000000000a3".to_owned()).unwrap(),
        &rows,
        clock
            .monotonic_now()
            .after(std::time::Duration::from_secs(30)),
        authority,
    )
    .unwrap();
    assert_eq!(notice.text(), FIRST_BOARD_TEXT);
    assert_eq!(notice.board_notices().len(), 2);
    notice
}

fn second_board_notice(
    recipient: &MailSessionRef,
    attempt_id: &str,
    clock: &ManualClock,
    authority: Arc<NoticeAuthority>,
) -> ClaimedNotice {
    let rows = vec![board_row(
        recipient,
        "019f0000-0000-7000-8000-0000000000a4",
        vec![notice_item(WS_ONE, 4), notice_item(WS_ONE, 5)],
    )];
    let notice = ClaimedNotice::board(
        recipient.clone(),
        NoticeAttemptId::try_from(attempt_id.to_owned()).unwrap(),
        &rows,
        clock
            .monotonic_now()
            .after(std::time::Duration::from_secs(30)),
        authority,
    )
    .unwrap();
    assert_eq!(notice.text(), SECOND_BOARD_TEXT);
    assert_eq!(notice.board_notices().len(), 1);
    notice
}

async fn board_acp_fixture(
    clock: Arc<ManualClock>,
    steer_declined: bool,
) -> (SteeringSession, ManagedAcpNoticeAdapter, MailSessionRef) {
    use crate::provider_test_support::AcpFixtureScript;
    use collaboration_protocol::{
        ConversationBindingIdentity, ProviderKind, ProviderOperationKind,
    };
    use provider_session_machines::session_lifecycle_machine::RestoreVia;
    use serde_json::json;
    use switchboard_session_store::{ProviderOperationAdmission, ProviderSessionRecord};

    let root = tempfile::tempdir().unwrap();
    let receipt = root.path().join("wire.json");
    let mut identity = binding();
    identity.runtime.provider = ProviderKind::ClaudeCode;
    identity.endpoint.endpoint_id = collaboration_protocol::EndpointId::try_from(
        ProviderKind::ClaudeCode.canonical_endpoint_id().to_owned(),
    )
    .unwrap();
    let target = SessionRef {
        endpoint: identity.endpoint.clone(),
        session_id: SessionId::try_from("saved-board-notice-session".to_owned()).unwrap(),
    };
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let record = ProviderSessionRecord {
        target: target.clone(),
        working_directory: ProviderWorkingDirectory::try_from(root.path().display().to_string())
            .unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: target.clone().into(),
        approver: target.clone().into(),
        updated_at_ms: 0,
        resume: Default::default(),
    };
    let operation = OperationId::generate();
    store.record_session(&record).await.unwrap();
    store
        .admit(ProviderOperationAdmission {
            operation_id: operation.clone(),
            operation_kind: ProviderOperationKind::ConversationLoad,
            binding: ConversationBindingIdentity::ExternalProvider {
                binding: identity.clone(),
            },
            admitted_at_ms: 0,
        })
        .await
        .unwrap();
    store.record_target(&operation, &target, 0).await.unwrap();
    store.mark_may_have_dispatched(&operation, 0).await.unwrap();

    let script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond(
            "init",
            json!({
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": true, "mcpCapabilities": {"http": true}},
                "agentInfo": {"name": "board-notice-acp-fixture", "version": "1"},
                "_meta": {"steering": {"supported": true}}
            }),
        )
        .expect_request(
            "load",
            "session/load",
            json!({"sessionId": "saved-board-notice-session"}),
        )
        .respond("load", json!({}))
        .record_diagnostics(receipt.clone())
        .expect_request(
            "first-board",
            "session/prompt",
            json!({
                "sessionId": "saved-board-notice-session",
                "prompt": [{"type": "text", "text": FIRST_BOARD_TEXT}]
            }),
        )
        .write_marker(&receipt.with_extension("prompt"));

    let script = if steer_declined {
        script
            .expect_request(
                "steer-board",
                "_session/steering",
                json!({
                    "sessionId": "saved-board-notice-session",
                    "prompt": [{"type": "text", "text": SECOND_BOARD_TEXT}]
                }),
            )
            .write_marker(&receipt.with_extension("steer"))
            .respond("steer-board", json!({"outcome": "promptRequired"}))
            .respond("first-board", json!({"stopReason": "end_turn"}))
            .expect_request(
                "retry-board",
                "session/prompt",
                json!({
                    "sessionId": "saved-board-notice-session",
                    "prompt": [{"type": "text", "text": SECOND_BOARD_TEXT}]
                }),
            )
            .write_marker(&receipt.with_extension("retry"))
            .respond("retry-board", json!({"stopReason": "end_turn"}))
    } else {
        script
            .expect_request(
                "steer-board",
                "_session/steering",
                json!({
                    "sessionId": "saved-board-notice-session",
                    "prompt": [{"type": "text", "text": SECOND_BOARD_TEXT}]
                }),
            )
            .write_marker(&receipt.with_extension("steer"))
            .respond("steer-board", json!({"outcome": "injected"}))
            .expect_message(json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": {"sessionId": "saved-board-notice-session"}
            }))
            .respond("first-board", json!({"stopReason": "cancelled"}))
    };

    let (supervisor, hub) = crate::provider_test_support::bind_scripted_provider(
        identity,
        script.launch(),
        Arc::new(Mutex::new(store)),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock,
    )
    .await
    .unwrap();
    let supervisor = Arc::new(supervisor);
    let owner = supervisor.session_owner_for(&target).unwrap();
    let restored = owner
        .restore_explicit(
            operation.as_str().parse().unwrap(),
            RestoreVia::Load,
            Box::new(record),
        )
        .await
        .unwrap();
    assert_eq!(
        supervisor.owner_session_activity(&target),
        crate::ProviderSessionActivity::Idle,
        "{:?}",
        restored.reply
    );
    let hub_target = serde_json::from_value(serde_json::to_value(&target).unwrap()).unwrap();
    let machine: MachineId = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let recipient = MailSessionRef {
        machine_id: machine.clone(),
        session_id: String::from(target.session_id.clone()).parse().unwrap(),
    };
    let adapter = ManagedAcpNoticeAdapter::new(supervisor.clone(), machine);
    let rig = SteeringSession {
        _root: root,
        receipt,
        target,
        hub,
        hub_target,
        supervisor,
    };
    (rig, adapter, recipient)
}

#[tokio::test]
async fn managed_board_notice_delivers_direct_on_idle_then_steers_running_turn_over_acp_wire() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (rig, adapter, recipient) = board_acp_fixture(clock.clone(), false).await;
    let authority = Arc::new(NoticeAuthority::new());

    // 1. Idle session receives multi-workspace board notice as a direct session/prompt.
    let first = first_board_notice(&recipient, &clock, authority.clone());
    let first_outcome = adapter.ready(&recipient).await.unwrap().offer(first).await;
    assert_eq!(
        first_outcome,
        NoticeWriteOutcome::Written {
            taken_at: clock.utc_now()
        }
    );

    // 2. While that turn is running, a second board notice steers via _session/steering.
    let second = second_board_notice(
        &recipient,
        "019f0000-0000-7000-8000-0000000000a5",
        &clock,
        authority,
    );
    let second_outcome = adapter.ready(&recipient).await.unwrap().offer(second).await;
    assert_eq!(
        second_outcome,
        NoticeWriteOutcome::Written {
            taken_at: clock.utc_now()
        }
    );
    assert!(rig.receipt.with_extension("prompt").is_file());
    assert!(rig.receipt.with_extension("steer").is_file());

    finish_notice_turn(&rig).await;
    rig.supervisor.shutdown().await.unwrap();
    assert_wire_script_completed(&rig, true);
}

#[tokio::test]
async fn managed_board_notice_steer_prompt_required_returns_steer_not_injected_and_allows_direct_retry()
 {
    use provider_session_machines::session_turn_machine::SessionTurn;

    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (rig, adapter, recipient) = board_acp_fixture(clock.clone(), true).await;
    let authority = Arc::new(NoticeAuthority::new());

    // 1. First board notice starts a running foreground turn.
    let first = first_board_notice(&recipient, &clock, authority.clone());
    assert!(matches!(
        adapter.ready(&recipient).await.unwrap().offer(first).await,
        NoticeWriteOutcome::Written { .. }
    ));

    // 2. While running, provider answers promptRequired -> SteerNotInjected (never falls back to
    // a direct prompt inside the same offer).
    let steered = second_board_notice(
        &recipient,
        "019f0000-0000-7000-8000-0000000000a6",
        &clock,
        authority.clone(),
    );
    assert_eq!(
        adapter
            .ready(&recipient)
            .await
            .unwrap()
            .offer(steered)
            .await,
        NoticeWriteOutcome::SteerNotInjected
    );
    let owner = rig.supervisor.session_owner_for(&rig.target).unwrap();
    let mut snapshots = owner.snapshots();
    snapshots
        .wait_for(|snapshot| snapshot.turn == SessionTurn::Idle)
        .await
        .unwrap();
    assert!(rig.receipt.with_extension("steer").is_file());
    assert!(!rig.receipt.with_extension("retry").exists());

    // 3. On the next mark once Idle, the board notice delivers cleanly as a direct prompt.
    clock.advance(std::time::Duration::from_secs(60)).unwrap();
    let retry_attempt = NoticeAttemptId::mint(clock.utc_now());
    let retry = second_board_notice(&recipient, &String::from(retry_attempt), &clock, authority);
    assert_eq!(
        adapter.ready(&recipient).await.unwrap().offer(retry).await,
        NoticeWriteOutcome::Written {
            taken_at: clock.utc_now()
        }
    );
    let retry_input = session_event_model::InputId::new(String::from(retry_attempt)).unwrap();
    snapshots
        .wait_for(|snapshot| {
            snapshot
                .last_live_turn
                .as_ref()
                .is_some_and(|turn| turn.input == retry_input)
        })
        .await
        .unwrap();
    assert!(rig.receipt.with_extension("retry").is_file());
    rig.supervisor.shutdown().await.unwrap();
    assert_wire_script_completed(&rig, true);
}
