//! The Owner who recorded a decision loses the workspace, then replays it
//! (`workspace-collaboration/DEL-04` V4, `data-and-access-spec` DA-R10).
use central_storage::{ReadOutcome, Statement, StoreFailure};
use serde_json::json;
use workspace_ids::{WorkLogEntryId, WorkspaceId};

use super::{CALL, Person, PersonApprovalRaceFixture, answer, proposal_state, text};
use crate::{ConformanceResult as Result, approval_link_scenarios::ApprovalLinkFixture};

/// The same Owner records successfully, leaves the workspace (another
/// manager stays), and replays the exact record: Central answers `notFound`,
/// byte-for-byte what a missing entry gets, and the proposal, the work log
/// entry and its effects are unchanged.
pub(super) async fn check_removed_owner_replay(
    fixture: &impl PersonApprovalRaceFixture,
    read_workspace: &impl AsyncFn(
        &WorkspaceId,
        Statement,
    ) -> std::result::Result<ReadOutcome, StoreFailure>,
    workspace: &WorkspaceId,
    entry_id: &WorkLogEntryId,
) -> Result<()> {
    let link = fixture.link();
    let organization = link.target()?.organization_id;
    let owner = Person::witnessing_owner(organization.as_str(), link.now_seconds())?;
    let mut person = fixture.connect_person(&owner).await?;
    let record = json!({"kind":"record","entryId":entry_id});
    assert_eq!(
        answer(person.call(CALL, organization.as_str(), &record).await?)?,
        json!({"kind":"recorded","entryId":entry_id}),
        "the member Owner's record succeeds before removal"
    );
    let snapshot = async || -> Result<_> {
        let entry = read_workspace(
            workspace,
            Statement {
                sql: "SELECT category,body,author,status,superseded_by_entry_id \
                      FROM workspace_work_log_entries WHERE entry_id=?1",
                args: vec![text(entry_id)],
            },
        )
        .await?
        .rows;
        let effects = read_workspace(
            workspace,
            Statement {
                sql: "SELECT (SELECT count(*) FROM workspace_work_log_tags WHERE entry_id=?1),
                             (SELECT count(*) FROM workspace_changes WHERE item_id=?1)",
                args: vec![text(entry_id)],
            },
        )
        .await?
        .rows;
        let proposal = link.read(proposal_state(entry_id)).await?.rows;
        Ok((entry, effects, proposal))
    };
    let before = snapshot().await?;
    assert_eq!(
        before.0.len(),
        1,
        "the recorded decision is in the work log"
    );
    assert_eq!(before.2.len(), 1, "the proposal is stored");

    person
        .leave_workspace(organization.as_str(), workspace.as_str())
        .await?;
    let hidden = person
        .call(CALL, organization.as_str(), &record)
        .await?
        .answer()?;
    let missing_entry = crate::signin_fixtures::fresh_request_id(link.now_seconds())?;
    let missing = person
        .call(
            CALL,
            organization.as_str(),
            &json!({"kind":"record","entryId":missing_entry}),
        )
        .await?
        .answer()?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&hidden)?,
        json!({"kind":"notFound"})
    );
    assert_eq!(
        hidden, missing,
        "the removed Owner's replay must answer exactly like a missing entry"
    );
    assert_eq!(snapshot().await?, before, "the replay changed stored state");
    Ok(())
}
