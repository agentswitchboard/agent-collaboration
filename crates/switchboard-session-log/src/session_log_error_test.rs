use super::{SessionLogStoreError, UnknownStoredKind};
use crate::SessionLogDecodeError;

#[test]
fn safe_log_detail_names_fields_without_forwarding_stored_or_driver_text() {
    let source = || sqlx::Error::Protocol("private prompt".into());
    let cases = [
        (
            SessionLogStoreError::InvalidRow("entry_version"),
            "entry_version",
        ),
        (
            SessionLogStoreError::UnknownKind(UnknownStoredKind {
                column: "item_state",
            }),
            "item_state",
        ),
        (
            SessionLogStoreError::Decode(SessionLogDecodeError::UnknownEncoding(
                "private event".into(),
            )),
            "decode",
        ),
        (
            SessionLogStoreError::Migration(sqlx::migrate::MigrateError::Execute(source())),
            "migration",
        ),
        (SessionLogStoreError::from_sqlx(source()), "store"),
    ];
    for (error, expected) in cases {
        assert_eq!(error.safe_log_detail(), expected);
    }
}

/// Row faults stay with one row or request. Everything about the file reaches everyone.
#[tokio::test]
async fn only_what_is_wrong_with_one_row_is_a_row_fault() {
    use super::{SessionLogFault, SessionLogTrouble};
    use sqlx::{Connection, Row, SqliteConnection};

    let mut connection = SqliteConnection::connect("sqlite::memory:")
        .await
        .expect("memory store");
    sqlx::raw_sql("CREATE TABLE kept (id TEXT UNIQUE, flag INTEGER CHECK (flag IN (0, 1))); INSERT INTO kept VALUES (X'ff', 0)")
        .execute(&mut connection)
        .await
        .expect("fixture");
    let refused = async |connection: &mut SqliteConnection, statement: &'static str| {
        let error = sqlx::query(statement)
            .execute(connection)
            .await
            .expect_err("refused");
        SessionLogStoreError::from(error)
    };
    let row = sqlx::query("SELECT id FROM kept")
        .fetch_one(&mut connection)
        .await
        .expect("row");
    let wrong_type = SessionLogStoreError::from(row.try_get::<String, _>(0).expect_err("bytes"));
    let missing = sqlx::query("SELECT id FROM kept WHERE id = 'absent'")
        .fetch_one(&mut connection)
        .await
        .map(|_| ())
        .expect_err("no such row");
    let unique = refused(&mut connection, "INSERT INTO kept VALUES (X'ff', 1)").await;
    let check = refused(&mut connection, "INSERT INTO kept VALUES ('other', 7)").await;
    let row_faults = [
        (wrong_type, "column type"),
        (SessionLogStoreError::from(missing), "missing row"),
        (unique, "constraint"),
        (check, "constraint"),
        (SessionLogStoreError::InvalidRow("place"), "place"),
        (
            SessionLogStoreError::Decode(SessionLogDecodeError::UnknownFormatVersion(2)),
            "decode",
        ),
    ];
    for (error, detail) in row_faults {
        assert_eq!(error.fault(), SessionLogFault::Row, "{error:?}");
        assert_eq!(error.trouble(), SessionLogTrouble::Damaged, "{error:?}");
        assert_eq!(error.safe_log_detail(), detail, "{error:?}");
    }

    sqlx::raw_sql("PRAGMA max_page_count = 1")
        .execute(&mut connection)
        .await
        .expect("cap the file");
    let full = refused(
        &mut connection,
        "INSERT INTO kept VALUES (randomblob(100000), 0)",
    )
    .await;
    let not_about_a_row = refused(&mut connection, "INSERT INTO absent VALUES (1)").await;
    let connection_lost =
        SessionLogStoreError::from(sqlx::Error::Io(std::io::Error::other("lost")));
    for (error, trouble) in [
        (full, SessionLogTrouble::Full),
        (not_about_a_row, SessionLogTrouble::Io),
        (connection_lost, SessionLogTrouble::Io),
    ] {
        assert_eq!(error.fault(), SessionLogFault::File, "{error:?}");
        assert_eq!(error.trouble(), trouble, "{error:?}");
    }
}
