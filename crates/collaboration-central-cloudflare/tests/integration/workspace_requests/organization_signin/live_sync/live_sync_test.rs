use super::*;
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
