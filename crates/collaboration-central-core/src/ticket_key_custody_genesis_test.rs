use super::*;
use crate::ticket_key_custody_sql::{
    ATOMIC_KEY_SET_SNAPSHOT_SQL, GUARDED_RELEASE_CHECK_SQL, RESERVE_ISSUANCE_WATERMARK_SQL,
    SELECT_ACTIVE_KEY_FULL_SQL, UPDATE_GRACE_ACTIVE_SQL, UPDATE_RETIRE_KEY_SQL,
    UPDATE_REVOKE_KEY_SQL,
};
use sqlx::{Connection, Row};

const ORG: &str = "019f0000-0000-7000-8000-00000000a281";
const KID: &str = "019f0000-0000-7000-8000-00000000a282";

#[test]
fn invalid_genesis_rows_are_corrupt_and_absence_is_distinct() {
    let org: OrganizationId = ORG.to_owned().try_into().unwrap();
    assert_eq!(decode_genesis(&org, &[]), Ok(None));
    let pending = |id: &str, owner: &str| {
        vec![
            SqlValue::Text(id.into()),
            SqlValue::Text("org".into()),
            SqlValue::Text(owner.into()),
            SqlValue::Text("pending_stage".into()),
            SqlValue::Null,
        ]
    };
    for rows in [
        vec![pending(KID, ORG)],
        vec![pending(ORG, KID)],
        vec![pending(ORG, ORG), pending(ORG, ORG)],
    ] {
        assert!(matches!(
            decode_genesis(&org, &rows),
            Err(StoreFailure::Corrupt { .. })
        ));
    }
    for (slot, status, kid) in [
        ("other", "pending_stage", None),
        ("org", "pending_stage", Some(KID)),
        ("org", "staged", None),
        ("org", "staged", Some("bad")),
        ("org", "activated", None),
        ("org", "activated", Some("")),
        ("org", "active", Some(KID)),
    ] {
        let row = vec![
            SqlValue::Text(ORG.into()),
            SqlValue::Text(slot.into()),
            SqlValue::Text(ORG.into()),
            SqlValue::Text(status.into()),
            kid.map_or(SqlValue::Null, |s| SqlValue::Text(s.into())),
        ];
        assert!(
            matches!(
                decode_genesis(&org, &[row]),
                Err(StoreFailure::Corrupt { .. })
            ),
            "{slot} {status} {kid:?}"
        );
    }
}

// Walk the complete status/payload matrix for each generated UUIDv7 pair.
// A present key must belong to a staged or activated record, never pending.
#[hegel::test(test_cases = 48)]
fn genesis_decode_enforces_status_and_key_shape_for_generated_ids(tc: hegel::TestCase) {
    let suffix = tc.draw(hegel::generators::integers::<u32>());
    let owner = format!("019f0000-0000-7000-8000-0000{suffix:08x}");
    let key = format!("019f0000-0000-7000-8001-0000{suffix:08x}");
    let org: OrganizationId = owner.clone().try_into().unwrap();
    let malformed = key.replacen("-7000-", "-0000-", 1);
    for status in ["pending_stage", "staged", "activated", "unknown"] {
        for kid in [None, Some(&key), Some(&malformed)] {
            let row = vec![
                SqlValue::Text(owner.clone()),
                SqlValue::Text("org".into()),
                SqlValue::Text(owner.clone()),
                SqlValue::Text(status.into()),
                kid.cloned().map_or(SqlValue::Null, SqlValue::Text),
            ];
            let decoded = decode_genesis(&org, &[row]);
            match (status, kid) {
                ("pending_stage", None) => assert_eq!(decoded, Ok(Some(GenesisState::Pending))),
                ("staged", Some(id)) if id == &key => {
                    assert_eq!(decoded, Ok(Some(GenesisState::Staged(key.clone()))))
                }
                ("activated", Some(id)) if id == &key => {
                    assert_eq!(decoded, Ok(Some(GenesisState::Activated)))
                }
                _ => assert!(matches!(decoded, Err(StoreFailure::Corrupt { .. }))),
            }
        }
    }
}

#[tokio::test]
async fn genesis_queries_seek_keys_including_the_snapshot_alias() {
    let mut db = sqlx::SqliteConnection::connect("sqlite::memory:")
        .await
        .unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&mut db)
        .await
        .unwrap();
    for sql in [
        READ_GENESIS,
        MARK_STAGED,
        MARK_ACTIVATED,
        INSERT_FIRST_KEY,
        ANY_KEY,
        SELECT_ACTIVE_KEY_ID_SQL,
        SELECT_ACTIVE_KEY_FULL_SQL,
        SELECT_KEY_META_SQL,
        UPDATE_GRACE_ACTIVE_SQL,
        UPDATE_ACTIVATE_STAGED_SQL,
        UPDATE_RETIRE_KEY_SQL,
        UPDATE_REVOKE_KEY_SQL,
        GUARDED_RELEASE_CHECK_SQL,
        RESERVE_ISSUANCE_WATERMARK_SQL,
        ATOMIC_KEY_SET_SNAPSHOT_SQL,
    ] {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .fetch_all(&mut db)
            .await
            .unwrap();
        let details: Vec<String> = rows.iter().map(|row| row.get("detail")).collect();
        let target = match sql {
            READ_GENESIS | MARK_STAGED | MARK_ACTIVATED => "ticket_signing_genesis_state",
            ATOMIC_KEY_SET_SNAPSHOT_SQL => "k",
            _ => "ticket_signing_keys",
        };
        assert!(
            details
                .iter()
                .any(|d| d.starts_with(&format!("SEARCH {target} USING "))
                    && d.contains("INDEX")
                    && d.contains("=?")),
            "{sql}: {details:?}"
        );
        for line in &details {
            assert!(
                !line.starts_with("SCAN ticket_signing_") && !line.starts_with("SCAN k "),
                "{sql}: {details:?}"
            );
        }
    }
}

#[tokio::test]
async fn activation_sql_independently_rejects_one_millisecond_early() {
    let mut db = sqlx::SqliteConnection::connect("sqlite::memory:")
        .await
        .unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO ticket_signing_keys(id, organization_id, key_purpose, algorithm, lifecycle, lifecycle_generation, public_key, staged_at_ms, created_at, updated_at) VALUES (?, ?, ?, ?, 'staged', 1, x'01', 5000, 't', 't')")
        .bind(KID).bind(ORG).bind(TICKET_KEY_PURPOSE).bind(TICKET_KEY_ALGORITHM).execute(&mut db).await.unwrap();
    for (now, expected) in [(604_999, 0), (605_000, 1), (605_001, 0)] {
        let changed = sqlx::query(UPDATE_ACTIVATE_STAGED_SQL)
            .bind(now)
            .bind("t")
            .bind(KID)
            .bind(ORG)
            .bind(TICKET_KEY_PURPOSE)
            .bind(now)
            .bind(STAGE_INTERVAL_MS)
            .bind(ORG)
            .bind(TICKET_KEY_PURPOSE)
            .execute(&mut db)
            .await
            .unwrap();
        assert_eq!(changed.rows_affected(), expected);
    }
}
