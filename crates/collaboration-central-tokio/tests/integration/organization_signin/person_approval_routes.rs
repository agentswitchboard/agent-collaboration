use central_storage::SqlValue;
use collaboration_central_conformance::{
    person_approval_cases,
    signin_fixtures::{
        approval_routes::{AdmissionCase, Case, PersonApprovalHarness, ReplayCase, check},
        approval_socket::PersonApprovalEndpoint,
    },
};
use collaboration_central_tokio::WorkspaceLink;
use fleet_runtime::PausePoint;
use serde_json::Value;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use super::support::{A, Fixture, REVISIONS, Result, post};

struct ApprovalFixture<'fixture> {
    fixture: &'fixture Fixture,
    public: (&'fixture reqwest::Client, &'fixture str),
}

impl PersonApprovalHarness for ApprovalFixture<'_> {
    fn person_socket(&self) -> PersonApprovalEndpoint<'_> {
        let (client, origin) = self.public;
        PersonApprovalEndpoint {
            client,
            origin,
            now_seconds: self.fixture.clock_time(),
        }
    }

    async fn drive_approval_alarm(&self) -> Result {
        self.fixture
            .runtime(A)
            .await?
            .after_event()
            .await
            .map_err(|error| format!("approval alarm failed: {error:?}"))?;
        Ok(())
    }

    async fn post_revision(&self, body: &Value) -> Result<(u16, Vec<u8>)> {
        let reply = post(
            &self.fixture.client(),
            REVISIONS,
            serde_json::to_string(body)?,
            Vec::new(),
        )
        .await?;
        Ok((reply.status, reply.body))
    }

    async fn advance_at_approval_sample<Reply>(
        &self,
        send: impl std::future::Future<Output = Result<Reply>>,
        advance_ms: u64,
    ) -> Result<Reply> {
        let runtime = self.fixture.runtime(A).await?;
        let mut held = runtime
            .runtime()
            .pause_points()
            .hold_central(PausePoint::BeforeSignInSample);
        tokio::pin!(send);
        tokio::select! {
            early = &mut send => {
                early?;
                return Err("approval request completed before the applying sample hold".into());
            },
            () = held.until_held() => {}
        }
        self.fixture
            .clock
            .advance(Duration::from_millis(advance_ms))
            .await?;
        held.release();
        send.await
    }

    async fn write(&self, statement: &'static str, args: Vec<SqlValue>) -> Result {
        self.fixture.apply(A, statement, args).await
    }

    async fn lose_reply_after_apply(&self, operation: &str) -> Result {
        self.fixture
            .runtime(A)
            .await?
            .runtime()
            .lose_reply_after_apply(operation.parse()?);
        Ok(())
    }

    async fn read_with_args(
        &self,
        statement: &'static str,
        args: Vec<SqlValue>,
    ) -> Result<Vec<Vec<SqlValue>>> {
        self.fixture.rows(A, statement, args).await
    }
}

async fn run_socket(case: Case) -> Result {
    let fixture = Fixture::new().await?;
    fixture.ready().await?;
    let link = WorkspaceLink::new(fixture.host.clone());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let client = reqwest::Client::builder().no_proxy().build()?;
    let cancel = CancellationToken::new();
    let shutdown = cancel.clone();
    let router = link.router();
    let serving = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await
    });
    let observed = check(
        &ApprovalFixture {
            fixture: &fixture,
            public: (&client, &origin),
        },
        case,
    )
    .await;
    link.begin_shutdown();
    cancel.cancel();
    serving.await??;
    link.shutdown().await;
    fixture.close().await?;
    observed
}

macro_rules! socket_approval_case {
    ($name:ident, $case:expr) => {
        #[tokio::test]
        async fn $name() -> Result {
            run_socket($case).await
        }
    };
}

person_approval_cases!(socket_approval_case);

#[tokio::test]
async fn approval_lease_web_requires_an_approver_membership_even_with_decide_permission() -> Result
{
    use super::support::{PublicLink, WORKSPACE, signed, text};
    use serde_json::json;
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

    let fixture = Fixture::new().await?;
    fixture.ready().await?;
    fixture.apply(A, "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at)
        VALUES (?, 'Lease authorization', 'active', '2030-01-01T00:00:00.000Z', '2030-01-01T00:00:00.000Z')",
        vec![text(WORKSPACE)]).await?;
    let public = PublicLink::start(&fixture.host).await?;
    let now = fixture.clock_time();
    let client = reqwest::Client::builder().no_proxy().build()?;
    let endpoint = PersonApprovalEndpoint {
        client: &client,
        origin: &public.origin,
        now_seconds: now,
    };
    let owner = signed::Person::witnessing_owner(A, now)?;
    let mut issuer = endpoint.connect(&owner).await?;
    issuer.join_as_owner(A, WORKSPACE).await?;
    let mut caller = signed::Person::member(A, now)?;
    caller.permissions.push("approval:decide".to_owned());
    let mut socket = endpoint.connect(&caller).await?;
    // Observe commits from the host through a separate, fixed SQLite connection.
    let mut observer = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(
                fixture
                    .root
                    .path()
                    .join("central")
                    .join(format!("{A}.sqlite")),
            )
            .read_only(true),
    )
    .await?;
    let version = async |db: &mut SqliteConnection| {
        sqlx::query_scalar::<_, i64>("PRAGMA data_version")
            .fetch_one(db)
            .await
    };
    let grant = |operation: String| {
        json!({
            "operationId":operation, "durationPreset":"1h",
            "target":{"kind":"workspaceRoot","workspaceId":WORKSPACE}
        })
    };
    let initial = version(&mut observer).await?;
    let granted: Value = serde_json::from_slice(
        &issuer
            .call(
                "grantApprovalLease",
                A,
                &grant(signed::fresh_request_id(now)?),
            )
            .await?
            .answer()?,
    )?;
    if granted.get("kind") != Some(&json!("granted")) {
        return Err(format!("owner grant failed: {granted}").into());
    }
    let id = granted
        .pointer("/lease/approvalGrantLeaseId")
        .and_then(Value::as_str)
        .ok_or("missing grant ID")?;
    if version(&mut observer).await? == initial {
        return Err("observer missed the committed grant".into());
    }

    for member in [false, true] {
        if member {
            // The reserved member role is readable but cannot be assigned by the UI.
            fixture.apply(A, "INSERT INTO workspace_members (membership_id,workspace_id,person_id,role,state,
                membership_generation,added_via,added_by_person_id,created_at,updated_at)
                VALUES (?, ?, ?, 'workspace_member', 'active', 1, 'invite', ?,
                '2030-01-01T00:00:00.000Z', '2030-01-01T00:00:00.000Z')",
                vec![text(signed::fresh_request_id(now)?), text(WORKSPACE), text(&caller.id), text(&owner.id)]).await?;
        }
        let roles = fixture.rows(A, "SELECT role FROM workspace_members WHERE workspace_id=? AND person_id=? AND state='active'",
            vec![text(WORKSPACE), text(&caller.id)]).await?;
        let expected = if member {
            vec![vec![text("workspace_member")]]
        } else {
            vec![]
        };
        if roles != expected {
            return Err(format!("expected {expected:?}, found {roles:?}").into());
        }
        let before = version(&mut observer).await?;
        for (call, body, refusal) in [
            (
                "grantApprovalLease",
                grant(signed::fresh_request_id(now)?),
                "notPermitted",
            ),
            (
                "revokeApprovalLease",
                json!({"operationId":signed::fresh_request_id(now)?, "approvalGrantLeaseId":id}),
                "notVisible",
            ),
        ] {
            let result: Value =
                serde_json::from_slice(&socket.call(call, A, &body).await?.answer()?)?;
            if result != json!({"kind":refusal}) {
                return Err(
                    format!("{call} expected {refusal}, member={member}, got {result}").into(),
                );
            }
            if version(&mut observer).await? != before {
                return Err(format!("{call} committed a write, member={member}").into());
            }
        }
    }
    observer.close().await?;
    drop(socket);
    drop(issuer);
    public.close().await?;
    fixture.close().await
}

socket_approval_case!(
    socket_page_uses_the_ending_when_stored_cutoff_is_corrupt,
    Case::ListWithCorruptStoredCutoff
);
socket_approval_case!(
    socket_hides_ended_approval_at_the_retention_cutoff,
    Case::ErasureCutoff
);

#[tokio::test]
async fn private_entry_returns_404_for_removed_private_routes() -> Result {
    let fixture = Fixture::new().await?;
    fixture.ready().await?;
    let observed =
        collaboration_central_conformance::signin_fixtures::check_removed_private_routes(
            &fixture.client(),
            "http://central.local",
            None,
        )
        .await;
    fixture.close().await?;
    observed
}
