use super::*;

#[test]
fn a_dependency_write_can_name_either_referenced_deliverable_as_missing() {
    let blocking: workspace_ids::DeliverableId =
        "01890f2e-7b4c-7cc0-98c4-000000000021".parse().unwrap();
    let blocked: workspace_ids::DeliverableId =
        "01890f2e-7b4c-7cc0-98c4-000000000022".parse().unwrap();
    let unrelated = "01890f2e-7b4c-7cc0-98c4-000000000023".parse().unwrap();
    let misses = WorkspaceMisses::for_request(&WorkspaceRequest {
        workspace_id: Some("01890f2e-7b4c-7cc0-98c4-000000000010".parse().unwrap()),
        request_id: Some("01890f2e-7b4c-7cc0-98c4-000000000020".parse().unwrap()),
        operation: WorkspaceOperation::AddDependency {
            blocking: blocking.clone(),
            blocked: blocked.clone(),
        },
    });
    for item in [blocked, blocking] {
        assert!(misses.accepts_refusal(&RefusalReason::NotFound {
            item: ItemRef::Deliverable(item),
        }));
    }
    assert!(!misses.accepts_refusal(&RefusalReason::NotFound {
        item: ItemRef::Deliverable(unrelated),
    }));
}

#[test]
fn ordering_projects_only_accepts_misses_for_the_initiative_and_named_projects() {
    let initiative_id: workspace_ids::InitiativeId =
        "01890f2e-7b4c-7cc0-98c4-000000000021".parse().unwrap();
    let project_ids: Vec<workspace_ids::ProjectId> = [
        "01890f2e-7b4c-7cc0-98c4-000000000022",
        "01890f2e-7b4c-7cc0-98c4-000000000023",
    ]
    .into_iter()
    .map(|id| id.parse().unwrap())
    .collect();
    let workspace: WorkspaceId = "01890f2e-7b4c-7cc0-98c4-000000000010".parse().unwrap();
    let misses = WorkspaceMisses::for_request(&WorkspaceRequest {
        workspace_id: Some(workspace.clone()),
        request_id: Some("01890f2e-7b4c-7cc0-98c4-000000000020".parse().unwrap()),
        operation: WorkspaceOperation::SetInitiativeProjects {
            initiative_id: initiative_id.clone(),
            project_ids: project_ids.clone(),
        },
    });
    assert!(misses.accepts_miss(&workspace, &ItemRef::Initiative(initiative_id)));
    for id in project_ids {
        assert!(misses.accepts_miss(&workspace, &ItemRef::Project(id)));
    }
    let unrelated = ItemRef::Project("01890f2e-7b4c-7cc0-98c4-000000000024".parse().unwrap());
    assert!(!misses.accepts_miss(&workspace, &unrelated));
}
