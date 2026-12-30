//! A recorded owner decision has two durable copies of the text.
use central_link_protocol::{
    LinkCallRefusal, TypedCallResult,
    person_link_rpc::{PersonDeleteWorkLogText, PersonDeleteWorkLogTextRpc},
};
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use serde_json::{Value, json};
use workspace_ids::{WorkLogEntryId, WorkspaceId};
use workspace_model::{ItemRef, ItemView, WorkspaceAnswer, WorkspaceOperation, WorkspaceResult};

use super::{
    Person, PersonApprovalRaceFixture, propose_owner_decision_for_cli, publish_person_floors,
};
use crate::{
    ConformanceResult as Result, approval_link_scenarios::ApprovalLinkFixture,
    session_actor_history_scenario::workspace_call, session_admission_scenarios::bind,
    session_link_scenarios::call, signin_fixtures::approval_socket::SocketApprovalReply,
};

const RECORD: &str = "recordOwnerDecision";
const DELETE: &str = "personDeleteWorkLogText";

fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

fn answer(reply: SocketApprovalReply) -> Result<Value> {
    Ok(serde_json::from_slice(&reply.answer()?)?)
}

#[derive(Debug, PartialEq)]
struct DecisionSnapshot {
    body: SqlValue,
    deleted_at: SqlValue,
    deleted_by: SqlValue,
    retained: Vec<SqlValue>,
    draft: Value,
}

async fn read_draft(
    link: &impl ApprovalLinkFixture,
    workspace: &WorkspaceId,
    entry_id: &WorkLogEntryId,
) -> Result<Value> {
    let result = link.read(Statement {
        sql: "SELECT draft_json FROM approval_owner_decision_proposals WHERE entry_id=?1 AND workspace_id=?2",
        args: vec![text(entry_id), text(workspace)],
    }).await?;
    let [row] = result.rows.as_slice() else {
        return Err("expected exactly one decision proposal".into());
    };
    let [SqlValue::Text(draft)] = row.as_slice() else {
        return Err("expected a stored decision draft".into());
    };
    Ok(serde_json::from_str(draft)?)
}

pub async fn check_work_log_deletion(
    fixture: &impl PersonApprovalRaceFixture,
    read_workspace: impl AsyncFn(
        &WorkspaceId,
        Statement,
    ) -> std::result::Result<ReadOutcome, StoreFailure>,
) -> Result<()> {
    let link = fixture.link();
    let target = link.target()?;
    let organization = target.organization_id.as_str();
    let mut machine = link.connect().await?;
    let (workspace, entry_id) =
        propose_owner_decision_for_cli(&mut machine, &target.organization_id, &target.machine_id)
            .await?;
    let reader = bind(
        &mut machine,
        &target.organization_id,
        &target.machine_id,
        "work-log-reader",
    )
    .await?;
    publish_person_floors(fixture, organization).await?;
    let owner = Person::witnessing_owner(organization, link.now_seconds())?;
    let mut person = fixture.connect_person(&owner).await?;
    person
        .join_as_owner(organization, workspace.as_str())
        .await?;
    let record = json!({"kind":"record", "entryId":entry_id});
    let recorded = json!({"kind":"recorded", "entryId":entry_id});
    assert_eq!(
        answer(person.call(RECORD, organization, &record).await?)?,
        recorded
    );

    let snapshot = async || -> Result<_> {
        let entry = read_workspace(&workspace, Statement {
            sql: "SELECT body, text_deleted_at, text_deleted_by_person_id, category, status, project_id,
                         author, created_at, superseded_by_entry_id, deliverable_id,
                         (SELECT count(*) FROM workspace_work_log_tags WHERE entry_id=?1 AND tag='decision') AS tags,
                         (SELECT count(*) FROM workspace_changes WHERE item_id=?1 AND change_kind='created') AS creations
                    FROM workspace_work_log_entries WHERE entry_id=?1",
            args: vec![text(&entry_id)],
        }).await?;
        let [row] = entry.rows.as_slice() else {
            return Err("expected exactly one retained work-log entry".into());
        };
        let [body, deleted_at, deleted_by, retained @ ..] = row.as_slice() else {
            return Err("missing work-log text or deletion audit columns".into());
        };
        Ok(DecisionSnapshot {
            body: body.clone(),
            deleted_at: deleted_at.clone(),
            deleted_by: deleted_by.clone(),
            retained: retained.to_vec(),
            draft: read_draft(link, &workspace, &entry_id).await?,
        })
    };
    let before = snapshot().await?;
    let original = "Record the decision from the approval CLI";
    assert_eq!(before.body, text(original));
    assert_eq!(before.deleted_at, SqlValue::Null);
    assert_eq!(before.deleted_by, SqlValue::Null);
    assert_eq!(before.draft.get("body"), Some(&json!(original)));
    let [category, status, .., tags, creations] = before.retained.as_slice() else {
        return Err("missing work-log structural columns".into());
    };
    assert_eq!(category, &text("decisionOwner"));
    assert_eq!(status, &text("current"));
    assert_eq!(tags, &SqlValue::Integer(1_i64.try_into()?));
    assert_eq!(creations, &SqlValue::Integer(1_i64.try_into()?));
    let request = PersonDeleteWorkLogText {
        workspace_id: workspace.clone(),
        entry_id: entry_id.clone(),
        confirm_permanent_delete: true,
    };
    let confirmed =
        json!({"workspaceId":workspace,"entryId":entry_id,"confirmPermanentDelete":true});
    assert_eq!(serde_json::to_value(&request)?, confirmed);
    let machine_reply =
        call::<PersonDeleteWorkLogTextRpc>(&mut machine, &target.organization_id, request).await?;
    assert_eq!(
        machine_reply,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        }
    );
    assert_eq!(snapshot().await?, before);

    let mut unconfirmed = confirmed.clone();
    *unconfirmed
        .get_mut("confirmPermanentDelete")
        .ok_or("missing confirmation field")? = json!(false);
    assert_eq!(
        answer(person.call(DELETE, organization, &unconfirmed).await?)?,
        json!({"result":"invalidInput"})
    );
    assert_eq!(snapshot().await?, before);
    // Keep the original signed-in Owner and socket. Only the live workspace
    // grant changes, including the reserved member preset.
    let set_role = async |role: &str| {
        link.fixture_write(Statement {
            sql: "UPDATE workspace_members SET role=?1 WHERE workspace_id=?2 AND person_id=?3 AND state='active'",
            args: vec![text(role), text(&workspace), text(&owner.id)],
        }).await
    };
    for role in ["workspace_operator", "workspace_member"] {
        set_role(role).await?;
        assert_eq!(
            person.call(DELETE, organization, &confirmed).await?,
            SocketApprovalReply::Refused {
                reason: "notPermitted".to_owned()
            },
            "{role}"
        );
        assert_eq!(snapshot().await?, before);
    }
    set_role("workspace_manager").await?;
    assert_eq!(
        answer(person.call(DELETE, organization, &confirmed).await?)?,
        json!({"result":"deleted","entryId":entry_id})
    );
    let after = snapshot().await?;
    assert_eq!(after.body, text(""));
    let SqlValue::Text(deleted_at) = &after.deleted_at else {
        return Err("missing deletion timestamp".into());
    };
    assert_eq!(
        deleted_at
            .parse::<workspace_model::Timestamp>()?
            .timestamp(),
        link.now_seconds()
    );
    assert_eq!(after.deleted_by, text(&owner.id));
    assert_eq!(after.retained, before.retained);
    let mut scrubbed = before.draft;
    *scrubbed.get_mut("body").ok_or("missing proposal text")? = json!("");
    assert_eq!(after.draft, scrubbed);

    let mut retry = fixture.connect_person(&owner).await?;
    // Recreate the boundary after the workspace commit but before the
    // proposal scrub. Repeating the confirmed call must finish both stores.
    link.fixture_write(Statement {
        sql: "UPDATE approval_owner_decision_proposals SET draft_json=json_set(draft_json,'$.body',?3)
              WHERE entry_id=?1 AND workspace_id=?2",
        args: vec![text(&entry_id), text(&workspace),text(original)],
    })
    .await?;
    assert_eq!(
        answer(retry.call(RECORD, organization, &record).await?)?,
        json!({"kind":"conflict"})
    );
    for _ in 0..2 {
        assert_eq!(
            answer(retry.call(DELETE, organization, &confirmed).await?)?,
            json!({"result":"deleted","entryId":entry_id})
        );
        assert_eq!(snapshot().await?, after);
    }
    for operation in [&record, &json!({"kind":"read", "entryId":entry_id})] {
        assert_eq!(
            answer(retry.call(RECORD, organization, operation).await?)?,
            recorded
        );
    }
    assert_eq!(snapshot().await?, after);
    let reply = workspace_call(
        &mut machine,
        0x7e90,
        &reader,
        &workspace,
        WorkspaceOperation::Show {
            item: ItemRef::WorkLogEntry(entry_id.clone()),
        },
    )
    .await?;
    let WorkspaceResult::Done(WorkspaceAnswer::Item {
        item: ItemView::WorkLogEntry(entry),
    }) = reply.result
    else {
        return Err("a deleted decision must remain readable as a tombstone".into());
    };
    assert_eq!(entry.entry_id, entry_id);
    assert_eq!(
        entry.body.as_str(),
        "[Text permanently deleted by workspace administrator]"
    );

    // A tombstone permits replay of the same decision only. Keep both bodies
    // empty and change one surviving draft field to catch blanket success.
    link.fixture_write(Statement {
        sql: "UPDATE approval_owner_decision_proposals SET draft_json=json_set(draft_json,'$.tags',json('[]'))
              WHERE entry_id=?1 AND workspace_id=?2",
        args: vec![text(&entry_id), text(&workspace)],
    })
    .await?;
    assert_eq!(
        answer(retry.call(RECORD, organization, &record).await?)?,
        json!({"kind":"conflict"})
    );
    Ok(())
}
