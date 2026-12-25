//! Invented inbox rows. Keep the raw columns for byte-level checks after settlement.
#![expect(clippy::unwrap_used, reason = "Invalid fixtures must fail their case.")]

use std::sync::Arc;

use central_link_client::ConnectionAttempt;
use router_clock::ManualClock;
use serde_json::{Value, json};
use sqlx::{Row, SqliteConnection};
use workspace_ids::MessageId;
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageDelivery, MessageRecord},
};

use super::{
    batch_replay::new_admission, board_notice_fixtures::board_notice_body,
    inbox_custody::recipient_session,
};

pub(super) const NOW: i64 = 1_763_380_800_000;

pub(super) fn at(ms: i64) -> Timestamp {
    Timestamp::from_timestamp_millis(ms).unwrap()
}

pub(super) fn connection() -> ConnectionAttempt {
    new_admission(
        recipient_session().machine_id,
        Arc::new(ManualClock::new(at(NOW))),
    )
    .connection
}

pub(super) fn key(n: usize) -> MessageId {
    format!("019f0000-0000-7000-8000-{n:012x}").parse().unwrap()
}

pub(super) fn direct() -> MessageBody {
    MessageBody::Direct {
        body: "Please check the sample build. "
            .repeat(44)
            .try_into()
            .unwrap(),
        delivery: MessageDelivery::Auto,
        reply_to: None,
    }
}

pub(super) fn wake() -> MessageBody {
    MessageBody::Wake {
        wake_id: key(900).as_str().parse().unwrap(),
        text: "Resume the example task. ".repeat(52).try_into().unwrap(),
        delivery: None,
        generation_guard: None,
    }
}

pub(super) fn notice() -> MessageBody {
    let mut body = board_notice_body();
    if let MessageBody::Notice { items } = &mut body {
        let first = items.first().unwrap().clone();
        items.resize(5, first);
    }
    body
}

pub(super) fn seen(kind: &str, receipt: &str) -> Value {
    json!({"kind":kind, "state":{"kind":"seen", "completedAt":at(NOW-1), "receipt":{"kind":receipt}}})
}

pub(super) fn writing(kind: &str) -> Value {
    json!({"kind":kind, "state":{"kind":"writing","attempt":key(501)}})
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct StoredRow {
    pub id: String,
    pub message: Option<String>,
    pub state: String,
    pub created: i64,
    pub updated: i64,
    pub expiry: Option<i64>,
}

impl StoredRow {
    pub fn new(n: usize, body: MessageBody, handoff: Value, confirmed: bool) -> Self {
        let direct = matches!(body, MessageBody::Direct { .. });
        let message =
            MessageRecord::queued_central(key(n), recipient_session(), body, at(NOW - 1000));
        let state = json!({
            "family":if direct { "direct" } else { "system" },
            "decision":{"kind":"accepted"},
            "receipt":{"kind":if confirmed { "confirmed" } else { "pending" }},
            "handoff":handoff,
        });
        Self {
            id: key(n).to_string(),
            message: Some(serde_json::to_string(&message).unwrap()),
            state: state.to_string(),
            created: NOW - 1000,
            updated: NOW - 1,
            expiry: direct.then_some(NOW + 60_000),
        }
    }

    pub async fn insert(&self, db: &mut SqliteConnection) {
        sqlx::query(
            "INSERT INTO inbox_messages
            (message_id,message_json,delivery_state_json,created_at,updated_at,expires_at)
            VALUES (?,?,?,?,?,?)",
        )
        .bind(&self.id)
        .bind(&self.message)
        .bind(&self.state)
        .bind(self.created)
        .bind(self.updated)
        .bind(self.expiry)
        .execute(db)
        .await
        .unwrap();
    }

    pub async fn repeat(&self, db: &mut SqliteConnection, first: usize, count: usize) {
        if count == 0 {
            return;
        }
        let inserted = sqlx::query(
            "WITH RECURSIVE ids(n) AS (VALUES(?) UNION ALL SELECT n+1 FROM ids WHERE n < ?),
              samples AS (SELECT printf('019f0000-0000-7000-8000-%012x', n) AS id FROM ids)
             INSERT INTO inbox_messages
                (message_id,message_json,delivery_state_json,created_at,updated_at,expires_at)
             SELECT id, json_set(?, '$.messageId', id), ?, ?, ?, ? FROM samples",
        )
        .bind(i64::try_from(first).unwrap())
        .bind(i64::try_from(first + count - 1).unwrap())
        .bind(&self.message)
        .bind(&self.state)
        .bind(self.created)
        .bind(self.updated)
        .bind(self.expiry)
        .execute(db)
        .await
        .unwrap();
        assert_eq!(inserted.rows_affected(), u64::try_from(count).unwrap());
    }

    pub async fn snapshot(db: &mut SqliteConnection) -> Vec<Self> {
        sqlx::query("SELECT * FROM inbox_messages ORDER BY message_id")
            .fetch_all(db)
            .await
            .unwrap()
            .into_iter()
            .map(|row| Self {
                id: row.get("message_id"),
                message: row.get("message_json"),
                state: row.get("delivery_state_json"),
                created: row.get("created_at"),
                updated: row.get("updated_at"),
                expiry: row.get("expires_at"),
            })
            .collect()
    }
}
