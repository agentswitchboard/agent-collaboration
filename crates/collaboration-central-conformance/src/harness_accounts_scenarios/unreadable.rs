//! Check one observation across many refills and silence on the clean requests.
use super::{HarnessAccountsFixture, Links, Result, account_visibility, install_members, uuid_key};
use central_link_protocol::{
    harness_accounts_mac_rpc::PublishMachineHarnessSnapshotReply,
    person_link_rpc::{
        ListMachineHarnessSnapshotsReply, ListMachineHarnessSnapshotsRpc, WorkspaceExtensionsOp,
        WorkspaceExtensionsReply, WorkspaceExtensionsRpc,
    },
};
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
};

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

fn batch(statements: impl Iterator<Item = Statement>) -> StatementBatch {
    StatementBatch {
        alarm: AlarmUpdate::Unchanged,
        statements: statements
            .map(|statement| GuardedStatement {
                statement,
                expect: RowExpectation::Exactly(1),
            })
            .collect(),
    }
}

async fn check_pages(links: &mut Links, expected: usize) -> Result<()> {
    let mut request = account_visibility::list(links)?;
    request.limit = 1u16.try_into()?;
    let ListMachineHarnessSnapshotsReply::Page {
        snapshots,
        next: None,
    } = links
        .owner::<ListMachineHarnessSnapshotsRpc>(request)
        .await?
    else {
        return Err("unexpected snapshot continuation or refusal".into());
    };
    assert_eq!(snapshots.len(), expected);
    assert!(
        snapshots
            .iter()
            .all(|row| row.machine_id == links.target.machine_id)
    );
    let op = WorkspaceExtensionsOp::ListProjections {
        workspace_id: links.workspace.clone(),
        machine_id: Some(links.target.machine_id.clone()),
        after: None,
        limit: 1u16.try_into()?,
    };
    let WorkspaceExtensionsReply::Projections {
        projections,
        next: None,
    } = links.owner::<WorkspaceExtensionsRpc>(op).await?
    else {
        return Err("unexpected projection continuation or refusal".into());
    };
    assert_eq!(projections.len(), expected);
    assert!(
        projections
            .iter()
            .all(|row| row.machine_id == links.target.machine_id)
    );
    Ok(())
}

const SNAPSHOTS: u32 = 0xbe00;
const PROJECTIONS: u32 = 0xbd00;

pub async fn run(f: &impl HarnessAccountsFixture) -> Result<()> {
    install_members(f).await?;
    let mut links = Links::open(f, 0xbb30).await?;
    let snapshot = account_visibility::snapshot(&links, "codex", 1, f.now_seconds())?;
    assert_eq!(
        account_visibility::publish(&mut links, snapshot).await?,
        PublishMachineHarnessSnapshotReply::Accepted {}
    );
    let projection = |key, harness: &str| {
        Statement {
        sql: "INSERT INTO workspace_extension_projections(
                  projection_id,workspace_id,machine_id,harness,target_revision,state,created_at,updated_at)
              VALUES (?,?,?,?,1,'unprojected','2026-01-01T00:00:00.000Z','2026-01-01T00:00:00.000Z')",
        args: vec![
            text(&uuid_key(key)),
            text(links.workspace.as_str()),
            text(links.target.machine_id.as_str()),
            text(harness),
        ],
    }
    };
    let good = projection(0xbb31, "codex");
    let damaged =
        batch((0..20).map(|n| projection(PROJECTIONS + n, &format!("bad-harness-{n:02}"))));
    f.write_projections(batch(std::iter::once(good))).await?;
    check_pages(&mut links, 1).await?;
    f.write_projections(damaged).await?;
    let snapshots = (0..20).map(|n| Statement {
        sql: "INSERT INTO machine_harness_snapshots(
                  snapshot_id,organization_id,machine_id,enrollment_id,router_run_id,harness,
                  owner_person_id,snapshot_revision,observed_at_ms,snapshot_json,created_at,updated_at)
              SELECT ?,organization_id,machine_id,enrollment_id,router_run_id,?,
                     owner_person_id,snapshot_revision,observed_at_ms,'bad-snapshot-content',created_at,updated_at
              FROM machine_harness_snapshots WHERE machine_id=? AND harness='codex'",
        args: vec![
            text(&uuid_key(SNAPSHOTS + n)),
            text(&format!("bad-harness-{n:02}")),
            text(links.target.machine_id.as_str()),
        ],
    });
    f.write(batch(snapshots)).await?;
    check_pages(&mut links, 1).await?;
    // Even a page with no readable row must emit exactly one observation.
    f.write(batch(std::iter::once(Statement {
        sql: "UPDATE machine_harness_snapshots SET snapshot_json='bad-snapshot-content' WHERE machine_id=? AND harness='codex'",
        args: vec![text(links.target.machine_id.as_str())],
    }))).await?;
    f.write_projections(batch(std::iter::once(Statement {
        sql: "UPDATE workspace_extension_projections SET state='bad-harness' WHERE workspace_id=? AND harness='codex'",
        args: vec![text(links.workspace.as_str())],
    }))).await?;
    check_pages(&mut links, 0).await
}

pub fn check_reports(lines: &[String]) -> Result<()> {
    let reports: Vec<_> = lines
        .iter()
        .filter(|line| line.contains("unreadable stored rows"))
        .collect();
    if reports.len() != 4 {
        return Err(format!("expected four damaged-page reports, got {}", reports.len()).into());
    }
    for (list, base) in [
        ("MachineAccountSnapshots", SNAPSHOTS),
        ("WorkspaceExtensionProjections", PROJECTIONS),
    ] {
        for count in [20, 21] {
            if !reports.iter().any(|line| {
                line.contains(&format!("list={list}"))
                    && line.contains(&format!("count={count}"))
                    && (0..20).all(|i| line.contains(&uuid_key(base + i)))
                    && !line.contains("bad-harness")
                    && !line.contains("bad-snapshot-content")
            }) {
                return Err(format!("incorrect or unsafe {list} observation").into());
            }
        }
    }
    Ok(())
}
