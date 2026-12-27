//! Single-term witnesses and query-plan guards for paged recovery and settlement reads (guard map G29).
//!
//! Each witness seeds one request the query must select and one that differs from it only in
//! what one WHERE term checks, then runs the shipped query file alone. The plan tests assert
//! that every paged settlement query uses its partial index in `approval_row_id` order with
//! no temporary B-tree sort.
use super::guard_witness_sql_seed::{
    Bind::{Integer, Text},
    CUTOFF, DEADLINE_MS, ENDED_BEFORE_CUTOFF, ENROLLMENT, MACHINE, ORGANIZATION, OTHER_ENROLLMENT,
    OTHER_MACHINE, OTHER_ORGANIZATION, OTHER_RUN, RUN, SESSION, SeededApprovalDatabase,
    SeededRequest, row_id,
};

const OUTSTANDING_ROWS: &str = include_str!("../../src/queries/read_outstanding_approval_rows.sql");
const WAITING_SESSION_ROWS: &str =
    include_str!("../../src/queries/read_waiting_approval_session_rows.sql");
const RECOVERABLE_ROWS: &str = include_str!("../../src/queries/read_recoverable_approval_rows.sql");

/// Seeds both requests, then reads the fixed run's recoverable rows at `DEADLINE_MS`.
async fn recoverable_rows(
    selected: SeededRequest,
    excluded: SeededRequest,
    after: &str,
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
                Text(after),
                Integer(32),
            ],
        )
        .await
}

#[tokio::test]
async fn recovery_skips_another_organizations_due_request() {
    let excluded = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(2)
    };
    let selected = recoverable_rows(SeededRequest::waiting(1), excluded, "").await;
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected another organization's due request"
    );
}

#[tokio::test]
async fn recovery_skips_another_machines_due_request() {
    let excluded = SeededRequest {
        machine: OTHER_MACHINE,
        ..SeededRequest::waiting(2)
    };
    let selected = recoverable_rows(SeededRequest::waiting(1), excluded, "").await;
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected another machine's due request"
    );
}

#[tokio::test]
async fn recovery_skips_another_enrollments_due_request() {
    let excluded = SeededRequest {
        enrollment: OTHER_ENROLLMENT,
        ..SeededRequest::waiting(2)
    };
    let selected = recoverable_rows(SeededRequest::waiting(1), excluded, "").await;
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected another enrollment's due request"
    );
}

#[tokio::test]
async fn recovery_skips_another_runs_due_request() {
    let excluded = SeededRequest {
        run: OTHER_RUN,
        ..SeededRequest::waiting(2)
    };
    let selected = recoverable_rows(SeededRequest::waiting(1), excluded, "").await;
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected another run's due request"
    );
}

#[tokio::test]
async fn recovery_skips_a_waiting_request_not_yet_due() {
    let excluded = SeededRequest {
        deadline_ms: DEADLINE_MS + 1,
        ..SeededRequest::waiting(2)
    };
    let selected = recoverable_rows(SeededRequest::waiting(1), excluded, "").await;
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected a waiting request before its deadline"
    );
}

#[tokio::test]
async fn recovery_skips_a_received_ending() {
    let selected = recoverable_rows(SeededRequest::owed(1), SeededRequest::received(2), "").await;
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected an ending its holder already received"
    );
}

#[tokio::test]
async fn recovery_skips_an_owed_ending_past_its_cutoff() {
    let excluded = SeededRequest {
        ended_at: Some(ENDED_BEFORE_CUTOFF),
        ..SeededRequest::owed(2)
    };
    let selected = recoverable_rows(SeededRequest::owed(1), excluded, "").await;
    assert_eq!(
        selected,
        Ok(vec![row_id(1)]),
        "recovery selected an owed ending past its cutoff"
    );
}

#[tokio::test]
async fn recovery_skips_rows_at_or_before_cursor() {
    let after = row_id(1);
    let selected = recoverable_rows(SeededRequest::owed(2), SeededRequest::owed(1), &after).await;
    assert_eq!(
        selected,
        Ok(vec![row_id(2)]),
        "recovery re-read a row at or before the cursor"
    );
}

fn assert_indexed_without_temp_sort(name: &str, plan: &[String], expected_index: &str) {
    assert!(
        plan.iter().any(|line| line.contains(expected_index)),
        "{name} must use index {expected_index}: {plan:?}"
    );
    assert!(
        !plan.iter().any(|line| line.contains("TEMP B-TREE")),
        "{name} must not build a temporary B-tree for ORDER BY: {plan:?}"
    );
    assert!(
        !plan
            .iter()
            .any(|line| line.contains("SCAN requests") || line.contains("SCAN approval_lifecycle")),
        "{name} must not scan approval_lifecycle_requests: {plan:?}"
    );
}

#[tokio::test]
async fn paged_settlement_and_recovery_queries_use_partial_indexes_without_temp_sort() {
    let database = SeededApprovalDatabase::open().await;

    let outstanding_plan = database
        .explain_query_plan(
            OUTSTANDING_ROWS,
            &[
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
                Text(RUN),
                Text(CUTOFF),
                Integer(32),
            ],
        )
        .await
        .expect("explain read_outstanding_approval_rows");
    assert_indexed_without_temp_sort(
        "read_outstanding_approval_rows",
        &outstanding_plan,
        "USING INDEX approval_requests_outstanding",
    );

    let session_plan = database
        .explain_query_plan(
            WAITING_SESSION_ROWS,
            &[
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
                Text(SESSION),
                Integer(32),
            ],
        )
        .await
        .expect("explain read_waiting_approval_session_rows");
    assert_indexed_without_temp_sort(
        "read_waiting_approval_session_rows",
        &session_plan,
        "USING INDEX approval_requests_waiting_session",
    );

    let recoverable_plan = database
        .explain_query_plan(
            RECOVERABLE_ROWS,
            &[
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
                Text(RUN),
                Integer(DEADLINE_MS),
                Text(CUTOFF),
                Text(""),
                Integer(32),
            ],
        )
        .await
        .expect("explain read_recoverable_approval_rows");
    assert_indexed_without_temp_sort(
        "read_recoverable_approval_rows",
        &recoverable_plan,
        "USING INDEX approval_requests_outstanding",
    );
    assert!(
        recoverable_plan
            .iter()
            .any(|line| line.contains("approval_row_id>?")),
        "read_recoverable_approval_rows must seek by approval_row_id cursor: {recoverable_plan:?}"
    );
}
