use super::*;
use central_link_protocol::{
    AttachmentGeneration, HandledMacCalls, MAX_SOCKET_MAC_CALL_ITEMS, MacCallDeliveryKey,
    MacCallKind, MacCapabilities, SOCKET_DIRECT_MAIL_LIMIT,
};

fn id(index: usize) -> String {
    format!("019f0000-0000-7000-8000-{index:012x}")
}

fn machine_cursors(count: usize) -> Vec<PersistedTicketFeedCursor> {
    (0..count)
        .map(|i| PersistedTicketFeedCursor {
            sync_id: id(i + 100).parse().unwrap(),
            scope: TicketAuthorityScope::Machine {
                machine: id(1).parse().unwrap(),
            },
            cursor: 9_007_199_254_740_991,
            stream_seq: 9_007_199_254_740_991,
        })
        .collect()
}

fn person_cursors(owner: &PersonId, count: usize) -> Vec<PersistedTicketFeedCursor> {
    let mut feeds = machine_cursors(count);
    for (i, cursor) in feeds.iter_mut().enumerate() {
        cursor.scope = TicketAuthorityScope::PersonOnMachine {
            person: owner.clone(),
            machine: id(300 + i).parse().unwrap(),
        };
    }
    feeds
}

#[test]
fn ticket_feed_attachment_rejects_inconsistent_ownership_and_cardinality() {
    use SocketTicketFeedState as State;
    let classify = |marked, feeds| {
        let mut record = machine_record();
        record.ticket_feed_open = marked;
        record.ticket_feeds = feeds;
        State::for_machine(record)
    };
    assert_eq!(classify(false, vec![]), State::None);
    assert_eq!(classify(true, vec![]), State::LegacyUnpersisted);
    assert_eq!(
        classify(true, machine_cursors(1)),
        State::Persisted(machine_cursors(1))
    );
    assert_eq!(classify(false, machine_cursors(1)), State::Invalid);
    assert_eq!(classify(true, machine_cursors(2)), State::Invalid);
    let mut wrong = machine_cursors(1);
    wrong[0].scope = TicketAuthorityScope::Machine {
        machine: id(2).parse().unwrap(),
    };
    assert_eq!(classify(true, wrong), State::Invalid);

    let owner: PersonId = id(2).parse().unwrap();
    let person = |feeds| State::for_person(&owner, true, feeds);
    assert_eq!(
        person(person_cursors(&owner, 16)),
        State::Persisted(person_cursors(&owner, 16))
    );
    assert_eq!(person(person_cursors(&owner, 17)), State::Invalid);
    assert_eq!(
        person(person_cursors(&id(3).parse().unwrap(), 1)),
        State::Invalid
    );
    assert_eq!(person(machine_cursors(1)), State::Invalid);
    assert_eq!(classify(true, person_cursors(&owner, 1)), State::Invalid);
    let mut duplicate = person_cursors(&owner, 2);
    duplicate[1].sync_id = duplicate[0].sync_id.clone();
    assert_eq!(person(duplicate), State::Invalid);
}

fn machine_record() -> SocketAttachment {
    SocketAttachment::new(
        serde_json::from_value(serde_json::json!({
            "organizationId":id(2), "machineId":id(1),"enrollmentId":id(3),
            "clientId":id(4),"effectiveExpiresAt":2_000_000_000
        }))
        .unwrap(),
        central_link_protocol::MacVocabulary::V0,
    )
}

#[test]
fn v0_1_257_socket_attachment_without_vocabulary_reads_as_v0_and_v0_omits_field() {
    let legacy_json = serde_json::json!({
        "authority": {
            "organizationId": id(2),
            "machineId": id(1),
            "enrollmentId": id(3),
            "clientId": id(4),
            "effectiveExpiresAt": 2_000_000_000_i64
        },
        "registeredRun": null,
        "mailOffers": { "c": {}, "d": false },
        "ticketFeedOpen": false,
        "ticketFeeds": []
    });
    let restored: SocketAttachment = serde_json::from_value(legacy_json).unwrap();
    assert_eq!(
        restored.mac_vocabulary,
        central_link_protocol::MacVocabulary::V0
    );
    let encoded = serde_json::to_value(&restored).unwrap();
    assert!(
        encoded.get("macVocabulary").is_none(),
        "v0 attachment must omit macVocabulary to stay byte-identical: {encoded}"
    );

    let mut current = restored;
    current.mac_vocabulary = central_link_protocol::MacVocabulary::CURRENT;
    let encoded_current = serde_json::to_value(&current).unwrap();
    assert_eq!(
        encoded_current.get("macVocabulary"),
        Some(&serde_json::json!(
            central_link_protocol::MacVocabulary::CURRENT.number()
        ))
    );
    let restored_current: SocketAttachment = serde_json::from_value(encoded_current).unwrap();
    assert_eq!(
        restored_current.mac_vocabulary,
        central_link_protocol::MacVocabulary::CURRENT
    );
}

#[test]
fn ticket_feed_machine_attachment_fits_full_ledgers() {
    let mut record = machine_record();
    record.mac_vocabulary = central_link_protocol::MacVocabulary::CURRENT;
    let run = id(5).parse::<workspace_ids::RouterRunId>().unwrap();
    record.registered_run = Some(run.clone());
    record
        .mac_calls
        .announce(MacCapabilities {
            handled_calls: HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding]).unwrap(),
        })
        .unwrap();
    for i in 0..MAX_SOCKET_MAC_CALL_ITEMS {
        record
            .mac_calls
            .begin(MacCallDeliveryKey::Ending(
                id(200 + i).parse().unwrap(),
                run.clone(),
            ))
            .unwrap();
    }
    for i in 0..SOCKET_DIRECT_MAIL_LIMIT {
        record
            .mail_offers
            .claim(
                &id(400 + i).parse().unwrap(),
                "2026-11-23T22:15:00Z".parse().unwrap(),
                Some(AttachmentGeneration::INITIAL),
            )
            .unwrap();
    }
    record.ticket_feed_open = true;
    record.ticket_feeds = machine_cursors(1);
    use fleet_contracts::mail_link::{
        MAX_PERSISTED_MOVED_BACKLOG_CURSORS, MAX_REMOTE_WORKSPACE_RETRY_ITEMS,
        REMOTE_WORKSPACE_RETRY_ATTEMPTS,
    };
    let cursor = |index| {
        Some(WelcomeRawCursor {
            created_at: "2026-11-23T22:15:00.123Z".into(),
            message_id: id(index),
        })
    };
    record.pending_mail_drains = SocketPendingMailDrains {
        initial_welcome: cursor(500),
        deferred_direct_active: true,
        deferred_direct_epoch: 9_007_199_254_740_991,
        deferred_direct_cursor: cursor(501),
        moved_backlogs: (0..MAX_PERSISTED_MOVED_BACKLOG_CURSORS)
            .map(|i| {
                (
                    id(600 + i).parse().unwrap(),
                    cursor(700 + i),
                    9_007_199_254_740_991,
                )
            })
            .collect(),
        retries: RemoteRetries {
            next_retry_at_ms: Some(9_007_199_254_740_991),
            remote_retry_items: (0..MAX_REMOTE_WORKSPACE_RETRY_ITEMS)
                .map(|i| {
                    (
                        id(800 + i).parse().unwrap(),
                        REMOTE_WORKSPACE_RETRY_ATTEMPTS,
                    )
                })
                .collect(),
            remote_retry_overflow: Some((cursor(900), REMOTE_WORKSPACE_RETRY_ATTEMPTS)),
        },
    };
    // JSON length is a proxy for the Workerd structured clone stored on the socket.
    let bytes = serde_json::to_vec(&record).unwrap();
    eprintln!(
        "machine attachment bytes {} headroom {}",
        bytes.len(),
        16384_i64 - i64::try_from(bytes.len()).unwrap()
    );
    assert!(bytes.len() < 16 * 1024);
    let restored: SocketAttachment = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored.mac_vocabulary, record.mac_vocabulary);
    assert_eq!(restored.pending_mail_drains, record.pending_mail_drains);
    assert_eq!(restored.ticket_feeds, record.ticket_feeds);
}
