//! The shared person-link edge oracles on the native host: floor, stamp and
//! deadline refusals at upgrade, workspace-list refusals, and a held create
//! that keeps its organization turn.
use super::support::{A, Fixture, PublicLink, Result, signed, text};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::signin_fixtures::person_link::{
    AdmissionRefusalCase, HeldCentralTurn, PersonLinkDeadline, PersonLinkEdgeHost,
    WorkspaceListRefusalCase, check_client_route_allowlist,
    check_held_create_serializes_floor_revision, check_link_request_gate,
    check_person_link_admission_refusal, check_person_link_deadline_edge, check_person_link_replay,
    check_workspace_list_refusal,
};
use fleet_runtime::{HeldPause, PausePoint};
use serde_json::Value;
use std::time::Duration;

struct NativeEdgeHost {
    inner: Fixture,
    public: PublicLink,
    public_client: reqwest::Client,
}

impl NativeEdgeHost {
    async fn start() -> Result<Self> {
        let inner = Fixture::new().await?;
        let public = PublicLink::start(&inner.host).await?;
        Ok(Self {
            inner,
            public,
            public_client: reqwest::Client::builder().no_proxy().build()?,
        })
    }

    async fn close(self) -> Result {
        self.public.close().await?;
        self.inner.close().await
    }
}

struct NativeHold(HeldPause);

impl HeldCentralTurn for NativeHold {
    async fn until_held(&mut self) -> Result {
        self.0.until_held().await;
        Ok(())
    }

    async fn release(self) -> Result {
        self.0.release();
        Ok(())
    }
}

impl PersonLinkEdgeHost for NativeEdgeHost {
    type Hold = NativeHold;

    fn organization(&self) -> &str {
        A
    }

    fn person_url(&self, organization: &str) -> String {
        self.public.person_url(organization)
    }

    fn public_client(&self) -> &reqwest::Client {
        &self.public_client
    }

    async fn stamp_organization(&self) -> Result {
        let reply = self
            .inner
            .provision(A, &signed::stamp(A, signed::NOW_SECONDS)?)
            .await?;
        if reply.status != 200 {
            return Err(format!("fixture stamp refused: HTTP {}", reply.status).into());
        }
        Ok(())
    }

    async fn post(&self, path: &str, body: &Value) -> Result<(u16, Vec<u8>)> {
        let reply = self.inner.post(path, body).await?;
        Ok((reply.status, reply.body))
    }

    async fn rows(&self, sql: &'static str) -> Result<Vec<Value>> {
        self.inner
            .rows(A, sql, vec![])
            .await?
            .into_iter()
            .map(|row| {
                let [SqlValue::Text(value)] = row.as_slice() else {
                    return Err(format!("expected one JSON array per owning row: {row:?}").into());
                };
                Ok(serde_json::from_str(value)?)
            })
            .collect()
    }

    async fn execute(&self, sql: &'static str, args: &[&str]) -> Result {
        let outcome = self
            .inner
            .runtime(A)
            .await?
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql,
                        args: args.iter().map(text).collect(),
                    },
                    expect: RowExpectation::Exactly(1),
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await?;
        if !matches!(outcome, BatchOutcome::Applied { .. }) {
            return Err(format!("fixture statement did not change one row: {outcome:?}").into());
        }
        Ok(())
    }

    async fn advance(&self, elapsed: Duration) -> Result {
        self.inner.clock.advance(elapsed).await?;
        Ok(())
    }

    async fn hold_after_sign_in_sample(&self) -> Result<NativeHold> {
        Ok(NativeHold(
            self.inner
                .runtime(A)
                .await?
                .runtime()
                .pause_points()
                .hold_central(PausePoint::AfterSignInSample),
        ))
    }

    async fn until_central_waiting(&self, count: usize) -> Result {
        self.inner
            .runtime(A)
            .await?
            .runtime()
            .until_central_waiting(count)
            .await;
        Ok(())
    }
}

async fn with_host(
    check: impl AsyncFnOnce(&NativeEdgeHost) -> collaboration_central_conformance::ConformanceResult<()>,
) -> Result {
    let host = NativeEdgeHost::start().await?;
    let result = check(&host).await;
    host.close().await?;
    result
}

macro_rules! refusal_case {
    ($name:ident, $case:ident) => {
        #[tokio::test]
        async fn $name() -> Result {
            with_host(async |host| {
                check_person_link_admission_refusal(host, AdmissionRefusalCase::$case).await
            })
            .await
        }
    };
}

refusal_case!(native_person_upgrade_refuses_wrong_subject, WrongSubject);
refusal_case!(
    native_person_upgrade_refuses_policy_digest_mismatch,
    PolicyDigestMismatch
);
refusal_case!(
    native_person_upgrade_refuses_stopped_organization,
    StoppedOrganization
);
refusal_case!(
    native_person_upgrade_refuses_deleted_organization,
    DeletedOrganization
);
refusal_case!(
    native_person_upgrade_refuses_unstamped_organization,
    UnstampedOrganization
);
refusal_case!(
    native_person_upgrade_is_unavailable_for_a_stamped_organization_without_its_floor,
    StampedWithoutOrganizationFloor
);

macro_rules! deadline_case {
    ($name:ident, $deadline:ident) => {
        #[tokio::test]
        async fn $name() -> Result {
            with_host(async |host| {
                check_person_link_deadline_edge(host, PersonLinkDeadline::$deadline).await
            })
            .await
        }
    };
}

deadline_case!(native_person_token_expiry_exact_millisecond, Token);
deadline_case!(native_person_session_deadline_exact_millisecond, Session);
deadline_case!(native_person_snapshot_deadline_exact_millisecond, Snapshot);

#[tokio::test]
async fn native_person_list_refuses_without_view_permission() -> Result {
    with_host(async |host| {
        check_workspace_list_refusal(host, WorkspaceListRefusalCase::WithoutViewPermission).await
    })
    .await
}

#[tokio::test]
async fn native_person_list_refuses_corrupt_directory_row() -> Result {
    with_host(async |host| {
        check_workspace_list_refusal(host, WorkspaceListRefusalCase::CorruptDirectoryRow).await
    })
    .await
}

#[tokio::test]
async fn native_person_held_create_keeps_the_organization_turn() -> Result {
    with_host(async |host| check_held_create_serializes_floor_revision(host).await).await
}

/// Every refused request on `/ws/web`, `/ws/cli` and `/link` leaves the
/// owning store unchanged; Tokio has no front door, so its owning rows are the
/// side effect a refusal must not have.
#[tokio::test]
async fn native_link_routes_refuse_malformed_and_foreign_requests_before_admission() -> Result {
    with_host(async |host| {
        check_link_request_gate(host, async || {
            Ok(Value::Array(host.rows(OWNING_ROW_COUNTS_FOR_GATE).await?))
        })
        .await
    })
    .await
}

#[tokio::test]
async fn native_person_bearer_opens_one_socket_and_its_record_is_pruned() -> Result {
    with_host(async |host| check_person_link_replay(host).await).await
}

#[tokio::test]
async fn native_web_and_cli_routes_answer_approval_and_organization_calls() -> Result {
    with_host(async |host| check_client_route_allowlist(host).await).await
}

/// The rows a refused request must not add: workspaces, change records,
/// proofs, floors and recorded bearers.
const OWNING_ROW_COUNTS_FOR_GATE: &str = "SELECT json_array(\
    (SELECT COUNT(*) FROM directory_workspaces),\
    (SELECT COUNT(*) FROM signin_change_records),\
    (SELECT COUNT(*) FROM admin_used_requests),\
    (SELECT COUNT(*) FROM signin_authorization_floors),\
    (SELECT COUNT(*) FROM signin_person_authorization_floors),\
    (SELECT COUNT(*) FROM login_used_client_link_jtis))";
