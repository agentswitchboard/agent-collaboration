use crate::fixtures::{context, description, id, name, project};
use crate::statement_plans::text;
use crate::{OrganizationReads, organize_work};
use workspace_model::{
    Initiative, ItemRef, OrganizationCommand, Project, RefusalReason, RuleAnswer, WorkStatus,
};

fn initiative() -> Initiative {
    Initiative {
        initiative_id: id(10),
        name: name("Migration"),
        description: description("Move projects"),
        status: WorkStatus::Open,
        project_ids: vec![id(5), id(6), id(7)],
    }
}

fn set_projects(projects: &[u32]) -> OrganizationCommand {
    OrganizationCommand::SetInitiativeProjects {
        initiative_id: id(10),
        project_ids: projects.iter().map(|&n| id(n)).collect(),
    }
}

#[test]
fn reorder_refuses_duplicates_missing_projects_and_open_children_of_a_closed_initiative() {
    let mut initiative = initiative();
    let projects = [project()];
    let run = |initiative: &Initiative, ids: &[u32]| {
        organize_work(
            &context(),
            &set_projects(ids),
            OrganizationReads {
                initiative: Some(initiative),
                projects: &projects,
                ..Default::default()
            },
        )
    };
    assert_eq!(
        run(&initiative, &[5, 5]).unwrap_err(),
        RefusalReason::InvalidInput {
            field: "projectIds".to_owned()
        }
    );
    assert_eq!(
        run(&initiative, &[5, 42]).unwrap_err(),
        RefusalReason::NotFound {
            item: ItemRef::Project(id(42))
        }
    );
    initiative.status = WorkStatus::Closed;
    assert!(
        matches!(run(&initiative, &[5]), Err(RefusalReason::ParentClosed{parent}) if parent.item == ItemRef::Initiative(id(10)))
    );
}

#[test]
fn replacing_one_project_and_swapping_two_retains_their_ids_with_one_change_record() {
    use central_storage::{SafeInteger, SqlValue};
    let ordinal = |value| SqlValue::Integer(SafeInteger::new(value).unwrap());
    let initiative = initiative();
    let projects = [5, 6, 8].map(|n| Project {
        project_id: id(n),
        ..project()
    });
    let plan = organize_work(
        &context(),
        &set_projects(&[6, 5, 8]),
        OrganizationReads {
            initiative: Some(&initiative),
            projects: &projects,
            initiative_project_ids: &[id(23)],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        plan.answer,
        RuleAnswer::Updated {
            item: ItemRef::Initiative(id(10))
        }
    );
    let rows = &plan.batch.statements;
    let matching = |prefix: &str| {
        rows.iter()
            .filter(|row| row.statement.sql.starts_with(prefix))
            .collect::<Vec<_>>()
    };
    assert_eq!(matching("INSERT INTO workspace_changes").len(), 1);
    let inserted = matching("INSERT INTO workspace_initiative_projects");
    assert_eq!(inserted.len(), 1);
    assert_eq!(
        inserted[0].statement.args[0],
        text(id::<workspace_model::InitiativeProjectId>(23))
    );
    assert_eq!(inserted[0].statement.args[2], text(&projects[2].project_id));
    assert_eq!(inserted[0].statement.args[3], ordinal(3));
    let moved = matching("UPDATE workspace_initiative_projects SET ordinal=?,");
    assert_eq!(moved.len(), 2);
    for (row, previous, next, project) in [
        (moved[0], 1, 2, &projects[0]),
        (moved[1], 2, 1, &projects[1]),
    ] {
        assert_eq!(row.statement.args[0], ordinal(next));
        assert_eq!(row.statement.args[2], text(&initiative.initiative_id));
        assert_eq!(row.statement.args[3], text(&project.project_id));
        assert_eq!(row.statement.args[4], ordinal(previous));
    }
    let deleted = matching("DELETE FROM workspace_initiative_projects");
    assert_eq!(deleted.len(), 1);
    assert_eq!(
        deleted[0].statement.args[1],
        text(&initiative.project_ids[2])
    );
}

#[test]
fn an_unchanged_order_writes_nothing_and_an_empty_order_clears_membership() {
    let initiative = initiative();
    let projects = [5, 6, 7].map(|n| Project {
        project_id: id(n),
        ..project()
    });
    let apply = |ids: &[u32]| {
        organize_work(
            &context(),
            &set_projects(ids),
            OrganizationReads {
                initiative: Some(&initiative),
                projects: &projects,
                ..Default::default()
            },
        )
        .unwrap()
    };

    let unchanged = apply(&[5, 6, 7]);
    assert_eq!(unchanged.answer, RuleAnswer::Unchanged);
    assert!(unchanged.batch.statements.is_empty());
    let cleared = apply(&[]);
    assert_eq!(cleared.batch.statements.len(), 4);
    for (row, project) in cleared.batch.statements.iter().zip(&projects) {
        assert!(
            row.statement
                .sql
                .starts_with("DELETE FROM workspace_initiative_projects")
        );
        assert_eq!(row.statement.args[0], text(&initiative.initiative_id));
        assert_eq!(row.statement.args[1], text(&project.project_id));
    }
}
