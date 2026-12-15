//! A signed-in person's Board and nudge calls over a real Person socket
//! (`workspaces-boards-and-nudge/DEL-BN-1`), and the store counts that show a
//! refused call wrote nothing.
use central_link_protocol::{
    CentralCall, CentralCallReply, CentralLinkRpc, LinkCallRefusal, TypedCallResult,
    person_link_rpc::{
        BoardPostOrder, BoardThreadCursor, FetchPersonInbox, FetchPersonInboxRpc, ListThreadPosts,
        ListThreadPostsRpc, ListWorkspaceThreads, ListWorkspaceThreadsRpc, PersonBoardPostPage,
        PersonBoardThreadPage, PersonDirectNudgeReply, PersonInboxPage, PersonPostToThreadReply,
        PostToThread, PostToThreadRpc, SendPersonDirectNudge, SendPersonDirectNudgeRpc,
    },
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use reqwest_websocket::WebSocket;
use workspace_ids::{ActorIdentityId, PostId, SessionRef, ThreadId, WorkspaceId};

use super::{
    PortableSessionFixture,
    owner_witness::{receive_person_result, send_person_call},
    uuid_key,
};
use crate::ConformanceResult as Result;

/// One Board call's raw result on a Person socket.
pub async fn board_call(
    socket: &mut WebSocket,
    request: CentralCall,
    key: u32,
) -> Result<TypedCallResult<CentralCallReply>> {
    let correlation = send_person_call(socket, request, key).await?;
    receive_person_result(socket, &correlation, "person board reply").await
}

fn answered<Call: CentralLinkRpc<Target = OrganizationId>>(
    result: TypedCallResult<CentralCallReply>,
    organization: &OrganizationId,
) -> Result<Call::Reply> {
    let TypedCallResult::Answered { reply } = result else {
        return Err(format!("expected an answered board call, got {result:?}").into());
    };
    let envelope = Call::take_reply(reply).ok_or("board reply answered another call")?;
    if &envelope.target != organization {
        return Err("board reply answered another organization".into());
    }
    Ok(envelope.body)
}

/// The call was refused at the link as not permitted.
pub fn is_link_not_permitted(result: &TypedCallResult<CentralCallReply>) -> bool {
    matches!(
        result,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        }
    )
}

pub fn list_threads_call(
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    after: Option<BoardThreadCursor>,
    limit: u16,
    key: u32,
) -> Result<CentralCall> {
    Ok(ListWorkspaceThreadsRpc::request(Envelope {
        target: organization.clone(),
        body: ListWorkspaceThreads {
            operation_id: uuid_key(key).parse()?,
            workspace_id: workspace.clone(),
            after,
            limit: limit.try_into()?,
        },
    }))
}

pub fn list_posts_call(
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    thread: &ThreadId,
    order: Option<BoardPostOrder>,
    cursor: Option<PostId>,
    limit: u16,
    key: u32,
) -> Result<CentralCall> {
    Ok(ListThreadPostsRpc::request(Envelope {
        target: organization.clone(),
        body: ListThreadPosts {
            operation_id: uuid_key(key).parse()?,
            workspace_id: workspace.clone(),
            thread_id: thread.clone(),
            order,
            cursor,
            limit: limit.try_into()?,
        },
    }))
}

pub fn post_call(
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    thread: &ThreadId,
    operation_key: u32,
    body: &str,
    addressees: Vec<ActorIdentityId>,
) -> Result<CentralCall> {
    Ok(PostToThreadRpc::request(Envelope {
        target: organization.clone(),
        body: PostToThread {
            operation_id: uuid_key(operation_key).parse()?,
            workspace_id: workspace.clone(),
            thread_id: thread.clone(),
            body: body.to_owned().try_into()?,
            addressees,
        },
    }))
}

pub fn inbox_call(
    organization: &OrganizationId,
    workspace: Option<&WorkspaceId>,
    after: Option<PostId>,
    limit: u16,
    key: u32,
) -> Result<CentralCall> {
    Ok(FetchPersonInboxRpc::request(Envelope {
        target: organization.clone(),
        body: FetchPersonInbox {
            operation_id: uuid_key(key).parse()?,
            workspace_id: workspace.cloned(),
            after,
            limit: limit.try_into()?,
        },
    }))
}

pub fn nudge_call(
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    target: &SessionRef,
    operation_key: u32,
    body: &str,
) -> Result<CentralCall> {
    Ok(SendPersonDirectNudgeRpc::request(Envelope {
        target: organization.clone(),
        body: SendPersonDirectNudge {
            operation_id: uuid_key(operation_key).parse()?,
            workspace_id: workspace.clone(),
            target_machine_id: target.machine_id.clone(),
            target_session_id: target.session_id.clone(),
            body: body.to_owned().try_into()?,
        },
    }))
}

pub async fn list_threads(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    key: u32,
) -> Result<PersonBoardThreadPage> {
    thread_page(socket, organization, workspace, None, 100, key).await
}

pub async fn thread_page(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    after: Option<BoardThreadCursor>,
    limit: u16,
    key: u32,
) -> Result<PersonBoardThreadPage> {
    let call = list_threads_call(organization, workspace, after, limit, key)?;
    answered::<ListWorkspaceThreadsRpc>(board_call(socket, call, key).await?, organization)
}

/// One thread a person's calls name.
#[derive(Clone, Copy)]
pub struct ThreadScope<'a> {
    pub organization: &'a OrganizationId,
    pub workspace: &'a WorkspaceId,
    pub thread: &'a ThreadId,
}

pub async fn list_posts(
    socket: &mut WebSocket,
    scope: ThreadScope<'_>,
    order: Option<BoardPostOrder>,
    cursor: Option<PostId>,
    limit: u16,
    key: u32,
) -> Result<PersonBoardPostPage> {
    let call = list_posts_call(
        scope.organization,
        scope.workspace,
        scope.thread,
        order,
        cursor,
        limit,
        key,
    )?;
    answered::<ListThreadPostsRpc>(board_call(socket, call, key).await?, scope.organization)
}

pub async fn post(
    socket: &mut WebSocket,
    scope: ThreadScope<'_>,
    operation_key: u32,
    body: &str,
    addressees: Vec<ActorIdentityId>,
    key: u32,
) -> Result<PersonPostToThreadReply> {
    let call = post_call(
        scope.organization,
        scope.workspace,
        scope.thread,
        operation_key,
        body,
        addressees,
    )?;
    answered::<PostToThreadRpc>(board_call(socket, call, key).await?, scope.organization)
}

pub async fn inbox(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace: Option<&WorkspaceId>,
    after: Option<PostId>,
    limit: u16,
    key: u32,
) -> Result<PersonInboxPage> {
    let call = inbox_call(organization, workspace, after, limit, key)?;
    answered::<FetchPersonInboxRpc>(board_call(socket, call, key).await?, organization)
}

pub async fn nudge(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    target: &SessionRef,
    operation_key: u32,
    body: &str,
    key: u32,
) -> Result<PersonDirectNudgeReply> {
    let call = nudge_call(organization, workspace, target, operation_key, body)?;
    answered::<SendPersonDirectNudgeRpc>(board_call(socket, call, key).await?, organization)
}

/// Row counts of every table a Board or nudge write could touch, in Central's
/// store and the fixture workspace's store.
pub async fn board_write_counts(fixture: &impl PortableSessionFixture) -> Result<Vec<i64>> {
    let mut counts = Vec::new();
    for table in [
        "actor_identities",
        "actor_persons",
        "mail_messages",
        "runtime_request_log",
    ] {
        counts.push(count(fixture.read(count_statement(table)).await?)?);
    }
    for table in [
        "workspace_posts",
        "workspace_thread_members",
        "workspace_changes",
        "workspace_request_log",
    ] {
        counts.push(count(
            fixture.read_workspace(count_statement(table)).await?,
        )?);
    }
    Ok(counts)
}

fn count_statement(table: &'static str) -> Statement {
    let sql = match table {
        "actor_identities" => "SELECT COUNT(*) AS n FROM actor_identities",
        "actor_persons" => "SELECT COUNT(*) AS n FROM actor_persons",
        "mail_messages" => "SELECT COUNT(*) AS n FROM mail_messages",
        "runtime_request_log" => "SELECT COUNT(*) AS n FROM runtime_request_log",
        "workspace_posts" => "SELECT COUNT(*) AS n FROM workspace_posts",
        "workspace_thread_members" => "SELECT COUNT(*) AS n FROM workspace_thread_members",
        "workspace_changes" => "SELECT COUNT(*) AS n FROM workspace_changes",
        _ => "SELECT COUNT(*) AS n FROM workspace_request_log",
    };
    Statement {
        sql,
        args: Vec::new(),
    }
}

fn count(rows: central_storage::ReadOutcome) -> Result<i64> {
    match rows.rows.as_slice() {
        [row] => match row.as_slice() {
            [SqlValue::Integer(n)] => Ok(n.get()),
            other => Err(format!("unexpected count row {other:?}").into()),
        },
        other => Err(format!("expected one count row, got {other:?}").into()),
    }
}

/// The canonical actor Central minted for `person`, if any.
pub async fn person_actor(
    fixture: &impl PortableSessionFixture,
    person: &str,
) -> Result<Option<ActorIdentityId>> {
    let rows = fixture
        .read(Statement {
            sql: "SELECT actor_id FROM actor_persons WHERE person_id = ?1",
            args: vec![SqlValue::Text(person.to_owned())],
        })
        .await?;
    match rows.rows.as_slice() {
        [] => Ok(None),
        [row] => match row.as_slice() {
            [SqlValue::Text(actor)] => Ok(Some(actor.parse()?)),
            other => Err(format!("unexpected actor_persons row {other:?}").into()),
        },
        other => Err(format!("expected at most one actor_persons row, got {other:?}").into()),
    }
}
