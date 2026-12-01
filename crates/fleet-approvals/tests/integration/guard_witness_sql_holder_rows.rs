//! Single-term witnesses for the retirement and session-end reads (guard map G61, G62).
//!
//! Each test seeds one request the query must select and one that differs from it only in
//! what one WHERE term checks, then runs the shipped query file alone.
use super::guard_witness_sql_seed::{
    Bind::{Integer, Text},
    CUTOFF, ENDED_BEFORE_CUTOFF, ENROLLMENT, MACHINE, ORGANIZATION, OTHER_ENROLLMENT,
    OTHER_MACHINE, OTHER_ORGANIZATION, RUN, SESSION, SeededApprovalDatabase, SeededRequest, row_id,
};

const OUTSTANDING_ROWS: &str = include_str!("../../src/queries/read_outstanding_approval_rows.sql");
const WAITING_SESSION_ROWS: &str =
    include_str!("../../src/queries/read_waiting_approval_session_rows.sql");

/// Seeds both requests, then reads the rows retiring the fixed run would end at `CUTOFF`.
async fn retirement_rows(
    selected: SeededRequest,
    excluded: SeededRequest,
) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_request(selected).await;
    database.insert_request(excluded).await;
    database
        .read_first_column(
            OUTSTANDING_ROWS,
            &[
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
                Text(RUN),
                Text(CUTOFF),
                Integer(10),
            ],
        )
        .await
}

/// Seeds both requests, then reads the waiting rows `SESSION` holds in the fixed scope.
async fn session_end_rows(
    selected: SeededRequest,
    excluded: SeededRequest,
) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_request(selected).await;
    database.insert_request(excluded).await;
    database
        .read_first_column(
            WAITING_SESSION_ROWS,
            &[
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
                Text(SESSION),
                Integer(10),
            ],
        )
        .await
}

#[tokio::test]
async fn retirement_skips_another_organizations_waiting_request() {
    // Arrange
    let excluded = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = retirement_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "retirement selected another organization's waiting request"
    );
}

#[tokio::test]
async fn retirement_skips_another_machines_waiting_request() {
    // Arrange
    let excluded = SeededRequest {
        machine: OTHER_MACHINE,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = retirement_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "retirement selected another machine's waiting request"
    );
}

#[tokio::test]
async fn retirement_skips_another_enrollments_waiting_request() {
    // Arrange
    let excluded = SeededRequest {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = retirement_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "retirement selected another enrollment's waiting request"
    );
}

#[tokio::test]
async fn retirement_selects_the_runs_waiting_request() {
    // Act
    let selected = retirement_rows(SeededRequest::waiting(1), SeededRequest::received(2)).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "retirement left out the run's waiting request"
    );
}

#[tokio::test]
async fn retirement_skips_a_received_ending() {
    // Act
    let selected = retirement_rows(SeededRequest::owed(1), SeededRequest::received(2)).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "retirement selected an ending its holder already received"
    );
}

#[tokio::test]
async fn retirement_skips_an_owed_ending_past_its_cutoff() {
    // Arrange
    let excluded = SeededRequest {
        ended_at: Some(ENDED_BEFORE_CUTOFF),
        ..SeededRequest::owed(2)
    };

    // Act
    let selected = retirement_rows(SeededRequest::owed(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "retirement selected an owed ending past its cutoff"
    );
}

#[tokio::test]
async fn session_end_skips_another_organizations_waiting_request() {
    // Arrange
    let excluded = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = session_end_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "ending a session selected another organization's waiting request"
    );
}

#[tokio::test]
async fn session_end_skips_another_machines_waiting_request() {
    // Arrange
    let excluded = SeededRequest {
        machine: OTHER_MACHINE,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = session_end_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "ending a session selected another machine's waiting request"
    );
}

#[tokio::test]
async fn session_end_skips_another_enrollments_waiting_request() {
    // Arrange
    let excluded = SeededRequest {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = session_end_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "ending a session selected another enrollment's waiting request"
    );
}
