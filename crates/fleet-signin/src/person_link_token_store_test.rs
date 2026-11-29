//! The prune and claim statements against the migrated central schema.
use super::claim_person_link_token;
use crate::person_proof::PersonLinkTokenId;
use central_storage::{GuardedStatement, RowExpectation, SqlValue};
use sqlx::{Row, SqlitePool};

const FIRST: &str = "019f0000-0000-7000-8000-00000000d001";
const SECOND: &str = "019f0000-0000-7000-8000-00000000d002";

async fn store() -> SqlitePool {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&pool)
        .await
        .unwrap();
    pool
}

/// Runs the statements in one transaction and keeps them only if every guard holds.
async fn run(pool: &SqlitePool, statements: [GuardedStatement; 2]) -> bool {
    let mut transaction = pool.begin().await.unwrap();
    for guarded in statements {
        let mut query = sqlx::query(guarded.statement.sql);
        for argument in guarded.statement.args {
            query = match argument {
                SqlValue::Integer(value) => query.bind(value.get()),
                SqlValue::Text(value) => query.bind(value),
                SqlValue::Null => query.bind(None::<String>),
                SqlValue::Blob(value) => query.bind(value),
            };
        }
        let changed = query
            .execute(&mut *transaction)
            .await
            .unwrap()
            .rows_affected();
        let holds = match guarded.expect {
            RowExpectation::Any => true,
            RowExpectation::Exactly(expected) => changed == expected,
            RowExpectation::AtLeastOne => changed >= 1,
        };
        if !holds {
            transaction.rollback().await.unwrap();
            return false;
        }
    }
    transaction.commit().await.unwrap();
    true
}

async fn recorded(pool: &SqlitePool) -> Vec<(String, i64)> {
    sqlx::query("SELECT jti, expires_at FROM login_used_client_link_jtis ORDER BY jti")
        .fetch_all(pool)
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.get(0), row.get(1)))
        .collect()
}

fn token(id: &str) -> PersonLinkTokenId {
    PersonLinkTokenId::try_from(id).unwrap()
}

#[tokio::test]
async fn a_second_claim_of_the_same_bearer_changes_nothing() {
    let pool = store().await;
    assert!(
        run(
            &pool,
            claim_person_link_token(token(FIRST), 60_000, 1_000).unwrap()
        )
        .await
    );
    assert!(
        !run(
            &pool,
            claim_person_link_token(token(FIRST), 60_000, 2_000).unwrap()
        )
        .await
    );
    assert_eq!(recorded(&pool).await, vec![(FIRST.to_owned(), 60_000)]);
}

#[tokio::test]
async fn a_record_is_pruned_exactly_when_its_bearer_expires() {
    let pool = store().await;
    assert!(
        run(
            &pool,
            claim_person_link_token(token(FIRST), 60_000, 1_000).unwrap()
        )
        .await
    );
    // One millisecond before the bearer's expiry its record stays.
    assert!(
        run(
            &pool,
            claim_person_link_token(token(SECOND), 120_000, 59_999).unwrap()
        )
        .await
    );
    assert_eq!(recorded(&pool).await.len(), 2);
    // At the expiry the record goes; the same bearer could no longer verify.
    assert!(
        run(
            &pool,
            claim_person_link_token(
                token("019f0000-0000-7000-8000-00000000d003"),
                120_000,
                60_000
            )
            .unwrap()
        )
        .await
    );
    let ids: Vec<_> = recorded(&pool).await.into_iter().map(|row| row.0).collect();
    assert_eq!(
        ids,
        vec![
            SECOND.to_owned(),
            "019f0000-0000-7000-8000-00000000d003".to_owned()
        ]
    );
}

#[test]
fn a_token_id_must_be_a_canonical_uuid_v7() {
    for refused in [
        "019f0000-0000-4000-8000-00000000d001",
        "019F0000-0000-7000-8000-00000000D001",
        "not-a-uuid",
    ] {
        assert!(PersonLinkTokenId::try_from(refused).is_err(), "{refused}");
    }
}
