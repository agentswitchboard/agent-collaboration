use super::*;
use sqlx::{Connection, Row};

#[tokio::test]
async fn listing_seeks_the_organization_purpose_index() {
    let mut db = sqlx::SqliteConnection::connect("sqlite::memory:")
        .await
        .unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&mut db)
        .await
        .unwrap();
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {LIST}")))
        .fetch_all(&mut db)
        .await
        .unwrap();
    let details: Vec<String> = rows.iter().map(|row| row.get("detail")).collect();
    assert!(
        details.iter().any(|line| line.contains(
            "SEARCH ticket_signing_keys USING INDEX idx_ticket_signing_keys_org_purpose_lifecycle"
        )),
        "{details:?}"
    );
    assert!(
        !details
            .iter()
            .any(|line| line.contains("SCAN ticket_signing_keys")),
        "{details:?}"
    );
}

#[test]
fn activation_is_inclusive_and_retirement_requires_one_more_millisecond() {
    let text = |value: &str| SqlValue::Text(value.to_owned());
    let number = |value: i64| SqlValue::Integer(value.try_into().unwrap());
    let mut row = vec![
        text("019f0000-0000-7000-8000-00000000a282"),
        text(TICKET_KEY_ALGORITHM),
        text("staged"),
        number(1),
        number(1000),
        SqlValue::Null,
        SqlValue::Null,
        SqlValue::Null,
        SqlValue::Null,
        SqlValue::Null,
    ];
    let staged = decode(&row).unwrap();
    assert_eq!(staged.earliest_activate_at_ms.unwrap().0, 601000);
    assert_eq!(staged.earliest_retire_at_ms, None);
    row[2] = text("active");
    row[3] = number(2);
    row[5] = number(601000);
    row[7] = number(901000);
    let active = decode(&row).unwrap();
    assert_eq!(active.earliest_activate_at_ms, None);
    assert_eq!(active.earliest_retire_at_ms.unwrap().0, 931001);
    row[2] = text("revoked");
    row[9] = number(901001);
    assert_eq!(decode(&row).unwrap().earliest_retire_at_ms, None);
    row[2] = text("unknown");
    assert!(matches!(decode(&row), Err(StoreFailure::Corrupt { .. })));
}
