//! Org workspace settings on the Tokio host's real store
//! (`data-and-access-spec` DA-R4, `workspace-collaboration/D9`): an org admin
//! renames, describes, archives and unarchives without joining.
use super::support::{Fixture, id, text};
use super::workspace_governance_support::{
    BOB, ORG_MANAGER, OWNER, OrgRole, caller, create, governance, op, org_settings, rows,
};
use central_link_protocol::person_link_rpc::{
    FieldPatch, OrgWorkspaceTargetState as Target, OrganizationWorkspace,
    OrganizationWorkspaceState, UpdateOrgWorkspaceSettings,
    UpdateOrgWorkspaceSettingsRefusal as Refusal, UpdateOrgWorkspaceSettingsReply as Reply,
    WorkspaceCreateDescription, WorkspaceCreateName,
};
use std::num::NonZeroU32;
use workspace_ids::WorkspaceId;

fn patch(
    operation: u32,
    workspace: &WorkspaceId,
    name: Option<&str>,
    description: FieldPatch<WorkspaceCreateDescription>,
    target_state: Option<Target>,
) -> UpdateOrgWorkspaceSettings {
    UpdateOrgWorkspaceSettings {
        operation_id: op(operation),
        workspace_id: workspace.clone(),
        name: name.map(|name| WorkspaceCreateName::try_from(name.to_owned()).unwrap()),
        description,
        target_state,
    }
}

fn refused(reason: Refusal) -> Reply {
    Reply::Refused { reason }
}

#[tokio::test]
async fn an_unjoined_org_manager_edits_directory_metadata_only() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x7001, "Payments").await;
    create(&runtime, &owner, 0x7002, "Billing").await;
    // ORG_MANAGER never joined either workspace.
    let manager = caller(&runtime, ORG_MANAGER, OrgRole::Manager, true).await;
    let described = FieldPatch::Set {
        value: WorkspaceCreateDescription::try_from("Cards".to_owned()).unwrap(),
    };

    let member = caller(&runtime, BOB, OrgRole::Member, true).await;
    assert_eq!(
        org_settings(
            &runtime,
            &member,
            patch(
                0x7003,
                &workspace,
                Some("X"),
                FieldPatch::Unchanged {},
                None
            )
        )
        .await,
        refused(Refusal::NotPermitted {})
    );
    let stale = caller(&runtime, ORG_MANAGER, OrgRole::Manager, false).await;
    assert_eq!(
        org_settings(
            &runtime,
            &stale,
            patch(
                0x7004,
                &workspace,
                Some("X"),
                FieldPatch::Unchanged {},
                None
            )
        )
        .await,
        refused(Refusal::SecondFactorRequired {
            within_seconds: NonZeroU32::new(3_600).unwrap()
        })
    );
    for (operation, request, reason) in [
        (
            0x7005,
            patch(0x7005, &workspace, None, FieldPatch::Unchanged {}, None),
            Refusal::EmptyPatch {},
        ),
        (
            0x7006,
            patch(
                0x7006,
                &id(0x7099),
                Some("Ghost"),
                FieldPatch::Unchanged {},
                None,
            ),
            Refusal::WorkspaceNotFound {},
        ),
        (
            0x7007,
            patch(
                0x7007,
                &workspace,
                Some("billing"),
                FieldPatch::Unchanged {},
                None,
            ),
            Refusal::NameInUse {},
        ),
        (
            0x7008,
            patch(
                0x7008,
                &workspace,
                None,
                FieldPatch::Unchanged {},
                Some(Target::Active),
            ),
            Refusal::InvalidStateTransition {},
        ),
    ] {
        assert_eq!(
            org_settings(&runtime, &manager, request).await,
            refused(reason),
            "{operation:x}"
        );
    }

    let renamed = Reply::Updated {
        workspace: OrganizationWorkspace {
            workspace_id: workspace.clone(),
            name: "Payments Core".to_owned().try_into().unwrap(),
            description: "Cards".to_owned().try_into().unwrap(),
            state: OrganizationWorkspaceState::Active,
        },
    };
    let rename = patch(
        0x7009,
        &workspace,
        Some("Payments Core"),
        described.clone(),
        None,
    );
    assert_eq!(
        org_settings(&runtime, &manager, rename.clone()).await,
        renamed
    );
    // The same operation replays its answer; another intent conflicts.
    assert_eq!(org_settings(&runtime, &manager, rename).await, renamed);
    assert_eq!(
        org_settings(
            &runtime,
            &manager,
            patch(0x7009, &workspace, Some("Other"), described, None)
        )
        .await,
        refused(Refusal::OperationConflict {})
    );

    let Reply::Updated {
        workspace: archived,
    } = org_settings(
        &runtime,
        &manager,
        patch(
            0x700a,
            &workspace,
            None,
            FieldPatch::Clear {},
            Some(Target::Archived),
        ),
    )
    .await
    else {
        panic!("archive refused");
    };
    assert_eq!(
        (archived.state, archived.description.as_str()),
        (OrganizationWorkspaceState::Archived, "")
    );
    let Reply::Updated {
        workspace: restored,
    } = org_settings(
        &runtime,
        &manager,
        patch(
            0x700b,
            &workspace,
            None,
            FieldPatch::Unchanged {},
            Some(Target::Active),
        ),
    )
    .await
    else {
        panic!("unarchive refused");
    };
    assert_eq!(restored.state, OrganizationWorkspaceState::Active);
    // Every change is audited by the person who made it, fields only.
    assert_eq!(
        rows(
            &runtime,
            "SELECT COUNT(*) FROM workspace_governance_events WHERE workspace_id=? AND subject_kind='org_workspace_settings' AND actor_kind='person' AND actor_person_id IS NOT NULL",
            vec![text(&workspace)],
        )
        .await,
        [[super::workspace_governance_support::integer(3)]]
    );
}
