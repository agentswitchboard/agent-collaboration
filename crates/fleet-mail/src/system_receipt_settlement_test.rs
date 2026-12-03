use super::*;

#[test]
fn system_receipt_files_fit_the_owning_schema() -> Result<(), Box<dyn std::error::Error>> {
    let message: MessageId = "019f0000-0000-7000-8000-000000000011".parse()?;
    let target: MachineId = "019f0000-0000-7000-8000-000000000012".parse()?;
    let now: Timestamp = "2030-01-01T00:00:00Z".parse()?;
    macro_rules! check_system_read {
        ($file:literal, $($arg:expr),+) => { sqlx::query_file_as!(StoredSystemState, $file, $($arg),+) };
    }
    macro_rules! check_system_update {
        ($file:literal, $($arg:expr),+) => { sqlx::query_file!($file, $($arg),+) };
    }
    let kind = SystemReceiptKind::Notice.storage_tag();
    let _ = system_state_query!(check_system_read, message, target, kind);
    let _ = system_update_query!(
        check_system_update,
        message,
        target,
        kind,
        "delivered",
        None::<String>,
        now
    );
    let _ = system_expiry_query!(
        check_system_update,
        message,
        target,
        kind,
        format_utc_millis(now),
        now
    );
    let _ = system_seen_query!(check_system_update, message, target, "delivered", now, now);
    Ok(())
}

#[test]
fn only_a_wake_records_its_session_hand_over() {
    use SystemReceiptKind::{Automation, DeliveryOutcome, Notice, Wake};

    let seen = |kind| {
        StoredSystemState {
            state: "seen".to_owned(),
            failure_reason: None,
            delivery_window_ends_at: None,
        }
        .decode_settlement(kind)
    };
    assert!(matches!(seen(Wake), Ok(SystemSettlement::Seen)));
    for kind in [Notice, DeliveryOutcome, Automation] {
        assert!(seen(kind).is_err(), "only a wake is ever seen");
    }
}

fn queued_with_deadline(deadline: Option<&str>) -> StoredSystemState {
    StoredSystemState {
        state: "queued".to_owned(),
        failure_reason: None,
        delivery_window_ends_at: deadline.map(str::to_owned),
    }
}

#[hegel::test(test_cases = 200)]
fn central_now_alone_closes_the_window_of_every_windowed_kind(case: hegel::TestCase) {
    use SystemReceiptKind::{DeliveryOutcome, Notice, Wake};
    use hegel::generators as gs;

    let deadline_ms = case.draw(
        gs::integers::<i64>()
            .min_value(0)
            .max_value(4_102_444_800_000),
    );
    let offset_ms = case.draw(
        gs::integers::<i64>()
            .min_value(-86_400_000)
            .max_value(86_400_000),
    );
    let deadline = Timestamp::from_timestamp_millis(deadline_ms).unwrap_or_default();
    let now = Timestamp::from_timestamp_millis(deadline_ms + offset_ms).unwrap_or_default();
    let stored_deadline = format_utc_millis(deadline);
    let row = queued_with_deadline(Some(&stored_deadline));
    for kind in [Notice, DeliveryOutcome, Wake] {
        let expected = if now >= deadline {
            ReceiptWindow::Closed {
                stored_deadline: stored_deadline.clone(),
            }
        } else {
            ReceiptWindow::Open
        };
        assert_eq!(row.receipt_window(kind, now).ok(), Some(expected));
    }
}

#[test]
fn the_window_needs_a_canonical_stored_deadline_and_automation_has_none() {
    use SystemReceiptKind::{Automation, DeliveryOutcome, Notice, Wake};

    let now: Timestamp = "2030-01-02T00:00:00Z".parse().unwrap();
    for kind in [Notice, DeliveryOutcome, Wake] {
        for invalid in [
            None,
            Some("not a time"),
            Some("2030-01-02T00:00:00Z"),
            Some("2030-01-02T00:00:00.000+00:00"),
        ] {
            assert!(
                queued_with_deadline(invalid)
                    .receipt_window(kind, now)
                    .is_err(),
                "{invalid:?} must be corrupt"
            );
        }
        assert_eq!(
            queued_with_deadline(Some(&format_utc_millis(now)))
                .receipt_window(kind, now)
                .unwrap(),
            ReceiptWindow::Closed {
                stored_deadline: format_utc_millis(now)
            },
            "the window is closed at its deadline"
        );
    }
    assert_eq!(
        queued_with_deadline(None)
            .receipt_window(Automation, now)
            .unwrap(),
        ReceiptWindow::Open
    );
}

#[test]
fn stored_system_settlement_checks_refusal_and_cancelled_shapes() {
    use SystemReceiptKind::{Automation, DeliveryOutcome, Notice, Wake};

    let decode = |kind, state: &str, reason: Option<&str>| {
        StoredSystemState {
            state: state.to_owned(),
            failure_reason: reason.map(str::to_owned),
            delivery_window_ends_at: None,
        }
        .decode_settlement(kind)
    };
    for kind in [Notice, DeliveryOutcome, Wake, Automation] {
        assert!(matches!(
            decode(kind, "queued", None),
            Ok(SystemSettlement::Queued)
        ));
        assert!(matches!(
            decode(kind, "delivered", None),
            Ok(SystemSettlement::Delivered)
        ));
        assert!(matches!(
            decode(kind, "cancelled", None),
            Ok(SystemSettlement::Cancelled)
        ));
        for (text, refusal) in [
            ("unknownSession", MessageRefusal::UnknownSession),
            ("ambiguousSession", MessageRefusal::AmbiguousSession),
            ("ambiguousSession", MessageRefusal::AmbiguousSession),
        ] {
            assert!(
                matches!(decode(kind, "failed", Some(text)), Ok(SystemSettlement::Refused(stored)) if stored == refusal)
            );
        }
        for state in ["queued", "delivered", "failed", "cancelled"] {
            assert!(decode(kind, state, Some("")).is_err());
            assert!(decode(kind, state, Some("unrecognized")).is_err());
        }
        assert!(decode(kind, "failed", None).is_err());
    }
    // Notices, delivery outcomes and fired wakes expire after 24 hours.
    for kind in [Notice, DeliveryOutcome, Wake] {
        assert!(matches!(
            decode(kind, "cancelled", Some(EXPIRED_24_HOURS)),
            Ok(SystemSettlement::Cancelled)
        ));
    }
    assert!(decode(Automation, "cancelled", Some(EXPIRED_24_HOURS)).is_err());
}
