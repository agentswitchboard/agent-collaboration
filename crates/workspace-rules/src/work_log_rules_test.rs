use super::{WorkLogReads, change_work_log};
use crate::CallerKind;
use crate::fixtures::{context, deliverable, id, project};
use central_storage::SqlValue;
use workspace_model::{
    Deliverable, ItemRef, RefusalReason, TrailTag, TrailText, WorkLogCategory, WorkLogCommand,
    WorkLogEntry, WorkLogStanding,
};

fn add(category: WorkLogCategory) -> WorkLogCommand {
    WorkLogCommand::Add {
        entry_id: id(10),
        project_id: id(5),
        body: TrailText::try_from("Chose the outbox for posts".to_owned()).unwrap(),
        tags: vec![TrailTag::try_from("decision".to_owned()).unwrap()],
        category,
        supersedes: None,
        deliverable_id: None,
    }
}

fn superseding(category: WorkLogCategory, old: u32) -> WorkLogCommand {
    let WorkLogCommand::Add {
        entry_id,
        project_id,
        body,
        tags,
        deliverable_id,
        ..
    } = add(category);
    WorkLogCommand::Add {
        entry_id,
        project_id,
        body,
        tags,
        category,
        supersedes: Some(id(old)),
        deliverable_id,
    }
}

fn entry(
    value: u32,
    project: u32,
    category: WorkLogCategory,
    standing: WorkLogStanding,
) -> WorkLogEntry {
    WorkLogEntry {
        entry_id: id(value),
        project_id: id(project),
        author: id(2),
        body: TrailText::try_from("An earlier entry".to_owned()).unwrap(),
        tags: vec![],
        category,
        standing,
        deliverable_id: None,
    }
}

fn reads<'a>(
    superseded: Option<&'a WorkLogEntry>,
    deliverable: Option<&'a Deliverable>,
) -> WorkLogReads<'a> {
    static PROJECT: std::sync::OnceLock<workspace_model::Project> = std::sync::OnceLock::new();
    static TAGS: std::sync::OnceLock<Vec<workspace_model::WorkLogTagId>> =
        std::sync::OnceLock::new();
    WorkLogReads {
        project: Some(PROJECT.get_or_init(project)),
        superseded,
        deliverable,
        tag_ids: TAGS.get_or_init(|| vec![id(11)]),
    }
}

fn person() -> crate::WriteContext {
    crate::WriteContext {
        caller: CallerKind::Person,
        ..context()
    }
}

#[test]
fn an_entry_is_one_insert_in_its_category_as_current_then_its_tags_and_one_change() {
    // Act
    let plan = change_work_log(&context(), &add(WorkLogCategory::Log), reads(None, None)).unwrap();

    // Assert
    let statements = &plan.batch.statements;
    assert_eq!(statements.len(), 3, "entry, tag, change row");
    assert_eq!(
        statements[0].statement.sql,
        "INSERT INTO workspace_work_log_entries (entry_id,project_id,author,body,category,status,superseded_by_entry_id,deliverable_id,created_at,updated_at,created_position) VALUES (?,?,?,?,?,'current',NULL,?,?,?,(SELECT COALESCE(MAX(position),0)+1 FROM workspace_changes))"
    );
    assert_eq!(
        statements[0].statement.args[4],
        SqlValue::Text("log".to_owned())
    );
    assert_eq!(
        statements[0].statement.args[5],
        SqlValue::Null,
        "no deliverable"
    );
    assert!(
        statements[1]
            .statement
            .sql
            .starts_with("INSERT INTO workspace_work_log_tags")
    );
}

#[test]
fn an_owner_decision_needs_a_person_and_an_agent_decision_does_not() {
    // Act
    let from_agent = change_work_log(
        &context(),
        &add(WorkLogCategory::DecisionOwner),
        reads(None, None),
    );
    let from_person = change_work_log(
        &person(),
        &add(WorkLogCategory::DecisionOwner),
        reads(None, None),
    );
    let agent_decision = change_work_log(
        &context(),
        &add(WorkLogCategory::DecisionAgent),
        reads(None, None),
    );

    // Assert
    assert_eq!(from_agent, Err(RefusalReason::OwnerDecisionNeedsPerson));
    assert_eq!(
        from_person.unwrap().batch.statements[0].statement.args[4],
        SqlValue::Text("decisionOwner".to_owned())
    );
    assert!(agent_decision.is_ok());
}

#[test]
fn a_supersede_inserts_the_new_entry_then_marks_the_old_one_superseded_by_it_in_one_batch() {
    // Arrange
    let old = entry(9, 5, WorkLogCategory::Log, WorkLogStanding::Current {});

    // Act
    let plan = change_work_log(
        &context(),
        &superseding(WorkLogCategory::DecisionAgent, 9),
        reads(Some(&old), None),
    )
    .unwrap();

    // Assert
    let statements = &plan.batch.statements;
    assert!(
        statements[0]
            .statement
            .sql
            .starts_with("INSERT INTO workspace_work_log_entries")
    );
    assert_eq!(
        statements[1].statement.sql,
        "UPDATE workspace_work_log_entries SET status='superseded',superseded_by_entry_id=?,updated_at=? WHERE entry_id=? AND status='current'"
    );
    assert_eq!(
        statements[1].statement.args[0],
        SqlValue::Text(id::<String>(10))
    );
    assert_eq!(
        statements[1].statement.args[2],
        SqlValue::Text(id::<String>(9))
    );
}

#[test]
fn each_broken_supersede_rule_is_refused_with_its_own_reason() {
    // Arrange
    let owner_decision = entry(
        9,
        5,
        WorkLogCategory::DecisionOwner,
        WorkLogStanding::Current {},
    );
    let superseded = entry(
        9,
        5,
        WorkLogCategory::Log,
        WorkLogStanding::Superseded { by: id(8) },
    );
    let elsewhere = entry(9, 6, WorkLogCategory::Log, WorkLogStanding::Current {});
    let agent = WorkLogCategory::DecisionAgent;

    // Act / Assert
    assert_eq!(
        change_work_log(
            &person(),
            &superseding(agent, 9),
            reads(Some(&owner_decision), None)
        ),
        Err(RefusalReason::OwnerDecisionSupersededOnlyByOwner { entry_id: id(9) })
    );
    assert!(
        change_work_log(
            &person(),
            &superseding(WorkLogCategory::DecisionOwner, 9),
            reads(Some(&owner_decision), None)
        )
        .is_ok(),
        "an owner decision supersedes an owner decision"
    );
    assert_eq!(
        change_work_log(
            &context(),
            &superseding(agent, 9),
            reads(Some(&superseded), None)
        ),
        Err(RefusalReason::WorkLogEntryAlreadySuperseded { entry_id: id(9) })
    );
    assert_eq!(
        change_work_log(
            &context(),
            &superseding(agent, 9),
            reads(Some(&elsewhere), None)
        ),
        Err(RefusalReason::OutsideProject {
            item: ItemRef::WorkLogEntry(id(9)),
            project_id: id(5),
        })
    );
    assert_eq!(
        change_work_log(&context(), &superseding(agent, 9), reads(None, None)),
        Err(RefusalReason::NotFound {
            item: ItemRef::WorkLogEntry(id(9)),
        })
    );
}

#[test]
fn a_deliverable_must_be_one_of_the_entry_s_project() {
    // Arrange
    let with_deliverable = |value: u32| {
        let WorkLogCommand::Add {
            entry_id,
            project_id,
            body,
            tags,
            category,
            supersedes,
            ..
        } = add(WorkLogCategory::Log);
        WorkLogCommand::Add {
            entry_id,
            project_id,
            body,
            tags,
            category,
            supersedes,
            deliverable_id: Some(id(value)),
        }
    };
    let ours = deliverable(20);
    let theirs = Deliverable {
        project_id: id(6),
        ..deliverable(21)
    };

    // Act
    let kept =
        change_work_log(&context(), &with_deliverable(20), reads(None, Some(&ours))).unwrap();

    // Assert
    assert_eq!(
        kept.batch.statements[0].statement.args[5],
        SqlValue::Text(id::<String>(20))
    );
    assert_eq!(
        change_work_log(
            &context(),
            &with_deliverable(21),
            reads(None, Some(&theirs))
        ),
        Err(RefusalReason::OutsideProject {
            item: ItemRef::Deliverable(id(21)),
            project_id: id(5),
        })
    );
    assert_eq!(
        change_work_log(&context(), &with_deliverable(22), reads(None, None)),
        Err(RefusalReason::NotFound {
            item: ItemRef::Deliverable(id(22)),
        })
    );
}
