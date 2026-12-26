//! Check the exact bundle delivered to the machine and its independently reported state.
use super::{Envelope, HarnessAccountsFixture, Links, MacCall, MacCallReply, Result, uuid_key};
use central_link_protocol::{
    harness_accounts_mac_rpc::{
        ReportWorkspaceExtensionProjection, ReportWorkspaceExtensionProjectionReply,
        ReportWorkspaceExtensionProjectionRpc, SyncWorkspaceExtensionsReply,
    },
    person_link_rpc::{
        ExtensionProjectionStateWire as State, HarnessAccountKindWire as Harness,
        WorkspaceExtensionBundleWire as Bundle,
        WorkspaceExtensionProjectionRecordWire as Projection, WorkspaceExtensionsOp as Op,
        WorkspaceExtensionsReply as Reply, WorkspaceExtensionsRpc, WorkspaceSkillEntryWire,
        WorkspaceSkillFileWire,
    },
};

pub(super) fn skills() -> Vec<WorkspaceSkillEntryWire> {
    vec![WorkspaceSkillEntryWire {
        name: "handoff".into(),
        relative_files: vec![
            WorkspaceSkillFileWire {
                path: "SKILL.md".into(),
                content: "# Handoff".into(),
            },
            WorkspaceSkillFileWire {
                path: "references/example.txt".into(),
                content: "Example".into(),
            },
        ],
    }]
}
pub(super) fn upsert(links: &Links) -> Result<Op> {
    Ok(Op::UpsertBundle {
        operation_id: uuid_key(links.serial()?).parse()?,
        workspace_id: links.workspace.clone(),
        expected_revision: None,
        skills: skills(),
    })
}
pub(super) fn sync(links: &Links) -> Result<Op> {
    Ok(Op::TriggerSync {
        operation_id: uuid_key(links.serial()?).parse()?,
        workspace_id: links.workspace.clone(),
        machine_id: links.target.machine_id.clone(),
        harness: Some(Harness::Codex),
    })
}

async fn read_projection(links: &mut Links, bundle: &Bundle) -> Result<Projection> {
    let read = Op::ReadBundle {
        workspace_id: links.workspace.clone(),
    };
    assert_eq!(
        links.owner::<WorkspaceExtensionsRpc>(read).await?,
        Reply::Bundle {
            bundle: bundle.clone()
        }
    );
    let list = Op::ListProjections {
        workspace_id: links.workspace.clone(),
        machine_id: None,
        after: None,
        limit: 10u16.try_into()?,
    };
    let Reply::Projections {
        mut projections,
        next: None,
    } = links.owner::<WorkspaceExtensionsRpc>(list).await?
    else {
        return Err("expected one projection page".into());
    };
    assert_eq!(projections.len(), 1);
    let row = projections.pop().ok_or("missing projection")?;
    assert_eq!(row.workspace_id, links.workspace);
    assert_eq!(row.machine_id, links.target.machine_id);
    assert_eq!(row.harness, Harness::Codex);
    assert_eq!(row.target_revision, bundle.bundle_revision);
    assert_eq!(row.last_error_code, None);
    Ok(row)
}

pub(super) async fn sync_and_reopen(
    f: &mut impl HarnessAccountsFixture,
    mut links: Links,
    bundle: Bundle,
    material: &super::ScanMaterial,
) -> Result<Vec<String>> {
    let read = Op::ReadBundle {
        workspace_id: links.workspace.clone(),
    };
    assert_eq!(
        links.owner::<WorkspaceExtensionsRpc>(read).await?,
        Reply::Bundle {
            bundle: bundle.clone()
        }
    );
    let operation_id = uuid_key(links.serial()?).parse()?;
    let reply = links
        .relay::<WorkspaceExtensionsRpc>(sync(&links)?, |call, target| {
            let MacCall::SyncWorkspaceExtensions(request) = call else {
                return Err("expected SyncWorkspaceExtensions".into());
            };
            assert_eq!(&request.target, target);
            assert_eq!(request.body.operation_id, operation_id);
            assert_eq!(request.body.bundle, bundle);
            assert_eq!(request.body.harness, Harness::Codex);
            Ok(MacCallReply::SyncWorkspaceExtensions(Envelope {
                target: request.target,
                body: SyncWorkspaceExtensionsReply::Accepted {},
            }))
        })
        .await?;
    assert_eq!(reply, Reply::SyncRequested {});
    let mut projection = read_projection(&mut links, &bundle).await?;
    assert_eq!(projection.state, State::Syncing);
    assert_eq!(projection.observed_revision, None);
    assert_eq!(projection.observed_digest, None);
    projection.state = State::Projected;
    projection.observed_revision = Some(bundle.bundle_revision);
    projection.observed_digest = Some(bundle.digest.clone());
    let report = ReportWorkspaceExtensionProjection {
        projection: projection.clone(),
    };
    assert_eq!(
        links
            .machine::<ReportWorkspaceExtensionProjectionRpc>(report)
            .await?,
        ReportWorkspaceExtensionProjectionReply::Accepted {}
    );
    assert_eq!(read_projection(&mut links, &bundle).await?, projection);
    f.scan_live_stores(material).await?;
    let mut links = links.reopen(f, 0xaa36).await?;
    assert_eq!(read_projection(&mut links, &bundle).await?, projection);
    Ok(links.replies)
}
