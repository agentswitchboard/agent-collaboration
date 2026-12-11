//! Person link routing for workspace governance (`workspace-collaboration/DEL-04`)
//! over the Tokio host's real WebSockets: the machine link refuses the calls,
//! another organization is a wrong target, and a person gets typed answers.
use super::{receive, send, signed, start_fixture};
use central_link_protocol::{
    CentralCall, CentralCallReply, CorrelationId, DataFrame, FrameDirection, LinkCallRefusal,
    LinkFrame, TypedCallResult, decode_text, encode_text,
    person_link_rpc::{
        CreateOrganizationWorkspace, CreateOrganizationWorkspaceResult, FieldPatch,
        UpdateOrgWorkspaceSettings, UpdateOrgWorkspaceSettingsReply, WorkspaceCreateDescription,
        WorkspaceCreateName, WorkspaceJoinRequestOp, WorkspaceJoinRequestReply,
        WorkspaceMembershipRefusal, WorkspaceMembershipReply, WorkspaceMembershipRequest,
    },
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    fixture_link_reader::read_fixture_frame,
    signin_fixtures::person_link::{LinkRoute, client_link_bearer},
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use futures_util::SinkExt;
use reqwest_websocket::{Message, RequestBuilderExt, WebSocket};
use serde_json::json;
use workspace_ids::WorkspaceId;
use workspace_model::workspace_membership::{MembershipAddedVia, WorkspaceRole};

/// One typed call on a person socket and its correlated answer.
pub(super) async fn call(
    socket: &mut WebSocket,
    serial: u16,
    request: CentralCall,
) -> Result<TypedCallResult<CentralCallReply>> {
    let correlation: CorrelationId =
        format!("019f0000-0000-7000-8000-0000000e{serial:04x}").parse()?;
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.clone(),
        request: Box::new(request),
    });
    socket
        .send(Message::Text(encode_text(
            &frame,
            FrameDirection::ToCentral,
        )?))
        .await?;
    let Some(message) = read_fixture_frame(socket, "governance reply").await? else {
        return Err("person socket closed before reply".into());
    };
    let Message::Text(text) = message? else {
        return Err("expected a text reply".into());
    };
    match decode_text(&text, FrameDirection::ToRouter)? {
        LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result,
        }) if correlation_id == correlation => Ok(*result),
        other => Err(format!("expected the correlated reply, got {other:?}").into()),
    }
}

async fn open(client: &reqwest::Client, url: &str, second_factor: bool) -> Result<WebSocket> {
    let mut owner = signed::Person::owner(signed::ORGANIZATION, signed::NOW_SECONDS)?;
    owner.permissions.extend(
        [
            "workspace:joinAny",
            "workspace:discover",
            "workspace:manageOrgSettings",
        ]
        .map(str::to_owned),
    );
    owner.second_factor_at = second_factor.then_some(signed::NOW_SECONDS - 30);
    let bearer = client_link_bearer(&owner, LinkRoute::Cli, signed::NOW_SECONDS, 300, 600)?;
    Ok(client
        .get(url)
        .upgrade()
        .protocols(["switchboard.v1".to_owned(), format!("bearer.{bearer}")])
        .send()
        .await?
        .into_websocket()
        .await?)
}

fn list_members(org: &OrganizationId, workspace: &WorkspaceId) -> Result<CentralCall> {
    Ok(CentralCall::WorkspaceMembership(Envelope {
        target: org.clone(),
        body: WorkspaceMembershipRequest::ListMembers {
            workspace_id: workspace.clone(),
            after: None,
            limit: 10u16.try_into()?,
        },
    }))
}

#[tokio::test]
async fn workspace_governance_calls_answer_people_and_refuse_machines() -> Result<()> {
    let fixture = start_fixture().await?;
    let observed = async {
        let org: OrganizationId = signed::ORGANIZATION.to_owned().try_into()?;
        let unknown: WorkspaceId = "019f0000-0000-7000-8000-00000000e999".parse()?;
        // The machine link never carries a person's governance call.
        let mut machine = fixture.connect().await?;
        let _welcome = receive(&mut machine).await?;
        let correlation: CorrelationId = "019f0000-0000-7000-8000-00000000e001".parse()?;
        send(
            &mut machine,
            &LinkFrame::Data(DataFrame::CallCentral {
                correlation_id: correlation.clone(),
                request: Box::new(list_members(&org, &unknown)?),
            }),
        )
        .await?;
        let expected = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id: correlation,
            result: Box::new(TypedCallResult::Refused { reason: LinkCallRefusal::NotPermitted }),
        });
        if receive(&mut machine).await? != expected {
            return Err("machine link answered a membership call".into());
        }
        drop(machine);

        let runtime = fixture.host.central(&fixture.organization_id).await?;
        for floor in [
            json!({"kind":"organization","organizationId":signed::ORGANIZATION,"revision":3,"state":"active","permissionPolicyDigest":signed::POLICY}),
            json!({"kind":"person","organizationId":signed::ORGANIZATION,"personId":signed::OWNER,"subjectId":signed::OWNER_SUBJECT,"revision":4,"state":"active"}),
        ] {
            runtime.deliver_authorization_revision(&serde_json::from_value(floor)?).await?;
        }
        let url = format!(
            "{}/ws/cli",
            fixture.url(fixture.organization_id.as_str()).strip_suffix("/link").ok_or("link url")?
        );
        let client = fixture.client()?;
        let mut owner = open(&client, &url, true).await?;
        let created = call(
            &mut owner,
            1,
            CentralCall::CreateOrganizationWorkspace(Envelope {
                target: org.clone(),
                body: CreateOrganizationWorkspace {
                    operation_id: "019f0000-0000-7000-8000-00000000e101".parse()?,
                    name: WorkspaceCreateName::try_from("Governed".to_owned())?,
                    description: WorkspaceCreateDescription::try_from(String::new())?,
                },
            }),
        )
        .await?;
        let TypedCallResult::Answered {
            reply: CentralCallReply::CreateOrganizationWorkspace(Envelope { body: CreateOrganizationWorkspaceResult::Created { workspace }, .. }),
        } = created
        else {
            return Err(format!("create refused: {created:?}").into());
        };
        // The creator is the first Workspace Manager.
        match call(&mut owner, 2, list_members(&org, &workspace.workspace_id)?).await? {
            TypedCallResult::Answered { reply: CentralCallReply::WorkspaceMembership(Envelope { body, .. }) }
                if matches!(body.as_ref(), WorkspaceMembershipReply::MembersPage { members, next: None }
                    if matches!(members.as_slice(), [creator] if creator.role == WorkspaceRole::WorkspaceManager
                        && creator.added_via == MembershipAddedVia::Creator)) => {}
            other => return Err(format!("expected the creator roster, got {other:?}").into()),
        }
        // An unknown workspace is `notMember`, typed, not a link refusal.
        match call(&mut owner, 3, list_members(&org, &unknown)?).await? {
            TypedCallResult::Answered { reply: CentralCallReply::WorkspaceMembership(Envelope { body, .. }) }
                if *body == (WorkspaceMembershipReply::Refused { reason: WorkspaceMembershipRefusal::NotMember {} }) => {}
            other => return Err(format!("expected notMember, got {other:?}").into()),
        }
        match call(
            &mut owner,
            4,
            CentralCall::UpdateOrgWorkspaceSettings(Envelope {
                target: org.clone(),
                body: UpdateOrgWorkspaceSettings {
                    operation_id: "019f0000-0000-7000-8000-00000000e102".parse()?,
                    workspace_id: workspace.workspace_id.clone(),
                    name: Some(WorkspaceCreateName::try_from("Governed Too".to_owned())?),
                    description: FieldPatch::Unchanged {},
                    target_state: None,
                },
            }),
        )
        .await?
        {
            TypedCallResult::Answered { reply: CentralCallReply::UpdateOrgWorkspaceSettings(Envelope { body: UpdateOrgWorkspaceSettingsReply::Updated { workspace }, .. }) }
                if workspace.name.as_str() == "Governed Too" => {}
            other => return Err(format!("expected the rename, got {other:?}").into()),
        }
        match call(
            &mut owner,
            5,
            CentralCall::WorkspaceJoinRequest(Envelope {
                target: org.clone(),
                body: WorkspaceJoinRequestOp::ListMyJoinRequests { after: None, limit: 10u16.try_into()? },
            }),
        )
        .await?
        {
            TypedCallResult::Answered { reply: CentralCallReply::WorkspaceJoinRequest(Envelope { body, .. }) }
                if matches!(body.as_ref(), WorkspaceJoinRequestReply::MyRequestsPage { requests, next: None } if requests.is_empty()) => {}
            other => return Err(format!("expected an empty page, got {other:?}").into()),
        }
        // Another organization is a wrong target before any read.
        let other_org: OrganizationId = "019f0000-0000-7000-8000-00000000e777".to_owned().try_into()?;
        if call(&mut owner, 6, list_members(&other_org, &workspace.workspace_id)?).await?
            != (TypedCallResult::Refused { reason: LinkCallRefusal::WrongTarget })
        {
            return Err("another organization's call was not a wrong target".into());
        }
        drop(owner);

        // Without a fresh second factor, an admin write is a typed refusal.
        let mut stale = open(&client, &url, false).await?;
        match call(
            &mut stale,
            7,
            CentralCall::WorkspaceMembership(Envelope {
                target: org.clone(),
                body: WorkspaceMembershipRequest::AddMember {
                    operation_id: "019f0000-0000-7000-8000-00000000e103".parse()?,
                    workspace_id: workspace.workspace_id.clone(),
                    target_person_id: signed::MEMBER.parse()?,
                    role: WorkspaceRole::WorkspaceOperator,
                },
            }),
        )
        .await?
        {
            TypedCallResult::Answered { reply: CentralCallReply::WorkspaceMembership(Envelope { body, .. }) }
                if matches!(body.as_ref(), WorkspaceMembershipReply::Refused { reason: WorkspaceMembershipRefusal::SecondFactorRequired { .. } }) => {}
            other => return Err(format!("expected secondFactorRequired, got {other:?}").into()),
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

/// D7 / D11: a machine session never decides (or even reads) an MCP tool
/// approval: `mcpPerson` on the machine link is `notPermitted`, for a decide
/// and for a read alike.
#[tokio::test]
async fn the_machine_link_refuses_mcp_person_calls() -> Result<()> {
    use central_link_protocol::mcp_control_plane_rpc::{McpPersonOp, McpToolApprovalDecision};
    let fixture = start_fixture().await?;
    let observed = async {
        let org: OrganizationId = signed::ORGANIZATION.to_owned().try_into()?;
        let mut machine = fixture.connect().await?;
        let _welcome = receive(&mut machine).await?;
        let calls = [
            (
                "019f0000-0000-7000-8000-00000000e201",
                McpPersonOp::DecideMcpToolApproval {
                    operation_id: "019f0000-0000-7000-8000-00000000e202".parse()?,
                    approval_id: "019f0000-0000-7000-8000-00000000e203".parse()?,
                    decision: McpToolApprovalDecision::Approve,
                },
            ),
            (
                "019f0000-0000-7000-8000-00000000e204",
                McpPersonOp::ListAccounts {},
            ),
        ];
        for (correlation, body) in calls {
            let correlation: CorrelationId = correlation.parse()?;
            send(
                &mut machine,
                &LinkFrame::Data(DataFrame::CallCentral {
                    correlation_id: correlation.clone(),
                    request: Box::new(CentralCall::McpPerson(Envelope {
                        target: org.clone(),
                        body,
                    })),
                }),
            )
            .await?;
            let expected = LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id: correlation,
                result: Box::new(TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                }),
            });
            let answered = receive(&mut machine).await?;
            if answered != expected {
                return Err(format!("machine link answered mcpPerson: {answered:?}").into());
            }
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}
