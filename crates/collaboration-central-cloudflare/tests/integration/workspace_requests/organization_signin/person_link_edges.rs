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
            AdmissionRefusalCase, HeldCentralTurn, MachineManagementCase, PersonLinkDeadline,
            PersonLinkEdgeHost, WorkspaceListRefusalCase, check_client_route_allowlist,
            check_directory_walk_drops_a_workspace_removed_mid_walk,
            check_held_create_serializes_floor_revision,
            check_joined_machine_page_hides_unjoined_allowances_before_limit_and_budget,
            check_link_request_gate, check_machine_management, check_person_link_admission_refusal,
            check_person_link_deadline_edge, check_person_link_replay,
            check_person_reads_answer_while_a_write_holds_the_turn, check_workspace_list_refusal,
            dial, install_floors, list_workspace_page, person_link_bearer,
        },
    },
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

const AFTER_SAMPLE: &str = "afterSignInSample";

pub(super) struct WorkerdEdgeHost {
    pub(super) inner: Fixture,
    pub(super) public_client: reqwest::Client,
}

/// One armed central point on the Worker's runtime, named as its controls name it.
pub(super) struct WorkerdHold(pub(super) Arc<RemoteRuntime>, pub(super) &'static str);

impl HeldCentralTurn for WorkerdHold {
    async fn until_held(&mut self) -> Result<()> {
        if !self
            .0
            .control::<bool>("until-held-central", &self.1)
            .await?
        {
            return Err(format!("nothing reached the held point {}", self.1).into());
        }
        Ok(())
    }

    async fn release(self) -> Result<()> {
        if !self.0.control::<bool>("release-central", &self.1).await? {
            return Err(format!("the held point {} was not released", self.1).into());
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

    async fn execute_changing(&self, sql: &'static str, args: &[&str], rows: u64) -> Result<()> {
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
                    expect: RowExpectation::Exactly(rows),
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await?;
        if !matches!(outcome, BatchOutcome::Applied { .. }) {
            return Err(
                format!("fixture statement did not change {rows} rows: {outcome:?}").into(),
            );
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
        Ok(WorkerdHold(runtime, AFTER_SAMPLE))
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
        "{}/v1/organizations/{organization}/ws/web",
        fixture.host.public_origin()
    )
}

pub(super) async fn with_host(
    check: impl AsyncFnOnce(&WorkerdEdgeHost) -> Result<()>,
) -> Result<()> {
    run_on(Fixture::new().await, check).await
}

/// Runs `check` on a host over `inner`, then closes it.
pub(super) async fn run_on(
    inner: Fixture,
    check: impl AsyncFnOnce(&WorkerdEdgeHost) -> Result<()>,
) -> Result<()> {
    let host = WorkerdEdgeHost {
        inner,
        public_client: crate::workspace_requests::support::http_client_builder()
            .no_proxy()
            .build()?,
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

macro_rules! machine_management_case {
    ($name:ident, $case:ident) => {
        #[tokio::test]
        async fn $name() -> Result<()> {
            with_host(async |host| {
                check_machine_management(host, MachineManagementCase::$case).await
            })
            .await
        }
    };
}

machine_management_case!(
    workerd_person_lists_machine_pages_filters_and_allowances,
    ListsPagesAndFilters
);
machine_management_case!(
    workerd_person_machine_list_refuses_without_view_permission,
    ListRefusedWithoutView
);
machine_management_case!(
    workerd_person_allows_withdraws_and_reallows_a_machine_workspace_once_each,
    AllowWithdrawReallow
);
machine_management_case!(
    workerd_person_allowance_refuses_without_permission,
    RefusedWithoutPermission
);
machine_management_case!(
    workerd_person_allowance_refuses_without_second_factor,
    RefusedWithoutSecondFactor
);
machine_management_case!(
    workerd_person_allowance_refuses_a_revoked_machine,
    RefusedForRevokedMachine
);
machine_management_case!(
    workerd_person_allowance_refuses_an_unknown_machine,
    RefusedForUnknownMachine
);
machine_management_case!(
    workerd_person_allowance_refuses_an_unknown_workspace,
    RefusedForUnknownWorkspace
);
machine_management_case!(
    workerd_person_allowance_unchanged_operation_replays_after_another_change,
    UnchangedOperationReplaysAfterAnotherChange
);
machine_management_case!(
    workerd_person_allowance_replay_after_a_rename_shows_the_live_name,
    ReplayAfterRenameShowsTheLiveName
);
machine_management_case!(
    workerd_person_allowance_refuses_one_more_at_the_limit,
    RefusedAtTheAllowanceLimit
);
machine_management_case!(
    workerd_person_allowance_refuses_an_inactive_workspace,
    RefusedForInactiveWorkspace
);
machine_management_case!(
    workerd_person_withdrawal_refuses_without_withdraw_permission,
    WithdrawRefusedWithoutPermission
);
machine_management_case!(
    workerd_person_allowance_reply_faults_before_commit,
    UnreadableReplyFaultsBeforeCommit
);

#[tokio::test]
async fn workerd_joined_machine_page_hides_unjoined_allowances_before_limit_and_budget()
-> Result<()> {
    with_host(async |host| {
        check_joined_machine_page_hides_unjoined_allowances_before_limit_and_budget(host).await
    })
    .await
}

#[tokio::test]
async fn workerd_directory_walk_drops_a_workspace_removed_mid_walk() -> Result<()> {
    with_host(async |host| check_directory_walk_drops_a_workspace_removed_mid_walk(host).await)
        .await
}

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

#[tokio::test]
async fn workerd_person_reads_answer_while_a_write_holds_the_turn() -> Result<()> {
    with_host(async |host| check_person_reads_answer_while_a_write_holds_the_turn(host).await).await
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
        // The Owner discovers every workspace, joined or not (DA-R1).
        let mut owner = Person::owner(ORG, NOW_SECONDS)?;
        owner.permissions.push("workspace:discover".to_owned());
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
        if late.pointer("/workspaces/0/workspace/workspaceId")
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

/// A fresh organization the fixture never addresses until the gate's
/// refusals are over, so a front-door object call would be its first touch.
const UNTOUCHED_ORG: &str = "019f0000-0000-7000-8000-00000000c9a7";

/// The edge host for [`UNTOUCHED_ORG`]: only what the gate oracle uses.
struct UntouchedGateHost<'fixture> {
    fixture: &'fixture WorkerdEdgeHost,
}

impl PersonLinkEdgeHost for UntouchedGateHost<'_> {
    type Hold = WorkerdHold;

    fn organization(&self) -> &str {
        UNTOUCHED_ORG
    }

    fn person_url(&self, organization: &str) -> String {
        person_url(&self.fixture.inner, organization)
    }

    fn public_client(&self) -> &reqwest::Client {
        &self.fixture.public_client
    }

    async fn stamp_organization(&self) -> Result<()> {
        // The first touch: it also carries the scenario clock to the object.
        let organization = UNTOUCHED_ORG.to_owned().try_into()?;
        self.fixture.inner.host.central(&organization).await;
        let stamp =
            collaboration_central_conformance::signin_fixtures::stamp(UNTOUCHED_ORG, NOW_SECONDS)?;
        let (status, _) = self
            .fixture
            .inner
            .post_bytes(
                fleet_contracts::PROVISION_ORGANIZATION_ROUTE,
                &serde_json::json!({"organizationId":UNTOUCHED_ORG,"organizationStatement":stamp}),
                &[],
            )
            .await;
        if status != 200 {
            return Err(format!("fixture stamp refused: HTTP {status}").into());
        }
        Ok(())
    }

    async fn post(&self, path: &str, body: &Value) -> Result<(u16, Vec<u8>)> {
        Ok(self.fixture.inner.post_bytes(path, body, &[]).await)
    }

    async fn rows(&self, _sql: &'static str) -> Result<Vec<Value>> {
        Err("the gate oracle reads no rows".into())
    }

    async fn execute_changing(&self, _sql: &'static str, _args: &[&str], _rows: u64) -> Result<()> {
        Err("the gate oracle runs no statements".into())
    }

    async fn advance(&self, _elapsed: Duration) -> Result<()> {
        Err("the gate oracle does not move time".into())
    }

    async fn hold_after_sign_in_sample(&self) -> Result<WorkerdHold> {
        Err("the gate oracle holds no turn".into())
    }

    async fn until_central_waiting(&self, _count: usize) -> Result<()> {
        Err("the gate oracle holds no turn".into())
    }
}

/// The front door's own count of object calls for `organization`.
async fn object_calls(host: &WorkerdEdgeHost, organization: &str) -> Result<u64> {
    Ok(host
        .public_client
        .get(format!(
            "{}/test-support/front-door/object-calls/{organization}",
            host.inner.host.public_origin()
        ))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

/// Every refused upgrade on `/ws/web`, `/ws/cli` and `/link` is answered by the
/// front door with no call to any Durable Object: the untouched
/// organization's object is never addressed, so it is never woken or
/// instantiated, and its store cannot change.
#[tokio::test]
async fn workerd_front_door_refuses_before_any_durable_object_call() -> Result<()> {
    with_host(async |host| {
        let untouched = UntouchedGateHost { fixture: host };
        check_link_request_gate(&untouched, async || {
            let calls = object_calls(host, UNTOUCHED_ORG).await?;
            if calls != 0 {
                return Err(format!("the front door made {calls} object calls").into());
            }
            Ok(Value::from(calls))
        })
        .await?;
        // The positive controls after the refusals did reach the object.
        if object_calls(host, UNTOUCHED_ORG).await? == 0 {
            return Err("the admitted upgrades never reached the object".into());
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn workerd_person_bearer_opens_one_socket_and_its_record_is_pruned() -> Result<()> {
    with_host(async |host| check_person_link_replay(host).await).await
}

#[tokio::test]
async fn workerd_web_and_cli_routes_answer_organization_and_approval_calls() -> Result<()> {
    with_host(async |host| check_client_route_allowlist(host).await).await
}

#[tokio::test]
async fn live_sync_permissions_and_machine_changes() -> Result<()> {
    with_host(async |host| collaboration_central_conformance::signin_fixtures::person_link::live_sync::permissions_and_machine_changes(host).await).await
}

#[tokio::test]
async fn live_sync_deadlines() -> Result<()> {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::deadlines(host)
            .await
    })
    .await
}

#[tokio::test]
async fn live_sync_revision() -> Result<()> {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::revision(host)
            .await
    })
    .await
}

#[tokio::test]
async fn live_sync_waiting_page_uses_the_partial_index_on_workerd() -> Result<()> {
    use fleet_approvals::waiting_page_fixture::{
        DESTINATIONS, EXPLAIN_WAITING, ORGANIZATION, PROVENANCE, REQUESTS, WAITING, WORKSPACE,
        WORKSPACES, check_plan,
    };
    with_host(async |host| {
        host.stamp_organization().await?;
        host.execute(WORKSPACE, &[]).await?;
        let runtime = host.inner.runtime().await;
        let mut first = 1_u64;
        for ended in [100_u64, 1000, 5000, 10000] {
            let last = ended + 3;
            for sql in [REQUESTS, PROVENANCE, DESTINATIONS] {
                host.execute_changing(
                    sql,
                    &[&first.to_string(), &last.to_string()],
                    last - first + 1,
                )
                .await?;
            }
            first = last + 1;
            let args = vec![
                SqlValue::Text(ORGANIZATION.into()),
                SqlValue::Text(String::new()),
                SqlValue::Text(WORKSPACES.into()),
                SqlValue::Null,
                SqlValue::Text(String::new()),
                SqlValue::Integer(central_storage::SafeInteger::new(51).unwrap()),
            ];
            let plan = runtime
                .read(Statement {
                    sql: EXPLAIN_WAITING,
                    args: args.clone(),
                })
                .await?;
            let details = plan
                .rows
                .iter()
                .filter_map(|row| match row.last() {
                    Some(SqlValue::Text(detail)) => Some(detail.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            println!("{ended} ended\n{details}");
            check_plan(&details);
            let count = runtime
                .read(Statement { sql: WAITING, args })
                .await?
                .rows
                .len();
            if count != 3 {
                return Err(
                    format!("expected 3 waiting rows with {ended} ended, got {count}").into(),
                );
            }
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn live_sync_quiet_tabs_and_ping_use_no_statements_or_alarms() -> Result<()> {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::quiet_tabs(
            host,
            async || {
                Ok(host
                    .inner
                    .runtime()
                    .await
                    .control("live-activity", &())
                    .await?)
            },
        )
        .await
    })
    .await
}

#[tokio::test]
async fn live_sync_session_raise_notifies_but_expiry_on_read_is_silent() -> Result<()> {
    with_host(async |host| collaboration_central_conformance::signin_fixtures::person_link::live_sync::session_read_expiry(host).await).await
}

#[tokio::test]
async fn live_sync_pipeline_cannot_miss_an_allowance_commit() -> Result<()> {
    with_host(async |host| collaboration_central_conformance::signin_fixtures::person_link::live_sync::pipelined_machine_read(host).await).await
}

macro_rules! live_expiry_case {
    ($test:ident, $trigger:ident) => {
        #[tokio::test]
        async fn $test() -> Result<()> {
            use collaboration_central_conformance::signin_fixtures::person_link::live_sync::session_expiry::{check, ExpiryTrigger};
            with_host(async |host| check(host, ExpiryTrigger::$trigger).await).await
        }
    };
}

live_expiry_case!(live_sync_expiry_machine_check, MachineCheck);
live_expiry_case!(live_sync_expiry_late_decision, LateDecision);
live_expiry_case!(live_sync_expiry_reuse_pending, ReusePending);
live_expiry_case!(live_sync_expiry_reuse_approved, ReuseApproved);
live_expiry_case!(live_sync_expiry_consume_full_access, ConsumeFullAccess);

#[tokio::test]
async fn live_sync_expiry_fanout_ignores_unsubscribed_links() -> Result<()> {
    use collaboration_central_conformance::signin_fixtures::person_link::live_sync::worker_broadcast_skips_unsubscribed_links;
    with_host(async |host| worker_broadcast_skips_unsubscribed_links(host).await).await
}

#[tokio::test]
async fn live_sync_boards_and_inbox() -> Result<()> {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::boards_inbox_workspaces::boards_and_inbox(host).await
    })
    .await
}

#[tokio::test]
async fn live_sync_workspaces_and_governance() -> Result<()> {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::boards_inbox_workspaces::workspaces_and_governance(host).await
    })
    .await
}

#[tokio::test]
async fn live_sync_membership_changes_inbox_visibility() -> Result<()> {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::membership_inbox_visibility::membership_changes_inbox_visibility(host).await
    })
    .await
}
