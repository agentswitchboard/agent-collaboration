//! The shared person-link edge oracles on the native host: floor, stamp and
//! deadline refusals at upgrade, workspace-list refusals, and a held create
//! that keeps its organization turn.
use super::support::{A, Fixture, PublicLink, Result, settings, signed, text};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::signin_fixtures::person_link::{
    AdmissionRefusalCase, HeldCentralTurn, LinkRoute, MachineManagementCase, PersonLinkDeadline,
    PersonLinkEdgeHost, WorkspaceListRefusalCase, check_client_route_allowlist,
    check_directory_walk_drops_a_workspace_removed_mid_walk,
    check_held_create_serializes_floor_revision,
    check_joined_machine_page_hides_unjoined_allowances_before_limit_and_budget,
    check_link_request_gate, check_machine_management, check_person_link_admission_refusal,
    check_person_link_deadline_edge, check_person_link_replay,
    check_person_reads_answer_while_a_write_holds_the_turn, check_workspace_list_refusal,
    client_link_bearer, dial, install_floors, upgrade_request,
};
use collaboration_central_tokio::TokioWorkspaceHost;
use fleet_runtime::{HeldPause, PausePoint};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

pub(super) struct NativeEdgeHost {
    pub(super) inner: Fixture,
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

pub(super) struct NativeHold(pub(super) HeldPause);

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

    async fn execute_changing(&self, sql: &'static str, args: &[&str], rows: u64) -> Result {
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

pub(super) async fn with_host(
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

macro_rules! machine_management_case {
    ($name:ident, $case:ident) => {
        #[tokio::test]
        async fn $name() -> Result {
            with_host(async |host| {
                check_machine_management(host, MachineManagementCase::$case).await
            })
            .await
        }
    };
}

machine_management_case!(
    native_person_lists_machine_pages_filters_and_allowances,
    ListsPagesAndFilters
);
machine_management_case!(
    native_person_machine_list_refuses_without_view_permission,
    ListRefusedWithoutView
);
machine_management_case!(
    native_person_allows_withdraws_and_reallows_a_machine_workspace_once_each,
    AllowWithdrawReallow
);
machine_management_case!(
    native_person_allowance_refuses_without_permission,
    RefusedWithoutPermission
);
machine_management_case!(
    native_person_allowance_refuses_without_second_factor,
    RefusedWithoutSecondFactor
);
machine_management_case!(
    native_person_allowance_refuses_a_revoked_machine,
    RefusedForRevokedMachine
);
machine_management_case!(
    native_person_allowance_refuses_an_unknown_machine,
    RefusedForUnknownMachine
);
machine_management_case!(
    native_person_allowance_refuses_an_unknown_workspace,
    RefusedForUnknownWorkspace
);
machine_management_case!(
    native_person_allowance_unchanged_operation_replays_after_another_change,
    UnchangedOperationReplaysAfterAnotherChange
);
machine_management_case!(
    native_person_allowance_replay_after_a_rename_shows_the_live_name,
    ReplayAfterRenameShowsTheLiveName
);
machine_management_case!(
    native_person_allowance_refuses_one_more_at_the_limit,
    RefusedAtTheAllowanceLimit
);
machine_management_case!(
    native_person_allowance_refuses_an_inactive_workspace,
    RefusedForInactiveWorkspace
);
machine_management_case!(
    native_person_withdrawal_refuses_without_withdraw_permission,
    WithdrawRefusedWithoutPermission
);
machine_management_case!(
    native_person_allowance_reply_faults_before_commit,
    UnreadableReplyFaultsBeforeCommit
);

#[tokio::test]
async fn native_joined_machine_page_hides_unjoined_allowances_before_limit_and_budget() -> Result {
    with_host(async |host| {
        check_joined_machine_page_hides_unjoined_allowances_before_limit_and_budget(host).await
    })
    .await
}

#[tokio::test]
async fn native_directory_walk_drops_a_workspace_removed_mid_walk() -> Result {
    with_host(async |host| check_directory_walk_drops_a_workspace_removed_mid_walk(host).await)
        .await
}

#[tokio::test]
async fn native_person_list_refuses_without_view_permission() -> Result {
    with_host(async |host| {
        check_workspace_list_refusal(host, WorkspaceListRefusalCase::WithoutViewPermission).await
    })
    .await
}

#[tokio::test]
async fn native_person_list_skips_corrupt_directory_row_but_lookup_refuses_it() -> Result {
    with_host(async |host| {
        check_workspace_list_refusal(host, WorkspaceListRefusalCase::CorruptDirectoryRow).await
    })
    .await
}

#[tokio::test]
async fn native_person_held_create_keeps_the_organization_turn() -> Result {
    with_host(async |host| check_held_create_serializes_floor_revision(host).await).await
}

#[tokio::test]
async fn native_person_reads_answer_while_a_write_holds_the_turn() -> Result {
    with_host(async |host| check_person_reads_answer_while_a_write_holds_the_turn(host).await).await
}

/// Every refused request on `/ws/web`, `/ws/cli` and `/link` leaves an already
/// open organization's rows unchanged.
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
async fn native_front_door_keeps_refused_organizations_unopened() -> Result {
    let keys = signed::SignInKeys::start().await?;
    collaboration_central_tokio::test_support::install_tls_provider()?;
    let client = reqwest::Client::builder().no_proxy().build()?;
    for (trust, expected) in [(Some(settings(&keys.url)?), 401), (None, 503)] {
        let root = tempfile::tempdir()?;
        let clock = Arc::new(router_clock::ManualClock::starting_at(
            runtime_primitives::SyncTime::from_unix_millis(signed::NOW_SECONDS * 1000),
        )?);
        let host = Arc::new(match trust {
            Some(settings) => {
                TokioWorkspaceHost::open_with_signin(root.path(), clock, settings).await?
            }
            None => TokioWorkspaceHost::open(root.path(), clock).await?,
        });
        let public = PublicLink::start(&host).await?;
        let web = public.person_url(A);
        let store = root.path().join("central").join(format!("{A}.sqlite"));
        let owner = signed::Person::owner(A, signed::NOW_SECONDS)?;
        for url in [LinkRoute::Cli.sibling(&web)?, public.machine_url(A), web] {
            let route = LinkRoute::of(&url)?;
            let valid = match route {
                LinkRoute::Machine => signed::machine_token(
                    A,
                    super::support::INSTALLATION,
                    super::support::ENROLLMENT,
                    signed::NOW_SECONDS,
                    signed::NOW_SECONDS + 300,
                )?,
                _ => client_link_bearer(&owner, route, signed::NOW_SECONDS, 100, 140)?,
            };
            for token in [
                "fixture.bearer.token".to_owned(),
                signed::tamper_signature(&valid)?,
                format!("{}.b.c", "a".repeat(16 * 1024 - 3)),
            ] {
                let response = upgrade_request(&client, &url, &token)?.send().await?;
                let status = response.status().as_u16();
                if status != expected || !response.bytes().await?.is_empty() {
                    return Err(
                        format!("{url}: expected empty HTTP {expected}, got {status}").into(),
                    );
                }
                if store.try_exists()? || !host.signin_live_organizations().await.is_empty() {
                    return Err(format!("{url}: a rejected request opened an organization").into());
                }
            }
        }
        public.close().await?;
        host.close().await;
    }
    keys.shutdown().await
}

#[tokio::test]
async fn native_upgrades_share_retained_keys_from_a_zero_ttl_issuer() -> Result {
    with_host(async |host| {
        host.stamp_organization().await?;
        install_floors(A, &async |path, body, _headers| host.post(path, body).await).await?;
        host.advance(Duration::from_secs(301)).await?;
        let now = host.inner.clock_time();
        let owner = signed::Person::owner(A, now)?;
        let url = LinkRoute::Cli.sibling(&host.public.person_url(A))?;
        let before = host.inner.keys.fetches();
        host.inner.keys.hold_next_fetch().send_issuer_reply(
            signed::IssuerReply::CacheableDocument {
                document: signed::published_keys()?,
                max_age_seconds: 0,
            },
        )?;
        let bearer = client_link_bearer(&owner, LinkRoute::Cli, now, 100, 140)?;
        let socket = dial(&host.public_client, &url, &bearer).await?;
        socket
            .close(reqwest_websocket::CloseCode::Normal, None)
            .await?;
        let next = client_link_bearer(&owner, LinkRoute::Cli, now, 100, 140)?;
        dial(&host.public_client, &url, &next)
            .await?
            .close(reqwest_websocket::CloseCode::Normal, None)
            .await?;
        let fetches = host.inner.keys.fetches() - before;
        if fetches != 1 {
            return Err(format!(
                "expected one issuer fetch across two successful upgrades, got {fetches}"
            )
            .into());
        }
        Ok(())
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

#[tokio::test]
async fn live_sync_permissions_and_machine_changes() -> Result {
    with_host(async |host| collaboration_central_conformance::signin_fixtures::person_link::live_sync::permissions_and_machine_changes(host).await).await
}

#[tokio::test]
async fn live_sync_deadlines() -> Result {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::deadlines(host)
            .await
    })
    .await
}

#[tokio::test]
async fn live_sync_revision() -> Result {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::revision(host)
            .await
    })
    .await
}

#[tokio::test]
async fn live_sync_quiet_tabs_and_ping_use_no_statements_or_alarms() -> Result {
    with_host(async |host| {
        let runtime = host.inner.runtime(A).await?;
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::quiet_tabs(
            host,
            async || Ok(runtime.runtime().statement_host().live_activity()),
        )
        .await
    })
    .await
}

#[tokio::test]
async fn live_sync_session_raise_notifies_but_expiry_on_read_is_silent() -> Result {
    with_host(async |host| collaboration_central_conformance::signin_fixtures::person_link::live_sync::session_read_expiry(host).await).await
}

#[tokio::test]
async fn live_sync_busy_socket_keeps_both_topics() -> Result {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::busy_socket(
            host,
            async || {
                Ok(NativeHold(
                    host.inner
                        .runtime(A)
                        .await?
                        .runtime()
                        .pause_points()
                        .hold_central(PausePoint::BeforeSignInSample),
                ))
            },
        )
        .await
    })
    .await
}

macro_rules! live_expiry_case {
    ($test:ident, $trigger:ident) => {
        #[tokio::test]
        async fn $test() -> Result {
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
async fn live_sync_boards_and_inbox() -> Result {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::boards_inbox_workspaces::boards_and_inbox(host).await
    })
    .await
}

#[tokio::test]
async fn live_sync_workspaces_and_governance() -> Result {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::boards_inbox_workspaces::workspaces_and_governance(host).await
    })
    .await
}

#[tokio::test]
async fn live_sync_membership_changes_inbox_visibility() -> Result {
    with_host(async |host| {
        collaboration_central_conformance::signin_fixtures::person_link::live_sync::membership_inbox_visibility::membership_changes_inbox_visibility(host).await
    })
    .await
}
