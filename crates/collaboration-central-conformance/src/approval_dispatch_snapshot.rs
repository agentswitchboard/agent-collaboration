use central_storage::{ReadOutcome, Statement};

use super::{ApprovalDispatchCase, ApprovalSnapshot, ApprovalWriteTrace, Result, query};

pub async fn approval_snapshot(
    read: impl AsyncFn(Statement) -> Result<ReadOutcome>,
) -> Result<ApprovalSnapshot> {
    let mut snapshot = Vec::new();
    for sql in [
        "SELECT * FROM approval_lifecycle_requests ORDER BY approval_row_id",
        "SELECT * FROM approval_requests ORDER BY approval_row_id",
        "SELECT * FROM approval_request_destinations ORDER BY approval_destination_id",
        "SELECT * FROM approval_router_runs ORDER BY router_run_id",
        "SELECT * FROM approval_applying_time ORDER BY organization_id",
        "SELECT * FROM engine_work_attempts ORDER BY attempt_id",
        "SELECT * FROM engine_due_entries ORDER BY due_entry_id",
        "SELECT * FROM runtime_request_log ORDER BY request_id",
        "SELECT * FROM actor_identities ORDER BY actor_id",
        "SELECT * FROM actor_persons ORDER BY actor_id",
    ] {
        snapshot.push(read(query(sql)).await?.rows);
    }
    Ok(snapshot)
}

pub(super) fn assert_write_order(case: ApprovalDispatchCase, writes: &ApprovalWriteTrace) {
    let mut expected = Vec::new();
    let timeout = [
        "UPDATE approval_lifecycle_requests",
        "DELETE FROM engine_work_attempts",
        "INSERT INTO engine_due_entries",
    ];
    let first_person = [
        "INSERT INTO actor_identities",
        "INSERT INTO actor_persons",
        "INSERT INTO runtime_request_log",
        "DELETE FROM runtime_request_log",
        "UPDATE runtime_request_log",
    ];
    let floor = "INSERT INTO approval_applying_time";
    match case {
        ApprovalDispatchCase::CorruptAttempt => expected.extend([
            floor,
            "INSERT INTO engine_work_attempts",
            "UPDATE engine_due_entries",
        ]),
        ApprovalDispatchCase::DeadlineFloor => {
            expected.push(floor);
            expected.extend(timeout);
        }
        ApprovalDispatchCase::FirstPersonSaved | ApprovalDispatchCase::FirstPersonLate => {
            expected.extend(timeout);
            expected.extend(first_person);
            expected.push(floor);
        }
        ApprovalDispatchCase::FirstPersonInvalid => expected.extend(first_person),
        ApprovalDispatchCase::HolderFloor => {
            expected.extend([floor, "INSERT INTO approval_router_runs"])
        }
        ApprovalDispatchCase::SessionReadFloor => {
            expected.extend(["UPDATE approval_request_destinations", floor])
        }
        ApprovalDispatchCase::NoticeRecoveryFloor => {
            expected.extend(timeout);
            expected.push(floor);
        }
    }
    assert_eq!(writes.len(), expected.len(), "{case:?} successful trace");
    for ((ordinal, label), (index, expected)) in writes.iter().zip(expected.into_iter().enumerate())
    {
        assert_eq!(*ordinal, index + 1);
        assert!(
            label.starts_with(expected),
            "statement {ordinal}: expected {expected}, got {label}"
        );
    }
}
