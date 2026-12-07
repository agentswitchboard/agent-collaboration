//! A Workspace Manager removed from a workspace loses every Person-link write
//! there at once, retained answers included (`workspace-collaboration/DEL-04`;
//! `data-and-access-spec` DA-R2, DA-R7; reviewer finding F8/V3).
//!
//! The member manages workspaces A and C. In A they propose a collaboration,
//! register a bot and let a machine in (then withdraw it), and each exact retry
//! replays the retained success. After the Owner removes them from A:
//! 1. `WorkspaceCollaboration`: a fresh Propose from A and the exact retained
//!    Propose are both refused `NotPermitted` at the link.
//! 2. `WorkspaceBot`: a fresh and the exact retained RegisterBot homed in A are
//!    refused `NotPermitted`; a revoke of A's bot answers like a missing bot.
//! 3. `SetMachineWorkspaceAllowance`: a fresh and the exact retained allow into
//!    A are refused `NotPermitted`.
//!
//! The owning rows are unchanged across every refusal. The same member, still
//! a manager of C, then makes each kind of write in C: the positive control.
use central_link_protocol::{
    CentralCall, CentralCallReply, LinkCallRefusal, TypedCallResult,
    person_link_rpc::{
        CreateOrganizationWorkspace, CreateOrganizationWorkspaceResult, MachineAllowanceState,
        SetMachineWorkspaceAllowance, SetMachineWorkspaceAllowanceRefusal,
        SetMachineWorkspaceAllowanceResult, WorkspaceCreateDescription, WorkspaceCreateName,
        WorkspaceMembershipReply, WorkspaceMembershipRequest,
    },
};
use central_storage::{ReadOutcome, Statement};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use reqwest_websocket::WebSocket;
use workspace_ids::{MachineId, WorkspaceId};
use workspace_model::workspace_bot_wire::{
    BotHarnessSubmission, WorkspaceBotAnswer, WorkspaceBotOperation, WorkspaceBotRefusal,
    WorkspaceBotResult,
};
use workspace_model::workspace_collaboration_wire::{
    WorkspaceCollaborationAnswer, WorkspaceCollaborationOperation, WorkspaceCollaborationResult,
};
use workspace_model::workspace_membership::WorkspaceRole;

use super::{
    PortableSessionFixture, install_owner_and_member_floors, member_with_fresh_2fa,
    owner_with_fresh_2fa,
    owner_witness::{membership_call, receive_person_result, send_person_call},
    uuid_key,
};
use crate::{ConformanceResult as Result, signin_fixtures::Person};

/// Every owning table a refused write could have touched, read in full.
const OWNING_TABLES: [&str; 11] = [
    "SELECT * FROM workspace_collaborations ORDER BY collaboration_id",
    "SELECT * FROM actor_workspace_bots ORDER BY bot_id",
    "SELECT * FROM actor_identities ORDER BY actor_id",
    "SELECT * FROM actor_persons ORDER BY actor_id",
    "SELECT * FROM runtime_request_log ORDER BY request_id",
    "SELECT * FROM login_machines ORDER BY machine_id",
    "SELECT * FROM login_machine_allowances ORDER BY allowance_id",
    "SELECT * FROM signin_change_records ORDER BY id",
    "SELECT * FROM workspace_members ORDER BY membership_id",
    "SELECT * FROM workspace_member_events ORDER BY event_id",
    "SELECT * FROM directory_workspaces ORDER BY workspace_id",
];

/// What the member's write in A left behind: one proposed collaboration, one
/// bot in A, a withdrawn allowance into A, and their removed membership.
const REMOVAL_FACTS: &str = "SELECT \
    (SELECT COUNT(*) FROM workspace_collaborations), \
    (SELECT COUNT(*) FROM actor_workspace_bots WHERE workspace_id = ?1), \
    (SELECT state FROM login_machine_allowances WHERE machine_id = ?2 AND workspace_id = ?1), \
    (SELECT state FROM workspace_members WHERE workspace_id = ?1 AND person_id = ?3)";

pub async fn run_removed_manager_write_refusals(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let machine = fixture.machine_a()?.machine_id;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut owner = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let removed_from = create_workspace(&mut owner, &org, "Removal A", 0x00f8_0101).await?;
    let peer = create_workspace(&mut owner, &org, "Removal B", 0x00f8_0103).await?;
    let control = create_workspace(&mut owner, &org, "Removal C", 0x00f8_0105).await?;
    let member_id = Person::member(org.as_str(), fixture.now_seconds())?.id;
    for (workspace, key) in [(&removed_from, 0x00f8_0111), (&control, 0x00f8_0113)] {
        let body = WorkspaceMembershipRequest::AddMember {
            operation_id: uuid_key(key).parse()?,
            workspace_id: workspace.clone(),
            target_person_id: member_id.parse()?,
            role: WorkspaceRole::WorkspaceManager,
        };
        let added = membership_call(&mut owner, &org, body, key + 1).await?;
        if !matches!(added, WorkspaceMembershipReply::Member { .. }) {
            return Err(format!("expected the member to manage {workspace}, got {added:?}").into());
        }
    }
    let mut person = member_with_fresh_2fa(&org, fixture.now_seconds())?;
    person.permissions.extend(
        [
            "workspaceAdmin:allowMachine",
            "workspaceAdmin:withdrawMachine",
        ]
        .map(str::to_owned),
    );
    let mut member = fixture.connect_person(&person, 300, 600).await?;

    // The active manager writes in A, and each exact retry replays its success.
    let propose_in_a = || propose(&org, 0x00f8_0201, &removed_from, &peer);
    let proposed = call(&mut member, propose_in_a()?, 0x00f8_0202).await?;
    if !matches!(
        collaboration(&proposed),
        Some(WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Proposed { .. }
        })
    ) {
        return Err(format!("expected the manager to propose from A, got {proposed:?}").into());
    }
    let register_in_a = || register(&org, 0x00f8_0211, &removed_from, "Removal bot");
    let registered = call(&mut member, register_in_a()?, 0x00f8_0212).await?;
    let Some(WorkspaceBotResult::Done {
        answer: WorkspaceBotAnswer::Registered { bot, .. },
    }) = bot_result(&registered)
    else {
        return Err(
            format!("expected the manager to register a bot in A, got {registered:?}").into(),
        );
    };
    let bot_in_a = bot.bot_id().clone();
    let allow_in_a = || {
        allowance(
            &org,
            0x00f8_0221,
            &machine,
            &removed_from,
            MachineAllowanceState::Active,
        )
    };
    let allowed = call(&mut member, allow_in_a()?, 0x00f8_0222).await?;
    if !matches!(allowance_result(&allowed), Some(SetMachineWorkspaceAllowanceResult::Applied { allowance }) if allowance.state == MachineAllowanceState::Active)
    {
        return Err(
            format!("expected the manager to allow the machine into A, got {allowed:?}").into(),
        );
    }
    for (request, retained, key) in [
        (propose_in_a()?, &proposed, 0x00f8_0203),
        (register_in_a()?, &registered, 0x00f8_0213),
        (allow_in_a()?, &allowed, 0x00f8_0223),
    ] {
        require_eq(
            "a replay before removal",
            &call(&mut member, request, key).await?,
            retained,
        )?;
    }
    // Withdrawn again, so a fresh allow after removal would be a real change.
    let withdraw = allowance(
        &org,
        0x00f8_0224,
        &machine,
        &removed_from,
        MachineAllowanceState::Withdrawn,
    )?;
    let withdrawn = call(&mut member, withdraw, 0x00f8_0225).await?;
    if !matches!(allowance_result(&withdrawn), Some(SetMachineWorkspaceAllowanceResult::Applied { allowance }) if allowance.state == MachineAllowanceState::Withdrawn)
    {
        return Err(format!(
            "expected the manager to withdraw the machine from A, got {withdrawn:?}"
        )
        .into());
    }

    // The Owner removes the member from A.
    let removal = WorkspaceMembershipRequest::RemoveMember {
        operation_id: uuid_key(0x00f8_0301).parse()?,
        workspace_id: removed_from.clone(),
        target_person_id: member_id.parse()?,
    };
    let removed = membership_call(&mut owner, &org, removal, 0x00f8_0302).await?;
    if !matches!(removed, WorkspaceMembershipReply::Removed { .. }) {
        return Err(format!("expected the member to be removed from A, got {removed:?}").into());
    }
    let facts = fixture
        .read(Statement {
            sql: REMOVAL_FACTS,
            args: vec![
                super::text(removed_from.as_str()),
                super::text(machine.as_str()),
                super::text(&member_id),
            ],
        })
        .await
        .map_err(|failure| format!("the removal facts: {failure}"))?
        .rows;
    let expected_facts = vec![vec![
        central_storage::SqlValue::Integer(1.try_into()?),
        central_storage::SqlValue::Integer(1.try_into()?),
        super::text("withdrawn"),
        super::text("removed"),
    ]];
    require_eq("the stored state after removal", &facts, &expected_facts)?;
    let before = owning_rows(fixture).await?;

    // Fresh and exact retained writes in A are refused, on all three surfaces.
    // Every arm is checked and every mismatch reported, so a broken guard
    // shows which of the fresh and retained arms it let through.
    let mut failures = Vec::new();
    let link_refused = TypedCallResult::Refused {
        reason: LinkCallRefusal::NotPermitted,
    };
    let fresh_propose = propose(&org, 0x00f8_0401, &removed_from, &control)?;
    let answer = call(&mut member, fresh_propose, 0x00f8_0402).await?;
    record_mismatch(
        &mut failures,
        "a fresh Propose from A",
        &answer,
        &link_refused,
    );
    let answer = call(&mut member, propose_in_a()?, 0x00f8_0403).await?;
    record_mismatch(
        &mut failures,
        "the retained Propose from A",
        &answer,
        &link_refused,
    );
    let fresh_register = register(&org, 0x00f8_0411, &removed_from, "Removal bot two")?;
    let answer = call(&mut member, fresh_register, 0x00f8_0412).await?;
    record_mismatch(
        &mut failures,
        "a fresh RegisterBot in A",
        &answer,
        &link_refused,
    );
    let answer = call(&mut member, register_in_a()?, 0x00f8_0413).await?;
    record_mismatch(
        &mut failures,
        "the retained RegisterBot in A",
        &answer,
        &link_refused,
    );
    // A bot in a workspace the caller left answers like a missing bot.
    let revoke = bot_call(
        &org,
        WorkspaceBotOperation::RevokeBot {
            request_id: uuid_key(0x00f8_0414).parse()?,
            bot_id: bot_in_a.clone(),
        },
    );
    let revoked = call(&mut member, revoke, 0x00f8_0415).await?;
    let hidden = WorkspaceBotResult::Refused {
        refusal: WorkspaceBotRefusal::BotNotFound { bot_id: bot_in_a },
    };
    record_mismatch(
        &mut failures,
        "a revoke of A's bot",
        &bot_result(&revoked),
        &Some(&hidden),
    );
    let not_permitted = SetMachineWorkspaceAllowanceResult::Refused {
        reason: SetMachineWorkspaceAllowanceRefusal::NotPermitted {},
    };
    let fresh_allow = allowance(
        &org,
        0x00f8_0421,
        &machine,
        &removed_from,
        MachineAllowanceState::Active,
    )?;
    let answer = call(&mut member, fresh_allow, 0x00f8_0422).await?;
    let expected = Some(&not_permitted);
    record_mismatch(
        &mut failures,
        "a fresh allow into A",
        &allowance_result(&answer),
        &expected,
    );
    let answer = call(&mut member, allow_in_a()?, 0x00f8_0423).await?;
    let retained = allowance_result(&answer);
    record_mismatch(
        &mut failures,
        "the retained allow into A",
        &retained,
        &expected,
    );
    let changed = changed_tables(&before, &owning_rows(fixture).await?);
    record_mismatch(
        &mut failures,
        "tables changed by the refusals",
        &changed,
        &Vec::new(),
    );
    if !failures.is_empty() {
        return Err(failures.join("\n").into());
    }

    // Positive control: the same member still writes in C.
    let proposed_in_c = call(
        &mut member,
        propose(&org, 0x00f8_0501, &control, &peer)?,
        0x00f8_0502,
    )
    .await?;
    if !matches!(
        collaboration(&proposed_in_c),
        Some(WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Proposed { .. }
        })
    ) {
        return Err(
            format!("expected the manager to propose from C, got {proposed_in_c:?}").into(),
        );
    }
    let registered_in_c = call(
        &mut member,
        register(&org, 0x00f8_0511, &control, "Control bot")?,
        0x00f8_0512,
    )
    .await?;
    if !matches!(bot_result(&registered_in_c), Some(WorkspaceBotResult::Done { answer: WorkspaceBotAnswer::Registered { bot, .. } }) if bot.workspace_id() == &control)
    {
        return Err(format!(
            "expected the manager to register a bot in C, got {registered_in_c:?}"
        )
        .into());
    }
    let allow_in_c = allowance(
        &org,
        0x00f8_0521,
        &machine,
        &control,
        MachineAllowanceState::Active,
    )?;
    let allowed_in_c = call(&mut member, allow_in_c, 0x00f8_0522).await?;
    if !matches!(allowance_result(&allowed_in_c), Some(SetMachineWorkspaceAllowanceResult::Applied { allowance }) if allowance.workspace_id == control && allowance.state == MachineAllowanceState::Active)
    {
        return Err(format!(
            "expected the manager to allow the machine into C, got {allowed_in_c:?}"
        )
        .into());
    }
    if owning_rows(fixture).await? == before {
        return Err("the control writes in C left no owning row".into());
    }
    drop(member);
    drop(owner);
    Ok(())
}

/// The Owner creates a workspace, which they then manage.
async fn create_workspace(
    owner: &mut WebSocket,
    org: &OrganizationId,
    name: &str,
    key: u32,
) -> Result<WorkspaceId> {
    let request = CentralCall::CreateOrganizationWorkspace(Envelope {
        target: org.clone(),
        body: CreateOrganizationWorkspace {
            operation_id: uuid_key(key).parse()?,
            name: WorkspaceCreateName::try_from(name.to_owned())?,
            description: WorkspaceCreateDescription::try_from(String::new())?,
        },
    });
    match call(owner, request, key + 1).await? {
        TypedCallResult::Answered {
            reply:
                CentralCallReply::CreateOrganizationWorkspace(Envelope {
                    body: CreateOrganizationWorkspaceResult::Created { workspace },
                    ..
                }),
        } => Ok(workspace.workspace_id),
        other => Err(format!("expected {name} to be created, got {other:?}").into()),
    }
}

/// One Person call and its correlated result, whether answered or refused.
async fn call(
    socket: &mut WebSocket,
    request: CentralCall,
    corr_key: u32,
) -> Result<TypedCallResult<CentralCallReply>> {
    let correlation = send_person_call(socket, request, corr_key).await?;
    receive_person_result(socket, &correlation, "removed manager write reply").await
}

fn propose(
    org: &OrganizationId,
    key: u32,
    proposing: &WorkspaceId,
    peer: &WorkspaceId,
) -> Result<CentralCall> {
    Ok(CentralCall::WorkspaceCollaboration(Envelope {
        target: org.clone(),
        body: WorkspaceCollaborationOperation::Propose {
            request_id: uuid_key(key).parse()?,
            proposing_workspace_id: proposing.clone(),
            peer_workspace_id: peer.clone(),
        },
    }))
}

fn register(org: &OrganizationId, key: u32, home: &WorkspaceId, name: &str) -> Result<CentralCall> {
    Ok(bot_call(
        org,
        WorkspaceBotOperation::RegisterBot {
            request_id: uuid_key(key).parse()?,
            home_workspaces: vec![home.clone()],
            display_name: name.to_owned().try_into()?,
            harness_kind: BotHarnessSubmission::OssHarness,
        },
    ))
}

fn bot_call(org: &OrganizationId, operation: WorkspaceBotOperation) -> CentralCall {
    CentralCall::WorkspaceBot(Envelope {
        target: org.clone(),
        body: operation,
    })
}

fn allowance(
    org: &OrganizationId,
    key: u32,
    machine: &MachineId,
    workspace: &WorkspaceId,
    state: MachineAllowanceState,
) -> Result<CentralCall> {
    Ok(CentralCall::SetMachineWorkspaceAllowance(Envelope {
        target: org.clone(),
        body: SetMachineWorkspaceAllowance {
            operation_id: uuid_key(key).parse()?,
            machine_id: machine.clone(),
            workspace_id: workspace.clone(),
            state,
        },
    }))
}

fn collaboration(
    result: &TypedCallResult<CentralCallReply>,
) -> Option<&WorkspaceCollaborationResult> {
    match result {
        TypedCallResult::Answered {
            reply: CentralCallReply::WorkspaceCollaboration(Envelope { body, .. }),
        } => Some(body.as_ref()),
        _ => None,
    }
}

fn bot_result(result: &TypedCallResult<CentralCallReply>) -> Option<&WorkspaceBotResult> {
    match result {
        TypedCallResult::Answered {
            reply: CentralCallReply::WorkspaceBot(Envelope { body, .. }),
        } => Some(body.as_ref()),
        _ => None,
    }
}

fn allowance_result(
    result: &TypedCallResult<CentralCallReply>,
) -> Option<&SetMachineWorkspaceAllowanceResult> {
    match result {
        TypedCallResult::Answered {
            reply: CentralCallReply::SetMachineWorkspaceAllowance(Envelope { body, .. }),
        } => Some(body),
        _ => None,
    }
}

async fn owning_rows(fixture: &impl PortableSessionFixture) -> Result<Vec<ReadOutcome>> {
    let mut tables = Vec::with_capacity(OWNING_TABLES.len());
    for sql in OWNING_TABLES {
        tables.push(
            fixture
                .read(Statement {
                    sql,
                    args: Vec::new(),
                })
                .await
                .map_err(|failure| format!("{sql}: {failure}"))?,
        );
    }
    Ok(tables)
}

/// The owning-table reads whose full rows differ between two snapshots.
fn changed_tables(before: &[ReadOutcome], after: &[ReadOutcome]) -> Vec<&'static str> {
    OWNING_TABLES
        .iter()
        .zip(before.iter().zip(after))
        .filter(|(_, (was, now))| was != now)
        .map(|(sql, _)| *sql)
        .collect()
}

fn record_mismatch<Value: PartialEq + std::fmt::Debug>(
    failures: &mut Vec<String>,
    label: &str,
    actual: &Value,
    expected: &Value,
) {
    if actual != expected {
        failures.push(format!("{label}: got {actual:?}, expected {expected:?}"));
    }
}

fn require_eq<Value: PartialEq + std::fmt::Debug>(
    label: &str,
    actual: &Value,
    expected: &Value,
) -> Result<()> {
    if actual != expected {
        return Err(format!("{label}: got {actual:?}, expected {expected:?}").into());
    }
    Ok(())
}
