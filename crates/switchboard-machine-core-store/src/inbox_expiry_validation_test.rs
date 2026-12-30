use super::{
    InboxDecision, InboxOfferExpiry, InboxRefusalReason, InboxStore, InboxStoreError,
    MachineLocalStore, message,
};
use crate::{MAX_INBOX_DELIVERY_WINDOW_MS, RowCorruption, RowCorruptionReason, StoreScan};
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageRecord},
};

const ARRIVAL_MS: i64 = 50_000;
const DECISIONS: [InboxDecision; 2] = [
    InboxDecision::Accepted,
    InboxDecision::Refused {
        reason: InboxRefusalReason::UnknownSession,
    },
];

fn at(millis: i64) -> Timestamp {
    Timestamp::from_timestamp_millis(millis).unwrap()
}

fn system_message(index: u8) -> MessageRecord {
    let mut system = message(index);
    system.body = MessageBody::Notice { items: Vec::new() };
    system
}

fn system_message_with_body(index: u8, body: serde_json::Value) -> MessageRecord {
    let mut system = message(index);
    system.body = serde_json::from_value(body).unwrap();
    system
}

fn wake_message(index: u8) -> MessageRecord {
    system_message_with_body(
        index,
        serde_json::json!({
            "kind": "wake",
            "wakeId": "01890f2e-7b4c-7cc0-98c4-0000000000a1",
            "text": "check the build",
        }),
    )
}

#[tokio::test]
async fn a_wake_system_row_survives_reopen_while_automation_and_an_expiry_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut inbox = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let wake = wake_message(5);
    let automation = system_message_with_body(
        6,
        serde_json::json!({
            "kind": "automation",
            "automationId": "01890f2e-7b4c-7cc0-98c4-0000000000a2",
            "text": "run the report",
        }),
    );

    let refused_automation = inbox
        .record_delivery(
            &automation,
            InboxDecision::Accepted,
            ARRIVAL_MS,
            InboxOfferExpiry::SystemWithoutExpiry,
        )
        .await;
    assert!(
        matches!(
            refused_automation,
            Err(InboxStoreError::OfferFamilyMismatch)
        ),
        "automation stays refused until schedules-and-runs: {refused_automation:?}"
    );
    let wake_with_expiry = inbox
        .record_delivery(
            &wake,
            InboxDecision::Accepted,
            ARRIVAL_MS,
            InboxOfferExpiry::DirectWithExpiry(at(ARRIVAL_MS + 1)),
        )
        .await;
    assert!(
        matches!(wake_with_expiry, Err(InboxStoreError::OfferFamilyMismatch)),
        "a wake is a system offer and carries no expiry: {wake_with_expiry:?}"
    );
    inbox
        .record_delivery(
            &wake,
            InboxDecision::Accepted,
            ARRIVAL_MS,
            InboxOfferExpiry::SystemWithoutExpiry,
        )
        .await
        .unwrap();
    drop(inbox);

    let mut reopened = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    assert_eq!(
        reopened
            .message_for(&wake.message_id)
            .await
            .unwrap()
            .expect_clean(),
        Some(wake.clone())
    );
    assert_eq!(
        reopened
            .expiry_for(&wake.message_id)
            .await
            .unwrap()
            .expect_clean(),
        None
    );
    assert_eq!(
        reopened.pending_handoffs().await.unwrap().expect_clean(),
        std::slice::from_ref(&wake)
    );
    let receipts = reopened.pending_receipts().await.unwrap().expect_clean();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].message_id, wake.message_id);
    assert_eq!(receipts[0].decision, InboxDecision::Accepted);

    let mut raw = MachineLocalStore::open(&path).await.unwrap();
    replace_expiry(&mut raw, &wake, Some(ARRIVAL_MS + 1)).await;
    assert_eq!(
        reopened.expiry_for(&wake.message_id).await.unwrap(),
        corrupt_expiry(&wake),
        "a stored wake row with an expiry is damaged"
    );
}

#[tokio::test]
async fn invalid_offer_families_and_expiry_windows_fail_on_first_insert_for_both_decisions() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut inbox = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let direct = message(1);
    let system = system_message(2);
    for decision in DECISIONS {
        let non_direct = InboxOfferExpiry::SystemWithoutExpiry;
        let valid_direct = InboxOfferExpiry::DirectWithExpiry(at(ARRIVAL_MS + 1));
        for (offer, expiry) in [(&direct, non_direct), (&system, valid_direct)] {
            let result = inbox
                .record_delivery(offer, decision, ARRIVAL_MS, expiry)
                .await;
            assert!(
                matches!(result, Err(InboxStoreError::OfferFamilyMismatch)),
                "write-time family must reject either kind mismatch, including a missing direct expiry: {decision:?}, {result:?}"
            );
        }
        for invalid_delta in [0, -1, i64::from(MAX_INBOX_DELIVERY_WINDOW_MS) + 1] {
            let expiry = InboxOfferExpiry::DirectWithExpiry(at(ARRIVAL_MS + invalid_delta));
            let result = inbox
                .record_delivery(&direct, decision, ARRIVAL_MS, expiry)
                .await;
            assert!(
                matches!(result, Err(InboxStoreError::InvalidExpiry)),
                "write-time expiry must reject delta {invalid_delta} for {decision:?}: {result:?}"
            );
        }
    }
    assert!(
        inbox
            .pending_receipts()
            .await
            .unwrap()
            .expect_clean()
            .is_empty()
    );
}

async fn replace_expiry(
    database: &mut MachineLocalStore,
    event: &MessageRecord,
    value: Option<i64>,
) {
    sqlx::query("UPDATE inbox_messages SET expires_at = ? WHERE message_id = ?")
        .bind(value)
        .bind(event.message_id.as_str())
        .execute(database.connection_mut().await.unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn impossible_expiry_is_corrupt_for_accepted_and_refused_direct_and_system_rows() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut raw = MachineLocalStore::open(&path).await.unwrap();
    let mut inbox = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    for (offset, decision) in DECISIONS.into_iter().enumerate() {
        let index = u8::try_from(offset).unwrap();
        let direct = message(index);
        let system = system_message(index + 2);
        let max_valid = ARRIVAL_MS + i64::from(MAX_INBOX_DELIVERY_WINDOW_MS);
        inbox
            .record_delivery(
                &direct,
                decision,
                ARRIVAL_MS,
                InboxOfferExpiry::DirectWithExpiry(at(max_valid)),
            )
            .await
            .unwrap();
        inbox
            .record_delivery(
                &system,
                decision,
                ARRIVAL_MS,
                InboxOfferExpiry::SystemWithoutExpiry,
            )
            .await
            .unwrap();
        assert_eq!(
            inbox
                .expiry_for(&direct.message_id)
                .await
                .unwrap()
                .expect_clean(),
            Some(at(max_valid))
        );
        for invalid in [
            None,
            Some(ARRIVAL_MS),
            Some(ARRIVAL_MS - 1),
            Some(max_valid + 1),
        ] {
            replace_expiry(&mut raw, &direct, invalid).await;
            assert_eq!(
                inbox.expiry_for(&direct.message_id).await.unwrap(),
                corrupt_expiry(&direct),
                "stored direct expiry {invalid:?} must fail for {decision:?}"
            );
        }
        replace_expiry(&mut raw, &system, Some(ARRIVAL_MS + 1)).await;
        assert_eq!(
            inbox.expiry_for(&system.message_id).await.unwrap(),
            corrupt_expiry(&system),
            "stored system expiry must be absent for {decision:?}"
        );
    }
    let receipts = inbox.pending_receipts().await.unwrap();
    assert_eq!(receipts.corrupt_rows.len(), 4);
    assert!(receipts.healthy.is_empty());
}

/// 0.1.270 wrote exactly this state for an accepted direct message, and never
/// an expiry more than fifteen minutes after arrival.
const STATE_WRITTEN_BY_0_1_270: &str = r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"pending"},"handoff":{"kind":"pending"},"family":"direct"}"#;
const SHIPPED_WINDOW_MS: i64 = 15 * 60 * 1_000;

#[tokio::test]
async fn an_upgraded_store_reads_fifteen_minute_rows_beside_seven_day_ones() {
    // Arrange: a row the last release left, then this version's store over the same file.
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut raw = MachineLocalStore::open(&path).await.unwrap();
    let shipped = message(1);
    sqlx::query(
        "INSERT INTO inbox_messages
         (message_id, message_json, delivery_state_json, created_at, updated_at, expires_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(shipped.message_id.as_str())
    .bind(serde_json::to_string(&shipped).unwrap())
    .bind(STATE_WRITTEN_BY_0_1_270)
    .bind(ARRIVAL_MS)
    .bind(ARRIVAL_MS)
    .bind(ARRIVAL_MS + SHIPPED_WINDOW_MS)
    .execute(raw.connection_mut().await.unwrap())
    .await
    .unwrap();
    raw.close().await.unwrap();
    let week_long = message(2);
    let week_end = at(ARRIVAL_MS + 604_800_000);

    // Act
    let mut inbox = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    inbox
        .record_delivery(
            &week_long,
            InboxDecision::Accepted,
            ARRIVAL_MS,
            InboxOfferExpiry::DirectWithExpiry(week_end),
        )
        .await
        .unwrap();
    drop(inbox);

    // Assert: both rows read cleanly after a reopen, each with its own expiry.
    let mut reopened = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    for (stored, expiry) in [
        (&shipped, at(ARRIVAL_MS + SHIPPED_WINDOW_MS)),
        (&week_long, week_end),
    ] {
        assert_eq!(
            reopened
                .expiry_for(&stored.message_id)
                .await
                .unwrap()
                .expect_clean(),
            Some(expiry)
        );
        assert_eq!(
            reopened
                .message_for(&stored.message_id)
                .await
                .unwrap()
                .expect_clean()
                .as_ref(),
            Some(stored)
        );
    }
    let receipts = reopened.pending_receipts().await.unwrap().expect_clean();
    assert_eq!(receipts.len(), 2);
}

fn corrupt_expiry(event: &MessageRecord) -> StoreScan<Option<Timestamp>> {
    StoreScan {
        healthy: None,
        corrupt_rows: vec![RowCorruption {
            key: event.message_id.to_string(),
            field: "expires_at",
            reason: RowCorruptionReason::InconsistentState,
        }],
    }
}

#[tokio::test]
async fn a_retained_payload_with_the_wrong_family_is_reported_by_field() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut raw = MachineLocalStore::open(&path).await.unwrap();
    let mut inbox = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let direct = message(1);
    inbox
        .record_delivery(
            &direct,
            InboxDecision::Accepted,
            ARRIVAL_MS,
            InboxOfferExpiry::DirectWithExpiry(at(ARRIVAL_MS + 1)),
        )
        .await
        .unwrap();
    sqlx::query("UPDATE inbox_messages SET message_json = ? WHERE message_id = ?")
        .bind(serde_json::to_string(&system_message(1)).unwrap())
        .bind(direct.message_id.as_str())
        .execute(raw.connection_mut().await.unwrap())
        .await
        .unwrap();
    assert_eq!(
        inbox.expiry_for(&direct.message_id).await.unwrap(),
        StoreScan {
            healthy: None,
            corrupt_rows: vec![RowCorruption {
                key: direct.message_id.to_string(),
                field: "message_json.body.kind",
                reason: RowCorruptionReason::InconsistentState,
            }],
        },
        "the kept payload kind must agree with the original offer family"
    );
}

#[tokio::test]
async fn historical_payloads_are_skipped_until_a_confirmed_row_is_due() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut raw = MachineLocalStore::open(&path).await.unwrap();
    let mut inbox = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let direct = message(1);
    inbox
        .record_delivery(
            &direct,
            InboxDecision::Accepted,
            ARRIVAL_MS,
            InboxOfferExpiry::DirectWithExpiry(at(ARRIVAL_MS + 1)),
        )
        .await
        .unwrap();
    inbox
        .record_handoff(&direct.message_id, ARRIVAL_MS)
        .await
        .unwrap();
    inbox
        .mark_receipt_confirmed(&direct.message_id, ARRIVAL_MS)
        .await
        .unwrap();
    sqlx::query("UPDATE inbox_messages SET message_json = '{' WHERE message_id = ?")
        .bind(direct.message_id.as_str())
        .execute(raw.connection_mut().await.unwrap())
        .await
        .unwrap();

    assert_eq!(
        inbox.pending_handoffs().await.unwrap(),
        StoreScan {
            healthy: Vec::new(),
            corrupt_rows: Vec::new()
        },
        "handoff polling must not decode a completed body"
    );
    let cutoff = ARRIVAL_MS + 60 * 24 * 60 * 60 * 1_000;
    let wake = inbox.next_prune_at_ms().await.unwrap();
    assert!(
        wake.corrupt_rows.is_empty(),
        "retention scheduling must not decode historical bodies"
    );
    assert_eq!(wake.healthy, Some(cutoff));
    assert_eq!(
        inbox
            .prune_past_retention(cutoff - 1)
            .await
            .unwrap()
            .expect_clean(),
        0
    );
    let prune = inbox.prune_past_retention(cutoff).await.unwrap();
    assert_eq!(prune.healthy, 0);
    assert_eq!(prune.corrupt_rows[0].field, "message_json");
    assert_eq!(
        inbox.next_prune_at_ms().await.unwrap().expect_clean(),
        None,
        "a damaged due-row payload must not rearm an already elapsed retention wake"
    );
}
