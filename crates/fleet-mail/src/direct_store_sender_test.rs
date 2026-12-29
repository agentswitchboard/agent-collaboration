use super::*;
use central_engine_test_support::sqlite::database;
use workspace_ids::{MessageId, SessionRef};
use workspace_model::central_mail::{MessageDelivery, MessageState};

#[path = "direct_still_waiting_store_test.rs"]
mod direct_still_waiting_store_test;
#[path = "message_wait_store_test.rs"]
mod message_wait_store_test;

struct TestTx<'a>(&'a mut sqlx::SqliteConnection);

impl CentralTransaction for TestTx<'_> {
    type Database = sqlx::Sqlite;

    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Self::Database> {
        &mut *self.0
    }

    fn rows_affected(result: <sqlx::Sqlite as sqlx::Database>::QueryResult) -> u64 {
        result.rows_affected()
    }
}

#[test]
fn the_sender_and_label_reads_match_the_central_schema() {
    macro_rules! actor {
        ($file:literal, $argument:expr) => {
            sqlx::query_file_as!(StoredSender, $file, $argument)
        };
    }
    macro_rules! label {
        ($file:literal, $argument:expr) => {
            sqlx::query_file_as!(StoredLabel, $file, $argument)
        };
    }
    macro_rules! bot_actor {
        ($file:literal, $argument:expr) => {
            sqlx::query_file_as!(StoredBotActorKind, $file, $argument)
        };
    }
    let _ = actor_query!(actor, "actor");
    let _ = label_query!(label, "machine");
    let _ = bot_actor_query!(bot_actor, "bot");
}

#[test]
fn classify_sender_sql_error_preserves_decode_corruption() {
    let err = sqlx::Error::ColumnDecode {
        index: "actor_kind".to_owned(),
        source: Box::new(std::io::Error::other("bad utf8")),
    };
    assert!(matches!(
        classify_sender_sql_error(err, "actor_identities.actor_kind"),
        DirectReadFailure::Corrupt { .. }
    ));
    assert!(matches!(
        classify_sender_sql_error(
            sqlx::Error::ColumnNotFound("actor_kind".to_owned()),
            "actor_identities.actor_kind",
        ),
        DirectReadFailure::Corrupt { .. }
    ));
    assert!(matches!(
        classify_sender_sql_error(sqlx::Error::PoolClosed, "actor_identities.actor_kind"),
        DirectReadFailure::Unavailable
    ));
}

#[tokio::test]
async fn resolve_offer_sender_handles_valid_and_corrupt_workspace_bot_senders() {
    let migrator = sqlx::migrate!("../fleet-storage-schema/migrations/central");
    let mut conn = database(&migrator).await;
    let ts = "2026-12-03T10:00:00.000Z";
    let ws = "019f0000-0000-7000-8000-000000000001";
    let bot = "019f0000-0000-7000-8000-000000000101";
    let person = "019f0000-0000-7000-8000-000000000501";
    let now = ts.parse().unwrap();

    sqlx::query(
        "INSERT INTO directory_workspaces (workspace_id, name, description, state, created_at, updated_at) VALUES (?1, 'Home', 'desc', 'active', ?2, ?2)",
    )
    .bind(ws)
    .bind(ts)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO actor_identities (actor_id, actor_kind, notice_cadence, created_at, updated_at) VALUES (?1, 'workspace_bot', 'm15', ?2, ?2)",
    )
    .bind(bot)
    .bind(ts)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO actor_workspace_bots (bot_id, workspace_id, display_name, harness_kind, bot_state, registered_by_person_id, created_at, updated_at) VALUES (?1, ?2, 'Bot', 'pi_durable', 'active', ?3, ?4, ?4)",
    )
    .bind(bot)
    .bind(ws)
    .bind(person)
    .bind(ts)
    .execute(&mut conn)
    .await
    .unwrap();

    let message = MessageRecord {
        message_id: "019f0000-0000-7000-8000-000000000901"
            .parse::<MessageId>()
            .unwrap(),
        sender: MessageSender::Actor(bot.parse::<ActorIdentityId>().unwrap()),
        target: SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000022".parse().unwrap(),
            session_id: "peer-sess".to_owned().try_into().unwrap(),
        },
        body: MessageBody::Direct {
            body: "hello".to_owned().try_into().unwrap(),
            delivery: MessageDelivery::Auto,
            reply_to: None,
        },
        state: MessageState::Queued,
        source: None,
        created_at: now,
        updated_at: now,
    };

    // Valid registered Workspace bot resolves cleanly.
    let resolved = resolve_offer_sender(&mut TestTx(&mut conn), &message)
        .await
        .unwrap();
    assert_eq!(resolved, ResolvedSender::Central {});

    // Retired switchboard_bot actor_kind string -> DirectReadFailure::Corrupt (no alias).
    sqlx::query("UPDATE actor_identities SET actor_kind = 'switchboard_bot' WHERE actor_id = ?1")
        .bind(bot)
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        resolve_offer_sender(&mut TestTx(&mut conn), &message).await,
        Err(DirectReadFailure::Corrupt { .. })
    ));

    // Corrupt actor_kind string -> DirectReadFailure::Corrupt.
    sqlx::query("UPDATE actor_identities SET actor_kind = 'agent_session' WHERE actor_id = ?1")
        .bind(bot)
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        resolve_offer_sender(&mut TestTx(&mut conn), &message).await,
        Err(DirectReadFailure::Corrupt { .. })
    ));

    // Malformed non-UTF8 blob in actor_kind -> ColumnDecode -> DirectReadFailure::Corrupt (NOT Unavailable!).
    sqlx::query("UPDATE actor_identities SET actor_kind = X'FFFE' WHERE actor_id = ?1")
        .bind(bot)
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        resolve_offer_sender(&mut TestTx(&mut conn), &message).await,
        Err(DirectReadFailure::Corrupt { .. })
    ));

    sqlx::query("UPDATE actor_identities SET actor_kind = 'workspace_bot' WHERE actor_id = ?1")
        .bind(bot)
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("DELETE FROM actor_workspace_bots WHERE bot_id = ?1")
        .bind(bot)
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        resolve_offer_sender(&mut TestTx(&mut conn), &message).await,
        Err(DirectReadFailure::Corrupt {
            reason: CorruptReason::BadValue { column },
        }) if column == "actor_workspace_bots.bot_id"
    ));
}
