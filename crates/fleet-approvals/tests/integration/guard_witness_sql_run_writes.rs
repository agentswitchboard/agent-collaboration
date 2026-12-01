//! Single-term witnesses for the run writes (guard map G83, G85, G89).
//!
//! Each test seeds the fixed scope's run beside `OTHER_RUN`, which differs from what the write
//! expects in only the term under test, and has the write name `OTHER_RUN` from the fixed
//! scope, so that term alone keeps the write from changing it. The marker terms instead name
//! a run that holds an erasure marker; without them SQLite's foreign key refuses the deletion,
//! which the witness reports as well.
use super::guard_witness_sql_seed::{
    Bind::{Integer, Null, Text},
    CLEANUP_MS, ENROLLMENT, MACHINE, ORGANIZATION, OTHER_ENROLLMENT, OTHER_MACHINE,
    OTHER_ORGANIZATION, OTHER_RUN, RUN, SeededApprovalDatabase, SeededRun, request_id, row_id,
};

const RETIRE_RUN: &str = include_str!("../../src/queries/retire_approval_run.sql");
const STAMP_CLEANUP: &str = include_str!("../../src/queries/set_approval_enrollment_cleanup.sql");
const DELETE_OLD_RUNS: &str = include_str!("../../src/queries/delete_approval_enrollment_runs.sql");
const DELETE_LAST_RUN: &str =
    include_str!("../../src/queries/delete_last_approval_enrollment_run.sql");
const INSERT_MARKER: &str = include_str!("../../src/queries/insert_erased_approval.sql");

const WRITTEN_AT: &str = "2026-11-22T00:00:00.000Z";
const OLD_RUN_PAGE: i64 = 10;

/// Seeds `runs`, then gives every erasure marker in `markers` to the run it names.
async fn seeded(runs: Vec<SeededRun>, markers: &[&'static str]) -> SeededApprovalDatabase {
    let database = SeededApprovalDatabase::open().await;
    for run in runs {
        database.insert_run(run).await;
    }
    for (row, run) in (1..).zip(markers.iter().copied()) {
        database.insert_erased_marker(row, run).await;
    }
    database
}

/// Seeds the fixed scope's active run beside `other`, then retires `OTHER_RUN` from the fixed scope.
async fn retire_other_run(other: SeededRun) -> Result<u64, String> {
    let database = seeded(vec![SeededRun::active(RUN, 1), other], &[]).await;
    database
        .execute(
            RETIRE_RUN,
            &[
                Text(WRITTEN_AT),
                Text(OTHER_RUN),
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
            ],
        )
        .await
}

/// Seeds `runs`, then stamps `run`'s enrollment cleanup for the fixed organization.
async fn stamp_cleanup(runs: Vec<SeededRun>, run: &'static str) -> Result<u64, String> {
    let database = seeded(runs, &[]).await;
    database
        .execute(
            STAMP_CLEANUP,
            &[Integer(CLEANUP_MS), Null, Text(run), Text(ORGANIZATION)],
        )
        .await
}

/// Seeds the fixed scope's parked anchor `RUN` beside `old`, with `markers`, then deletes the
/// fixed enrollment's old runs.
async fn delete_old_runs(old: SeededRun, markers: &[&'static str]) -> Result<u64, String> {
    let database = seeded(vec![SeededRun::parked(RUN, 2), old], markers).await;
    database
        .execute(
            DELETE_OLD_RUNS,
            &[
                Text(ORGANIZATION),
                Text(ENROLLMENT),
                Text(RUN),
                Integer(OLD_RUN_PAGE),
            ],
        )
        .await
}

/// Seeds `runs` with `markers`, then deletes `run` as the fixed organization's last run.
async fn delete_last_run(
    runs: Vec<SeededRun>,
    markers: &[&'static str],
    run: &'static str,
) -> Result<u64, String> {
    let database = seeded(runs, markers).await;
    database
        .execute(
            DELETE_LAST_RUN,
            &[Text(run), Text(ORGANIZATION), Integer(CLEANUP_MS)],
        )
        .await
}

#[tokio::test]
async fn retire_skips_another_organizations_run() {
    // Arrange
    let other = SeededRun {
        organization: OTHER_ORGANIZATION,
        ..SeededRun::active(OTHER_RUN, 2)
    };

    // Act
    let changed = retire_other_run(other).await;

    // Assert
    assert_eq!(changed, Ok(0), "another organization's run was retired");
}

#[tokio::test]
async fn retire_skips_another_machines_run() {
    // Arrange
    let other = SeededRun {
        machine: OTHER_MACHINE,
        ..SeededRun::active(OTHER_RUN, 2)
    };

    // Act
    let changed = retire_other_run(other).await;

    // Assert
    assert_eq!(changed, Ok(0), "another machine's run was retired");
}

#[tokio::test]
async fn retire_skips_another_enrollments_run() {
    // Arrange
    let other = SeededRun {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRun::active(OTHER_RUN, 2)
    };

    // Act
    let changed = retire_other_run(other).await;

    // Assert
    assert_eq!(changed, Ok(0), "another enrollment's run was retired");
}

#[tokio::test]
async fn cleanup_stamp_skips_another_organizations_retired_run() {
    // Arrange
    let runs = vec![
        SeededRun::retired(RUN, 1),
        SeededRun {
            organization: OTHER_ORGANIZATION,
            ..SeededRun::retired(OTHER_RUN, 2)
        },
    ];

    // Act
    let changed = stamp_cleanup(runs, OTHER_RUN).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "an enrollment cleanup was stamped on another organization's run"
    );
}

#[tokio::test]
async fn cleanup_stamp_skips_a_run_that_is_not_retired() {
    // Arrange
    let runs = vec![SeededRun::active(RUN, 1)];

    // Act
    let changed = stamp_cleanup(runs, RUN).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "an enrollment cleanup was stamped on a run that is not retired"
    );
}

#[tokio::test]
async fn old_run_deletion_skips_another_organizations_retired_run() {
    // Arrange
    let old = SeededRun {
        organization: OTHER_ORGANIZATION,
        ..SeededRun::retired(OTHER_RUN, 1)
    };

    // Act
    let deleted = delete_old_runs(old, &[]).await;

    // Assert
    assert_eq!(
        deleted,
        Ok(0),
        "the old-run deletion removed another organization's retired run"
    );
}

#[tokio::test]
async fn old_run_deletion_skips_another_enrollments_retired_run() {
    // Arrange
    let old = SeededRun {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRun::retired(OTHER_RUN, 1)
    };

    // Act
    let deleted = delete_old_runs(old, &[]).await;

    // Assert
    assert_eq!(
        deleted,
        Ok(0),
        "the old-run deletion removed another enrollment's retired run"
    );
}

#[tokio::test]
async fn old_run_deletion_skips_a_retired_run_holding_markers() {
    // Arrange
    let old = SeededRun::retired(OTHER_RUN, 1);

    // Act
    let deleted = delete_old_runs(old, &[OTHER_RUN]).await;

    // Assert
    assert_eq!(
        deleted,
        Ok(0),
        "the old-run deletion reached a retired run that still holds erasure markers"
    );
}

#[tokio::test]
async fn last_run_deletion_skips_another_organizations_run() {
    // Arrange
    let runs = vec![
        SeededRun::parked(RUN, 1),
        SeededRun {
            organization: OTHER_ORGANIZATION,
            ..SeededRun::parked(OTHER_RUN, 1)
        },
    ];

    // Act
    let deleted = delete_last_run(runs, &[], OTHER_RUN).await;

    // Assert
    assert_eq!(
        deleted,
        Ok(0),
        "the last-run deletion removed another organization's run"
    );
}

#[tokio::test]
async fn last_run_deletion_skips_a_run_holding_markers() {
    // Arrange
    let runs = vec![SeededRun::parked(RUN, 1)];

    // Act
    let deleted = delete_last_run(runs, &[RUN], RUN).await;

    // Assert
    assert_eq!(
        deleted,
        Ok(0),
        "the last-run deletion reached a run that still holds erasure markers"
    );
}

#[tokio::test]
async fn erasure_marker_skips_another_organizations_active_run() {
    // Arrange
    let database = seeded(
        vec![
            SeededRun::active(RUN, 1),
            SeededRun {
                organization: OTHER_ORGANIZATION,
                ..SeededRun::active(OTHER_RUN, 1)
            },
        ],
        &[],
    )
    .await;
    let row = row_id(1);
    let request = request_id(1);

    // Act
    let inserted = database
        .execute(
            INSERT_MARKER,
            &[
                Text(&row),
                Text(ORGANIZATION),
                Text(&request),
                Text(OTHER_RUN),
                Text("{}"),
                Text(WRITTEN_AT),
            ],
        )
        .await;

    // Assert
    assert_eq!(
        inserted,
        Ok(0),
        "an erasure marker was filed under another organization's run"
    );
}
