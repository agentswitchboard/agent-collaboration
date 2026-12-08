//! What a signed-in person may see and do across workspaces, over the Tokio
//! host's real person link (`workspace-collaboration/DEL-04`;
//! `data-and-access-spec` DA-R1, DA-R2, DA-R9, DA-R10). The Owner creates two
//! workspaces and adds an organization Member to one as an operator; the
//! Member must never learn anything about the other.
use super::workspace_governance::call;
use super::{INSTALLATION, signed, start_fixture};
use central_link_protocol::{
    CentralCall, CentralCallReply, LinkCallRefusal, TypedCallResult,
    person_link_rpc::{
        CallerWorkspaceMembership, CreateOrganizationWorkspace, CreateOrganizationWorkspaceResult,
        ListOrganizationMachines, ListOrganizationWorkspaces, LookupOrganizationWorkspace,
        LookupOrganizationWorkspaceResult, MachineAllowanceState, OrganizationMachineStateFilter,
        SetMachineWorkspaceAllowance, SetMachineWorkspaceAllowanceRefusal,
        SetMachineWorkspaceAllowanceResult, WorkspaceCreateDescription, WorkspaceCreateName,
        WorkspaceJoinRequestOp, WorkspaceJoinRequestReply, WorkspaceMembershipReply,
        WorkspaceMembershipRequest,
    },
};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::person_link::{LinkRoute, client_link_bearer},
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use reqwest_websocket::{RequestBuilderExt, WebSocket};
use serde_json::json;
use workspace_ids::WorkspaceId;
use workspace_model::workspace_bot_wire::{
    BotHarnessSubmission, WorkspaceBotAnswer, WorkspaceBotOperation, WorkspaceBotRefusal,
    WorkspaceBotResult,
};
use workspace_model::workspace_collaboration_wire::{
    CollaborationPageLimit, WorkspaceCollaborationOperation,
};
use workspace_model::workspace_membership::WorkspaceRole;

const MISSING: &str = "019f0000-0000-7000-8000-00000000e9ff";

/// A person socket for `person` holding `extra` permissions on top of their own.
async fn open_as(
    client: &reqwest::Client,
    url: &str,
    mut person: signed::Person,
    extra: &[&str],
) -> Result<WebSocket> {
    person
        .permissions
        .extend(extra.iter().map(|permission| (*permission).to_owned()));
    let bearer = client_link_bearer(&person, LinkRoute::Cli, signed::NOW_SECONDS, 300, 600)?;
    Ok(client
        .get(url)
        .upgrade()
        .protocols(["switchboard.v1".to_owned(), format!("bearer.{bearer}")])
        .send()
        .await?
        .into_websocket()
        .await?)
}

/// The Owner's workspaces: the Member joins one as an operator, never the other.
struct Directory {
    org: OrganizationId,
    url: String,
    client: reqwest::Client,
    owner: WebSocket,
    joined: WorkspaceId,
    hidden: WorkspaceId,
}

const OWNER_EXTRA: [&str; 4] = [
    "workspace:joinAny",
    "workspace:discover",
    "workspaceAdmin:allowMachine",
    "workspaceAdmin:withdrawMachine",
];

async fn create(
    socket: &mut WebSocket,
    org: &OrganizationId,
    serial: u16,
    name: &str,
) -> Result<WorkspaceId> {
    match call(
        socket,
        serial,
        CentralCall::CreateOrganizationWorkspace(Envelope {
            target: org.clone(),
            body: CreateOrganizationWorkspace {
                operation_id: format!("019f0000-0000-7000-8000-00000000e{serial:03x}").parse()?,
                name: WorkspaceCreateName::try_from(name.to_owned())?,
                description: WorkspaceCreateDescription::try_from(String::new())?,
            },
        }),
    )
    .await?
    {
        TypedCallResult::Answered {
            reply:
                CentralCallReply::CreateOrganizationWorkspace(Envelope {
                    body: CreateOrganizationWorkspaceResult::Created { workspace },
                    ..
                }),
        } => Ok(workspace.workspace_id),
        other => Err(format!("create refused: {other:?}").into()),
    }
}

async fn directory(fixture: &super::Fixture) -> Result<Directory> {
    let org: OrganizationId = signed::ORGANIZATION.to_owned().try_into()?;
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    for floor in [
        json!({"kind":"organization","organizationId":signed::ORGANIZATION,"revision":3,"state":"active","permissionPolicyDigest":signed::POLICY}),
        json!({"kind":"person","organizationId":signed::ORGANIZATION,"personId":signed::OWNER,"subjectId":signed::OWNER_SUBJECT,"revision":4,"state":"active"}),
        json!({"kind":"person","organizationId":signed::ORGANIZATION,"personId":signed::MEMBER,"subjectId":signed::MEMBER_SUBJECT,"revision":1,"state":"active"}),
    ] {
        runtime
            .deliver_authorization_revision(&serde_json::from_value(floor)?)
            .await?;
    }
    let url = format!(
        "{}/ws/cli",
        fixture
            .url(fixture.organization_id.as_str())
            .strip_suffix("/link")
            .ok_or("link url")?
    );
    let client = fixture.client()?;
    let owner_person = signed::Person::owner(signed::ORGANIZATION, signed::NOW_SECONDS)?;
    let mut owner = open_as(&client, &url, owner_person, &OWNER_EXTRA).await?;
    let joined = create(&mut owner, &org, 0x101, "Joined").await?;
    let hidden = create(&mut owner, &org, 0x102, "Hidden").await?;
    let added = call(
        &mut owner,
        0x103,
        CentralCall::WorkspaceMembership(Envelope {
            target: org.clone(),
            body: WorkspaceMembershipRequest::AddMember {
                operation_id: "019f0000-0000-7000-8000-00000000e103".parse()?,
                workspace_id: joined.clone(),
                target_person_id: signed::MEMBER.parse()?,
                role: WorkspaceRole::WorkspaceOperator,
            },
        }),
    )
    .await?;
    if !matches!(&added, TypedCallResult::Answered { reply: CentralCallReply::WorkspaceMembership(Envelope { body, .. }) }
        if matches!(body.as_ref(), WorkspaceMembershipReply::Member { .. }))
    {
        return Err(format!("member not added: {added:?}").into());
    }
    Ok(Directory {
        org,
        url,
        client,
        owner,
        joined,
        hidden,
    })
}

async fn member(directory: &Directory, extra: &[&str]) -> Result<WebSocket> {
    let person = signed::Person::member(signed::ORGANIZATION, signed::NOW_SECONDS)?;
    open_as(&directory.client, &directory.url, person, extra).await
}

/// One page of the directory as `socket` sees it: ids and badges, and the cursor.
async fn page(
    socket: &mut WebSocket,
    org: &OrganizationId,
    serial: u16,
    after: Option<WorkspaceId>,
) -> Result<(
    Vec<(WorkspaceId, CallerWorkspaceMembership)>,
    Option<WorkspaceId>,
)> {
    match call(
        socket,
        serial,
        CentralCall::ListOrganizationWorkspaces(Envelope {
            target: org.clone(),
            body: ListOrganizationWorkspaces {
                operation_id: "019f0000-0000-7000-8000-00000000e1f0".parse()?,
                after,
                limit: 1u16.try_into()?,
            },
        }),
    )
    .await?
    {
        TypedCallResult::Answered {
            reply: CentralCallReply::ListOrganizationWorkspaces(Envelope { body, .. }),
        } => Ok((
            body.workspaces
                .into_iter()
                .map(|entry| (entry.workspace.workspace_id, entry.caller_membership))
                .collect(),
            body.next,
        )),
        other => Err(format!("list refused: {other:?}").into()),
    }
}

async fn lookup(
    socket: &mut WebSocket,
    org: &OrganizationId,
    serial: u16,
    workspace: &WorkspaceId,
) -> Result<LookupOrganizationWorkspaceResult> {
    match call(
        socket,
        serial,
        CentralCall::LookupOrganizationWorkspace(Envelope {
            target: org.clone(),
            body: LookupOrganizationWorkspace {
                workspace_id: workspace.clone(),
            },
        }),
    )
    .await?
    {
        TypedCallResult::Answered {
            reply: CentralCallReply::LookupOrganizationWorkspace(Envelope { body, .. }),
        } => Ok(body),
        other => Err(format!("lookup refused: {other:?}").into()),
    }
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Live socket answers are asserted while fixture errors propagate."
)]
#[tokio::test]
async fn the_directory_shows_a_member_only_joined_workspaces_and_badges_discoverers() -> Result<()>
{
    let fixture = start_fixture().await?;
    let observed = async {
        let mut dir = directory(&fixture).await?;
        let (org, joined, hidden) = (dir.org.clone(), dir.joined.clone(), dir.hidden.clone());
        let missing: WorkspaceId = MISSING.parse()?;
        use CallerWorkspaceMembership::{ActiveManager, ActiveOperator, JoinPending, NotMember};

        // A plain member pages only through the workspace they joined: the
        // hidden one never fills a page or leaves a cursor behind.
        let mut plain = member(&dir, &[]).await?;
        assert_eq!(page(&mut plain, &org, 0x110, None).await?, (vec![(joined.clone(), ActiveOperator)], None));
        // A hidden workspace looks up exactly like a missing one.
        let hidden_answer = lookup(&mut plain, &org, 0x111, &hidden).await?;
        assert_eq!(hidden_answer, LookupOrganizationWorkspaceResult::Absent {});
        assert_eq!(lookup(&mut plain, &org, 0x112, &missing).await?, hidden_answer);
        assert!(matches!(lookup(&mut plain, &org, 0x113, &joined).await?, LookupOrganizationWorkspaceResult::Found { workspace } if workspace.workspace_id == joined));

        // A discoverer sees every workspace, badged with their own membership.
        let mut discoverer = member(&dir, &["workspace:discover"]).await?;
        let (first, next) = page(&mut discoverer, &org, 0x120, None).await?;
        assert_eq!((first, next.clone()), (vec![(joined.clone(), ActiveOperator)], Some(joined.clone())));
        assert_eq!(page(&mut discoverer, &org, 0x121, next).await?, (vec![(hidden.clone(), NotMember)], None));
        assert!(matches!(lookup(&mut discoverer, &org, 0x122, &hidden).await?, LookupOrganizationWorkspaceResult::Found { .. }));
        // Asking to join badges the workspace until the request ends.
        let requested = call(
            &mut discoverer,
            0x123,
            CentralCall::WorkspaceJoinRequest(Envelope {
                target: org.clone(),
                body: WorkspaceJoinRequestOp::RequestJoin {
                    operation_id: "019f0000-0000-7000-8000-00000000e124".parse()?,
                    workspace_id: hidden.clone(),
                    requested_role: WorkspaceRole::WorkspaceOperator,
                    note: None,
                },
            }),
        )
        .await?;
        assert!(matches!(&requested, TypedCallResult::Answered { reply: CentralCallReply::WorkspaceJoinRequest(Envelope { body, .. }) }
            if matches!(body.as_ref(), WorkspaceJoinRequestReply::Requested { .. })), "{requested:?}");
        let (_, next) = page(&mut discoverer, &org, 0x125, None).await?;
        assert_eq!(page(&mut discoverer, &org, 0x126, next).await?, (vec![(hidden.clone(), JoinPending)], None));

        // The Owner created both, so manages both.
        let (first, next) = page(&mut dir.owner, &org, 0x130, None).await?;
        assert_eq!(first, vec![(joined, ActiveManager)]);
        assert_eq!(page(&mut dir.owner, &org, 0x131, next).await?, (vec![(hidden, ActiveManager)], None));
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

async fn set_allowance(
    socket: &mut WebSocket,
    org: &OrganizationId,
    serial: u16,
    workspace: &WorkspaceId,
    state: MachineAllowanceState,
) -> Result<SetMachineWorkspaceAllowanceResult> {
    match call(
        socket,
        serial,
        CentralCall::SetMachineWorkspaceAllowance(Envelope {
            target: org.clone(),
            body: SetMachineWorkspaceAllowance {
                operation_id: format!("019f0000-0000-7000-8000-00000000e{serial:03x}").parse()?,
                machine_id: INSTALLATION.parse()?,
                workspace_id: workspace.clone(),
                state,
            },
        }),
    )
    .await?
    {
        TypedCallResult::Answered {
            reply: CentralCallReply::SetMachineWorkspaceAllowance(Envelope { body, .. }),
        } => Ok(body),
        other => Err(format!("allowance call refused: {other:?}").into()),
    }
}

/// The machine's allowed workspaces as `socket` sees them, if it sees the machine.
async fn listed_allowances(
    socket: &mut WebSocket,
    org: &OrganizationId,
    serial: u16,
) -> Result<Option<Vec<WorkspaceId>>> {
    match call(
        socket,
        serial,
        CentralCall::ListOrganizationMachines(Envelope {
            target: org.clone(),
            body: ListOrganizationMachines {
                operation_id: "019f0000-0000-7000-8000-00000000e2f0".parse()?,
                after: None,
                limit: 100u16.try_into()?,
                state_filter: OrganizationMachineStateFilter::All,
            },
        }),
    )
    .await?
    {
        TypedCallResult::Answered {
            reply: CentralCallReply::ListOrganizationMachines(Envelope { body, .. }),
        } => Ok(body
            .machines
            .into_iter()
            .find(|machine| machine.machine_id.as_str() == INSTALLATION)
            .map(|machine| {
                machine
                    .allowed_workspaces
                    .into_iter()
                    .map(|allowance| allowance.workspace_id)
                    .collect()
            })),
        other => Err(format!("machine list refused: {other:?}").into()),
    }
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Live socket answers and owning-store rows are asserted while fixture errors propagate."
)]
#[tokio::test]
async fn managers_allow_machines_anyone_with_withdraw_can_withdraw_and_members_see_only_their_allowances()
-> Result<()> {
    let fixture = start_fixture().await?;
    let observed = async {
        let mut dir = directory(&fixture).await?;
        let (org, joined, hidden) = (dir.org.clone(), dir.joined.clone(), dir.hidden.clone());
        let applied = |state| move |answer: &SetMachineWorkspaceAllowanceResult| matches!(answer, SetMachineWorkspaceAllowanceResult::Applied { allowance } if allowance.state == state);
        let not_permitted = SetMachineWorkspaceAllowanceResult::Refused { reason: SetMachineWorkspaceAllowanceRefusal::NotPermitted {} };
        let runtime = fixture.host.central(&fixture.organization_id).await?;
        let generation = || async {
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(runtime.runtime().statement_host().read(Statement {
                sql: "SELECT allowance_generation FROM login_machine_allowances WHERE machine_id=? AND workspace_id=?",
                args: vec![SqlValue::Text(INSTALLATION.to_owned()), SqlValue::Text(hidden.as_str().to_owned())],
            }).await?.rows)
        };
        // The Owner manages both workspaces, so may let the machine into both.
        for (serial, workspace) in [(0x201, &joined), (0x202, &hidden)] {
            assert!(applied(MachineAllowanceState::Active)(&set_allowance(&mut dir.owner, &org, serial, workspace, MachineAllowanceState::Active).await?));
        }
        assert_eq!(generation().await?, vec![vec![SqlValue::Integer(1.try_into()?)]]);

        // An operator with both organization permissions: listing shows only
        // the joined allowance; letting a machine in needs management; the
        // organization's emergency withdraw needs no membership at all.
        let mut operator = member(&dir, &["workspaceAdmin:allowMachine", "workspaceAdmin:withdrawMachine"]).await?;
        assert_eq!(listed_allowances(&mut operator, &org, 0x210).await?, Some(vec![joined.clone()]));
        assert_eq!(set_allowance(&mut operator, &org, 0x211, &joined, MachineAllowanceState::Active).await?, not_permitted);
        assert!(applied(MachineAllowanceState::Withdrawn)(&set_allowance(&mut operator, &org, 0x212, &hidden, MachineAllowanceState::Withdrawn).await?));
        assert_eq!(set_allowance(&mut operator, &org, 0x213, &hidden, MachineAllowanceState::Active).await?, not_permitted);
        // Every transition advances the generation, so withdraw then re-allow
        // fences grants issued before the withdrawal.
        assert!(applied(MachineAllowanceState::Active)(&set_allowance(&mut dir.owner, &org, 0x214, &hidden, MachineAllowanceState::Active).await?));
        assert_eq!(generation().await?, vec![vec![SqlValue::Integer(3.try_into()?)]]);

        // Without an allowance in a joined workspace, the machine is hidden.
        assert!(applied(MachineAllowanceState::Withdrawn)(&set_allowance(&mut dir.owner, &org, 0x215, &joined, MachineAllowanceState::Withdrawn).await?));
        assert_eq!(listed_allowances(&mut operator, &org, 0x216).await?, None);
        let full = listed_allowances(&mut dir.owner, &org, 0x217).await?.ok_or("owner sees the machine")?;
        assert!(full.contains(&hidden) && !full.contains(&joined), "{full:?}");
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

async fn bot(
    socket: &mut WebSocket,
    org: &OrganizationId,
    serial: u16,
    operation: WorkspaceBotOperation,
) -> Result<TypedCallResult<CentralCallReply>> {
    call(
        socket,
        serial,
        CentralCall::WorkspaceBot(Envelope {
            target: org.clone(),
            body: operation,
        }),
    )
    .await
}

fn bot_result(reply: TypedCallResult<CentralCallReply>) -> Result<WorkspaceBotResult> {
    match reply {
        TypedCallResult::Answered {
            reply: CentralCallReply::WorkspaceBot(Envelope { body, .. }),
        } => Ok(*body),
        other => Err(format!("bot call refused at the link: {other:?}").into()),
    }
}

async fn register(
    socket: &mut WebSocket,
    org: &OrganizationId,
    serial: u16,
    home: &WorkspaceId,
) -> Result<workspace_ids::WorkspaceBotId> {
    let operation = WorkspaceBotOperation::RegisterBot {
        request_id: format!("019f0000-0000-7000-8000-00000000e{serial:03x}").parse()?,
        home_workspaces: vec![home.clone()],
        display_name: format!("Bot {serial}").try_into()?,
        harness_kind: BotHarnessSubmission::OssHarness,
    };
    match bot_result(bot(socket, org, serial, operation).await?)? {
        WorkspaceBotResult::Done {
            answer: WorkspaceBotAnswer::Registered { bot, .. },
        } => Ok(bot.bot_id().clone()),
        other => Err(format!("bot not registered: {other:?}").into()),
    }
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Live socket answers are asserted while fixture errors propagate."
)]
#[tokio::test]
async fn collaborations_and_bots_need_live_membership_and_hidden_bots_read_as_missing() -> Result<()>
{
    let fixture = start_fixture().await?;
    let observed = async {
        let mut dir = directory(&fixture).await?;
        let (org, joined, hidden) = (dir.org.clone(), dir.joined.clone(), dir.hidden.clone());
        let missing: WorkspaceId = MISSING.parse()?;
        let refused = TypedCallResult::Refused { reason: LinkCallRefusal::NotPermitted };
        let mut operator = member(&dir, &[]).await?;
        let list = |workspace: &WorkspaceId| CentralCall::WorkspaceCollaboration(Envelope {
            target: org.clone(),
            body: WorkspaceCollaborationOperation::List { workspace_id: workspace.clone(), state: None, limit: CollaborationPageLimit::default(), after_collaboration_id: None },
        });

        // Collaborations: reads need the workspace, writes its management.
        assert!(matches!(call(&mut operator, 0x301, list(&joined)).await?, TypedCallResult::Answered { .. }));
        assert_eq!(call(&mut operator, 0x302, list(&hidden)).await?, refused);
        assert_eq!(call(&mut operator, 0x303, list(&missing)).await?, refused);
        let propose = |serial: u16| -> Result<CentralCall> {
            Ok(CentralCall::WorkspaceCollaboration(Envelope {
                target: org.clone(),
                body: WorkspaceCollaborationOperation::Propose {
                    request_id: format!("019f0000-0000-7000-8000-00000000e{serial:03x}").parse()?,
                    proposing_workspace_id: joined.clone(),
                    peer_workspace_id: hidden.clone(),
                },
            }))
        };
        assert_eq!(call(&mut operator, 0x304, propose(0x304)?).await?, refused);
        assert!(matches!(call(&mut dir.owner, 0x305, propose(0x305)?).await?, TypedCallResult::Answered { .. }));

        // Bots: the Owner registers one in each workspace.
        let visible_bot = register(&mut dir.owner, &org, 0x310, &joined).await?;
        let hidden_bot = register(&mut dir.owner, &org, 0x311, &hidden).await?;
        let missing_bot: workspace_ids::WorkspaceBotId = "019f0000-0000-7000-8000-00000000e9fe".parse()?;
        let not_found = |bot_id: &workspace_ids::WorkspaceBotId| WorkspaceBotResult::Refused { refusal: WorkspaceBotRefusal::BotNotFound { bot_id: bot_id.clone() } };
        for (serial, bot_id) in [(0x320, &hidden_bot), (0x321, &missing_bot)] {
            let answer = bot_result(bot(&mut operator, &org, serial, WorkspaceBotOperation::GetBot { bot_id: bot_id.clone() }).await?)?;
            assert_eq!(answer, not_found(bot_id));
        }
        assert!(matches!(bot_result(bot(&mut operator, &org, 0x322, WorkspaceBotOperation::GetBot { bot_id: visible_bot.clone() }).await?)?, WorkspaceBotResult::Done { .. }));
        let listed = |workspace: Option<WorkspaceId>| WorkspaceBotOperation::ListBots { workspace_id: workspace, state: None, limit: CollaborationPageLimit::default(), after_bot_id: None };
        let WorkspaceBotResult::Done { answer: WorkspaceBotAnswer::BotsListed { bots, .. } } = bot_result(bot(&mut operator, &org, 0x323, listed(None)).await?)? else {
            return Err("org-wide bot list".into());
        };
        assert_eq!(bots.iter().map(|bot| bot.bot_id().clone()).collect::<Vec<_>>(), vec![visible_bot.clone()]);
        let hidden_list = bot_result(bot(&mut operator, &org, 0x324, listed(Some(hidden.clone()))).await?)?;
        let missing_list = bot_result(bot(&mut operator, &org, 0x325, listed(Some(missing))).await?)?;
        assert_eq!(hidden_list, missing_list);
        // Writes: a hidden bot is missing; a visible one needs management.
        let revoke = |serial: u16, bot_id: &workspace_ids::WorkspaceBotId| -> Result<WorkspaceBotOperation> {
            Ok(WorkspaceBotOperation::RevokeBot { request_id: format!("019f0000-0000-7000-8000-00000000e{serial:03x}").parse()?, bot_id: bot_id.clone() })
        };
        assert_eq!(bot_result(bot(&mut operator, &org, 0x330, revoke(0x330, &hidden_bot)?).await?)?, not_found(&hidden_bot));
        assert_eq!(bot(&mut operator, &org, 0x331, revoke(0x331, &visible_bot)?).await?, refused);
        let register_here = WorkspaceBotOperation::RegisterBot {
            request_id: "019f0000-0000-7000-8000-00000000e332".parse()?,
            home_workspaces: vec![joined.clone()],
            display_name: "Operator bot".to_owned().try_into()?,
            harness_kind: BotHarnessSubmission::OssHarness,
        };
        assert_eq!(bot(&mut operator, &org, 0x332, register_here).await?, refused);
        // The hidden bot is still active: the refused revoke changed nothing.
        assert!(matches!(bot_result(bot(&mut dir.owner, &org, 0x333, WorkspaceBotOperation::GetBot { bot_id: hidden_bot }).await?)?,
            WorkspaceBotResult::Done { answer: WorkspaceBotAnswer::Bot { bot } } if bot.state() == workspace_model::workspace_bot_wire::WorkspaceBotState::Active));
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}
