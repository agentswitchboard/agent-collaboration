//! A kept board notice's handover steps survive a reopen, commit per session or not at all, and
//! a damaged row is reported while every healthy notice is still returned.
use std::collections::BTreeMap;

use hegel::generators as gs;
use serde_json::json;
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageRecord},
};

use super::{BoardNoticeHandoff, BoardNoticeHandoffChange, BoardNoticeHandoffRow};
use crate::{
    HandoffCommit, InboxDecision, InboxOfferExpiry, InboxRefusalReason, InboxStore,
    MachineLocalStore, NoticeAttemptId, RowCorruptionReason,
};

const MACHINE: &str = "01890f2e-7b4c-7cc0-98c4-000000000002";
const ARRIVAL: i64 = 1_000;

fn at(millis: i64) -> Timestamp {
    Timestamp::from_timestamp_millis(millis).unwrap()
}

fn session(name: &str) -> SessionRef {
    SessionRef {
        machine_id: MACHINE.parse().unwrap(),
        session_id: name.to_owned().try_into().unwrap(),
    }
}

fn message_id(index: u8) -> MessageId {
    format!("01890f2e-7b4c-7cc0-98c5-{index:012x}")
        .parse()
        .unwrap()
}

/// One board notice for `target`, naming one post in one workspace.
fn board_notice(index: u8, target: &SessionRef) -> MessageRecord {
    let body: MessageBody = serde_json::from_value(json!({
        "kind": "notice",
        "items": [{
            "workspaceId": "01890f2e-7b4c-7cc0-98c6-000000000001",
            "threadId": "01890f2e-7b4c-7cc0-98c6-000000000002",
            "changeId": format!("01890f2e-7b4c-7cc0-98c7-{index:012x}"),
            "position": u64::from(index) + 1,
            "item": {"kind": "post", "id": format!("01890f2e-7b4c-7cc0-98c8-{index:012x}")},
            "actor": "01890f2e-7b4c-7cc0-98c6-000000000003",
            "event": {"kind": "posted"},
        }],
    }))
    .unwrap();
    MessageRecord::queued_central(message_id(index), target.clone(), body, at(ARRIVAL))
}

fn attempt(tail: u8) -> NoticeAttemptId {
    NoticeAttemptId::try_from(format!("019f0000-0000-7000-8000-{tail:012x}")).unwrap()
}

async fn open(path: &std::path::Path) -> InboxStore {
    InboxStore::new(MachineLocalStore::open(path).await.unwrap())
}

async fn keep(store: &mut InboxStore, message: &MessageRecord, arrival: i64) {
    store
        .record_delivery(
            message,
            InboxDecision::Accepted,
            arrival,
            InboxOfferExpiry::SystemWithoutExpiry,
        )
        .await
        .unwrap();
}

async fn step(
    store: &mut InboxStore,
    target: &SessionRef,
    changes: &[(MessageId, BoardNoticeHandoff, BoardNoticeHandoff)],
) -> HandoffCommit {
    let changes: Vec<_> = changes
        .iter()
        .map(|(message_id, expected, next)| BoardNoticeHandoffChange {
            message_id: message_id.clone(),
            expected: *expected,
            next: *next,
        })
        .collect();
    store
        .compare_and_set_board_notice_handoffs(target, &changes, at(ARRIVAL + 1))
        .await
        .unwrap()
}

fn steps(rows: &[BoardNoticeHandoffRow]) -> Vec<(MessageId, BoardNoticeHandoff)> {
    rows.iter()
        .map(|row| (row.message_id.clone(), row.handoff))
        .collect()
}

#[tokio::test]
async fn a_kept_board_notice_is_waiting_and_its_claim_and_outcome_survive_a_reopen() {
    // Arrange
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let reader = session("reader");
    let mut store = open(&path).await;
    let (first, second) = (board_notice(1, &reader), board_notice(2, &reader));
    keep(&mut store, &first, ARRIVAL).await;
    keep(&mut store, &second, ARRIVAL + 1).await;
    let writing = BoardNoticeHandoff::Writing {
        attempt: attempt(1),
    };

    // Act
    let waiting = store
        .scan_board_notice_handoffs()
        .await
        .unwrap()
        .expect_clean();
    let claimed = step(
        &mut store,
        &reader,
        &[
            (
                first.message_id.clone(),
                BoardNoticeHandoff::Waiting,
                writing,
            ),
            (
                second.message_id.clone(),
                BoardNoticeHandoff::Waiting,
                writing,
            ),
        ],
    )
    .await;
    drop(store);
    let mut reopened = open(&path).await;
    let after_reopen = reopened
        .scan_board_notice_handoffs()
        .await
        .unwrap()
        .expect_clean();
    let settled = step(
        &mut reopened,
        &reader,
        &[
            (
                first.message_id.clone(),
                writing,
                BoardNoticeHandoff::Handed,
            ),
            (
                second.message_id.clone(),
                writing,
                BoardNoticeHandoff::NotKnown,
            ),
        ],
    )
    .await;
    drop(reopened);
    let mut last = open(&path).await;
    let active = last.scan_board_notice_handoffs().await.unwrap();
    assert!(active.corrupt_rows.is_empty());

    // Assert
    assert_eq!(
        waiting,
        [first.clone(), second.clone()].map(|notice| {
            let MessageBody::Notice { items } = notice.body else {
                panic!("a board notice");
            };
            BoardNoticeHandoffRow {
                message_id: notice.message_id,
                target: reader.clone(),
                items,
                handoff: BoardNoticeHandoff::Waiting,
            }
        })
    );
    assert_eq!(claimed, HandoffCommit::Committed);
    assert_eq!(
        steps(&after_reopen),
        [
            (first.message_id.clone(), writing),
            (second.message_id.clone(), writing)
        ]
    );
    assert_eq!(settled, HandoffCommit::Committed);
    assert!(active.healthy.is_empty());
    let finished = last
        .load_board_notice_handoffs_by_ids(std::slice::from_ref(&second.message_id))
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(
        steps(&finished),
        [(second.message_id.clone(), BoardNoticeHandoff::NotKnown)]
    );
    // Claimed notices no longer wait for a session read either.
    assert!(
        last.pending_handoffs()
            .await
            .unwrap()
            .expect_clean()
            .is_empty()
    );
    assert_eq!(
        last.message_for(&first.message_id)
            .await
            .unwrap()
            .expect_clean(),
        Some(first)
    );
}

#[tokio::test]
async fn one_session_s_steps_commit_together_or_not_at_all() {
    // Arrange
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let (reader, other) = (session("reader"), session("other"));
    let mut store = open(&path).await;
    let (first, second) = (board_notice(1, &reader), board_notice(2, &reader));
    keep(&mut store, &first, ARRIVAL).await;
    keep(&mut store, &second, ARRIVAL + 1).await;
    let writing = BoardNoticeHandoff::Writing {
        attempt: attempt(2),
    };

    // Act
    let stale = step(
        &mut store,
        &reader,
        &[
            (
                first.message_id.clone(),
                BoardNoticeHandoff::Waiting,
                writing,
            ),
            (
                second.message_id.clone(),
                writing,
                BoardNoticeHandoff::Handed,
            ),
        ],
    )
    .await;
    let wrong_session = step(
        &mut store,
        &other,
        &[(
            first.message_id.clone(),
            BoardNoticeHandoff::Waiting,
            writing,
        )],
    )
    .await;
    let duplicate = store
        .compare_and_set_board_notice_handoffs(
            &reader,
            &[
                BoardNoticeHandoffChange {
                    message_id: first.message_id.clone(),
                    expected: BoardNoticeHandoff::Waiting,
                    next: writing,
                },
                BoardNoticeHandoffChange {
                    message_id: first.message_id.clone(),
                    expected: BoardNoticeHandoff::Waiting,
                    next: writing,
                },
            ],
            at(ARRIVAL + 1),
        )
        .await;
    let unchanged = store
        .scan_board_notice_handoffs()
        .await
        .unwrap()
        .expect_clean();

    // Assert
    assert_eq!(stale, HandoffCommit::ChangedSinceRead);
    assert_eq!(wrong_session, HandoffCommit::ChangedSinceRead);
    assert!(duplicate.is_err(), "{duplicate:?}");
    assert_eq!(
        steps(&unchanged),
        [
            (first.message_id, BoardNoticeHandoff::Waiting),
            (second.message_id, BoardNoticeHandoff::Waiting)
        ],
        "nothing was committed"
    );
}

#[tokio::test]
async fn a_settlement_skips_a_pruned_or_changed_row_and_settles_every_row_still_claimed() {
    // Arrange: three claimed notices; the first is pruned and the second already settled.
    let root = tempfile::tempdir().unwrap();
    let reader = session("reader");
    let mut store = open(&root.path().join("machine_local.sqlite")).await;
    let notices = [1, 2, 3].map(|index| board_notice(index, &reader));
    let writing = BoardNoticeHandoff::Writing {
        attempt: attempt(3),
    };
    for (offset, notice) in (0..).zip(&notices) {
        keep(&mut store, notice, ARRIVAL + offset).await;
    }
    let ids = notices.map(|notice| notice.message_id);
    let claims: Vec<_> = ids
        .iter()
        .map(|id| (id.clone(), BoardNoticeHandoff::Waiting, writing))
        .collect();
    let claimed = step(&mut store, &reader, &claims).await;
    let confirmed = store.mark_receipt_confirmed(&ids[0], ARRIVAL + 3).await;
    let pruned = store.prune_past_retention(ARRIVAL + 61 * 86_400_000).await;
    let hand_second = (ids[1].clone(), writing, BoardNoticeHandoff::Handed);
    let handed = step(&mut store, &reader, &[hand_second]).await;
    let returns: Vec<_> = ids
        .iter()
        .map(|id| BoardNoticeHandoffChange {
            message_id: id.clone(),
            expected: writing,
            next: BoardNoticeHandoff::Waiting,
        })
        .collect();

    // Act
    let settlement = store
        .settle_board_notice_handoffs(&reader, &returns, at(ARRIVAL + 4))
        .await
        .unwrap();
    let after = steps(&store.scan_board_notice_handoffs().await.unwrap().healthy);

    // Assert
    assert_eq!(claimed, HandoffCommit::Committed);
    assert_eq!(handed, HandoffCommit::Committed);
    assert!(confirmed.is_ok(), "{confirmed:?}");
    assert_eq!(pruned.unwrap().expect_clean(), 1);
    assert_eq!(settlement.settled, [ids[2].clone()]);
    assert_eq!(settlement.skipped, [ids[0].clone(), ids[1].clone()]);
    assert_eq!(after, [(ids[2].clone(), BoardNoticeHandoff::Waiting)]);
}

#[tokio::test]
async fn only_accepted_board_notices_are_handed_over() {
    // Arrange
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let reader = session("reader");
    let mut store = open(&path).await;
    let notice = board_notice(1, &reader);
    let refused = board_notice(2, &reader);
    let wake: MessageRecord = MessageRecord::queued_central(
        message_id(3),
        reader.clone(),
        serde_json::from_value(json!({
            "kind": "wake",
            "wakeId": "01890f2e-7b4c-7cc0-98c9-000000000001",
            "text": "wake up",
        }))
        .unwrap(),
        at(ARRIVAL),
    );
    let mut direct = board_notice(4, &reader);
    direct.body = serde_json::from_value(
        json!({"kind": "direct", "body": "hello", "delivery": "auto", "replyTo": null}),
    )
    .unwrap();
    keep(&mut store, &notice, ARRIVAL).await;
    keep(&mut store, &wake, ARRIVAL + 1).await;
    store
        .record_delivery(
            &refused,
            InboxDecision::Refused {
                reason: InboxRefusalReason::UnknownSession,
            },
            ARRIVAL + 2,
            InboxOfferExpiry::SystemWithoutExpiry,
        )
        .await
        .unwrap();
    store
        .record_delivery(
            &direct,
            InboxDecision::Accepted,
            ARRIVAL + 3,
            InboxOfferExpiry::DirectWithExpiry(at(ARRIVAL + 60_000)),
        )
        .await
        .unwrap();

    // Act
    let scanned = store
        .scan_board_notice_handoffs()
        .await
        .unwrap()
        .expect_clean();

    // Assert
    assert_eq!(
        steps(&scanned),
        [(notice.message_id, BoardNoticeHandoff::Waiting)]
    );
}

/// A row this build cannot read as a board notice's handover: an unreadable state, a board
/// write on a direct row, a board write on a wake, and a waiting board notice with no changes,
/// which Central never writes.
const DAMAGED_STATES: [(&str, &str, &str); 4] = [
    ("not json", "notice", "delivery_state_json"),
    (
        r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"pending"},"handoff":{"kind":"boardNotice","state":{"kind":"notKnown"}},"family":"direct"}"#,
        "direct",
        "delivery_state_json.handoff",
    ),
    (
        r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"pending"},"handoff":{"kind":"boardNotice","state":{"kind":"notKnown"}},"family":"system"}"#,
        "wake",
        "message_json.body.kind",
    ),
    (
        r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"pending"},"handoff":{"kind":"pending"},"family":"system"}"#,
        "empty notice",
        "message_json.body.items",
    ),
];

#[tokio::test]
async fn a_damaged_row_ahead_of_healthy_notices_is_reported_and_the_healthy_notices_return() {
    // Arrange
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let (reader, other) = (session("reader"), session("other"));
    let mut database = MachineLocalStore::open(&path).await.unwrap();
    for (index, (state, body, _)) in DAMAGED_STATES.iter().enumerate() {
        let index = u8::try_from(index).unwrap() + 10;
        let mut damaged = board_notice(index, &reader);
        damaged.body = match *body {
            "direct" => serde_json::from_value(
                json!({"kind": "direct", "body": "hello", "delivery": "auto", "replyTo": null}),
            )
            .unwrap(),
            "wake" => serde_json::from_value(json!({
                "kind": "wake",
                "wakeId": "01890f2e-7b4c-7cc0-98c9-000000000002",
                "text": "wake up",
            }))
            .unwrap(),
            "empty notice" => {
                serde_json::from_value(json!({"kind": "notice", "items": []})).unwrap()
            }
            _ => damaged.body,
        };
        let expires_at = (*body == "direct").then_some(60_000_i64);
        sqlx::query(
            "INSERT INTO inbox_messages
             (message_id, message_json, delivery_state_json, created_at, updated_at, expires_at)
             VALUES (?, ?, ?, 0, 0, ?)",
        )
        .bind(damaged.message_id.as_str())
        .bind(serde_json::to_string(&damaged).unwrap())
        .bind(*state)
        .bind(expires_at)
        .execute(database.connection_mut().await.unwrap())
        .await
        .unwrap();
    }
    let mut store = InboxStore::new(database);
    let (healthy, elsewhere) = (board_notice(1, &reader), board_notice(2, &other));
    keep(&mut store, &healthy, ARRIVAL).await;
    keep(&mut store, &elsewhere, ARRIVAL + 1).await;

    // Act
    let scan = store.scan_board_notice_handoffs().await.unwrap();

    // Assert
    assert_eq!(
        steps(&scan.healthy),
        [
            (healthy.message_id, BoardNoticeHandoff::Waiting),
            (elsewhere.message_id, BoardNoticeHandoff::Waiting)
        ]
    );
    let reported: Vec<_> = scan
        .corrupt_rows
        .iter()
        .map(|row| (row.key.as_str(), row.field))
        .collect();
    let expected: Vec<_> = DAMAGED_STATES
        .iter()
        .enumerate()
        .map(|(index, (_, _, field))| {
            let index = u8::try_from(index).unwrap() + 10;
            (message_id(index).to_string(), *field)
        })
        .collect();
    assert_eq!(
        reported,
        expected
            .iter()
            .map(|(key, field)| (key.as_str(), *field))
            .collect::<Vec<_>>()
    );
    assert!(
        scan.corrupt_rows.iter().all(|row| matches!(
            row.reason,
            RowCorruptionReason::InvalidJson | RowCorruptionReason::InconsistentState
        )),
        "{:?}",
        scan.corrupt_rows
    );
}

/// The final step each drawn notice is taken to.
fn final_steps() -> [BoardNoticeHandoff; 4] {
    [
        BoardNoticeHandoff::Waiting,
        BoardNoticeHandoff::Writing {
            attempt: attempt(9),
        },
        BoardNoticeHandoff::NotKnown,
        BoardNoticeHandoff::Handed,
    ]
}

#[hegel::test(test_cases = 40)]
fn every_committed_path_reads_back_after_a_reopen_and_handed_notices_leave_the_scan(
    case: hegel::TestCase,
) {
    // Arrange
    let count = case.draw(gs::integers::<u8>().min_value(1).max_value(5));
    let finals: Vec<BoardNoticeHandoff> = (0..count)
        .map(|_| final_steps()[case.draw(gs::integers::<usize>().min_value(0).max_value(3))])
        .collect();
    let sessions = [session("reader"), session("other")];
    let targets: Vec<SessionRef> = (0..count)
        .map(|_| sessions[usize::from(case.draw(gs::booleans()))].clone())
        .collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    runtime.block_on(async {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("machine_local.sqlite");
        let mut store = open(&path).await;
        let mut model = BTreeMap::new();
        for (index, (target, last)) in targets.iter().zip(&finals).enumerate() {
            let notice = board_notice(u8::try_from(index).unwrap(), target);
            keep(&mut store, &notice, ARRIVAL + i64::try_from(index).unwrap()).await;
            let writing = final_steps()[1];
            // Act: walk the notice through the steps the runner takes to reach its final step.
            let walk: Vec<BoardNoticeHandoff> = match last {
                BoardNoticeHandoff::Expired => vec![BoardNoticeHandoff::Expired],
                BoardNoticeHandoff::Waiting => vec![],
                BoardNoticeHandoff::Writing { .. } => vec![writing],
                BoardNoticeHandoff::NotKnown => vec![writing, BoardNoticeHandoff::NotKnown],
                BoardNoticeHandoff::Handed => vec![writing, BoardNoticeHandoff::Handed],
            };
            let mut current = BoardNoticeHandoff::Waiting;
            for next in &walk {
                let committed = step(
                    &mut store,
                    target,
                    &[(notice.message_id.clone(), current, *next)],
                )
                .await;
                assert_eq!(committed, HandoffCommit::Committed);
                current = *next;
            }
            if matches!(
                current,
                BoardNoticeHandoff::Waiting | BoardNoticeHandoff::Writing { .. }
            ) {
                model.insert(notice.message_id, current);
            }
        }
        drop(store);
        let mut reopened = open(&path).await;
        let scanned = reopened
            .scan_board_notice_handoffs()
            .await
            .unwrap()
            .expect_clean();

        // Assert
        assert_eq!(
            steps(&scanned),
            model.into_iter().collect::<Vec<_>>(),
            "arrival order, every unfinished notice, nothing handed"
        );
    });
}
