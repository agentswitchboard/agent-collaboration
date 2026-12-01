//! Single-term witnesses for the run reads (guard map G60, G93).
//!
//! The last-run read seeds the fixed scope's run at order 1 beside a later run that differs
//! only in what one term checks. The parked and blocking-marker reads stop at one row, so
//! they seed only the run one term must exclude and expect nothing back.
use super::guard_witness_sql_seed::{
    Bind::{self, Text},
    ENROLLMENT, MACHINE, ORGANIZATION, OTHER_ENROLLMENT, OTHER_MACHINE, OTHER_ORGANIZATION,
    OTHER_RUN, RUN, SeededApprovalDatabase, SeededRun,
};

const LAST_RUN: &str = include_str!("../../src/queries/read_last_approval_run.sql");
const PARKED_CLEANUP: &str = include_str!("../../src/queries/read_parked_enrollment_cleanup.sql");
const BLOCKING_MARKER: &str = include_str!("../../src/queries/read_blocking_enrollment_marker.sql");

/// The fixed scope's binds in the parked and blocking-marker reads' order.
const ENROLLMENT_SCOPE: [Bind<'static>; 3] = [Text(ORGANIZATION), Text(ENROLLMENT), Text(MACHINE)];

/// Seeds `first` and then `later`, and reads the fixed scope's last run.
async fn last_run_beside(first: SeededRun, later: SeededRun) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_run(first).await;
    database.insert_run(later).await;
    database
        .read_first_column(
            LAST_RUN,
            &[Text(ORGANIZATION), Text(MACHINE), Text(ENROLLMENT)],
        )
        .await
}

/// Seeds `run`, then reads the fixed scope's parked enrollment cleanup.
async fn parked_cleanup(run: SeededRun) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_run(run).await;
    database
        .read_first_column(PARKED_CLEANUP, &ENROLLMENT_SCOPE)
        .await
}

/// Seeds `run` holding row 1's erasure marker, then reads the fixed scope's blocking marker.
async fn blocking_marker(run: SeededRun) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_run(run).await;
    database.insert_erased_marker(1, RUN).await;
    database
        .read_first_column(BLOCKING_MARKER, &ENROLLMENT_SCOPE)
        .await
}

#[tokio::test]
async fn last_run_skips_another_organizations_later_run() {
    // Arrange
    let later = SeededRun {
        organization: OTHER_ORGANIZATION,
        ..SeededRun::active(OTHER_RUN, 2)
    };

    // Act
    let last = last_run_beside(SeededRun::active(RUN, 1), later).await;

    // Assert
    assert_eq!(
        last,
        Ok(vec![RUN.to_owned()]),
        "the last-run read took another organization's later run"
    );
}

#[tokio::test]
async fn last_run_skips_another_machines_later_run() {
    // Arrange
    let later = SeededRun {
        machine: OTHER_MACHINE,
        ..SeededRun::active(OTHER_RUN, 2)
    };

    // Act
    let last = last_run_beside(SeededRun::active(RUN, 1), later).await;

    // Assert
    assert_eq!(
        last,
        Ok(vec![RUN.to_owned()]),
        "the last-run read took another machine's later run"
    );
}

#[tokio::test]
async fn last_run_skips_another_enrollments_later_run() {
    // Arrange
    let later = SeededRun {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRun::active(OTHER_RUN, 2)
    };

    // Act
    let last = last_run_beside(SeededRun::active(RUN, 1), later).await;

    // Assert
    assert_eq!(
        last,
        Ok(vec![RUN.to_owned()]),
        "the last-run read took another enrollment's later run"
    );
}

#[tokio::test]
async fn last_run_reads_only_the_highest_registration_order() {
    // Arrange: the earlier run was retired when the later one registered.
    let first = SeededRun {
        retired_at: SeededRun::parked(RUN, 1).retired_at,
        ..SeededRun::active(RUN, 1)
    };

    // Act
    let last = last_run_beside(first, SeededRun::active(OTHER_RUN, 2)).await;

    // Assert
    assert_eq!(
        last,
        Ok(vec![OTHER_RUN.to_owned()]),
        "the last-run read returned a run other than the one with the highest registration order"
    );
}

#[tokio::test]
async fn parked_cleanup_skips_another_organizations_run() {
    // Arrange
    let run = SeededRun {
        organization: OTHER_ORGANIZATION,
        ..SeededRun::parked(RUN, 1)
    };

    // Act
    let parked = parked_cleanup(run).await;

    // Assert
    assert_eq!(
        parked,
        Ok(vec![]),
        "the parked cleanup read took another organization's parked run"
    );
}

#[tokio::test]
async fn parked_cleanup_skips_another_enrollments_run() {
    // Arrange
    let run = SeededRun {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRun::parked(RUN, 1)
    };

    // Act
    let parked = parked_cleanup(run).await;

    // Assert
    assert_eq!(
        parked,
        Ok(vec![]),
        "the parked cleanup read took another enrollment's parked run"
    );
}

#[tokio::test]
async fn parked_cleanup_skips_another_machines_run() {
    // Arrange
    let run = SeededRun {
        machine: OTHER_MACHINE,
        ..SeededRun::parked(RUN, 1)
    };

    // Act
    let parked = parked_cleanup(run).await;

    // Assert
    assert_eq!(
        parked,
        Ok(vec![]),
        "the parked cleanup read took another machine's parked run"
    );
}

#[tokio::test]
async fn parked_cleanup_skips_a_run_without_a_stamped_cleanup() {
    // Arrange
    let run = SeededRun {
        cleanup_ms: None,
        ..SeededRun::parked(RUN, 1)
    };

    // Act
    let parked = parked_cleanup(run).await;

    // Assert
    assert_eq!(
        parked,
        Ok(vec![]),
        "the parked cleanup read took a run whose enrollment cleanup was never stamped"
    );
}

#[tokio::test]
async fn parked_cleanup_skips_a_cleanup_already_scheduled() {
    // Arrange
    let run = SeededRun {
        cleanup_due_ms: SeededRun::parked(RUN, 1).cleanup_ms,
        ..SeededRun::parked(RUN, 1)
    };

    // Act
    let parked = parked_cleanup(run).await;

    // Assert
    assert_eq!(
        parked,
        Ok(vec![]),
        "the parked cleanup read took a cleanup already scheduled"
    );
}

#[tokio::test]
async fn blocking_marker_skips_another_organizations_run() {
    // Arrange
    let run = SeededRun {
        organization: OTHER_ORGANIZATION,
        ..SeededRun::parked(RUN, 1)
    };

    // Act
    let blocking = blocking_marker(run).await;

    // Assert
    assert_eq!(
        blocking,
        Ok(vec![]),
        "the blocking-marker read took a marker on another organization's run"
    );
}

#[tokio::test]
async fn blocking_marker_skips_another_enrollments_run() {
    // Arrange
    let run = SeededRun {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRun::parked(RUN, 1)
    };

    // Act
    let blocking = blocking_marker(run).await;

    // Assert
    assert_eq!(
        blocking,
        Ok(vec![]),
        "the blocking-marker read took a marker on another enrollment's run"
    );
}

#[tokio::test]
async fn blocking_marker_skips_another_machines_run() {
    // Arrange
    let run = SeededRun {
        machine: OTHER_MACHINE,
        ..SeededRun::parked(RUN, 1)
    };

    // Act
    let blocking = blocking_marker(run).await;

    // Assert
    assert_eq!(
        blocking,
        Ok(vec![]),
        "the blocking-marker read took a marker on another machine's run"
    );
}
