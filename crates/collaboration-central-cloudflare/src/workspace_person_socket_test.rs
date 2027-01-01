use super::*;
use collaboration_central_core::ticket_authority_feed::TicketAuthorityScope;

fn id(index: usize) -> String {
    format!("019f0000-0000-7000-8000-{index:012x}")
}

#[test]
fn ticket_feed_person_attachment_fits_sixteen_subscriptions() {
    let person: PersonSocketAttachment = serde_json::from_value(serde_json::json!({
        "connectionId":id(1),"clientType":"web","personId":id(2),"sessionId":id(3),
        "organizationId":id(4),"permissions":[], "authorizationSnapshotAtMs":1000,
        "authorizationSnapshotValidUntilMs":301000,"personRevision":1,
        "organizationRevision":1,"sessionExpiresAtMs":401000,"secondFactor":null
    }))
    .unwrap();
    assert!(person.is_well_formed());
    let ticket_feeds = (0..16)
        .map(|i| PersistedTicketFeedCursor {
            sync_id: id(i + 100).parse().unwrap(),
            scope: TicketAuthorityScope::PersonOnMachine {
                person: person.person().clone(),
                machine: id(300 + i).parse().unwrap(),
            },
            cursor: 9_007_199_254_740_991,
            stream_seq: 9_007_199_254_740_991,
        })
        .collect();
    let record = PersonSocketRecord {
        person,
        live_topics: central_link_protocol::LiveTopic::ALL.into_iter().collect(),
        ticket_feed_open: true,
        ticket_feeds,
    };
    let bytes = serde_json::to_vec(&record).unwrap();
    eprintln!("person attachment bytes {}", bytes.len());
    assert!(bytes.len() < 16 * 1024);
    let restored: PersonSocketRecord = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored.ticket_feeds, record.ticket_feeds);
    assert_eq!(restored.live_topics, record.live_topics);
    let mut legacy = serde_json::to_value(record).unwrap();
    assert_eq!(
        legacy.get("liveTopics"),
        Some(&serde_json::json!([
            "approvals",
            "machines",
            "boards",
            "inbox",
            "workspaces"
        ]))
    );
    let duplicate: LiveTopicSet = serde_json::from_str(
        r#"["workspaces","inbox","machines","boards","approvals","machines"]"#,
    )
    .unwrap();
    assert_eq!(duplicate, restored.live_topics);
    assert!(serde_json::from_str::<LiveTopicSet>(r#"["unknown"]"#).is_err());

    // A hibernated pre-DEL-LS-2 attachment holding only ["approvals", "machines"]
    // restores cleanly onto the 5-topic Worker with the 3 new topics unset.
    let mut hibernated_two_topic = legacy.clone();
    hibernated_two_topic["liveTopics"] = serde_json::json!(["approvals", "machines"]);
    let hibernated: PersonSocketRecord = serde_json::from_value(hibernated_two_topic).unwrap();
    assert!(
        hibernated
            .live_topics
            .contains(central_link_protocol::LiveTopic::Approvals)
    );
    assert!(
        hibernated
            .live_topics
            .contains(central_link_protocol::LiveTopic::Machines)
    );
    assert!(
        !hibernated
            .live_topics
            .contains(central_link_protocol::LiveTopic::Boards)
    );
    assert!(
        !hibernated
            .live_topics
            .contains(central_link_protocol::LiveTopic::Inbox)
    );
    assert!(
        !hibernated
            .live_topics
            .contains(central_link_protocol::LiveTopic::Workspaces)
    );
    assert_eq!(
        hibernated.live_topics.topics(),
        [
            central_link_protocol::LiveTopic::Approvals,
            central_link_protocol::LiveTopic::Machines,
        ]
    );

    legacy.as_object_mut().unwrap().remove("liveTopics");
    let legacy: PersonSocketRecord = serde_json::from_value(legacy).unwrap();
    assert!(legacy.live_topics.is_empty());
    assert_eq!(legacy.ticket_feeds, restored.ticket_feeds);
}
