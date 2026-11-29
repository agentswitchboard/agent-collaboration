//! The shared person-link edge oracles on the real Worker: floor, stamp and
//! deadline refusals at upgrade, workspace-list refusals and row bounds, and a
//! held create that keeps its organization turn.
use super::super::workerd_host::RemoteRuntime;
use super::support::{Fixture, ORG};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::{
        NOW_SECONDS, Person,
        person_link::{
            AdmissionRefusalCase, HeldCentralTurn, PersonLinkDeadline, PersonLinkEdgeHost,
            WorkspaceListRefusalCase, check_held_create_serializes_floor_revision,
            check_person_link_admission_refusal, check_person_link_deadline_edge,
            check_workspace_list_refusal, dial, install_floors, list_workspace_page,
            person_link_bearer,
        },
    },
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

const AFTER_SAMPLE: &str = "afterSignInSample";

struct WorkerdEdgeHost {
    inner: Fixture,
    public_client: reqwest::Client,
}

struct WorkerdHold(Arc<RemoteRuntime>);

impl HeldCentralTurn for WorkerdHold {
    async fn until_held(&mut self) -> Result<()> {
        if !self
            .0
            .control::<bool>("until-held-central", &AFTER_SAMPLE)
            .await?
        {
            return Err("the create never reached its held sample".into());
        }
        Ok(())
    }

    async fn release(self) -> Result<()> {
        if !self
            .0
            .control::<bool>("release-central", &AFTER_SAMPLE)
            .await?
        {
            return Err("the held sample was not released".into());
        }
        Ok(())
    }
}

impl PersonLinkEdgeHost for WorkerdEdgeHost {
    type Hold = WorkerdHold;

    fn organization(&self) -> &str {
        ORG
    }

    fn person_url(&self, organization: &str) -> String {
        person_url(&self.inner, organization)
    }

    fn public_client(&self) -> &reqwest::Client {
        &self.public_client
    }

    async fn stamp_organization(&self) -> Result<()> {
        let (status, _) = self.inner.provision().await;
        if status != 200 {
            return Err(format!("fixture stamp refused: HTTP {status}").into());
        }
        Ok(())
    }

    async fn post(&self, path: &str, body: &Value) -> Result<(u16, Vec<u8>)> {
        Ok(self.inner.post_bytes(path, body, &[]).await)
    }

    async fn rows(&self, sql: &'static str) -> Result<Vec<Value>> {
        self.inner
            .runtime()
            .await
            .read(Statement { sql, args: vec![] })
            .await?
            .rows
            .into_iter()
            .map(|row| {
                let [SqlValue::Text(value)] = row.as_slice() else {
                    return Err(format!("expected one JSON array per owning row: {row:?}").into());
                };
                Ok(serde_json::from_str(value)?)
            })
            .collect()
    }

    async fn execute(&self, sql: &'static str, args: &[&str]) -> Result<()> {
        let outcome = self
            .inner
            .runtime()
            .await
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql,
                        args: args
                            .iter()
                            .map(|value| SqlValue::Text((*value).to_owned()))
                            .collect(),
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

    async fn advance(&self, elapsed: Duration) -> Result<()> {
        self.inner.clock.advance(elapsed)?;
        // `central` carries this one scenario clock to the Worker.
        self.inner.runtime().await;
        Ok(())
    }

    async fn hold_after_sign_in_sample(&self) -> Result<WorkerdHold> {
        let runtime = self.inner.runtime().await;
        if !runtime
            .control::<bool>("hold-central", &AFTER_SAMPLE)
            .await?
        {
            return Err("the sample hold was not armed".into());
        }
        Ok(WorkerdHold(runtime))
    }

    async fn until_central_waiting(&self, count: usize) -> Result<()> {
        if !self
            .inner
            .runtime()
            .await
            .control::<bool>("until-central-waiting", &count)
            .await?
        {
            return Err("no writer waited for the organization turn".into());
        }
        Ok(())
    }
}

fn person_url(fixture: &Fixture, organization: &str) -> String {
    format!(
        "{}/v1/organizations/{organization}/person-link",
        fixture.host.public_origin()
    )
}

async fn with_host(check: impl AsyncFnOnce(&WorkerdEdgeHost) -> Result<()>) -> Result<()> {
    let host = WorkerdEdgeHost {
        inner: Fixture::new().await,
        public_client: reqwest::Client::builder().no_proxy().build()?,
    };
    let result = check(&host).await;
    host.inner.close().await;
    result
}

macro_rules! refusal_case {
    ($name:ident, $case:ident) => {
        #[tokio::test]
        async fn $name() -> Result<()> {
            with_host(async |host| {
                check_person_link_admission_refusal(host, AdmissionRefusalCase::$case).await
            })
            .await
        }
    };
}

refusal_case!(workerd_person_upgrade_refuses_wrong_subject, WrongSubject);
refusal_case!(
    workerd_person_upgrade_refuses_policy_digest_mismatch,
    PolicyDigestMismatch
);
refusal_case!(
    workerd_person_upgrade_refuses_stopped_organization,
    StoppedOrganization
);
refusal_case!(
    workerd_person_upgrade_refuses_deleted_organization,
    DeletedOrganization
);
refusal_case!(
    workerd_person_upgrade_refuses_unstamped_organization,
    UnstampedOrganization
);
refusal_case!(
    workerd_person_upgrade_is_unavailable_for_a_stamped_organization_without_its_floor,
    StampedWithoutOrganizationFloor
);

macro_rules! deadline_case {
    ($name:ident, $deadline:ident) => {
        #[tokio::test]
        async fn $name() -> Result<()> {
            with_host(async |host| {
                check_person_link_deadline_edge(host, PersonLinkDeadline::$deadline).await
            })
            .await
        }
    };
}

deadline_case!(workerd_person_token_expiry_exact_millisecond, Token);
deadline_case!(workerd_person_session_deadline_exact_millisecond, Session);
deadline_case!(workerd_person_snapshot_deadline_exact_millisecond, Snapshot);

#[tokio::test]
async fn workerd_person_list_refuses_without_view_permission() -> Result<()> {
    with_host(async |host| {
        check_workspace_list_refusal(host, WorkspaceListRefusalCase::WithoutViewPermission).await
    })
    .await
}

#[tokio::test]
async fn workerd_person_list_refuses_corrupt_directory_row() -> Result<()> {
    with_host(async |host| {
        check_workspace_list_refusal(host, WorkspaceListRefusalCase::CorruptDirectoryRow).await
    })
    .await
}

#[tokio::test]
async fn workerd_person_held_create_keeps_the_organization_turn() -> Result<()> {
    with_host(async |host| check_held_create_serializes_floor_revision(host).await).await
}

/// A full person-link page and a late one-row page each run one directory
/// statement that reads no more than one row past its limit.
#[tokio::test]
async fn workerd_person_list_pages_bound_durable_object_rows_read() -> Result<()> {
    with_host(async |host| {
        host.stamp_organization().await?;
        install_floors(ORG, &async |path, body, _| host.post(path, body).await).await?;
        let directory = host.inner.runtime().await;
        let seeded = directory.run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "WITH RECURSIVE fixture_rows(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM fixture_rows WHERE n<160) INSERT INTO directory_workspaces SELECT printf('019f0000-0000-7000-8000-%012d',n), printf('Workspace %d',n), '', 'active', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z' FROM fixture_rows",
                    args: vec![],
                },
                expect: RowExpectation::Exactly(160),
            }],
            alarm: AlarmUpdate::Unchanged,
        }).await?;
        if !matches!(seeded, BatchOutcome::Applied { .. }) {
            return Err(format!("directory seed refused: {seeded:?}").into());
        }
        let owner = Person::owner(ORG, NOW_SECONDS)?;
        let mut socket = dial(
            &host.public_client,
            &host.person_url(ORG),
            &person_link_bearer(&owner, NOW_SECONDS, 100, 140)?,
        )
        .await?;
        let idle: Option<Vec<u64>> = directory
            .control("workspace-page-read-observations", &true)
            .await?;
        if idle.is_some() {
            return Err(format!("page reads were armed before the case: {idle:?}").into());
        }
        let first = list_workspace_page(&mut socket, ORG, None, 100, 1).await?;
        let first_reads: Option<Vec<u64>> = directory
            .control("workspace-page-read-observations", &true)
            .await?;
        let next = first
            .get("next")
            .and_then(Value::as_str)
            .ok_or("a full page has a cursor")?
            .to_owned();
        if first.get("workspaces").and_then(Value::as_array).map(Vec::len) != Some(100)
            || next != "019f0000-0000-7000-8000-000000000100"
        {
            return Err(format!("unexpected first page: {first}").into());
        }
        let late = list_workspace_page(&mut socket, ORG, Some(&next), 1, 2).await?;
        let late_reads: Option<Vec<u64>> = directory
            .control("workspace-page-read-observations", &false)
            .await?;
        if late.pointer("/workspaces/0/workspaceId")
            != Some(&Value::from("019f0000-0000-7000-8000-000000000101"))
            || late.get("next") != Some(&Value::from("019f0000-0000-7000-8000-000000000101"))
        {
            return Err(format!("unexpected late page: {late}").into());
        }
        let (Some([first_rows_read]), Some([late_rows_read])) =
            (first_reads.as_deref(), late_reads.as_deref())
        else {
            return Err(format!(
                "expected one page statement per call, observed {first_reads:?} and {late_reads:?}"
            )
            .into());
        };
        if *first_rows_read > 101 || *late_rows_read > 2 {
            return Err(format!(
                "person-link pages read {first_rows_read} and {late_rows_read} rows, above bounds 101 and 2"
            )
            .into());
        }
        Ok(())
    })
    .await
}
