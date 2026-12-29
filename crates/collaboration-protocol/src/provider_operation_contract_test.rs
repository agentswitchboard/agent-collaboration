use super::{ConversationOperationQueueState, QueueWait};
use serde::Deserialize;

/// The queue state as every program up to 0.1.276 reads it.
#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum QueueStateBefore {
    RouterQueued,
    NotSubmitted { reason: String },
}

#[test]
fn an_older_program_reads_a_queued_prompt_that_says_why_it_waits() {
    let waits = ConversationOperationQueueState::RouterQueued {
        waiting: Some(QueueWait {
            reason: "saving is behind".to_owned(),
            since: Some("2026-12-28T11:00:00.000Z".to_owned().try_into().unwrap()),
        }),
    };
    let sent = serde_json::to_value(&waits).unwrap();

    assert_eq!(
        serde_json::from_value::<QueueStateBefore>(sent.clone()).unwrap(),
        QueueStateBefore::RouterQueued
    );
    assert_eq!(
        serde_json::from_value::<ConversationOperationQueueState>(sent).unwrap(),
        waits
    );
}

#[test]
fn a_queued_prompt_with_nothing_more_to_say_is_written_and_read_as_before() {
    let plain = serde_json::json!({"kind": "routerQueued"});

    assert_eq!(
        serde_json::to_value(ConversationOperationQueueState::QUEUED).unwrap(),
        plain
    );
    assert_eq!(
        serde_json::from_value::<ConversationOperationQueueState>(plain).unwrap(),
        ConversationOperationQueueState::QUEUED
    );
    assert_eq!(
        serde_json::from_value::<QueueStateBefore>(
            serde_json::json!({"kind": "notSubmitted", "reason": "closed"})
        )
        .unwrap(),
        QueueStateBefore::NotSubmitted {
            reason: "closed".to_owned()
        }
    );
}
