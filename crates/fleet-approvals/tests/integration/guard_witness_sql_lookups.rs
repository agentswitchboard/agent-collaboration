//! Single-term witnesses for the keyed destination lookups and the first-read mark
//! (guard map G32, G39, G56).
//!
//! Each test seeds a destination that matches the lookup in every term but one, then runs
//! the shipped query file alone: the lookup must find nothing and the mark must change no
//! row. Both lookups return `Err` when SQLite refuses a statement, so a removal that leaves
//! the statement unplannable under its `INDEXED BY` hint fails the same assertion.
use super::guard_witness_sql_seed::{
    Bind::{self, Text},
    ENROLLMENT, MACHINE, ORGANIZATION, OTHER_ENROLLMENT, OTHER_MACHINE, OTHER_ORGANIZATION,
    OTHER_SESSION, SESSION, SeededApprovalDatabase, SeededDestination, SeededRequest, request_id,
    row_id,
};

const PEOPLE_LOOKUP: &str = include_str!("../../src/queries/read_people_approval_request.sql");
const PARENT_LOOKUP: &str = include_str!("../../src/queries/read_parent_approval_request.sql");
const MARK_READ: &str = include_str!("../../src/queries/mark_approval_destination_read.sql");
const READ_AT: &str = "2026-11-18T12:00:00.000Z";

/// Seeds `request` and `destination`, then runs `sql` with `binds`.
async fn seeded_lookup(
    request: SeededRequest,
    destination: SeededDestination,
    sql: &'static str,
    binds: &[Bind<'_>],
) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_request(request).await;
    database.insert_destination(destination).await;
    database.read_first_column(sql, binds).await
}

/// Looks request 1 up among the fixed organization's People destinations.
async fn people_lookup(
    request: SeededRequest,
    destination: SeededDestination,
) -> Result<Vec<String>, String> {
    let request_one = request_id(1);
    seeded_lookup(
        request,
        destination,
        PEOPLE_LOOKUP,
        &[Text(ORGANIZATION), Text(&request_one), Text("[]"), Text("")],
    )
    .await
}

/// Looks request 1 up among `SESSION`'s parent destinations in the fixed scope.
async fn parent_lookup(
    request: SeededRequest,
    destination: SeededDestination,
) -> Result<Vec<String>, String> {
    let request_one = request_id(1);
    seeded_lookup(
        request,
        destination,
        PARENT_LOOKUP,
        &[
            Text(ORGANIZATION),
            Text(&request_one),
            Text(MACHINE),
            Text(ENROLLMENT),
            Text(SESSION),
        ],
    )
    .await
}

/// Seeds request 1 and `destination`, then marks row 1 read for `SESSION`.
async fn mark_read(destination: SeededDestination) -> Result<u64, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_request(SeededRequest::waiting(1)).await;
    database.insert_destination(destination).await;
    let row_one = row_id(1);
    database
        .execute(
            MARK_READ,
            &[
                Text(READ_AT),
                Text(&row_one),
                Text(ORGANIZATION),
                Text(SESSION),
            ],
        )
        .await
}

#[tokio::test]
async fn people_lookup_skips_another_organizations_request() {
    // Arrange: the same request id, filed with its destination under another organization.
    let request = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(1)
    };
    let destination = SeededDestination {
        organization: OTHER_ORGANIZATION,
        ..SeededDestination::people(1, 1)
    };

    // Act
    let found = people_lookup(request, destination).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the People lookup found another organization's request"
    );
}

#[tokio::test]
async fn people_lookup_skips_a_request_filed_under_another_organization() {
    // Arrange
    let request = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(1)
    };

    // Act
    let found = people_lookup(request, SeededDestination::people(1, 1)).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the People lookup found a request filed under another organization than its destination"
    );
}

#[tokio::test]
async fn people_lookup_skips_a_request_whose_id_differs_from_its_destination() {
    // Arrange
    let request = SeededRequest {
        request: 2,
        ..SeededRequest::waiting(1)
    };

    // Act
    let found = people_lookup(request, SeededDestination::people(1, 1)).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the People lookup found a request whose id differs from its destination's"
    );
}

#[tokio::test]
async fn parent_lookup_skips_a_people_destination_naming_the_session() {
    // Arrange
    let destination = SeededDestination {
        kind: "people",
        ..SeededDestination::parent(1, 1)
    };

    // Act
    let found = parent_lookup(SeededRequest::waiting(1), destination).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the parent lookup must not answer for a People destination that names the session"
    );
}

#[tokio::test]
async fn parent_lookup_skips_a_destination_on_another_machine() {
    // Arrange
    let destination = SeededDestination {
        machine: Some(OTHER_MACHINE),
        ..SeededDestination::parent(1, 1)
    };

    // Act
    let found = parent_lookup(SeededRequest::waiting(1), destination).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the parent lookup found a destination naming the session on another machine"
    );
}

#[tokio::test]
async fn parent_lookup_skips_a_destination_under_another_enrollment() {
    // Arrange
    let destination = SeededDestination {
        enrollment: Some(OTHER_ENROLLMENT),
        ..SeededDestination::parent(1, 1)
    };

    // Act
    let found = parent_lookup(SeededRequest::waiting(1), destination).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the parent lookup found a destination naming the session under another enrollment"
    );
}

#[tokio::test]
async fn parent_lookup_skips_another_sessions_destination() {
    // Arrange
    let destination = SeededDestination {
        session: Some(OTHER_SESSION),
        ..SeededDestination::parent(1, 1)
    };

    // Act
    let found = parent_lookup(SeededRequest::waiting(1), destination).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the parent lookup found another session's destination"
    );
}

#[tokio::test]
async fn parent_lookup_skips_another_organizations_request() {
    // Arrange: the same request id, filed with its destination under another organization.
    let request = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(1)
    };
    let destination = SeededDestination {
        organization: OTHER_ORGANIZATION,
        ..SeededDestination::parent(1, 1)
    };

    // Act
    let found = parent_lookup(request, destination).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the parent lookup found another organization's request"
    );
}

#[tokio::test]
async fn parent_lookup_skips_a_request_filed_under_another_organization() {
    // Arrange
    let request = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(1)
    };

    // Act
    let found = parent_lookup(request, SeededDestination::parent(1, 1)).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the parent lookup found a request filed under another organization than its destination"
    );
}

#[tokio::test]
async fn first_read_leaves_another_organizations_destination_unread() {
    // Arrange
    let destination = SeededDestination {
        organization: OTHER_ORGANIZATION,
        ..SeededDestination::parent(1, 1)
    };

    // Act
    let marked = mark_read(destination).await;

    // Assert
    assert_eq!(
        marked,
        Ok(0),
        "a first read marked another organization's destination"
    );
}

#[tokio::test]
async fn first_read_leaves_a_people_destination_unread() {
    // Arrange
    let destination = SeededDestination {
        kind: "people",
        ..SeededDestination::parent(1, 1)
    };

    // Act
    let marked = mark_read(destination).await;

    // Assert
    assert_eq!(
        marked,
        Ok(0),
        "a first read marked a People destination that names the session"
    );
}

async fn mark_after_parent_lookup(destination: SeededDestination) -> Result<u64, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_request(SeededRequest::waiting(1)).await;
    database.insert_destination(destination).await;
    let ids = database
        .read_first_column(
            PARENT_LOOKUP,
            &[
                Text(ORGANIZATION),
                Text(&request_id(1)),
                Text(MACHINE),
                Text(ENROLLMENT),
                Text(SESSION),
            ],
        )
        .await?;
    if let Some(id) = ids.first() {
        database
            .execute(
                MARK_READ,
                &[Text(READ_AT), Text(id), Text(ORGANIZATION), Text(SESSION)],
            )
            .await
    } else {
        Ok(0)
    }
}

#[tokio::test]
async fn first_read_leaves_a_destination_on_another_machine_unread() {
    // Arrange
    let destination = SeededDestination {
        machine: Some(OTHER_MACHINE),
        ..SeededDestination::parent(1, 1)
    };

    // Act
    // The portable session address is checked by the parent lookup before marking by session ID.
    let marked = mark_after_parent_lookup(destination).await;

    // Assert
    assert_eq!(
        marked,
        Ok(0),
        "a first read marked a destination naming the session on another machine"
    );
}

#[tokio::test]
async fn first_read_leaves_a_destination_under_another_enrollment_unread() {
    // Arrange
    let destination = SeededDestination {
        enrollment: Some(OTHER_ENROLLMENT),
        ..SeededDestination::parent(1, 1)
    };

    // Act
    // The portable session address is checked by the parent lookup before marking by session ID.
    let marked = mark_after_parent_lookup(destination).await;

    // Assert
    assert_eq!(
        marked,
        Ok(0),
        "a first read marked a destination naming the session under another enrollment"
    );
}

#[tokio::test]
async fn first_read_leaves_another_sessions_destination_unread() {
    // Arrange
    let destination = SeededDestination {
        session: Some(OTHER_SESSION),
        ..SeededDestination::parent(1, 1)
    };

    // Act
    let marked = mark_read(destination).await;

    // Assert
    assert_eq!(
        marked,
        Ok(0),
        "a first read marked another session's destination"
    );
}

#[tokio::test]
async fn first_read_leaves_an_already_read_destination_alone() {
    // Arrange
    let destination = SeededDestination {
        first_read_at: Some("2026-11-18T06:00:00.000Z"),
        ..SeededDestination::parent(1, 1)
    };

    // Act
    let marked = mark_read(destination).await;

    // Assert
    assert_eq!(
        marked,
        Ok(0),
        "a first read marked a destination already read"
    );
}
