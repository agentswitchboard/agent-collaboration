//! `workspace-collaboration/DEL-04` V6 on either host: a production-history
//! 0001..=0027 Central store holding workspaces, reopened onto 0001..=0028.
//! 0028 guesses no member; each pre-0028 workspace stays closed to people
//! until an Org Owner adopts it with `JoinWorkspaceAsOwner`; a damaged
//! membership row fails loudly with `corrupt(...)` and an exhausted
//! `MembershipGeneration` fails closed, never filtered or overflowed.
use central_link_protocol::person_link_rpc::{
    CallerWorkspaceMembership, OrganizationWorkspacePage, WorkspaceMembershipRefusal,
    WorkspaceMembershipReply, WorkspaceMembershipRequest,
};
use central_storage::{
    GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement, StoreFailure,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::workspace_membership::WorkspaceRole;

use crate::ConformanceResult as Result;
use crate::signin_fixtures::{Person, fresh_request_id};
use crate::workspace_membership_schema_fixture::membership_schema_expectations;

/// Each applied migration's version and checksum, in order.
pub const MIGRATION_LEDGER: &str =
    "SELECT version, hex(checksum) FROM _sqlx_migrations ORDER BY version";

mod damaged_rows;
use damaged_rows::{check_damaged_rows_fail_loudly, check_exhausted_generation_fails_closed};

const WORKSPACE_MEMBERSHIP: &str = "workspaceMembership";

/// The organization's Central store after the host reopened it onto 0028,
/// with its link served and the fixture people's floors stored: the Owner
/// (revision 4) and an ordinary member (revision 1).
pub trait UpgradedCentral {
    fn organization(&self) -> &str;
    fn now_seconds(&self) -> i64;
    fn read(
        &self,
        sql: &'static str,
        args: Vec<SqlValue>,
    ) -> impl Future<Output = Result<ReadOutcome>>;
    /// Applies one fixture statement, which must touch `rows` rows.
    fn write(&self, statement: GuardedStatement) -> impl Future<Output = Result<()>>;
    /// Central's own scoped membership read for `person`, run on the host.
    fn active_workspace_roles(
        &self,
        person: &PersonId,
    ) -> impl Future<Output = Result<std::result::Result<Vec<(WorkspaceId, WorkspaceRole)>, StoreFailure>>>;
    /// One typed person-link call; its `result`.
    fn person_call(
        &self,
        person: &Person,
        call: &'static str,
        body: Value,
    ) -> impl Future<Output = Result<Value>>;
}

/// What the host knows about the store it upgraded.
pub struct UpgradeFacts<'facts> {
    /// [`MIGRATION_LEDGER`] read from the 0001..=0027 store before the reopen.
    pub ledger_before: &'facts ReadOutcome,
    /// How many migrations the host's current migrator holds.
    pub migrations_now: usize,
    /// The workspaces seeded under 0027, in id order.
    pub workspaces: [&'facts str; 2],
}

pub async fn check_membership_upgrade(
    central: &impl UpgradedCentral,
    facts: UpgradeFacts<'_>,
) -> Result<()> {
    check_clean_upgrade(central, &facts).await?;
    let [release, research] = facts.workspaces.map(str::parse::<WorkspaceId>);
    let (release, research) = (release?, research?);
    let owner = Person::witnessing_owner(central.organization(), central.now_seconds())?;
    let member = Person::member(central.organization(), central.now_seconds())?;
    check_closed_until_adopted(central, &owner, &member, &release, &research).await?;
    check_damaged_rows_fail_loudly(central, &owner, &member, &release).await?;
    check_exhausted_generation_fails_closed(central, &owner, &release, &research).await
}

/// 0028 is appended after the untouched 0027 history, has its full shape, and
/// adds no member, event or approval for the workspaces already stored.
async fn check_clean_upgrade(
    central: &impl UpgradedCentral,
    facts: &UpgradeFacts<'_>,
) -> Result<()> {
    let ledger = central.read(MIGRATION_LEDGER, vec![]).await?;
    let before = facts.ledger_before.rows.as_slice();
    if before.len() != 27
        || ledger.rows.len() != facts.migrations_now
        || ledger.rows.get(..27) != Some(before)
        || ledger.rows.get(27).and_then(|row| row.first()) != Some(&integer(28)?)
    {
        return Err(format!("0028 did not extend 0027: {before:?} -> {:?}", ledger.rows).into());
    }
    for (sql, expected) in membership_schema_expectations() {
        let observed = central.read(sql, vec![]).await?.rows;
        if observed != expected {
            return Err(
                format!("upgraded 0028 shape differs: {observed:?} != {expected:?}").into(),
            );
        }
    }
    expect_rows(
        central,
        "SELECT (SELECT COUNT(*) FROM workspace_members),(SELECT COUNT(*) FROM workspace_member_events),(SELECT COUNT(*) FROM durable_action_approvals),(SELECT COUNT(*) FROM workspace_governance_events)",
        vec![],
        vec![vec![integer(0)?, integer(0)?, integer(0)?, integer(0)?]],
        "0028 backfilled governance rows",
    )
    .await?;
    expect_rows(
        central,
        "SELECT workspace_id,state FROM directory_workspaces ORDER BY workspace_id",
        vec![],
        facts
            .workspaces
            .iter()
            .map(|workspace| vec![text(workspace), text("active")])
            .collect(),
        "the pre-0028 workspaces changed",
    )
    .await
}

/// Nobody acts in, or sees inside, a pre-0028 workspace until an Org Owner
/// adopts it; adopting one opens only that one, to only that Owner.
async fn check_closed_until_adopted(
    central: &impl UpgradedCentral,
    owner: &Person,
    member: &Person,
    release: &WorkspaceId,
    research: &WorkspaceId,
) -> Result<()> {
    for person in [owner, member] {
        expect_roles(central, person, &[]).await?;
        for workspace in [release, research] {
            expect_not_member(central, person, workspace).await?;
        }
    }
    let not_member = CallerWorkspaceMembership::NotMember;
    expect_listed(
        central,
        owner,
        &[(release, not_member), (research, not_member)],
    )
    .await?;
    expect_listed(central, member, &[]).await?;
    let lookup = answered::<Value>(
        "lookupOrganizationWorkspace",
        central
            .person_call(
                member,
                "lookupOrganizationWorkspace",
                json!({"workspaceId": release}),
            )
            .await?,
    )?;
    if lookup != json!({"result": "absent"}) {
        return Err(format!("a pre-0028 workspace was visible to a member: {lookup}").into());
    }

    let adopted = membership(central, owner, join(central, release)?).await?;
    let WorkspaceMembershipReply::Member { membership: record } = &adopted else {
        return Err(format!("the Owner could not adopt a pre-0028 workspace: {adopted:?}").into());
    };
    if record.role != WorkspaceRole::WorkspaceManager || record.person_id.as_str() != owner.id {
        return Err(format!("adoption stored the wrong member: {record:?}").into());
    }
    expect_rows(
        central,
        "SELECT workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id FROM workspace_members",
        vec![],
        vec![vec![
            text(release),
            text(&owner.id),
            text("workspace_manager"),
            text("active"),
            integer(1)?,
            text("owner_self_join"),
            text(&owner.id),
            SqlValue::Null,
            SqlValue::Null,
        ]],
        "adoption wrote a different membership row",
    )
    .await?;
    expect_rows(
        central,
        "SELECT workspace_id,target_person_id,actor_person_id,action,origin,new_role FROM workspace_member_events",
        vec![],
        vec![vec![
            text(release),
            text(&owner.id),
            text(&owner.id),
            text("owner_self_joined"),
            text("owner_self_join"),
            text("workspace_manager"),
        ]],
        "adoption wrote a different membership event",
    )
    .await?;
    expect_roles(
        central,
        owner,
        &[(release, WorkspaceRole::WorkspaceManager)],
    )
    .await?;
    expect_roster(central, owner, release, 1).await?;
    expect_not_member(central, owner, research).await?;
    expect_listed(
        central,
        owner,
        &[
            (release, CallerWorkspaceMembership::ActiveManager),
            (research, not_member),
        ],
    )
    .await?;
    expect_roles(central, member, &[]).await?;
    expect_listed(central, member, &[]).await
}

async fn expect_roles(
    central: &impl UpgradedCentral,
    person: &Person,
    expected: &[(&WorkspaceId, WorkspaceRole)],
) -> Result<()> {
    let observed = central.active_workspace_roles(&person_id(person)?).await?;
    let expected: Vec<_> = expected
        .iter()
        .map(|(workspace, role)| ((*workspace).clone(), *role))
        .collect();
    if observed != Ok(expected.clone()) {
        return Err(format!("{}: roles {observed:?}, expected {expected:?}", person.id).into());
    }
    Ok(())
}

async fn expect_listed(
    central: &impl UpgradedCentral,
    person: &Person,
    expected: &[(&WorkspaceId, CallerWorkspaceMembership)],
) -> Result<()> {
    let page: OrganizationWorkspacePage = answered(
        "listOrganizationWorkspaces",
        central
            .person_call(person, "listOrganizationWorkspaces", list_body(central)?)
            .await?,
    )?;
    let observed: Vec<_> = page
        .workspaces
        .iter()
        .map(|entry| {
            (
                entry.workspace.workspace_id.clone(),
                entry.caller_membership,
            )
        })
        .collect();
    let expected: Vec<_> = expected
        .iter()
        .map(|(workspace, badge)| ((*workspace).clone(), *badge))
        .collect();
    if observed != expected || page.next.is_some() {
        return Err(format!("{}: listed {observed:?}, expected {expected:?}", person.id).into());
    }
    Ok(())
}

async fn expect_not_member(
    central: &impl UpgradedCentral,
    person: &Person,
    workspace: &WorkspaceId,
) -> Result<()> {
    let reply = membership(central, person, list_members_request(workspace)?).await?;
    match reply {
        WorkspaceMembershipReply::Refused {
            reason: WorkspaceMembershipRefusal::NotMember {},
        } => Ok(()),
        other => Err(format!("{} saw inside {workspace}: {other:?}", person.id).into()),
    }
}

async fn expect_roster(
    central: &impl UpgradedCentral,
    manager: &Person,
    workspace: &WorkspaceId,
    members: usize,
) -> Result<()> {
    match membership(central, manager, list_members_request(workspace)?).await? {
        WorkspaceMembershipReply::MembersPage {
            members: listed,
            next: None,
        } if listed.len() == members => Ok(()),
        other => Err(format!("roster of {workspace} was {other:?}, not {members} members").into()),
    }
}

async fn membership(
    central: &impl UpgradedCentral,
    person: &Person,
    request: WorkspaceMembershipRequest,
) -> Result<WorkspaceMembershipReply> {
    answered(
        WORKSPACE_MEMBERSHIP,
        central
            .person_call(person, WORKSPACE_MEMBERSHIP, serde_json::to_value(request)?)
            .await?,
    )
}

fn join(
    central: &impl UpgradedCentral,
    workspace: &WorkspaceId,
) -> Result<WorkspaceMembershipRequest> {
    Ok(WorkspaceMembershipRequest::JoinWorkspaceAsOwner {
        operation_id: fresh_request_id(central.now_seconds())?.parse()?,
        workspace_id: workspace.clone(),
    })
}

fn list_members_request(workspace: &WorkspaceId) -> Result<WorkspaceMembershipRequest> {
    Ok(WorkspaceMembershipRequest::ListMembers {
        workspace_id: workspace.clone(),
        after: None,
        limit: 10_u16.try_into()?,
    })
}

fn list_members(workspace: &WorkspaceId) -> Result<Value> {
    Ok(serde_json::to_value(list_members_request(workspace)?)?)
}

fn list_body(central: &impl UpgradedCentral) -> Result<Value> {
    Ok(json!({
        "operationId": fresh_request_id(central.now_seconds())?,
        "after": null,
        "limit": 10,
    }))
}

/// The answered body of a person-link `result`, decoded.
fn answered<T: DeserializeOwned>(call: &str, result: Value) -> Result<T> {
    let body = result
        .pointer("/reply/envelope/body")
        .cloned()
        .ok_or_else(|| format!("{call} was not answered: {result}"))?;
    Ok(serde_json::from_value(body)?)
}

/// The link refusal a person-link `result` carries, if it was refused.
fn link_refusal(result: &Value) -> Option<&str> {
    if result.get("kind").and_then(Value::as_str) != Some("refused") {
        return None;
    }
    result.pointer("/reason/kind").and_then(Value::as_str)
}

async fn expect_rows(
    central: &impl UpgradedCentral,
    sql: &'static str,
    args: Vec<SqlValue>,
    expected: Vec<Vec<SqlValue>>,
    failure: &str,
) -> Result<()> {
    let observed = central.read(sql, args).await?.rows;
    if observed != expected {
        return Err(format!("{failure}: {observed:?} != {expected:?}").into());
    }
    Ok(())
}

fn guarded(sql: &'static str, args: Vec<SqlValue>, rows: u64) -> GuardedStatement {
    GuardedStatement {
        statement: Statement { sql, args },
        expect: RowExpectation::Exactly(rows),
    }
}

fn person_id(person: &Person) -> Result<PersonId> {
    Ok(person.id.parse()?)
}

fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

fn integer(value: i64) -> Result<SqlValue> {
    Ok(SqlValue::Integer(value.try_into()?))
}
