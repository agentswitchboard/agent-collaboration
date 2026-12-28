use super::*;

#[test]
fn direct_reads_are_checked_on_their_owning_schema() {
    let lookup = DirectOfferLookup {
        message_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
        recipient: "019f0000-0000-7000-8000-000000000002".parse().unwrap(),
        now: "2030-01-01T00:00:00Z".parse().unwrap(),
    };
    macro_rules! state {
        ($file:literal, $($arg:expr),+ $(,)?) => {
            sqlx::query_file_as!(StoredDirectState, $file, $($arg),+)
        };
    }
    macro_rules! offer {
        ($file:literal, $($arg:expr),+ $(,)?) => {
            sqlx::query_file_as!(StoredOffer, $file, $($arg),+)
        };
    }
    let page = OfferPageLookup {
        recipient: lookup.recipient.clone(),
        after: None,
        now: lookup.now,
        session_filter: None,
    };
    let _ = offer_page_query!(offer, page, 250_i64);
    let _ = offer_query!(offer, lookup);
    let _ = state_query!(state, lookup.message_id);
    let _ = status_query!(state, lookup.message_id, "sender".to_owned());
}

#[test]
fn corrupt_tail_keeps_exact_sql_key_after_the_last_decodable_row() {
    let stored = |raw: &str, at: &str| StoredOffer {
        message_id: raw.to_owned(),
        sender: r#"{"kind":"central"}"#.to_owned(),
        target_machine_id: "019f0000-0000-7000-8000-000000000001".to_owned(),
        target_session:
            r#"{"machineId":"019f0000-0000-7000-8000-000000000001","sessionId":"reader"}"#
                .to_owned(),
        message_kind: "wake".to_owned(),
        body: r#"{"kind":"wake","wakeId":"019f0000-0000-7000-8000-000000000005","text":"wake"}"#
            .to_owned(),
        state: "queued".to_owned(),
        failure_reason: None,
        source_change_id: None,
        recipient_actor: None,
        source_workspace_id: None,
        source_thread_id: None,
        created_at: at.to_owned(),
        updated_at: "2026-12-15T00:00:00Z".into(),
        delivery_window_ends_at: Some("2026-12-16T00:00:00Z".into()),
        cancel_due_at: None,
        deadline_settled_at: None,
        still_waiting_due_at: None,
        still_waiting_notified_at: None,
        target_central_session_id: None,
        resolved_machine_id: None,
        resolved_agent_session_id: None,
        resolved_attachment_generation: None,
    };
    let first = "2026-12-15T00:00:00+00:00";
    let page = decode_offer_page(vec![
        stored("019f0000-0000-7000-8000-000000000002", first),
        stored("bad-key", "not-a-timestamp"),
    ])
    .unwrap();
    assert_eq!(page.raw_count, 2);
    assert_eq!(page.skipped_corrupt, 1);
    assert_eq!(page.deliveries.len(), 1);
    assert_eq!(page.deliveries[0].cursor.created_at, first);
    let tail = page.next_cursor.unwrap();
    assert_eq!(tail.message_id, "bad-key");
    assert_eq!(tail.created_at, "not-a-timestamp");
}
