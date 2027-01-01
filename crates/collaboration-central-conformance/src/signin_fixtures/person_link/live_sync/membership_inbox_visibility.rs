//! Dual-host proof for B1: starting or ending active workspace membership flips
//! `fetchPersonInbox` (without `workspaceId`) visibility and emits
//! `["boards", "inbox", "workspaces"]` on subscribed `ViewOrganization` sockets.
use super::super::super::{MEMBER, NOW_SECONDS, Person, fresh_request_id};
use super::super::{membership_fixture::install_member_floor, organization_reads::call_reply};
use super::boards_inbox_workspaces::{
    ALL_TOPICS, RegisteredMachine, assert_silent, expect_topics, owner_socket, rpc_call, web_with,
};
use super::{FIRST_MACHINE, PersonLinkEdgeHost, create, expect_created, setup, subscribe};
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::{
    JoinRequestDecision, WorkspaceJoinRequestOp as JoinOp, WorkspaceJoinRequestReply as JoinReply,
    WorkspaceMembershipReply as MemberReply, WorkspaceMembershipRequest as MemberReq,
};
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};
use workspace_ids::{ActorIdentityId, WorkspaceId};
use workspace_model::{
    Addressee, ItemRef, WorkspaceAnswer, WorkspaceOperation as Op, WorkspaceResult,
    workspace_membership::WorkspaceRole,
};

const WORKSPACE_NAME: &str = "Live sync inbox visibility workspace";
const MEMBERSHIP_TOPICS: [&str; 3] = ["boards", "inbox", "workspaces"];

async fn inbox_contains(
    socket: &mut WebSocket,
    org: &str,
    post_id: &str,
    serial: u16,
) -> Result<bool> {
    let page = call_reply(
        socket,
        serial,
        org,
        "fetchPersonInbox",
        json!({"operationId": fresh_request_id(NOW_SECONDS)?, "workspaceId": null, "limit": 20}),
    )
    .await?;
    let items = page
        .get("items")
        .and_then(Value::as_array)
        .ok_or("missing inbox items")?;
    Ok(items
        .iter()
        .any(|item| item.get("postId").and_then(Value::as_str) == Some(post_id)))
}

pub async fn membership_changes_inbox_visibility(host: &impl PersonLinkEdgeHost) -> Result<()> {
    setup(host).await?;
    install_member_floor(host).await?;
    let org = host.organization();

    let mut owner = owner_socket(host, NOW_SECONDS).await?;
    let ws_str = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut owner, org, &ws_str, WORKSPACE_NAME, 1).await?,
        &ws_str,
        WORKSPACE_NAME,
    )?;
    let ws_id: WorkspaceId = ws_str.parse()?;
    let mut machine = RegisteredMachine::open(host, &ws_str, FIRST_MACHINE).await?;

    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Area(area_id),
        ..
    }) = machine
        .workspace_op(
            Some(&ws_id),
            Op::CreateArea {
                name: "Inbox".to_owned().try_into()?,
                description: "Visibility area".to_owned().try_into()?,
            },
        )
        .await?
    else {
        return Err("expected Created area".into());
    };
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Thread(thread_id),
        ..
    }) = machine
        .workspace_op(
            Some(&ws_id),
            Op::CreateThread {
                area_id,
                title: "Visibility thread".to_owned().try_into()?,
                body: "Opening post".to_owned().try_into()?,
                addressees: vec![],
            },
        )
        .await?
    else {
        return Err("expected Created thread".into());
    };

    // Temporarily add MEMBER so their first board post mints a real canonical person actor,
    // then remove them so they hold no active workspace membership before the visibility check.
    let mut member = web_with(
        host,
        Person::member(org, NOW_SECONDS)?,
        NOW_SECONDS,
        &["organization:view", "workspace:discover"],
    )
    .await?;
    assert!(matches!(
        rpc_call::<_, MemberReply>(
            &mut owner,
            org,
            "workspaceMembership",
            &MemberReq::AddMember {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
                target_person_id: MEMBER.parse()?,
                role: WorkspaceRole::WorkspaceOperator,
            },
            2,
        )
        .await?,
        MemberReply::Member { .. }
    ));
    let seed_post = call_reply(
        &mut member,
        3,
        org,
        "postToThread",
        json!({"operationId": fresh_request_id(NOW_SECONDS)?, "workspaceId": ws_str, "threadId": thread_id, "body": "Mint member actor", "addressees": []}),
    )
    .await?;
    let seed_post_id = seed_post
        .get("postId")
        .and_then(Value::as_str)
        .ok_or("missing seed postId")?;
    let posts = call_reply(
        &mut owner,
        4,
        org,
        "listThreadPosts",
        json!({"operationId": fresh_request_id(NOW_SECONDS)?, "workspaceId": ws_str, "threadId": thread_id, "limit": 10}),
    )
    .await?;
    let member_actor: ActorIdentityId = posts
        .get("posts")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .find(|row| row.get("postId").and_then(Value::as_str) == Some(seed_post_id))
        })
        .and_then(|row| row.get("authorActorId").and_then(Value::as_str))
        .ok_or("missing member authorActorId")?
        .parse()?;
    assert!(matches!(
        rpc_call::<_, MemberReply>(
            &mut owner,
            org,
            "workspaceMembership",
            &MemberReq::RemoveMember {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
                target_person_id: MEMBER.parse()?,
            },
            5,
        )
        .await?,
        MemberReply::Removed { .. }
    ));

    // Subscribe MEMBER to all 5 topics and create an addressed post naming MEMBER while unjoined.
    let mut member_observer = web_with(
        host,
        Person::member(org, NOW_SECONDS)?,
        NOW_SECONDS,
        &["organization:view", "workspace:discover"],
    )
    .await?;
    subscribe(&mut member_observer, &ALL_TOPICS, &ALL_TOPICS).await?;

    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Post(addressed_post),
        ..
    }) = machine
        .workspace_op(
            Some(&ws_id),
            Op::ThreadPost {
                thread_id,
                body: "Mention while unjoined".to_owned().try_into()?,
                addressees: vec![Addressee::Actor {
                    actor_identity_id: member_actor,
                }],
            },
        )
        .await?
    else {
        return Err("expected addressed post".into());
    };
    let post_id = addressed_post.to_string();
    expect_topics(&mut member_observer, &["boards", "inbox"]).await?;

    // 1. Before membership: fetchPersonInbox (workspaceId: null) does NOT contain the post.
    assert!(!inbox_contains(&mut member, org, &post_id, 6).await?);

    // 2. Approve join request -> emits ["boards", "inbox", "workspaces"] AND post appears in Inbox.
    let JoinReply::Requested { request: join_req } = rpc_call(
        &mut member,
        org,
        "workspaceJoinRequest",
        &JoinOp::RequestJoin {
            operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
            workspace_id: ws_id.clone(),
            requested_role: WorkspaceRole::WorkspaceOperator,
            note: None,
        },
        7,
    )
    .await?
    else {
        return Err("expected Requested join".into());
    };
    expect_topics(&mut member_observer, &["workspaces"]).await?;
    assert!(matches!(
        rpc_call::<_, JoinReply>(
            &mut owner,
            org,
            "workspaceJoinRequest",
            &JoinOp::DecideJoinRequest {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
                join_request_id: join_req.join_request_id,
                decision: JoinRequestDecision::Approve,
            },
            8,
        )
        .await?,
        JoinReply::Decided {
            membership: Some(_),
            ..
        }
    ));
    expect_topics(&mut member_observer, &MEMBERSHIP_TOPICS).await?;
    assert!(inbox_contains(&mut member, org, &post_id, 9).await?);

    // 3. RemoveMember -> emits ["boards", "inbox", "workspaces"] AND post disappears from Inbox.
    assert!(matches!(
        rpc_call::<_, MemberReply>(
            &mut owner,
            org,
            "workspaceMembership",
            &MemberReq::RemoveMember {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
                target_person_id: MEMBER.parse()?,
            },
            10,
        )
        .await?,
        MemberReply::Removed { .. }
    ));
    expect_topics(&mut member_observer, &MEMBERSHIP_TOPICS).await?;
    assert!(!inbox_contains(&mut member, org, &post_id, 11).await?);

    // 4. AddMember + LeaveWorkspace flip visibility with the same ["boards", "inbox", "workspaces"] notices.
    assert!(matches!(
        rpc_call::<_, MemberReply>(
            &mut owner,
            org,
            "workspaceMembership",
            &MemberReq::AddMember {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id.clone(),
                target_person_id: MEMBER.parse()?,
                role: WorkspaceRole::WorkspaceOperator,
            },
            12,
        )
        .await?,
        MemberReply::Member { .. }
    ));
    expect_topics(&mut member_observer, &MEMBERSHIP_TOPICS).await?;
    assert!(inbox_contains(&mut member, org, &post_id, 13).await?);

    assert!(matches!(
        rpc_call::<_, MemberReply>(
            &mut member,
            org,
            "workspaceMembership",
            &MemberReq::LeaveWorkspace {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: ws_id,
            },
            14,
        )
        .await?,
        MemberReply::Left { .. }
    ));
    expect_topics(&mut member_observer, &MEMBERSHIP_TOPICS).await?;
    assert!(!inbox_contains(&mut member, org, &post_id, 15).await?);
    assert_silent(&mut member_observer, &ALL_TOPICS).await
}
