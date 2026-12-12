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

include!("board_acp_setup_test.rs");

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

struct IdleLinkLane {
    admitted: tokio::sync::watch::Sender<Option<central_link_client::AdmittedConnection>>,
    registered: tokio::sync::watch::Sender<Option<central_link_client::RegisteredConnection>>,
}

impl central_link_client::ReadyLinkLane for IdleLinkLane {
    fn watch_admitted(
        &self,
    ) -> tokio::sync::watch::Receiver<Option<central_link_client::AdmittedConnection>> {
        self.admitted.subscribe()
    }

    fn watch_registered(
        &self,
    ) -> tokio::sync::watch::Receiver<Option<central_link_client::RegisteredConnection>> {
        self.registered.subscribe()
    }

    fn submit_write_batch(
        &self,
        _command: central_link_client::WriteBatchCommand,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = central_link_client::WriteBatchDisposition>
                + Send
                + '_,
        >,
    > {
        Box::pin(std::future::pending())
    }

    fn submit_receipts(
        &self,
        _command: central_link_client::SubmitReceiptsCommand,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = central_link_client::LinkLaneDisposition<
                        central_link_client::CorrelatedReceiptResults,
                    >,
                > + Send
                + '_,
        >,
    > {
        Box::pin(std::future::pending())
    }

    fn request_status(
        &self,
        _command: central_link_client::RequestStatusCommand,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = central_link_client::LinkLaneDisposition<
                        central_link_client::CorrelatedStatusReply,
                    >,
                > + Send
                + '_,
        >,
    > {
        Box::pin(std::future::pending())
    }

    fn submit_immediate_request(
        &self,
        _command: central_link_client::ImmediateRequestCommand,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = central_link_client::LinkLaneDisposition<
                        central_link_client::CorrelatedRequestReply,
                    >,
                > + Send
                + '_,
        >,
    > {
        Box::pin(std::future::pending())
    }

    fn next_event(
        &self,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Option<central_link_client::LinkLaneEvent>>
                + Send
                + '_,
        >,
    > {
        Box::pin(std::future::pending())
    }
}

struct ZeroJitter;
impl switchboard_message_custody::flush_clock::FlushJitter for ZeroJitter {
    fn jitter_millis(&self, _mark: runtime_primitives::SyncTime) -> i64 {
        0
    }
}

struct IgnoreCustodyEvents;
impl switchboard_message_custody::custody_task::CustodyEventSink for IgnoreCustodyEvents {
    fn record_event(&self, _event: switchboard_message_custody::custody_task::CustodyTaskEvent) {}
}

struct KnownSavedSession(workspace_ids::SessionId);
impl switchboard_message_custody::recipient_sessions::RecipientSessionDirectory
    for KnownSavedSession
{
    fn query_recipient_session<'lookup>(
        &'lookup self,
        session_id: &'lookup workspace_ids::SessionId,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = switchboard_message_custody::recipient_sessions::RecipientSessionAnswer,
                > + Send
                + 'lookup,
        >,
    >{
        let answer = if session_id == &self.0 {
            switchboard_message_custody::recipient_sessions::RecipientSessionAnswer::KnownOnce
        } else {
            switchboard_message_custody::recipient_sessions::RecipientSessionAnswer::UnknownSession
        };
        Box::pin(std::future::ready(answer))
    }
}

#[tokio::test]
async fn durable_custody_hands_board_notices_through_managed_acp_adapter_with_next_mark_retry_after_steer_refusal()
 {
    // Joined proof: real SQLite MachineLocalStore + RecipientInbox + CustodyLink + custody_task
    // -> real shipping ManagedAcpNoticeAdapter -> real ExternalProviderSupervisor -> real ACP wire
    // covering Idle direct prompt, Running steer promptRequired returning the durable row to
    // Waiting, and next-mark direct retry settling to Handed.
    use central_link_client::ValidatedDeliveryOffer;
    use central_link_protocol::DeliveryMessage;
    use provider_session_machines::session_turn_machine::SessionTurn;
    use switchboard_machine_core_store::{InboxStore, MachineLocalOutbox, MachineLocalStore};
    use switchboard_message_custody::{
        custody_link::CustodyLink,
        custody_task::custody_task,
        outbox_work::OutboxWork,
        recipient_inbox::{InboxOfferResult, RecipientInbox},
    };
    use workspace_model::central_mail::{MessageBody, MessageRecord, MessageSender, MessageState};

    let start_ms = 1_763_380_800_000i64 - 20_000;
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp_millis(start_ms).unwrap(),
    ));
    let (rig, adapter, recipient) = board_acp_fixture(clock.clone(), true).await;
    let custody_root = tempfile::tempdir().unwrap();
    let db_path = custody_root.path().join("machine_local.sqlite");

    let keep_board = |message_id: &str, items: Vec<NoticeItem>| {
        let record = MessageRecord {
            message_id: message_id.parse().unwrap(),
            sender: MessageSender::Central,
            target: recipient.clone(),
            body: MessageBody::Notice { items },
            state: MessageState::Queued,
            source: None,
            created_at: clock.utc_now(),
            updated_at: clock.utc_now(),
        };
        ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(record)), None).unwrap()
    };

    // Keep the first multi-workspace board notice (2 rows coalesced into FIRST_BOARD_TEXT).
    let mut seeder = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&db_path).await.unwrap()),
        recipient.machine_id.clone(),
        Arc::new(KnownSavedSession(recipient.session_id.clone())),
        clock.clone(),
    );
    for (id, items) in [
        (
            "019f0000-0000-7000-8000-0000000000b1",
            vec![notice_item(WS_ONE, 1), notice_item(WS_TWO, 2)],
        ),
        (
            "019f0000-0000-7000-8000-0000000000b2",
            vec![notice_item(WS_TWO, 3)],
        ),
    ] {
        assert!(matches!(
            seeder
                .receive_offer(keep_board(id, items), clock.utc_now())
                .await
                .unwrap(),
            InboxOfferResult::Recorded { .. }
        ));
    }

    // Start real CustodyLink wired with the shipping ManagedAcpNoticeAdapter.
    let lane = Arc::new(IdleLinkLane {
        admitted: tokio::sync::watch::channel(None).0,
        registered: tokio::sync::watch::channel(None).0,
    });
    let outbox = OutboxWork::new(
        Box::new(MachineLocalOutbox::new(
            MachineLocalStore::open(&db_path).await.unwrap(),
        )),
        clock.clone(),
    );
    let inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&db_path).await.unwrap()),
        recipient.machine_id.clone(),
        Arc::new(KnownSavedSession(recipient.session_id.clone())),
        clock.clone(),
    );
    let custody = CustodyLink::new(lane, clock.clone(), Arc::new(ZeroJitter), outbox, inbox)
        .with_notice_port(Arc::new(adapter));
    let (_calls, group) = custody_task(custody, Arc::new(IgnoreCustodyEvents));

    let mut observer = InboxStore::new(MachineLocalStore::open(&db_path).await.unwrap());

    // Mark 1: custody claims and delivers FIRST_BOARD_TEXT via real ManagedAcpNoticeAdapter
    // (Idle -> session/prompt), settling both rows durably to Completed (`Handed`) in SQLite.
    let assert_durable_handed = |ids: &[&str]| {
        let db = db_path.clone();
        let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
        async move {
            let options = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&db)
                .read_only(true);
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .unwrap();
            for id in ids {
                let raw: String = sqlx::query_scalar(
                    "SELECT delivery_state_json FROM inbox_messages WHERE message_id = ?",
                )
                .bind(&id)
                .fetch_one(&pool)
                .await
                .unwrap_or_else(|err| panic!("row {id} missing from inbox_messages: {err}"));
                let decoded: serde_json::Value = serde_json::from_str(&raw).unwrap();
                assert_eq!(decoded["family"], serde_json::json!("system"));
                assert_eq!(decoded["decision"], serde_json::json!({"kind": "accepted"}));
                assert_eq!(
                    decoded["handoff"],
                    serde_json::json!({"kind": "completed"}),
                    "row {id} must persist durable Handed (completed) handoff state: {decoded}"
                );
            }
            pool.close().await;
        }
    };

    clock.advance(std::time::Duration::from_secs(20)).unwrap();
    for _ in 0..2_000 {
        let scan = observer.scan_board_notice_handoffs().await.unwrap();
        if scan.healthy.is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    let mark1_scan = observer.scan_board_notice_handoffs().await.unwrap();
    assert!(
        mark1_scan.healthy.is_empty() && mark1_scan.corrupt_rows.is_empty(),
        "Mark 1 must settle both coalesced board notices cleanly: {mark1_scan:?}"
    );
    assert_durable_handed(&[
        "019f0000-0000-7000-8000-0000000000b1",
        "019f0000-0000-7000-8000-0000000000b2",
    ])
    .await;

    // Keep second board notice (SECOND_BOARD_TEXT) while foreground turn is Running.
    let second_id = "019f0000-0000-7000-8000-0000000000b3";
    seeder
        .receive_offer(
            keep_board(
                second_id,
                vec![notice_item(WS_ONE, 4), notice_item(WS_ONE, 5)],
            ),
            clock.utc_now(),
        )
        .await
        .unwrap();

    // Mark 2: custody claims and offers via real ManagedAcpNoticeAdapter while Running ->
    // _session/steering returns promptRequired -> SteerNotInjected -> custody returns the
    // durable row back to Waiting without sending a direct prompt while running.
    clock.advance(std::time::Duration::from_secs(60)).unwrap();
    let owner = rig.supervisor.session_owner_for(&rig.target).unwrap();
    let mut snapshots = owner.snapshots();
    snapshots
        .wait_for(|snapshot| snapshot.turn == SessionTurn::Idle)
        .await
        .unwrap();
    let mut returned_to_waiting = false;
    for _ in 0..2_000 {
        let scan = observer.scan_board_notice_handoffs().await.unwrap();
        if scan.healthy.len() == 1
            && scan.healthy[0].message_id.as_str() == second_id
            && scan.healthy[0].handoff == BoardNoticeHandoff::Waiting
        {
            returned_to_waiting = true;
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        returned_to_waiting,
        "SteerNotInjected must return the durable board-notice row to Waiting"
    );
    assert!(rig.receipt.with_extension("prompt").is_file());
    assert!(rig.receipt.with_extension("steer").is_file());
    assert!(!rig.receipt.with_extension("retry").exists());

    // Mark 3: now Idle, custody durably re-claims and delivers SECOND_BOARD_TEXT via real
    // ManagedAcpNoticeAdapter -> session/prompt -> settles to Handed in SQLite.
    clock.advance(std::time::Duration::from_secs(60)).unwrap();
    for _ in 0..2_000 {
        let scan = observer.scan_board_notice_handoffs().await.unwrap();
        if scan.healthy.is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    let mark3_scan = observer.scan_board_notice_handoffs().await.unwrap();
    assert!(
        mark3_scan.healthy.is_empty() && mark3_scan.corrupt_rows.is_empty(),
        "Mark 3 must deliver the retried board notice cleanly: {mark3_scan:?}"
    );
    assert_durable_handed(&[
        "019f0000-0000-7000-8000-0000000000b1",
        "019f0000-0000-7000-8000-0000000000b2",
        second_id,
    ])
    .await;
    for _ in 0..2_000 {
        if rig.receipt.with_extension("retry").is_file() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(rig.receipt.with_extension("retry").is_file());

    group.request_stop();
    group.join().await.unwrap();
    rig.supervisor.shutdown().await.unwrap();
    assert_wire_script_completed(&rig, true);
}
