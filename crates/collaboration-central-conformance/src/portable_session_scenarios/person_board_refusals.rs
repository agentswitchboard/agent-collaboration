//! The refusals `workspaces-boards-and-nudge/DEL-BN-1` V1 expects: a person
//! outside the workspace on their Person socket, and any of the five person
//! calls on a machine link.
use central_link_protocol::{
    CentralLinkRpc, TypedCallResult,
    person_link_rpc::{
        FetchPersonInbox, FetchPersonInboxRpc, ListThreadPosts, ListThreadPostsRpc,
        ListWorkspaceThreads, ListWorkspaceThreadsRpc, PersonBoardRefusalReason,
        PersonDirectNudgeRefusalReason, PersonDirectNudgeReply, PersonPostToThreadReply,
        PostToThread, PostToThreadRpc, SendPersonDirectNudge, SendPersonDirectNudgeRpc,
    },
};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use workspace_ids::{SessionRef, ThreadId, WorkspaceId};

use super::{
    BoundSession, call_central,
    person_board_calls::{
        ThreadScope, board_call, inbox_call, is_link_not_permitted, list_posts_call,
        list_threads_call, nudge_call, post,
    },
    uuid_key,
};
use crate::ConformanceResult as Result;

/// A person who is not a member of the workspace: the three reads are
/// refused at the link and both writes answer a typed `notPermitted`.
pub async fn refuse_outsider(
    socket: &mut WebSocket,
    org: &OrganizationId,
    ws: &WorkspaceId,
    thread: &ThreadId,
    agent: &BoundSession,
) -> Result<()> {
    for (call, key) in [
        (list_threads_call(org, ws, None, 10, 0xb_0100)?, 0xb_0101),
        (
            list_posts_call(org, ws, thread, None, None, 10, 0xb_0102)?,
            0xb_0103,
        ),
        (inbox_call(org, Some(ws), None, 10, 0xb_0104)?, 0xb_0105),
    ] {
        let result = board_call(socket, call, key).await?;
        if !is_link_not_permitted(&result) {
            return Err(format!("an outsider's read was answered: {result:?}").into());
        }
    }
    let posted = post(
        socket,
        ThreadScope {
            organization: org,
            workspace: ws,
            thread,
        },
        0xb_0106,
        "Let me in",
        Vec::new(),
        0xb_0107,
    )
    .await?;
    if posted
        != (PersonPostToThreadReply::Refused {
            reason: PersonBoardRefusalReason::NotPermitted {},
        })
    {
        return Err(format!("an outsider's post was not refused: {posted:?}").into());
    }
    expect_nudge_refusal(
        socket,
        org,
        ws,
        &agent.address,
        0xb_0108,
        PersonDirectNudgeRefusalReason::NotPermitted {},
    )
    .await
}

/// A machine link carries none of the five person calls.
pub async fn refuse_on_machine_link(
    socket: &mut WebSocket,
    org: &OrganizationId,
    ws: &WorkspaceId,
    thread: &ThreadId,
    agent: &BoundSession,
) -> Result<()> {
    let operation = || uuid_key(0xb_0110).parse();
    let results = [
        call_central::<ListWorkspaceThreadsRpc>(
            socket,
            org.clone(),
            ListWorkspaceThreads {
                operation_id: operation()?,
                workspace_id: ws.clone(),
                after: None,
                limit: 10.try_into()?,
            },
            0xb_0111,
        )
        .await?,
        call_central::<ListThreadPostsRpc>(
            socket,
            org.clone(),
            ListThreadPosts {
                operation_id: operation()?,
                workspace_id: ws.clone(),
                thread_id: thread.clone(),
                order: None,
                cursor: None,
                limit: 10.try_into()?,
            },
            0xb_0112,
        )
        .await?,
        call_central::<PostToThreadRpc>(
            socket,
            org.clone(),
            PostToThread {
                operation_id: operation()?,
                workspace_id: ws.clone(),
                thread_id: thread.clone(),
                body: "x".to_owned().try_into()?,
                addressees: Vec::new(),
            },
            0xb_0113,
        )
        .await?,
        call_central::<FetchPersonInboxRpc>(
            socket,
            org.clone(),
            FetchPersonInbox {
                operation_id: operation()?,
                workspace_id: None,
                after: None,
                limit: 10.try_into()?,
            },
            0xb_0114,
        )
        .await?,
        call_central::<SendPersonDirectNudgeRpc>(
            socket,
            org.clone(),
            SendPersonDirectNudge {
                operation_id: operation()?,
                workspace_id: ws.clone(),
                target_machine_id: agent.address.machine_id.clone(),
                target_session_id: agent.address.session_id.clone(),
                body: "x".to_owned().try_into()?,
            },
            0xb_0115,
        )
        .await?,
    ];
    for result in results {
        if !is_link_not_permitted(&result) {
            return Err(format!("a machine link carried a person call: {result:?}").into());
        }
    }
    Ok(())
}

/// The nudge to `target` is answered with exactly `expected`.
pub async fn expect_nudge_refusal(
    socket: &mut WebSocket,
    org: &OrganizationId,
    ws: &WorkspaceId,
    target: &SessionRef,
    key: u32,
    expected: PersonDirectNudgeRefusalReason,
) -> Result<()> {
    let result = board_call(socket, nudge_call(org, ws, target, key, "Hello?")?, key + 1).await?;
    let TypedCallResult::Answered { reply } = result else {
        return Err(format!("expected an answered nudge, got {result:?}").into());
    };
    let body = SendPersonDirectNudgeRpc::take_reply(reply)
        .ok_or("nudge reply answered another call")?
        .body;
    if body
        != (PersonDirectNudgeReply::Refused {
            reason: expected.clone(),
        })
    {
        return Err(format!("expected {expected:?}, got {body:?}").into());
    }
    Ok(())
}
