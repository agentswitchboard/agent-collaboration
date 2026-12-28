//! Rows seeded straight into a migrated central database for the SQL read and write witnesses.
//!
//! A witness runs one shipped approval query file on its own against rows written here, so a
//! single WHERE term alone decides whether a seeded row is read or changed. Every seeded row
//! sits in one fixed scope unless its witness changes the one column that term checks.
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};

use super::native_approval_store::NativeApprovalStoreFixture;

pub(super) const ORGANIZATION: &str = "019b5000-0000-7000-8000-00000000a001";
pub(super) const OTHER_ORGANIZATION: &str = "019b5000-0000-7000-8000-00000000a002";
pub(super) const MACHINE: &str = "019b5000-0000-7000-8000-00000000b001";
pub(super) const OTHER_MACHINE: &str = "019b5000-0000-7000-8000-00000000b002";
pub(super) const ENROLLMENT: &str = "019b5000-0000-7000-8000-00000000c001";
pub(super) const OTHER_ENROLLMENT: &str = "019b5000-0000-7000-8000-00000000c002";
pub(super) const RUN: &str = "019b5000-0000-7000-8000-00000000d001";
pub(super) const OTHER_RUN: &str = "019b5000-0000-7000-8000-00000000d002";
pub(super) const SESSION: &str = "019b5000-0000-7000-8000-00000000e001";
pub(super) const OTHER_SESSION: &str = "019b5000-0000-7000-8000-00000000e002";

/// The ending cutoff the witnesses bind: an ending at or before it is past its cutoff.
pub(super) const CUTOFF: &str = "2026-11-20T00:00:00.000Z";
pub(super) const ENDED_BEFORE_CUTOFF: &str = "2026-11-19T00:00:00.000Z";
pub(super) const ENDED_AFTER_CUTOFF: &str = "2026-11-21T00:00:00.000Z";
/// Every seeded waiting request falls due at this millisecond.
pub(super) const DEADLINE_MS: i64 = 1_795_000_000_000;
/// The occurrence a seeded enrollment cleanup is stamped with.
pub(super) const CLEANUP_MS: i64 = 1_796_000_000_000;
/// The contents digest every seeded request stores.
pub(super) const DIGEST: &str = "digest";
const SEEDED_AT: &str = "2026-11-18T00:00:00.000Z";

/// The approval row id seeded under `number`.
pub(super) fn row_id(number: u16) -> String {
    format!("019b5000-0000-7000-8000-0000000a{number:04x}")
}

/// The public request id seeded under `number`.
pub(super) fn request_id(number: u16) -> String {
    format!("019b5000-0000-7000-8000-0000000b{number:04x}")
}

/// The destination id seeded under `number`.
pub(super) fn destination_id(number: u16) -> String {
    let saved = u128::try_from(DEADLINE_MS - super::fixtures::HOUR).unwrap();
    uuid::Uuid::from_u128((saved << 80) | 0x7000_8000_0000_000c_0000 | u128::from(number))
        .to_string()
}

fn due_entry_id(number: u16) -> String {
    format!("019b5000-0000-7000-8000-0000000d{number:04x}")
}

/// One value bound to a numbered parameter, in parameter order.
#[derive(Clone, Copy)]
pub(super) enum Bind<'value> {
    Text(&'value str),
    Integer(i64),
    Null,
}

/// One `approval_lifecycle_requests` row.
pub(super) struct SeededRequest {
    pub row: u16,
    pub request: u16,
    pub organization: &'static str,
    pub machine: &'static str,
    pub enrollment: &'static str,
    pub run: &'static str,
    pub state: &'static str,
    pub delivery: Option<&'static str>,
    pub deadline_ms: i64,
    pub ended_at: Option<&'static str>,
    pub holder_session: &'static str,
    /// Left unset by the read witnesses; the write witnesses compare it.
    pub waiting_status: Option<&'static str>,
    /// Left unset by the read witnesses; the write witnesses compare it.
    pub ending_json: Option<&'static str>,
    /// Left unset by the read witnesses; the write witnesses compare it.
    pub erase_after_ms: Option<i64>,
}

impl SeededRequest {
    /// A request waiting in the fixed scope, held by `SESSION` and due at `DEADLINE_MS`.
    pub fn waiting(row: u16) -> Self {
        Self {
            row,
            request: row,
            organization: ORGANIZATION,
            machine: MACHINE,
            enrollment: ENROLLMENT,
            run: RUN,
            state: "waiting",
            delivery: None,
            deadline_ms: DEADLINE_MS,
            ended_at: None,
            holder_session: SESSION,
            waiting_status: None,
            ending_json: None,
            erase_after_ms: None,
        }
    }

    /// An ending still owed to its holder, ended after the cutoff.
    pub fn owed(row: u16) -> Self {
        Self {
            state: "ended",
            delivery: Some("owed"),
            ended_at: Some(ENDED_AFTER_CUTOFF),
            ..Self::waiting(row)
        }
    }

    /// An ending its holder already received, ended after the cutoff.
    pub fn received(row: u16) -> Self {
        Self {
            delivery: Some("received_by_holder"),
            ..Self::owed(row)
        }
    }

    /// An ending at or before the cutoff whose holder already received it.
    pub fn expired(row: u16) -> Self {
        Self {
            ended_at: Some(ENDED_BEFORE_CUTOFF),
            ..Self::received(row)
        }
    }
}

/// One `approval_request_destinations` row.
pub(super) struct SeededDestination {
    pub id: u16,
    pub row: u16,
    pub request: u16,
    pub organization: &'static str,
    pub kind: &'static str,
    pub machine: Option<&'static str>,
    pub enrollment: Option<&'static str>,
    pub session: Option<&'static str>,
    pub first_read_at: Option<&'static str>,
}

impl SeededDestination {
    /// Row `row`'s parent-session destination naming `SESSION` in the fixed scope.
    pub fn parent(id: u16, row: u16) -> Self {
        Self {
            id,
            row,
            request: row,
            organization: ORGANIZATION,
            kind: "parent_session",
            machine: Some(MACHINE),
            enrollment: Some(ENROLLMENT),
            session: Some(SESSION),
            first_read_at: None,
        }
    }

    /// Row `row`'s People destination in the fixed organization.
    pub fn people(id: u16, row: u16) -> Self {
        Self {
            kind: "people",
            machine: None,
            enrollment: None,
            session: None,
            ..Self::parent(id, row)
        }
    }
}

/// One `approval_router_runs` row.
pub(super) struct SeededRun {
    pub run: &'static str,
    pub organization: &'static str,
    pub machine: &'static str,
    pub enrollment: &'static str,
    pub order: i64,
    pub retired_at: Option<&'static str>,
    pub cleanup_ms: Option<i64>,
    pub cleanup_due_ms: Option<i64>,
}

impl SeededRun {
    /// An active run in the fixed scope at `order`.
    pub fn active(run: &'static str, order: i64) -> Self {
        Self {
            run,
            organization: ORGANIZATION,
            machine: MACHINE,
            enrollment: ENROLLMENT,
            order,
            retired_at: None,
            cleanup_ms: None,
            cleanup_due_ms: None,
        }
    }

    /// A retired run in the fixed scope whose enrollment cleanup is not stamped.
    pub fn retired(run: &'static str, order: i64) -> Self {
        Self {
            retired_at: Some(SEEDED_AT),
            ..Self::active(run, order)
        }
    }

    /// A retired run whose ended enrollment's cleanup is stamped and not yet scheduled.
    pub fn parked(run: &'static str, order: i64) -> Self {
        Self {
            cleanup_ms: Some(CLEANUP_MS),
            ..Self::retired(run, order)
        }
    }
}

/// One `engine_due_entries` row.
pub(super) struct SeededDueEntry {
    pub id: u16,
    pub work_kind: &'static str,
    pub role: &'static str,
    pub subject: String,
    pub occurrence_ms: i64,
}

/// A freshly migrated central database the witnesses seed and read directly.
pub(super) struct SeededApprovalDatabase {
    pool: SqlitePool,
    _fixture: NativeApprovalStoreFixture,
}

/// `sql` with `binds` bound to its numbered parameters in order.
fn bound(
    sql: &'static str,
    binds: &[Bind<'_>],
) -> sqlx::query::Query<'static, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    binds
        .iter()
        .fold(sqlx::query(sql), |query, bind| match *bind {
            Bind::Text(text) => query.bind(text.to_owned()),
            Bind::Integer(number) => query.bind(number),
            Bind::Null => query.bind(None::<String>),
        })
}

impl SeededApprovalDatabase {
    pub async fn open() -> Self {
        let fixture = NativeApprovalStoreFixture::open_fresh().await;
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(fixture.database_path())
                    .foreign_keys(true),
            )
            .await
            .unwrap();
        Self {
            pool,
            _fixture: fixture,
        }
    }

    pub async fn insert_request(&self, request: SeededRequest) {
        sqlx::query(
            "INSERT INTO approval_lifecycle_requests (approval_row_id, organization_id, machine_id,
                 enrollment_id, router_run_id, request_id, contents_digest, record_state,
                 holder_session_id, deadline_ms, ended_at, delivery_state, waiting_status,
                 ending_json, erase_after_ms, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?16)",
        )
        .bind(row_id(request.row))
        .bind(request.organization)
        .bind(request.machine)
        .bind(request.enrollment)
        .bind(request.run)
        .bind(request_id(request.request))
        .bind(DIGEST)
        .bind(request.state)
        .bind(request.holder_session)
        .bind(request.deadline_ms)
        .bind(request.ended_at)
        .bind(request.delivery)
        .bind(request.waiting_status)
        .bind(request.ending_json)
        .bind(request.erase_after_ms)
        .bind(SEEDED_AT)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    pub async fn insert_destination(&self, destination: SeededDestination) {
        sqlx::query(
            "INSERT INTO approval_request_destinations (approval_destination_id, approval_row_id,
                 organization_id, destination_kind, session_machine_id, session_enrollment_id,
                 session_id, request_id, position, first_read_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
        )
        .bind(destination_id(destination.id))
        .bind(row_id(destination.row))
        .bind(destination.organization)
        .bind(destination.kind)
        .bind(destination.machine)
        .bind(destination.enrollment)
        .bind(destination.session)
        .bind(request_id(destination.request))
        .bind(i64::from(destination.id))
        .bind(destination.first_read_at)
        .bind(SEEDED_AT)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    pub async fn insert_run(&self, run: SeededRun) {
        sqlx::query(
            "INSERT INTO approval_router_runs (router_run_id, organization_id, machine_id,
                 enrollment_id, registration_order, registered_at, retired_at,
                 enrollment_cleanup_ms, enrollment_cleanup_due_ms, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?6, ?6)",
        )
        .bind(run.run)
        .bind(run.organization)
        .bind(run.machine)
        .bind(run.enrollment)
        .bind(run.order)
        .bind(SEEDED_AT)
        .bind(run.retired_at)
        .bind(run.cleanup_ms)
        .bind(run.cleanup_due_ms)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// An erasure marker for row `row`, filed under `run`.
    pub async fn insert_erased_marker(&self, row: u16, run: &'static str) {
        sqlx::query(
            "INSERT INTO approval_erased_requests (approval_row_id, organization_id, request_id,
                 router_run_id, ending_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, '{}', ?5, ?5)",
        )
        .bind(row_id(row))
        .bind(ORGANIZATION)
        .bind(request_id(row))
        .bind(run)
        .bind(SEEDED_AT)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    pub async fn insert_due_entry(&self, entry: SeededDueEntry) {
        sqlx::query(
            "INSERT INTO engine_due_entries (due_entry_id, work_kind, entry_role, subject_key,
                 occurrence_ms, base_due_ms, effective_due_ms, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?5, ?6, ?6)",
        )
        .bind(due_entry_id(entry.id))
        .bind(entry.work_kind)
        .bind(entry.role)
        .bind(entry.subject)
        .bind(entry.occurrence_ms)
        .bind(SEEDED_AT)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// The first column of every row `sql` reads, or the error SQLite reports for it, so a
    /// statement SQLite refuses to plan reaches the witness's assertion too.
    pub async fn read_first_column(
        &self,
        sql: &'static str,
        binds: &[Bind<'_>],
    ) -> Result<Vec<String>, String> {
        bound(sql, binds)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| error.to_string())?
            .iter()
            .map(|row| {
                row.try_get::<String, _>(0)
                    .map_err(|error| error.to_string())
            })
            .collect()
    }

    /// How many rows `sql` changed, or the error SQLite reports for it.
    pub async fn execute(&self, sql: &'static str, binds: &[Bind<'_>]) -> Result<u64, String> {
        bound(sql, binds)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected())
            .map_err(|error| error.to_string())
    }

    /// The `EXPLAIN QUERY PLAN` detail lines for `sql` with `binds`.
    pub async fn explain_query_plan(
        &self,
        sql: &'static str,
        binds: &[Bind<'_>],
    ) -> Result<Vec<String>, String> {
        let explained = format!("EXPLAIN QUERY PLAN {sql}");
        let query = binds.iter().fold(
            sqlx::query(sqlx::AssertSqlSafe(explained)),
            |query, bind| match *bind {
                Bind::Text(text) => query.bind(text.to_owned()),
                Bind::Integer(number) => query.bind(number),
                Bind::Null => query.bind(None::<String>),
            },
        );
        query
            .fetch_all(&self.pool)
            .await
            .map_err(|error| error.to_string())?
            .iter()
            .map(|row| {
                row.try_get::<String, _>(3)
                    .map_err(|error| error.to_string())
            })
            .collect()
    }
}
