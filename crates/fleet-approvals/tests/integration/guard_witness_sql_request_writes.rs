//! Single-term witnesses for the request writes (guard map G80, G81, G82, G84).
//!
//! Each write names its row by key, so the counterexample is the named row itself: it is
//! seeded to match the write's plan in every compared column but one, and the write must
//! change no row. An organization term also seeds the caller's own request beside the other
//! organization's, and the write names the other organization's row.
use super::guard_witness_sql_seed::{
    Bind::{self, Integer, Null, Text},
    DEADLINE_MS, DIGEST, ORGANIZATION, OTHER_ORGANIZATION, SeededApprovalDatabase, SeededRequest,
    row_id,
};

const FINISH_WAITING: &str = include_str!("../../src/queries/finish_waiting_approval.sql");
const FORWARD_WAITING: &str = include_str!("../../src/queries/forward_waiting_approval.sql");
const UPDATE_DELIVERY: &str = include_str!("../../src/queries/update_approval_delivery.sql");
const DELETE_ERASED: &str = include_str!("../../src/queries/delete_erased_approval_request.sql");

const PENDING: &str = "pending";
const OWED: &str = "owed";
const ENDING_JSON: &str = r#"{"kind":"timed_out"}"#;
const ERASE_AFTER_MS: i64 = 1_797_000_000_000;
const WRITTEN_AT: &str = "2026-11-22T00:00:00.000Z";

/// One shipped write on `approval_lifecycle_requests` that compares the row it names before changing it.
#[derive(Clone, Copy)]
enum RequestWrite {
    FirstEnding,
    PassOn,
    Delivery,
    Erasure,
}

/// The compared column values a write was planned from.
#[derive(Clone, Copy)]
struct PlannedRow {
    organization: &'static str,
    digest: &'static str,
    waiting_status: &'static str,
    deadline_ms: i64,
    ending_json: &'static str,
    delivery: &'static str,
    erase_after_ms: i64,
}

impl PlannedRow {
    /// The plan every row seeded here matches.
    const SEEDED: Self = Self {
        organization: ORGANIZATION,
        digest: DIGEST,
        waiting_status: PENDING,
        deadline_ms: DEADLINE_MS,
        ending_json: ENDING_JSON,
        delivery: OWED,
        erase_after_ms: ERASE_AFTER_MS,
    };
}

impl RequestWrite {
    fn statement(self) -> &'static str {
        match self {
            Self::FirstEnding => FINISH_WAITING,
            Self::PassOn => FORWARD_WAITING,
            Self::Delivery => UPDATE_DELIVERY,
            Self::Erasure => DELETE_ERASED,
        }
    }

    /// The write's binds in parameter order, naming `target` and planned from `plan`.
    fn binds<'value>(self, target: &'value str, plan: PlannedRow) -> Vec<Bind<'value>> {
        match self {
            Self::FirstEnding => vec![
                Text(WRITTEN_AT),
                Integer(ERASE_AFTER_MS),
                Text(ENDING_JSON),
                Text(ENDING_JSON),
                Null,
                Text(OWED),
                Text(target),
                Text(plan.organization),
                Text(plan.digest),
                Text(plan.waiting_status),
                Integer(plan.deadline_ms),
            ],
            Self::PassOn => vec![
                Text(WRITTEN_AT),
                Text(target),
                Text(plan.organization),
                Text(plan.digest),
                Integer(plan.deadline_ms),
                Text(plan.waiting_status),
            ],
            Self::Delivery => vec![
                Text("received_by_holder"),
                Text(WRITTEN_AT),
                Text(target),
                Text(plan.organization),
                Text(plan.digest),
                Text(plan.ending_json),
                Text(plan.delivery),
            ],
            Self::Erasure => vec![
                Text(plan.organization),
                Text(target),
                Integer(plan.erase_after_ms),
            ],
        }
    }
}

/// A request waiting in the fixed scope, as its first save stores it.
fn waiting(row: u16) -> SeededRequest {
    SeededRequest {
        waiting_status: Some(PENDING),
        ..SeededRequest::waiting(row)
    }
}

/// An ending still owed to its holder, with its ending and erasure cutoff stored.
fn owed(row: u16) -> SeededRequest {
    SeededRequest {
        waiting_status: Some(PENDING),
        ending_json: Some(ENDING_JSON),
        erase_after_ms: Some(ERASE_AFTER_MS),
        ..SeededRequest::owed(row)
    }
}

/// `row` stored under the other organization.
fn in_other_organization(row: SeededRequest) -> SeededRequest {
    SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..row
    }
}

/// Seeds `rows`, runs `write` on row `target` as planned from `plan`, and counts the rows changed.
async fn write_after_seeding(
    rows: Vec<SeededRequest>,
    write: RequestWrite,
    target: u16,
    plan: PlannedRow,
) -> Result<u64, String> {
    let database = SeededApprovalDatabase::open().await;
    for row in rows {
        database.insert_request(row).await;
    }
    let target = row_id(target);
    database
        .execute(write.statement(), &write.binds(&target, plan))
        .await
}

#[tokio::test]
async fn first_ending_skips_another_organizations_waiting_request() {
    // Arrange
    let rows = vec![waiting(1), in_other_organization(waiting(2))];

    // Act
    let changed = write_after_seeding(rows, RequestWrite::FirstEnding, 2, PlannedRow::SEEDED).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a first ending was written to another organization's waiting request"
    );
}

#[tokio::test]
async fn first_ending_skips_a_request_with_other_contents() {
    // Arrange
    let plan = PlannedRow {
        digest: "other digest",
        ..PlannedRow::SEEDED
    };

    // Act
    let changed = write_after_seeding(vec![waiting(1)], RequestWrite::FirstEnding, 1, plan).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a first ending planned from other contents was written"
    );
}

#[tokio::test]
async fn first_ending_skips_a_request_that_already_ended() {
    // Arrange: the ended row still holds the waiting status and deadline it ended from.
    let rows = vec![owed(1)];

    // Act
    let changed = write_after_seeding(rows, RequestWrite::FirstEnding, 1, PlannedRow::SEEDED).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a first ending was written over a request that already ended"
    );
}

#[tokio::test]
async fn first_ending_skips_a_request_due_at_another_deadline() {
    // Arrange
    let plan = PlannedRow {
        deadline_ms: DEADLINE_MS + 1,
        ..PlannedRow::SEEDED
    };

    // Act
    let changed = write_after_seeding(vec![waiting(1)], RequestWrite::FirstEnding, 1, plan).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a first ending planned against another deadline was written"
    );
}

#[tokio::test]
async fn pass_on_skips_another_organizations_waiting_request() {
    // Arrange
    let rows = vec![waiting(1), in_other_organization(waiting(2))];

    // Act
    let changed = write_after_seeding(rows, RequestWrite::PassOn, 2, PlannedRow::SEEDED).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a pass-on was written to another organization's waiting request"
    );
}

#[tokio::test]
async fn pass_on_skips_a_request_with_other_contents() {
    // Arrange
    let plan = PlannedRow {
        digest: "other digest",
        ..PlannedRow::SEEDED
    };

    // Act
    let changed = write_after_seeding(vec![waiting(1)], RequestWrite::PassOn, 1, plan).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a pass-on planned from other contents was written"
    );
}

#[tokio::test]
async fn pass_on_skips_a_request_that_already_ended() {
    // Arrange: the ended row still holds the waiting status and deadline it ended from.
    let rows = vec![owed(1)];

    // Act
    let changed = write_after_seeding(rows, RequestWrite::PassOn, 1, PlannedRow::SEEDED).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a pass-on was written to a request that already ended"
    );
}

#[tokio::test]
async fn pass_on_skips_a_request_due_at_another_deadline() {
    // Arrange
    let plan = PlannedRow {
        deadline_ms: DEADLINE_MS + 1,
        ..PlannedRow::SEEDED
    };

    // Act
    let changed = write_after_seeding(vec![waiting(1)], RequestWrite::PassOn, 1, plan).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a pass-on planned against another deadline was written"
    );
}

#[tokio::test]
async fn delivery_skips_another_organizations_ending() {
    // Arrange
    let rows = vec![owed(1), in_other_organization(owed(2))];

    // Act
    let changed = write_after_seeding(rows, RequestWrite::Delivery, 2, PlannedRow::SEEDED).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a delivery was written to another organization's ending"
    );
}

#[tokio::test]
async fn delivery_skips_an_ending_with_other_contents() {
    // Arrange
    let plan = PlannedRow {
        digest: "other digest",
        ..PlannedRow::SEEDED
    };

    // Act
    let changed = write_after_seeding(vec![owed(1)], RequestWrite::Delivery, 1, plan).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a delivery planned from other contents was written"
    );
}

#[tokio::test]
async fn delivery_skips_a_request_that_has_not_ended() {
    // Arrange: the row holds an owed ending's columns but is stored waiting.
    let rows = vec![SeededRequest {
        state: "waiting",
        ..owed(1)
    }];

    // Act
    let changed = write_after_seeding(rows, RequestWrite::Delivery, 1, PlannedRow::SEEDED).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a delivery was written to a request that has not ended"
    );
}

#[tokio::test]
async fn delivery_skips_an_ending_that_differs() {
    // Arrange
    let plan = PlannedRow {
        ending_json: r#"{"kind":"cancelled"}"#,
        ..PlannedRow::SEEDED
    };

    // Act
    let changed = write_after_seeding(vec![owed(1)], RequestWrite::Delivery, 1, plan).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "a delivery planned from another ending was written"
    );
}

#[tokio::test]
async fn erasure_skips_another_organizations_ended_request() {
    // Arrange
    let rows = vec![owed(1), in_other_organization(owed(2))];

    // Act
    let changed = write_after_seeding(rows, RequestWrite::Erasure, 2, PlannedRow::SEEDED).await;

    // Assert
    assert_eq!(
        changed,
        Ok(0),
        "another organization's ended request was erased"
    );
}

#[tokio::test]
async fn erasure_skips_a_request_that_has_not_ended() {
    // Arrange: the row holds an ending's erasure cutoff but is stored waiting.
    let rows = vec![SeededRequest {
        state: "waiting",
        ..owed(1)
    }];

    // Act
    let changed = write_after_seeding(rows, RequestWrite::Erasure, 1, PlannedRow::SEEDED).await;

    // Assert
    assert_eq!(changed, Ok(0), "a request that has not ended was erased");
}
