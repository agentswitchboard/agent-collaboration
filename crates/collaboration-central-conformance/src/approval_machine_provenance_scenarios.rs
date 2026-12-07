//! R45 machine provenance through the real machine link on either host.
//!
//! The machine stays authenticated with its run registered, and its session
//! stays live. Only the machine's allowance for that session's workspace is
//! withdrawn, so the requester has no valid workspace binding. The raise must
//! be refused with no approval row of any kind. With the allowance active
//! again, the same machine's raise must save exactly one provenance row whose
//! organization, machine and workspace are the admitted ones.
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{
        ApprovalLinkFixture, heartbeat, raise, register_run, require_receipt,
    },
    approval_provider_scenarios::{ProviderAsk, create_bound, provider_raise},
    session_link_scenarios::SESSION_WORKSPACE,
};
use approval_request_protocol::{RaiseReply, RegisterRunReply};
use central_storage::{SqlValue, Statement};

/// Every row an admitted raise would write, counted together.
const APPROVAL_ROW_COUNTS: &str = "SELECT
    (SELECT COUNT(*) FROM approval_lifecycle_requests),
    (SELECT COUNT(*) FROM approval_requests),
    (SELECT COUNT(*) FROM approval_request_destinations),
    (SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='approval_request')";

pub async fn machine_raise_needs_its_workspace_allowance_and_reads_back_exact_provenance(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (session, _) = create_bound(&mut socket, organization, 1, None).await?;
    let before = row_counts(fixture).await?;

    // Arrange: withdraw only the machine's allowance for the session's workspace.
    set_allowance(fixture, target.machine_id.as_str(), "withdrawn").await?;

    // Act: the authenticated machine raises for its live session.
    let unbound = provider_raise(&target, &session, 9, ProviderAsk::Approval)?;
    let refused = raise(&mut socket, organization, unbound.clone()).await?;

    // Assert: refused with no approval row, and the link itself still answers.
    assert_eq!(
        refused,
        RaiseReply::SessionEnded {},
        "a machine without the session's workspace allowance was not refused"
    );
    assert_eq!(
        row_counts(fixture).await?,
        before,
        "a refused raise without a workspace binding wrote approval rows"
    );
    heartbeat(&mut socket).await?;

    // Same case, allowance active: one row with the exact admitted provenance.
    set_allowance(fixture, target.machine_id.as_str(), "active").await?;
    let bound = provider_raise(&target, &session, 10, ProviderAsk::Approval)?;
    require_receipt(raise(&mut socket, organization, bound.clone()).await?)?;
    let provenance = fixture
        .read(Statement {
            sql: "SELECT lifecycle.organization_id, provenance.machine_id, provenance.workspace_id, provenance.origin_kind, lifecycle.machine_id FROM approval_requests provenance JOIN approval_lifecycle_requests lifecycle USING (approval_row_id) WHERE lifecycle.request_id=?1",
            args: vec![text(bound.request_id().as_str())],
        })
        .await?;
    assert_eq!(
        provenance.rows,
        [vec![
            text(organization.as_str()),
            text(target.machine_id.as_str()),
            text(SESSION_WORKSPACE),
            text("machine_session"),
            text(target.machine_id.as_str()),
        ]],
        "the admitted raise did not save its exact organization, machine and workspace"
    );
    let unbound_rows = fixture
        .read(Statement {
            sql: "SELECT request_id FROM approval_lifecycle_requests WHERE request_id=?1",
            args: vec![text(unbound.request_id().as_str())],
        })
        .await?;
    assert!(unbound_rows.rows.is_empty());
    Ok(())
}

async fn set_allowance(
    fixture: &impl ApprovalLinkFixture,
    machine: &str,
    state: &str,
) -> Result<()> {
    fixture
        .fixture_write(Statement {
            sql: "UPDATE login_machine_allowances SET state=?1 WHERE machine_id=?2 AND workspace_id=?3",
            args: vec![text(state), text(machine), text(SESSION_WORKSPACE)],
        })
        .await?;
    let stored = fixture
        .read(Statement {
            sql: "SELECT state FROM login_machine_allowances WHERE machine_id=?1 AND workspace_id=?2",
            args: vec![text(machine), text(SESSION_WORKSPACE)],
        })
        .await?;
    assert_eq!(
        stored.rows,
        [vec![text(state)]],
        "the fixture must hold one allowance row for the session's workspace"
    );
    Ok(())
}

async fn row_counts(fixture: &impl ApprovalLinkFixture) -> Result<Vec<Vec<SqlValue>>> {
    Ok(fixture
        .read(Statement {
            sql: APPROVAL_ROW_COUNTS,
            args: vec![],
        })
        .await?
        .rows)
}

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}
