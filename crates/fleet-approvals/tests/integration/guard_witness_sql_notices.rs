//! Single-term witnesses for the notice read and the due occurrence read (guard map G52, G57).
//!
//! Each test seeds what the query must read beside one row that differs from it only in what
//! one WHERE term checks, then runs the shipped query file alone.
use super::guard_witness_sql_seed::{
    Bind::{self, Integer, Null, Text},
    ENROLLMENT, MACHINE, ORGANIZATION, OTHER_ENROLLMENT, OTHER_MACHINE, OTHER_ORGANIZATION,
    SeededApprovalDatabase, SeededDestination, SeededDueEntry, SeededRequest, destination_id,
    row_id,
};

const NOTICES: &str = include_str!("../../src/queries/read_approval_notices.sql");
const DUE_OCCURRENCE: &str = include_str!("../../src/queries/read_approval_due_occurrence.sql");
const OCCURRENCE_MS: i64 = 1_795_000_300_000;

/// Seeds request 1 with its parent destination 1 as the notice the read must list, then
/// `request` and `destination`, and lists the fixed machine's notices after `cursor`.
async fn notices_beside(
    request: SeededRequest,
    destination: SeededDestination,
    cursor: Bind<'_>,
) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_request(SeededRequest::waiting(1)).await;
    database
        .insert_destination(SeededDestination::parent(1, 1))
        .await;
    database.insert_request(request).await;
    database.insert_destination(destination).await;
    database
        .read_first_column(
            NOTICES,
            &[
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
                cursor,
                Integer(10),
            ],
        )
        .await
}

/// Seeds `entry`, then reads whether row 1's item is due at `OCCURRENCE_MS`.
async fn due_occurrence(entry: SeededDueEntry) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_due_entry(entry).await;
    let row_one = row_id(1);
    database
        .read_first_column(DUE_OCCURRENCE, &[Text(&row_one), Integer(OCCURRENCE_MS)])
        .await
}

/// Row 1's approval item, due at `OCCURRENCE_MS`.
fn approval_item() -> SeededDueEntry {
    SeededDueEntry {
        id: 1,
        work_kind: "approval_request",
        role: "item",
        subject: row_id(1),
        occurrence_ms: OCCURRENCE_MS,
    }
}

#[tokio::test]
async fn notices_skip_a_destination_filed_under_another_organization() {
    // Arrange
    let destination = SeededDestination {
        organization: OTHER_ORGANIZATION,
        ..SeededDestination::parent(2, 2)
    };

    // Act
    let listed = notices_beside(SeededRequest::waiting(2), destination, Null).await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed a destination filed under another organization"
    );
}

#[tokio::test]
async fn notices_skip_a_request_filed_under_another_organization() {
    // Arrange
    let request = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(2)
    };

    // Act
    let listed = notices_beside(request, SeededDestination::parent(2, 2), Null).await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed a request filed under another organization"
    );
}

#[tokio::test]
async fn notices_skip_a_people_destination_on_the_machine() {
    // Arrange
    let destination = SeededDestination {
        kind: "people",
        ..SeededDestination::parent(2, 2)
    };

    // Act
    let listed = notices_beside(SeededRequest::waiting(2), destination, Null).await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed a People destination as a session notice"
    );
}

#[tokio::test]
async fn notices_skip_a_destination_on_another_machine() {
    // Arrange
    let destination = SeededDestination {
        machine: Some(OTHER_MACHINE),
        ..SeededDestination::parent(2, 2)
    };

    // Act
    let listed = notices_beside(SeededRequest::waiting(2), destination, Null).await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed a destination on another machine"
    );
}

#[tokio::test]
async fn notices_skip_a_destination_under_another_enrollment() {
    // Arrange
    let destination = SeededDestination {
        enrollment: Some(OTHER_ENROLLMENT),
        ..SeededDestination::parent(2, 2)
    };

    // Act
    let listed = notices_beside(SeededRequest::waiting(2), destination, Null).await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed a destination under another enrollment"
    );
}

#[tokio::test]
async fn notices_skip_an_ended_request() {
    // Act
    let listed = notices_beside(
        SeededRequest::owed(2),
        SeededDestination::parent(2, 2),
        Null,
    )
    .await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed the destination of a request no longer waiting"
    );
}

#[tokio::test]
async fn notices_resume_after_the_cursor() {
    // Arrange
    let cursor = destination_id(1);

    // Act
    let listed = notices_beside(
        SeededRequest::waiting(2),
        SeededDestination::parent(2, 2),
        Text(&cursor),
    )
    .await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(2)]),
        "the notice read listed a destination at or before its cursor"
    );
}

#[tokio::test]
async fn due_occurrence_skips_another_work_kinds_entry() {
    // Arrange
    let entry = SeededDueEntry {
        work_kind: "machine_event",
        ..approval_item()
    };

    // Act
    let found = due_occurrence(entry).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the due occurrence read took another work kind's entry for the approval item"
    );
}

#[tokio::test]
async fn due_occurrence_skips_an_entry_in_another_role() {
    // Arrange
    let entry = SeededDueEntry {
        role: "subject_attempt",
        ..approval_item()
    };

    // Act
    let found = due_occurrence(entry).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the due occurrence read took an entry in another role for the approval item"
    );
}

#[tokio::test]
async fn due_occurrence_skips_the_item_at_another_occurrence() {
    // Arrange
    let entry = SeededDueEntry {
        occurrence_ms: OCCURRENCE_MS + 1,
        ..approval_item()
    };

    // Act
    let found = due_occurrence(entry).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the due occurrence read took the approval item at another occurrence"
    );
}
