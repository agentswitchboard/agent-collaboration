use super::*;

fn stored() -> StoredDirectState {
    StoredDirectState {
        message_id: "01890f2e-7b4c-7cc0-98c4-0000000000a1".into(),
        sender: r#"{"kind":"actor","value":"01890f2e-7b4c-7cc0-98c4-0000000000c1"}"#.into(),
        message_kind: "direct".into(),
        state: "queued".into(),
        failure_reason: None,
        cancel_due_at: Some("2100-01-01T00:20:00.000Z".into()),
        sender_request_id: Some("01890f2e-7b4c-7cc0-98c4-0000000000b1".into()),
        created_at: "2100-01-01T00:01:00Z".into(),
        updated_at: "2100-01-01T00:01:00Z".into(),
        target_machine_id: "01890f2e-7b4c-7cc0-98c4-000000000001".into(),
        delivery_window_ends_at: Some("2100-01-01T00:16:00.000Z".into()),
        delivered_arrived_at: None,
        seen_completed_at: None,
        deadline_settled_at: None,
        still_waiting_due_at: None,
        still_waiting_notified_at: None,
    }
}

/// A row as a seven-day send leaves it, before its still-waiting notice.
fn stored_seven_day() -> StoredDirectState {
    StoredDirectState {
        cancel_due_at: Some(NOTICE_MARK.into()),
        delivery_window_ends_at: Some("2100-01-08T00:01:00.000Z".into()),
        still_waiting_due_at: Some(NOTICE_MARK.into()),
        ..stored()
    }
}
const NOTICE_MARK: &str = "2100-01-01T00:20:00.000Z";
const DEADLINE_MARK: &str = "2100-01-08T00:05:00.000Z";

#[test]
fn stored_direct_state_requires_the_evidence_its_tag_claims() {
    let mut row = stored();
    assert_eq!(
        row.decode_direct_message().unwrap().lifecycle,
        DirectLifecycle::Queued
    );
    row.state = "delivered".into();
    assert!(row.decode_direct_message().is_err());
    row.delivered_arrived_at = Some("2100-01-01T00:01:30Z".into());
    assert!(matches!(
        row.decode_direct_message().unwrap().lifecycle,
        DirectLifecycle::Delivered { .. }
    ));
    row.state = "seen".into();
    assert!(row.decode_direct_message().is_err());
    row.seen_completed_at = Some("2100-01-01T00:01:30Z".into());
    assert!(matches!(
        row.decode_direct_message().unwrap().lifecycle,
        DirectLifecycle::Final {
            receipt: FinalReceipt::Seen { .. },
            ..
        }
    ));
    row.failure_reason = Some("sessionClosed".into());
    assert!(row.decode_direct_message().is_err());
    row.seen_completed_at = None;
    row.state = "refused".into();
    assert!(matches!(
        row.decode_direct_message().unwrap().lifecycle,
        DirectLifecycle::Final {
            receipt: FinalReceipt::Refused {
                reason: mail::MessageRefusal::SessionClosed
            },
            ..
        }
    ));
    row.failure_reason = Some("unrecognizedRefusal".into());
    assert!(row.decode_direct_message().is_err());
    row.failure_reason = Some("ambiguousSession".into());
    assert!(matches!(
        row.decode_direct_message().unwrap().lifecycle,
        DirectLifecycle::Final {
            receipt: FinalReceipt::Refused {
                reason: mail::MessageRefusal::AmbiguousSession
            },
            ..
        }
    ));
}

#[test]
fn a_direct_mark_must_follow_acceptance_and_the_cutoff_on_the_grid() {
    for mark in [
        None,
        Some("2100-01-01T00:10:00Z"),
        Some("2100-01-01T00:21:00Z"),
    ] {
        let mut row = stored();
        row.cancel_due_at = mark.map(str::to_owned);
        assert!(row.decode_direct_message().is_err());
    }
}

#[test]
fn a_stored_direct_message_requires_its_sender_request_id() {
    let mut row = stored();
    row.sender_request_id = None;

    assert_eq!(
        row.decode_direct_message().err(),
        Some(corrupt("mail_messages.sender_request_id"))
    );
}

#[test]
fn a_stored_direct_message_requires_an_actor_sender() {
    let mut row = stored();
    row.sender = r#"{"kind":"central"}"#.into();

    assert_eq!(
        row.decode_direct_message().err(),
        Some(corrupt("mail_messages.sender"))
    );
}

#[test]
fn deadline_settlement_is_independent_of_evidence_and_validated_on_read() {
    let mut row = stored();
    row.state = "pastTheMark".into();
    assert_eq!(
        row.decode_direct_message().err(),
        Some(corrupt("mail_messages.state"))
    );
    row.state = "queued".into();
    for invalid in [
        "invalid",
        "2100-01-01T00:15:59.999Z",
        "2100-01-01T00:16:00.000Z",
    ] {
        row.deadline_settled_at = Some(invalid.into());
        assert_eq!(
            row.decode_direct_message().err(),
            Some(corrupt("mail_messages.deadline_settled_at"))
        );
    }
    let settled_at = "2100-01-01T00:20:00.000Z";
    row.deadline_settled_at = Some(settled_at.into());
    let decoded = row.decode_direct_message().unwrap();
    assert_eq!(decoded.lifecycle, DirectLifecycle::Queued);
    assert_eq!(
        decoded.deadline_settled_at,
        Some(settled_at.parse().unwrap())
    );
}

#[test]
fn a_seven_day_row_is_due_at_its_notice_and_then_at_its_deadline() {
    let mut row = stored_seven_day();
    let decoded = row.decode_direct_message().unwrap();
    assert_eq!(
        decoded.active_mark,
        NOTICE_MARK.parse::<Timestamp>().unwrap()
    );
    assert_eq!(decoded.still_waiting_mark, Some(decoded.active_mark));
    assert_eq!(
        decoded.deadline_mark,
        DEADLINE_MARK.parse::<Timestamp>().unwrap()
    );

    row.still_waiting_notified_at = Some("2100-01-01T00:20:00.250Z".into());
    assert_eq!(
        row.decode_direct_message().err(),
        Some(corrupt("mail_messages.cancel_due_at")),
        "a recorded notice moves the mark in the same write"
    );
    row.cancel_due_at = Some(DEADLINE_MARK.into());
    let decoded = row.decode_direct_message().unwrap();
    assert_eq!(decoded.active_mark, decoded.deadline_mark);

    row.deadline_settled_at = Some(DEADLINE_MARK.into());
    assert!(
        row.decode_direct_message()
            .unwrap()
            .deadline_settled_at
            .is_some()
    );
}

#[test]
fn still_waiting_columns_that_contradict_each_other_are_corrupt() {
    type Change = fn(&mut StoredDirectState);
    let cases: [(&str, Change); 7] = [
        ("still_waiting_due_at", |row| {
            row.still_waiting_due_at = Some("2100-01-01T00:21:00.000Z".into());
        }),
        ("still_waiting_due_at", |row| {
            row.still_waiting_due_at = Some(DEADLINE_MARK.into());
        }),
        ("still_waiting_due_at", |row| {
            row.still_waiting_due_at = Some("2100-01-01T00:20:00Z".into());
        }),
        ("cancel_due_at", |row| {
            row.cancel_due_at = Some(DEADLINE_MARK.into());
        }),
        ("still_waiting_notified_at", |row| {
            row.still_waiting_notified_at = Some("2100-01-01T00:19:59.999Z".into());
        }),
        ("still_waiting_notified_at", |row| {
            row.still_waiting_due_at = None;
            row.still_waiting_notified_at = Some(NOTICE_MARK.into());
        }),
        ("deadline_settled_at", |row| {
            row.deadline_settled_at = Some(DEADLINE_MARK.into());
        }),
    ];
    for (column, change) in cases {
        let mut row = stored_seven_day();
        change(&mut row);
        assert_eq!(
            row.decode_direct_message().err(),
            Some(corrupt(&format!("mail_messages.{column}")))
        );
    }
}
