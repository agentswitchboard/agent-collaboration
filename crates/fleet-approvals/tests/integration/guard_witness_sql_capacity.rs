//! Single-term witnesses for the capacity count and the recovery read (guard map G15, G29).
//!
//! Each test seeds one request the query must count or select and one that differs from it
//! only in what one WHERE term checks, then runs the shipped query file alone. The count's
//! two UNION arms repeat the scope terms, so each arm's terms are witnessed separately.
use super::guard_witness_sql_seed::{
    Bind::{Integer, Text},
    CUTOFF, DEADLINE_MS, ENDED_BEFORE_CUTOFF, ENROLLMENT, MACHINE, ORGANIZATION, OTHER_ENROLLMENT,
    OTHER_MACHINE, OTHER_ORGANIZATION, OTHER_RUN, RUN, SeededApprovalDatabase, SeededRequest,
    row_id,
};

const OUTSTANDING_COUNT: &str =
    include_str!("../../src/queries/read_outstanding_approval_count.sql");
const RECOVERABLE_ROWS: &str = include_str!("../../src/queries/read_recoverable_approval_rows.sql");

/// Seeds both requests, then counts the fixed run's outstanding requests at `CUTOFF`.
async fn outstanding_count(counted: SeededRequest, excluded: SeededRequest) -> Result<i64, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_request(counted).await;
    database.insert_request(excluded).await;
    database
        .read_integer(
            OUTSTANDING_COUNT,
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

/// Seeds both requests, then reads the fixed run's recoverable rows at `DEADLINE_MS`.
async fn recoverable_rows(
    selected: SeededRequest,
    excluded: SeededRequest,
) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_request(selected).await;
    database.insert_request(excluded).await;
    database
        .read_first_column(
            RECOVERABLE_ROWS,
            &[
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
                Text(RUN),
                Integer(DEADLINE_MS),
                Text(CUTOFF),
                Integer(10),
            ],
        )
        .await
}

#[tokio::test]
async fn count_waiting_arm_skips_another_organizations_waiting_request() {
    // Arrange
    let excluded = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(2)
    };

    // Act
    let counted = outstanding_count(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the waiting arm counted another organization's waiting request"
    );
}

#[tokio::test]
async fn count_waiting_arm_skips_another_machines_waiting_request() {
    // Arrange
    let excluded = SeededRequest {
        machine: OTHER_MACHINE,
        ..SeededRequest::waiting(2)
    };

    // Act
    let counted = outstanding_count(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the waiting arm counted another machine's waiting request"
    );
}

#[tokio::test]
async fn count_waiting_arm_skips_another_enrollments_waiting_request() {
    // Arrange
    let excluded = SeededRequest {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRequest::waiting(2)
    };

    // Act
    let counted = outstanding_count(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the waiting arm counted another enrollment's waiting request"
    );
}

#[tokio::test]
async fn count_waiting_arm_skips_another_runs_waiting_request() {
    // Arrange
    let excluded = SeededRequest {
        run: OTHER_RUN,
        ..SeededRequest::waiting(2)
    };

    // Act
    let counted = outstanding_count(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the waiting arm counted another run's waiting request"
    );
}

#[tokio::test]
async fn count_waiting_arm_skips_a_received_ending() {
    // Act
    let counted = outstanding_count(SeededRequest::waiting(1), SeededRequest::received(2)).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the waiting arm counted an ending its holder already received"
    );
}

#[tokio::test]
async fn count_owed_arm_skips_another_organizations_owed_ending() {
    // Arrange
    let excluded = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::owed(2)
    };

    // Act
    let counted = outstanding_count(SeededRequest::owed(1), excluded).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the owed arm counted another organization's owed ending"
    );
}

#[tokio::test]
async fn count_owed_arm_skips_another_machines_owed_ending() {
    // Arrange
    let excluded = SeededRequest {
        machine: OTHER_MACHINE,
        ..SeededRequest::owed(2)
    };

    // Act
    let counted = outstanding_count(SeededRequest::owed(1), excluded).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the owed arm counted another machine's owed ending"
    );
}

#[tokio::test]
async fn count_owed_arm_skips_another_enrollments_owed_ending() {
    // Arrange
    let excluded = SeededRequest {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRequest::owed(2)
    };

    // Act
    let counted = outstanding_count(SeededRequest::owed(1), excluded).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the owed arm counted another enrollment's owed ending"
    );
}

#[tokio::test]
async fn count_owed_arm_skips_another_runs_owed_ending() {
    // Arrange
    let excluded = SeededRequest {
        run: OTHER_RUN,
        ..SeededRequest::owed(2)
    };

    // Act
    let counted = outstanding_count(SeededRequest::owed(1), excluded).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the owed arm counted another run's owed ending"
    );
}

#[tokio::test]
async fn count_owed_arm_skips_a_received_ending() {
    // Act
    let counted = outstanding_count(SeededRequest::owed(1), SeededRequest::received(2)).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the owed arm counted an ending its holder already received"
    );
}

#[tokio::test]
async fn count_owed_arm_skips_an_owed_ending_past_its_cutoff() {
    // Arrange
    let excluded = SeededRequest {
        ended_at: Some(ENDED_BEFORE_CUTOFF),
        ..SeededRequest::owed(2)
    };

    // Act
    let counted = outstanding_count(SeededRequest::owed(1), excluded).await;

    // Assert
    assert_eq!(
        counted,
        Ok(1),
        "the owed arm counted an owed ending past its cutoff"
    );
}

#[tokio::test]
async fn recovery_skips_another_organizations_due_request() {
    // Arrange
    let excluded = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = recoverable_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected another organization's due request"
    );
}

#[tokio::test]
async fn recovery_skips_another_machines_due_request() {
    // Arrange
    let excluded = SeededRequest {
        machine: OTHER_MACHINE,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = recoverable_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected another machine's due request"
    );
}

#[tokio::test]
async fn recovery_skips_another_enrollments_due_request() {
    // Arrange
    let excluded = SeededRequest {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = recoverable_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected another enrollment's due request"
    );
}

#[tokio::test]
async fn recovery_skips_another_runs_due_request() {
    // Arrange
    let excluded = SeededRequest {
        run: OTHER_RUN,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = recoverable_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected another run's due request"
    );
}

#[tokio::test]
async fn recovery_skips_a_waiting_request_not_yet_due() {
    // Arrange
    let excluded = SeededRequest {
        deadline_ms: DEADLINE_MS + 1,
        ..SeededRequest::waiting(2)
    };

    // Act
    let selected = recoverable_rows(SeededRequest::waiting(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected a waiting request before its deadline"
    );
}

#[tokio::test]
async fn recovery_skips_a_received_ending() {
    // Act
    let selected = recoverable_rows(SeededRequest::owed(1), SeededRequest::received(2)).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected an ending its holder already received"
    );
}

#[tokio::test]
async fn recovery_skips_an_owed_ending_past_its_cutoff() {
    // Arrange
    let excluded = SeededRequest {
        ended_at: Some(ENDED_BEFORE_CUTOFF),
        ..SeededRequest::owed(2)
    };

    // Act
    let selected = recoverable_rows(SeededRequest::owed(1), excluded).await;

    // Assert
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected an owed ending past its cutoff"
    );
}
