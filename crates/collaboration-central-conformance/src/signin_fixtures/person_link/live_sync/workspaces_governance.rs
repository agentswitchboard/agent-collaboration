//! Live-sync notices for `workspaces` directory, settings, membership, join requests,
//! and lazy join-request expiry silence (`DEL-LS-2`, `R1`/`R2`/`R7`).
use super::super::super::{MEMBER, NOW_SECONDS, Person, fresh_request_id};
use super::super::{membership_fixture::install_member_floor, organization_reads::call_reply};
use super::boards_inbox_workspaces::{
    ALL_TOPICS, DISCOVER_TOPICS, RegisteredMachine, WORKSPACE_ONE, assert_silent, expect_topics,
    owner_socket, rpc_call, web_with,
};
use super::{
    FIRST_MACHINE, PersonLinkEdgeHost, create, expect_created, manager, read, send, setup,
    subscribe,
};
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::{
    CreateOrganizationWorkspaceRefusal, CreateOrganizationWorkspaceResult, FieldPatch,
    JoinRequestDecision, OrgWorkspaceTargetState, UpdateOrgWorkspaceSettings,
    UpdateOrgWorkspaceSettingsReply, WorkspaceJoinRequestOp as JoinOp,
    WorkspaceJoinRequestReply as JoinReply, WorkspaceMembershipReply as MemberReply,
    WorkspaceMembershipRequest as MemberReq,
};
use reqwest_websocket::{Message, WebSocket};
use serde_json::{Value, json};
use std::time::Duration;
use workspace_ids::WorkspaceId;
use workspace_model::{
    WorkspaceAnswer, WorkspaceOperation as Op, WorkspaceResult,
    workspace_membership::{JoinRequestState, WorkspaceRole},
};

const WORKSPACE_TWO: &str = "Live sync expiry workspace";
const JOIN_EXPIRY_ADVANCE: u64 = 14 * 86_400 + 60;

async fn member_socket(
    host: &impl PersonLinkEdgeHost,
    now: i64,
    permissions: &[&str],
) -> Result<WebSocket> {
    web_with(
        host,
        Person::member(host.organization(), now)?,
        now,
        permissions,
    )
    .await
}

async fn expect_workspaces(a: &mut WebSocket, b: &mut WebSocket) -> Result<()> {
    expect_topics(a, &["workspaces"]).await?;
    expect_topics(b, &["workspaces"]).await
}

/// Active membership start/end changes Boards and Inbox visibility (`B1`), while a
/// `DiscoverWorkspaces`-only observer still receives only `["workspaces"]` (`R2`).
async fn expect_membership_boundary(
    observer: &mut WebSocket,
    discover_only: &mut WebSocket,
) -> Result<()> {
    expect_topics(observer, &["boards", "inbox", "workspaces"]).await?;
    expect_topics(discover_only, &["workspaces"]).await
}

/// Drains one or more `["machines"]` notices produced by machine enrollment/connect
/// until a `changesSubscribed` barrier arrives, failing on any unexpected topic.
async fn drain_machines(socket: &mut WebSocket) -> Result<()> {
    send(
        socket,
        json!({"kind":"subscribeChanges","topics":ALL_TOPICS}),
    )
    .await?;
    let mut saw_machines = false;
    loop {
        let Message::Text(text) = read(socket, "machines drain").await? else {
            return Err("socket closed while draining machines notices".into());
        };
        let frame: Value = serde_json::from_str(&text)?;
        if frame == json!({"kind":"centralChanged","topics":["machines"]}) {
            saw_machines = true;
            continue;
        }
        assert_eq!(
            frame,
            json!({"kind":"changesSubscribed","topics":ALL_TOPICS})
        );
        assert!(saw_machines, "expected at least one machines notice");
        return Ok(());
    }
}

pub async fn workspaces_and_governance(host: &impl PersonLinkEdgeHost) -> Result<()> {
    setup(host).await?;
    install_member_floor(host).await?;
    let org = host.organization();

    let mut writer = owner_socket(host, NOW_SECONDS).await?;
    let mut member = member_socket(
        host,
        NOW_SECONDS,
        &["organization:view", "workspace:discover"],
    )
    .await?;
    let mut observer = web_with(host, manager(org)?, NOW_SECONDS, &["organization:view"]).await?;
    let mut discover_only =
        web_with(host, manager(org)?, NOW_SECONDS, &["workspace:discover"]).await?;
    let mut restricted = web_with(host, manager(org)?, NOW_SECONDS, &[]).await?;
    subscribe(&mut observer, &ALL_TOPICS, &ALL_TOPICS).await?;
    subscribe(&mut discover_only, &ALL_TOPICS, &DISCOVER_TOPICS).await?;
    subscribe(&mut restricted, &ALL_TOPICS, &["approvals"]).await?;

    // 1. Person CreateOrganizationWorkspace -> ["workspaces"]; replay & NameInUse -> 0 notices.
    let ws_str = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut writer, org, &ws_str, WORKSPACE_ONE, 1).await?,
        &ws_str,
        WORKSPACE_ONE,
    )?;
    expect_workspaces(&mut observer, &mut discover_only).await?;
    expect_created(
        &create(&mut writer, org, &ws_str, WORKSPACE_ONE, 2).await?,
        &ws_str,
        WORKSPACE_ONE,
    )?;
    let dup = create(
        &mut writer,
        org,
        &fresh_request_id(NOW_SECONDS)?,
        WORKSPACE_ONE,
        3,
    )
    .await?;
    assert!(matches!(
        dup,
        CreateOrganizationWorkspaceResult::Refused {
            reason: CreateOrganizationWorkspaceRefusal::NameInUse {}
        }
    ));
    assert_silent(&mut observer, &ALL_TOPICS).await?;
    assert_silent(&mut discover_only, &DISCOVER_TOPICS).await?;

    // 2. Agent UpdateWorkspace, CreateWorkspace, ArchiveWorkspace -> ["workspaces"] each (T1).
    let ws_id: WorkspaceId = ws_str.parse()?;
    let mut machine = RegisteredMachine::open(host, &ws_str, FIRST_MACHINE).await?;
    drain_machines(&mut observer).await?;
    assert!(matches!(
        machine
            .workspace_op(
                Some(&ws_id),
                Op::UpdateWorkspace {
                    name: "Live sync boards renamed".to_owned().try_into()?,
                    description: "Updated by agent".to_owned().try_into()?,
                },
            )
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::WorkspaceUpdated { .. })
    ));
    expect_workspaces(&mut observer, &mut discover_only).await?;

    let WorkspaceResult::Done(WorkspaceAnswer::WorkspaceCreated { workspace: scratch }) = machine
        .workspace_op(
            None,
            Op::CreateWorkspace {
                name: "Agent scratch workspace".to_owned().try_into()?,
            },
        )
        .await?
    else {
        return Err("expected agent WorkspaceCreated".into());
    };
    expect_workspaces(&mut observer, &mut discover_only).await?;
    assert!(matches!(
        rpc_call::<_, MemberReply>(
            &mut writer,
            org,
            "workspaceMembership",
            &MemberReq::JoinWorkspaceAsOwner {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: scratch.workspace_id.clone(),
            },
            8,
        )
        .await?,
        MemberReply::Member { .. }
    ));
    expect_membership_boundary(&mut observer, &mut discover_only).await?;
    let allowed = call_reply(
        &mut writer,
        9,
        org,
        "setMachineWorkspaceAllowance",
        json!({"operationId":fresh_request_id(NOW_SECONDS)?,"machineId":FIRST_MACHINE,"workspaceId":scratch.workspace_id,"state":"active"}),
    )
    .await?;
    assert_eq!(allowed.get("result"), Some(&json!("applied")), "{allowed}");
    expect_topics(&mut observer, &["machines"]).await?;
    assert!(matches!(
        machine
            .workspace_op(Some(&scratch.workspace_id), Op::ArchiveWorkspace)
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::WorkspaceUpdated { .. })
    ));
    expect_workspaces(&mut observer, &mut discover_only).await?;

    // 3. Person UpdateOrgWorkspaceSettings -> ["workspaces"]; refused -> 0 notices.
    let ok: UpdateOrgWorkspaceSettingsReply = rpc_call(
        &mut writer,
        org,
        "updateOrgWorkspaceSettings",
        &UpdateOrgWorkspaceSettings {
            operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
            workspace_id: ws_id.clone(),
            name: None,
            description: FieldPatch::Set {
                value: "Updated by org admin".to_owned().try_into()?,
            },
            target_state: None,
        },
        10,
    )
    .await?;
    assert!(matches!(
        ok,
        UpdateOrgWorkspaceSettingsReply::Updated { .. }
    ));
    expect_workspaces(&mut observer, &mut discover_only).await?;

    let refused: UpdateOrgWorkspaceSettingsReply = rpc_call(
        &mut writer,
        org,
        "updateOrgWorkspaceSettings",
        &UpdateOrgWorkspaceSettings {
            operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
            workspace_id: ws_id.clone(),
            name: None,
            description: FieldPatch::Unchanged {},
            target_state: Some(OrgWorkspaceTargetState::Active),
        },
        11,
    )
    .await?;
    assert!(matches!(
        refused,
        UpdateOrgWorkspaceSettingsReply::Refused { .. }
    ));
    assert_silent(&mut observer, &ALL_TOPICS).await?;

    // 4. WorkspaceMembership: Add/Leave/Re-add/Remove -> ["boards","inbox","workspaces"] (B1);
    //    UpdateRole -> ["workspaces"] only; replay & idempotent UpdateRole -> 0 notices.
    let add_req = MemberReq::AddMember {
        operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
        workspace_id: ws_id.clone(),
        target_person_id: MEMBER.parse()?,
        role: WorkspaceRole::WorkspaceOperator,
    };
    assert!(matches!(
        rpc_call::<_, MemberReply>(&mut writer, org, "workspaceMembership", &add_req, 12).await?,
        MemberReply::Member { .. }
    ));
    expect_membership_boundary(&mut observer, &mut discover_only).await?;
    assert!(matches!(
        rpc_call::<_, MemberReply>(&mut writer, org, "workspaceMembership", &add_req, 13).await?,
        MemberReply::Member { .. }
    ));
    assert_silent(&mut observer, &ALL_TOPICS).await?;

    for (serial, role, notify) in [
        (14, WorkspaceRole::WorkspaceManager, true),
        (15, WorkspaceRole::WorkspaceManager, false),
    ] {
        let req = MemberReq::UpdateMemberRole {
            operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
            workspace_id: ws_id.clone(),
            target_person_id: MEMBER.parse()?,
            role,
        };
        assert!(matches!(
            rpc_call::<_, MemberReply>(&mut writer, org, "workspaceMembership", &req, serial)
                .await?,
            MemberReply::Member { .. }
        ));
        if notify {
            expect_workspaces(&mut observer, &mut discover_only).await?;
        } else {
            assert_silent(&mut observer, &ALL_TOPICS).await?;
        }
    }

    assert!(matches!(
        rpc_call::<_, MemberReply>(
            &mut member,
            org,
            "workspaceMembership",
            &MemberReq::LeaveWorkspace {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
            },
            16,
        )
        .await?,
        MemberReply::Left { .. }
    ));
    expect_membership_boundary(&mut observer, &mut discover_only).await?;

    assert!(matches!(
        rpc_call::<_, MemberReply>(
            &mut writer,
            org,
            "workspaceMembership",
            &MemberReq::AddMember {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
                target_person_id: MEMBER.parse()?,
                role: WorkspaceRole::WorkspaceOperator,
            },
            17,
        )
        .await?,
        MemberReply::Member { .. }
    ));
    expect_membership_boundary(&mut observer, &mut discover_only).await?;

    assert!(matches!(
        rpc_call::<_, MemberReply>(
            &mut writer,
            org,
            "workspaceMembership",
            &MemberReq::RemoveMember {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
                target_person_id: MEMBER.parse()?,
            },
            18,
        )
        .await?,
        MemberReply::Removed { .. }
    ));
    expect_membership_boundary(&mut observer, &mut discover_only).await?;

    // 5. WorkspaceJoinRequest: RequestJoin, refused duplicate (0), Withdraw, RequestJoin, Decide.
    let request_join = |ws: &WorkspaceId| -> Result<JoinOp> {
        Ok(JoinOp::RequestJoin {
            operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
            workspace_id: ws.clone(),
            requested_role: WorkspaceRole::WorkspaceOperator,
            note: None,
        })
    };
    let JoinReply::Requested {
        request: first_join,
    } = rpc_call(
        &mut member,
        org,
        "workspaceJoinRequest",
        &request_join(&ws_id)?,
        19,
    )
    .await?
    else {
        return Err("expected Requested join".into());
    };
    expect_workspaces(&mut observer, &mut discover_only).await?;

    assert!(matches!(
        rpc_call::<_, JoinReply>(
            &mut member,
            org,
            "workspaceJoinRequest",
            &request_join(&ws_id)?,
            20
        )
        .await?,
        JoinReply::Refused { .. }
    ));
    assert_silent(&mut observer, &ALL_TOPICS).await?;

    assert!(matches!(
        rpc_call::<_, JoinReply>(
            &mut member,
            org,
            "workspaceJoinRequest",
            &JoinOp::WithdrawJoinRequest {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                join_request_id: first_join.join_request_id,
            },
            21,
        )
        .await?,
        JoinReply::Withdrawn { .. }
    ));
    expect_workspaces(&mut observer, &mut discover_only).await?;

    let JoinReply::Requested {
        request: second_join,
    } = rpc_call(
        &mut member,
        org,
        "workspaceJoinRequest",
        &request_join(&ws_id)?,
        22,
    )
    .await?
    else {
        return Err("expected second Requested join".into());
    };
    expect_workspaces(&mut observer, &mut discover_only).await?;

    assert!(matches!(
        rpc_call::<_, JoinReply>(
            &mut writer,
            org,
            "workspaceJoinRequest",
            &JoinOp::DecideJoinRequest {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
                join_request_id: second_join.join_request_id,
                decision: JoinRequestDecision::Decline,
            },
            23,
        )
        .await?,
        JoinReply::Decided { .. }
    ));
    expect_workspaces(&mut observer, &mut discover_only).await?;

    // T2 + B1: DecideJoinRequest(Approve) enrolls requester and notifies ["boards","inbox","workspaces"];
    // then leave before expiry check.
    let JoinReply::Requested {
        request: approved_join,
    } = rpc_call(
        &mut member,
        org,
        "workspaceJoinRequest",
        &request_join(&ws_id)?,
        30,
    )
    .await?
    else {
        return Err("expected join request for Approve".into());
    };
    expect_workspaces(&mut observer, &mut discover_only).await?;
    assert!(matches!(
        rpc_call::<_, JoinReply>(
            &mut writer,
            org,
            "workspaceJoinRequest",
            &JoinOp::DecideJoinRequest {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
                join_request_id: approved_join.join_request_id,
                decision: JoinRequestDecision::Approve,
            },
            31,
        )
        .await?,
        JoinReply::Decided {
            membership: Some(_),
            ..
        }
    ));
    expect_membership_boundary(&mut observer, &mut discover_only).await?;
    assert!(matches!(
        rpc_call::<_, MemberReply>(
            &mut member,
            org,
            "workspaceMembership",
            &MemberReq::LeaveWorkspace {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
            },
            32,
        )
        .await?,
        MemberReply::Left { .. }
    ));
    expect_membership_boundary(&mut observer, &mut discover_only).await?;
    assert_silent(&mut restricted, &["approvals"]).await?;

    // 6. Lazy join-request expiry on ListWorkspaceJoinRequests & ListMyJoinRequests -> 0 notices (R7).
    let JoinReply::Requested { request: exp_ws } = rpc_call(
        &mut member,
        org,
        "workspaceJoinRequest",
        &request_join(&ws_id)?,
        24,
    )
    .await?
    else {
        return Err("expected expiring join 1".into());
    };
    expect_workspaces(&mut observer, &mut discover_only).await?;

    let ws2_str = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut writer, org, &ws2_str, WORKSPACE_TWO, 25).await?,
        &ws2_str,
        WORKSPACE_TWO,
    )?;
    expect_workspaces(&mut observer, &mut discover_only).await?;
    let ws2_id: WorkspaceId = ws2_str.parse()?;
    let JoinReply::Requested { request: exp_my } = rpc_call(
        &mut member,
        org,
        "workspaceJoinRequest",
        &request_join(&ws2_id)?,
        26,
    )
    .await?
    else {
        return Err("expected expiring join 2".into());
    };
    expect_workspaces(&mut observer, &mut discover_only).await?;

    host.advance(Duration::from_secs(JOIN_EXPIRY_ADVANCE))
        .await?;
    let later = NOW_SECONDS + i64::try_from(JOIN_EXPIRY_ADVANCE)?;
    let mut late_writer = owner_socket(host, later).await?;
    let mut late_member = member_socket(host, later, &["workspace:discover"]).await?;
    let mut late_observer = web_with(host, manager(org)?, later, &["organization:view"]).await?;
    subscribe(&mut late_observer, &ALL_TOPICS, &ALL_TOPICS).await?;

    let JoinReply::WorkspaceRequestsPage { requests, .. } = rpc_call(
        &mut late_writer,
        org,
        "workspaceJoinRequest",
        &JoinOp::ListWorkspaceJoinRequests {
            workspace_id: ws_id,
            after: None,
            limit: 10.try_into()?,
        },
        27,
    )
    .await?
    else {
        return Err("expected WorkspaceRequestsPage".into());
    };
    assert!(
        requests
            .iter()
            .any(|row| row.join_request_id == exp_ws.join_request_id
                && row.state == JoinRequestState::Expired),
        "expected lazy expiry on ListWorkspaceJoinRequests: {requests:?}"
    );
    assert_silent(&mut late_observer, &ALL_TOPICS).await?;

    let JoinReply::MyRequestsPage { requests, .. } = rpc_call(
        &mut late_member,
        org,
        "workspaceJoinRequest",
        &JoinOp::ListMyJoinRequests {
            after: None,
            limit: 10.try_into()?,
        },
        28,
    )
    .await?
    else {
        return Err("expected MyRequestsPage".into());
    };
    assert!(
        requests
            .iter()
            .any(|row| row.join_request_id == exp_my.join_request_id
                && row.state == JoinRequestState::Expired),
        "expected lazy expiry on ListMyJoinRequests: {requests:?}"
    );
    assert_silent(&mut late_observer, &ALL_TOPICS).await?;

    // T2: Org settings archive (target_state: Archived) -> ["workspaces"].
    let archived: UpdateOrgWorkspaceSettingsReply = rpc_call(
        &mut late_writer,
        org,
        "updateOrgWorkspaceSettings",
        &UpdateOrgWorkspaceSettings {
            operation_id: fresh_request_id(later)?.parse()?,
            workspace_id: ws2_id,
            name: None,
            description: FieldPatch::Unchanged {},
            target_state: Some(OrgWorkspaceTargetState::Archived),
        },
        29,
    )
    .await?;
    assert!(matches!(
        archived,
        UpdateOrgWorkspaceSettingsReply::Updated { .. }
    ));
    expect_topics(&mut late_observer, &["workspaces"]).await
}
