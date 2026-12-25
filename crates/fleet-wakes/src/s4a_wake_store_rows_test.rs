use super::*;
use crate::s4a_delivery_machine::{DeliveryState, WakeDelivery};
use crate::s4a_delivery_store_rows::{DeliveryRecord, StoredWakeDelivery};
use crate::s4a_test_fixtures::{at, handoff, receipt, repeating};
use crate::s4a_wake_model::{DeliveryView, WakeDeliveryLink, WakeFirstFire};

fn record() -> WakeRecord {
    WakeRecord {
        wake: repeating("creator"),
        target_central_session_id: None,
        latest_change_id: "01890f2e-7b4c-7cc0-98c4-0000000000e1".parse().unwrap(),
        updated_at: at("2026-12-02T10:00:00Z"),
    }
}

fn stored(record: &WakeRecord) -> StoredS4aWake {
    let columns = record.columns().unwrap();
    StoredS4aWake {
        wake_id: Some(columns.wake_id),
        target: columns.target,
        due_at: columns.due_at,
        text: columns.text,
        state: columns.state,
        created_at: columns.created_at,
        updated_at: columns.updated_at,
        wake_kind: S4A_WAKE_KIND.to_owned(),
        created_by: Some(columns.created_by),
        delivery_mode: Some(columns.delivery_mode),
        generation_guard: columns.generation_guard,
        timing_rule: Some(columns.timing_rule),
        expires_at: Some(columns.expires_at),
        next_due_at: columns.next_due_at,
        first_fire_json: columns.first_fire_json,
        delivery_link_json: columns.delivery_link_json,
        finished_reason: columns.finished_reason,
        latest_change_id: Some(columns.latest_change_id),
        target_machine_id: Some(columns.target_machine_id),
        target_session_id: Some(columns.target_session_id),
        created_by_key: Some(columns.created_by_key),
        target_central_session_id: columns.target_central_session_id,
    }
}

fn corrupt_column(row: StoredS4aWake) -> String {
    match row.decode() {
        Err(StoreFailure::Corrupt { reason }) => format!("{reason:?}"),
        other => panic!("expected a corrupt row, got {other:?}"),
    }
}

#[test]
fn an_s4a_wake_row_round_trips_through_its_columns() {
    let mut fired = record();
    fired.wake.first_fire = Some(WakeFirstFire {
        occurrence_id: "01890f2e-7b4c-7cc0-98c4-0000000000d2"
            .to_owned()
            .try_into()
            .unwrap(),
        due_at: at("2026-12-02T10:05:00Z"),
        fired_at: at("2026-12-02T10:05:00Z"),
    });
    fired.wake.delivery = Some(WakeDeliveryLink {
        delivery_id: "01890f2e-7b4c-7cc0-98c4-0000000000d4"
            .to_owned()
            .try_into()
            .unwrap(),
        occurrence_id: "01890f2e-7b4c-7cc0-98c4-0000000000d2"
            .to_owned()
            .try_into()
            .unwrap(),
        covered_through_at: at("2026-12-02T10:05:00Z"),
        view: DeliveryView::Uncertain,
    });
    for original in [record(), fired] {
        assert_eq!(stored(&original).decode().unwrap(), original);
    }
}

#[test]
fn a_corrupt_s4a_wake_row_is_refused_never_coerced() {
    let base = || stored(&record());
    let cases: Vec<(&str, StoredS4aWake)> = vec![
        ("wake_kind", StoredS4aWake { wake_kind: "timer".to_owned(), ..base() }),
        ("state", StoredS4aWake { state: "sleeping".to_owned(), ..base() }),
        (
            "state",
            StoredS4aWake { finished_reason: Some("completed".to_owned()), ..base() },
        ),
        ("state", StoredS4aWake { state: "finished".to_owned(), ..base() }),
        (
            "next_due_at",
            StoredS4aWake { state: "cancelled".to_owned(), ..base() },
        ),
        ("next_due_at", StoredS4aWake { next_due_at: None, ..base() }),
        (
            "created_at",
            StoredS4aWake { created_at: "2026-12-02T10:00:00Z".to_owned(), ..base() },
        ),
        ("created_by", StoredS4aWake { created_by: Some("{}".to_owned()), ..base() }),
        ("created_by", StoredS4aWake { created_by: None, ..base() }),
        (
            "delivery_mode",
            StoredS4aWake { delivery_mode: Some("shout".to_owned()), ..base() },
        ),
        ("timing_rule", StoredS4aWake { timing_rule: Some("[]".to_owned()), ..base() }),
        ("expires_at", StoredS4aWake { expires_at: None, ..base() }),
        (
            "first_fire_json",
            StoredS4aWake {
                first_fire_json: Some(
                    r#"{"occurrenceId":"01890f2e-7b4c-7cc0-98c4-0000000000d2","dueAt":"2026-12-02T10:05:00Z","firedAt":"2026-12-02T10:05:00Z"}"#
                        .to_owned(),
                ),
                ..base()
            },
        ),
        ("latest_change_id", StoredS4aWake { latest_change_id: None, ..base() }),
        ("text", StoredS4aWake { text: String::new(), ..base() }),
        // M-2: stored timing admission could never have written.
        (
            "timing_rule",
            StoredS4aWake {
                timing_rule: Some(r#"{"kind":"interval","seconds":0}"#.to_owned()),
                ..base()
            },
        ),
        (
            "timing_rule",
            StoredS4aWake {
                timing_rule: Some(r#"{"kind":"interval","seconds":301}"#.to_owned()),
                ..base()
            },
        ),
        (
            "timing_rule",
            StoredS4aWake { expires_at: Some("2026-12-10T10:00:00.000Z".to_owned()), ..base() },
        ),
        (
            "timing_rule",
            StoredS4aWake {
                due_at: "2026-12-02T10:10:00.000Z".to_owned(),
                next_due_at: Some("2026-12-02T10:10:00.000Z".to_owned()),
                ..base()
            },
        ),
        // M-3: the JSON identities must agree with, and be spelled as, the normalized columns.
        (
            "target",
            StoredS4aWake { target_session_id: Some("other".to_owned()), ..base() },
        ),
        ("target", StoredS4aWake { target_machine_id: None, ..base() }),
        (
            "target",
            StoredS4aWake { target: base().target.replace(',', ", "), ..base() },
        ),
        (
            "created_by",
            StoredS4aWake { created_by_key: Some("owner:someone".to_owned()), ..base() },
        ),
        (
            "created_by",
            StoredS4aWake {
                created_by: base().created_by.map(|creator| creator.replace(':', ": ")),
                ..base()
            },
        ),
    ];
    for (column, row) in cases {
        let reason = corrupt_column(row);
        assert!(reason.contains(column), "{column}: {reason}");
    }
}

fn delivery_record(state: DeliveryState) -> DeliveryRecord {
    DeliveryRecord {
        delivery: WakeDelivery {
            delivery_id: "01890f2e-7b4c-7cc0-98c4-0000000000d4"
                .to_owned()
                .try_into()
                .unwrap(),
            creator: record().wake.definition.creator,
            handoff: handoff(),
            state,
        },
        covered_through_at: at("2026-12-02T10:05:00Z"),
        created_at: at("2026-12-02T10:05:00Z"),
        updated_at: at("2026-12-02T10:06:00Z"),
    }
}

fn stored_delivery(record: &DeliveryRecord) -> StoredWakeDelivery {
    let columns = record.columns().unwrap();
    StoredWakeDelivery {
        delivery_id: columns.delivery_id,
        wake_id: columns.wake_id,
        occurrence_id: columns.occurrence_id,
        mail_message_id: columns.mail_message_id,
        covered_through_at: columns.covered_through_at,
        state: columns.state,
        attempt_count: columns.attempt_count,
        next_retry_at: columns.next_retry_at,
        state_json: columns.state_json,
        handoff_json: columns.handoff_json,
        created_at: columns.created_at,
        updated_at: columns.updated_at,
    }
}

#[test]
fn pre_queue_refusal_retryable_and_retired_rows_keep_their_original_meaning() {
    use crate::s4a_handoff::TemporaryFailure;
    let creator = record().wake.definition.creator;
    for (json, expected) in [
        (
            r#"{"state":"retryable","attempt":1,"nextRetryAt":"2026-12-02T10:10:00Z"}"#,
            DeliveryState::Retryable {
                attempt: 1,
                next_retry_at: at("2026-12-02T10:10:00Z"),
            },
        ),
        (
            r#"{"state":"retired","attempt":2,"reason":"retryableRefusal"}"#,
            DeliveryState::Retired {
                attempt: 2,
                reason: TemporaryFailure::RetryableRefusal,
            },
        ),
        (
            r#"{"state":"retired","attempt":2,"reason":"machineNotConnected"}"#,
            DeliveryState::Retired {
                attempt: 2,
                reason: TemporaryFailure::MachineNotConnected,
            },
        ),
    ] {
        let original = delivery_record(expected);
        let row = StoredWakeDelivery {
            state_json: json.to_owned(),
            ..stored_delivery(&original)
        };
        assert_eq!(row.decode(&creator).unwrap(), original);
    }
}

#[test]
fn every_delivery_state_round_trips_and_a_contradicting_summary_is_corrupt() {
    let creator = record().wake.definition.creator;
    let states = [
        DeliveryState::Pending { next_attempt: 2 },
        DeliveryState::Dispatching {
            attempt: 1,
            discard_on_failure: true,
        },
        DeliveryState::Retryable {
            attempt: 1,
            next_retry_at: at("2026-12-02T10:10:00Z"),
        },
        DeliveryState::Accepted { receipt: receipt() },
        DeliveryState::Failed {
            reason: crate::s4a_handoff::PermanentFailure::SessionGone,
        },
        DeliveryState::Retired {
            attempt: 2,
            reason: crate::s4a_handoff::TemporaryFailure::MachineNotConnected,
        },
        DeliveryState::Uncertain {
            attempt: 1,
            discard_on_failure: false,
        },
        DeliveryState::Discarded {
            possibly_delivered: true,
        },
    ];
    for state in states {
        let original = delivery_record(state);
        assert_eq!(
            stored_delivery(&original).decode(&creator).unwrap(),
            original
        );
    }
    let retryable = stored_delivery(&delivery_record(DeliveryState::Retryable {
        attempt: 1,
        next_retry_at: at("2026-12-02T10:10:00Z"),
    }));
    let contradictions = [
        StoredWakeDelivery {
            state: "pending".to_owned(),
            ..retryable.clone()
        },
        StoredWakeDelivery {
            attempt_count: 2,
            ..retryable.clone()
        },
        StoredWakeDelivery {
            next_retry_at: None,
            ..retryable.clone()
        },
        StoredWakeDelivery {
            mail_message_id: "other".to_owned(),
            ..retryable.clone()
        },
        StoredWakeDelivery {
            state_json: r#"{"state":"lost"}"#.to_owned(),
            ..retryable.clone()
        },
        StoredWakeDelivery {
            updated_at: "2026-12-02T10:00:00.000Z".to_owned(),
            ..retryable
        },
    ];
    for row in contradictions {
        assert!(matches!(
            row.decode(&creator),
            Err(StoreFailure::Corrupt { .. })
        ));
    }
}
