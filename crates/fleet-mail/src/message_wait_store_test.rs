//! Upgrade the history shipped at v0.1.255 with messages in every delivery state.
use super::TestTx;
use crate::{
    direct_store_reads::{message_status_detail, read_stored_direct_message},
    direct_store_writes::report_message_waits,
};
use central_engine_test_support::sqlite::{database, key};
use sqlx::{SqliteConnection, migrate::Migrator};
use workspace_model::{
    Timestamp,
    central_mail::{MessageRefusal, MessageSender, MessageStatus},
    message_wait::{MessageWait, MessageWaitReason, MessageWaitReport},
};

fn at(minute: i64) -> Timestamp {
    Timestamp::from_timestamp_millis(minute * 60_000).unwrap()
}

async fn filled_store(history: &Migrator) -> SqliteConnection {
    let mut db = database(history).await;
    sqlx::query(
        "INSERT INTO login_machines(machine_id,label,state,created_at,updated_at)
        VALUES (?, 'Mac', 'enrolled', ?2, ?2)",
    )
    .bind(key(2))
    .bind("1970-01-01T00:00:00.000Z")
    .execute(&mut db)
    .await
    .unwrap();
    let sender = serde_json::to_string(&MessageSender::Actor(key(3).parse().unwrap())).unwrap();
    for (id, state) in [(4, "delivered"), (5, "queued"), (6, "seen"), (7, "refused")] {
        sqlx::query(
            "INSERT INTO mail_messages(message_id, sender, target_machine_id,
            target_session, message_kind, body, state, created_at, updated_at, cancel_due_at,
            sender_request_id, delivery_window_ends_at, delivered_arrived_at, seen_completed_at,
            failure_reason) VALUES (?1,?2,?3,?4,'direct',?5,?6,?7,?7,?8,?9,?8,?10,?11,?12)",
        )
        .bind(key(id))
        .bind(&sender)
        .bind(key(2))
        .bind(serde_json::json!({"machineId": key(2), "sessionId":"chat"}).to_string())
        .bind(r#"{"kind":"direct","body":"kept","replyTo":null,"delivery":"auto"}"#)
        .bind(state)
        .bind("1970-01-01T00:00:00.000Z")
        .bind("1970-01-01T00:15:00.000Z")
        .bind(key(id + 10))
        .bind((state != "queued").then_some("1970-01-01T00:01:00.000Z"))
        .bind((state == "seen").then_some("1970-01-01T00:02:00.000Z"))
        .bind((state == "refused").then_some("cannotSteer"))
        .execute(&mut db)
        .await
        .unwrap();
    }
    db
}

async fn statuses(db: &mut SqliteConnection) -> Vec<MessageStatus> {
    let mut results = Vec::new();
    for id in 4..=7 {
        let row = read_stored_direct_message(&mut TestTx(db), &key(id).parse().unwrap())
            .await
            .unwrap()
            .unwrap()
            .decode_direct_message()
            .unwrap();
        results.push(row.lifecycle.project_message_status(false));
    }
    results
}

#[tokio::test]
async fn upgrade_preserves_every_status_and_does_not_invent_wait_evidence() {
    let current = sqlx::migrate!("../fleet-storage-schema/migrations/central");
    let shipped = Migrator::with_migrations(
        current
            .iter()
            .filter(|m| m.version <= 39)
            .cloned()
            .collect(),
    );
    let mut db = filled_store(&shipped).await;
    // Today's reader names columns that release did not have, so the rows it
    // filled are the expected answers.
    let arrived_at = at(1);
    let previous = vec![
        MessageStatus::Delivered {
            arrived_at,
            deadline_passed: false,
        },
        MessageStatus::Sent {
            deadline_passed: false,
        },
        MessageStatus::Seen {
            completed_at: at(2),
        },
        MessageStatus::Refused {
            reason: MessageRefusal::CannotSteer,
        },
    ];
    current.run(&mut db).await.unwrap();
    assert_eq!(statuses(&mut db).await, previous);
    for (id, old) in (4..=7).zip(previous) {
        let message = key(id).parse().unwrap();
        let detail = message_status_detail(
            &mut TestTx(&mut db),
            &message,
            &key(3).parse().unwrap(),
            at(3),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(detail.status, old);
        assert_eq!(detail.cutoff, at(15));
        assert_eq!(detail.wait, None);
        assert!(
            message_status_detail(
                &mut TestTx(&mut db),
                &message,
                &key(8).parse().unwrap(),
                at(3)
            )
            .await
            .unwrap()
            .is_none()
        );
    }
}

#[hegel::test(test_cases = 64)]
fn only_changed_waits_before_the_end_reach_the_sender(case: hegel::TestCase) {
    use hegel::generators as gs;
    let events: Vec<_> = (0..24)
        .map(|_| {
            (
                case.draw(gs::integers::<u8>().min_value(0).max_value(11)),
                case.draw(gs::integers::<i64>().min_value(1).max_value(16)),
            )
        })
        .collect();
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let mut db = filled_store(&sqlx::migrate!("../fleet-storage-schema/migrations/central")).await;
        let sender = key(3).parse().unwrap();
        let message: workspace_ids::MessageId = key(4).parse().unwrap();
        let mut expected: Option<MessageWait> = None;
        let mut now = at(14);
        let mut delivered = true;
        for (action, minute) in events {
            match action {
                0 if delivered => {
                    sqlx::query("UPDATE mail_messages SET state='seen', seen_completed_at='1970-01-01T00:12:00.000Z' WHERE message_id=?")
                        .bind(key(4)).execute(&mut db).await.unwrap();
                    delivered = false;
                }
                1 if delivered => {
                    sqlx::query("UPDATE mail_messages SET state='refused', failure_reason='cannotSteer' WHERE message_id=?")
                        .bind(key(4)).execute(&mut db).await.unwrap();
                    delivered = false;
                }
                2 => now = at(15),
                _ => {}
            }
            let recipient = if action == 3 { 9 } else { 2 };
            let observed_at = at(minute);
            let reason = match action % 4 {
                0 => MessageWaitReason::Busy,
                1 => MessageWaitReason::WaitingForApproval,
                2 => MessageWaitReason::NoWayIn,
                _ => MessageWaitReason::NotOpen,
            };
            let report = MessageWaitReport { message_id: message.clone(), reason, observed_at };
            let before = statuses(&mut db).await;
            report_message_waits(&mut TestTx(&mut db), &key(recipient).parse().unwrap(),
                &[report.clone(), report], now).await.unwrap();
            assert_eq!(statuses(&mut db).await, before);
            if delivered && recipient == 2 && now < at(15) && observed_at < at(15)
                && expected.is_none_or(|old| old.observed_at < observed_at && old.reason != reason)
            {
                expected = Some(MessageWait { reason, observed_at });
            }
            let detail = message_status_detail(&mut TestTx(&mut db), &message, &sender, now)
                .await.unwrap().unwrap();
            assert_eq!(detail.wait, expected);
        }
    });
}
