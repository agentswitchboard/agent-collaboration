//! Schema counterexamples for approval writes the store never repeats (guard map G87, G88).
//!
//! The store looks a request, destination or operation up before writing it, so it never
//! asks the schema to hold a second copy or to tag an operation twice. These tests write
//! the duplicate or repeat the tag directly on the fixture's migrated database, so only
//! the unique index or the SQL comparison refuses it.
use central_storage::{SqlValue, Statement};
use fleet_approvals::{ApprovalHolderAdmission, ApprovalHolderCommand, ApprovalStoreTransaction};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::{
    approval_atomicity_raise_stop::waiting_approval,
    approval_store_cases::{decide_input, first_holder, register},
    fixtures::{key, operation_id, person, provider, session},
    native_approval_store::NativeApprovalStoreFixture,
};

const TAG_OPERATION: &str = include_str!("../../src/queries/tag_approval_operation_result.sql");

const DUPLICATE_REQUEST: &str = "
CREATE TEMP TABLE copied AS SELECT * FROM approval_lifecycle_requests;
UPDATE copied SET approval_row_id = '019b3000-0000-7000-8000-000000000001';
INSERT INTO approval_lifecycle_requests SELECT * FROM copied;";

const DUPLICATE_POSITION: &str = "
CREATE TEMP TABLE copied AS SELECT * FROM approval_request_destinations;
UPDATE copied SET approval_destination_id = '019b3000-0000-7000-8000-000000000002',
    session_id = '019b3000-0000-7000-8000-000000000003';
INSERT INTO approval_request_destinations SELECT * FROM copied;";

const DUPLICATE_SESSION: &str = "
CREATE TEMP TABLE copied AS SELECT * FROM approval_request_destinations;
UPDATE copied SET approval_destination_id = '019b3000-0000-7000-8000-000000000004',
    position = 1;
INSERT INTO approval_request_destinations SELECT * FROM copied;";

/// Runs `sql` on the fixture's database outside any store transaction.
async fn write_directly(
    fixture: &NativeApprovalStoreFixture,
    sql: &'static str,
) -> Result<(), String> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(fixture.database_path())
                .foreign_keys(true),
        )
        .await
        .unwrap();
    let written = sqlx::raw_sql(sql)
        .execute(&pool)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string());
    pool.close().await;
    written
}

fn refused_as_duplicate(written: &Result<(), String>) -> bool {
    matches!(written, Err(error) if error.contains("UNIQUE constraint failed"))
}

/// One request waiting on its requester's parent session: one parent destination.
async fn waiting_on_parent() -> NativeApprovalStoreFixture {
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    let parent = session(&holder.run.enrollment, 0xa2b1);
    let requester = session(&holder.run.enrollment, 0xa2b2);
    fixture
        .store_session(&holder.organization_id, &parent, None, true)
        .await;
    fixture
        .store_session(&holder.organization_id, &requester, Some(&parent), true)
        .await;
    let (raised, _) = fixture
        .apply(None, async |store| {
            store
                .apply_holder_command(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    ApprovalHolderCommand::Raise(Box::new(provider(
                        &key(&holder.run, 1),
                        &requester,
                        "Waiting on a parent",
                    ))),
                )
                .await
        })
        .await;
    assert!(raised.is_ok());
    fixture
}

#[tokio::test]
async fn an_organization_cannot_hold_one_request_twice() {
    // Arrange
    let (fixture, _, _, _, _) = waiting_approval("Stored once").await;

    // Act
    let written = write_directly(&fixture, DUPLICATE_REQUEST).await;

    // Assert
    assert!(
        refused_as_duplicate(&written),
        "an organization held one request twice: {written:?}"
    );
}

#[tokio::test]
async fn a_request_cannot_hold_two_destinations_at_one_position() {
    // Arrange
    let fixture = waiting_on_parent().await;

    // Act
    let written = write_directly(&fixture, DUPLICATE_POSITION).await;

    // Assert
    assert!(
        refused_as_duplicate(&written),
        "a request held two destinations at one position: {written:?}"
    );
}

#[tokio::test]
async fn a_request_cannot_name_one_parent_session_twice() {
    // Arrange
    let fixture = waiting_on_parent().await;

    // Act
    let written = write_directly(&fixture, DUPLICATE_SESSION).await;

    // Assert
    assert!(
        refused_as_duplicate(&written),
        "a request named one parent session twice: {written:?}"
    );
}

#[tokio::test]
async fn an_operation_already_tagged_with_its_request_is_not_tagged_again() {
    // Arrange: a person decision retains its operation, tagged with the request row.
    let (fixture, holder, _, raise, _) = waiting_approval("Tagged once").await;
    let (decided, _) = fixture
        .apply(None, async |store| {
            store
                .fixture_decide_approval(
                    &holder.organization_id,
                    person(11),
                    decide_input(raise.request_id(), 101, 1),
                )
                .await
        })
        .await;
    assert!(decided.is_ok());
    let [row] = fixture
        .inspect_rows("SELECT approval_row_id FROM runtime_request_log")
        .await
        .try_into()
        .unwrap();
    let tag = Statement {
        sql: TAG_OPERATION,
        args: vec![
            SqlValue::Text(operation_id(101).as_str().to_owned()),
            SqlValue::Text(row),
        ],
    };

    // Act
    let (tagged, _) = fixture
        .apply_on_loan(None, async |loan, _, _| {
            Ok(loan.execute_approval_statement(tag).await?)
        })
        .await;

    // Assert
    let tagged = tagged
        .map(|(_, changed)| changed)
        .map_err(|failure| format!("{failure:?}"));
    assert!(
        matches!(tagged, Ok(0)),
        "an operation already tagged with its request was tagged again: {tagged:?}"
    );
    assert!(matches!(
        fixture
            .inspect_rows("SELECT record_state FROM approval_lifecycle_requests")
            .await
            .as_slice(),
        [state] if state == "ended"
    ));
}
