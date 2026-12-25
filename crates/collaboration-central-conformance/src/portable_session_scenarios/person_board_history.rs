//! Board read invariants observed through the same Person Link on both hosts.
use super::super::{
    BoundSession, PortableSessionFixture, owner_with_fresh_2fa,
    person_board_calls::{
        ThreadScope, inbox, list_posts, list_threads, person_actor, post, thread_page,
    },
    text,
};
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::{
    BoardThreadCursor, PersonBoardIdentity, PersonBoardRefusalReason, PersonPostToThreadReply,
    PersonSeatedActor, PersonSessionLiveness,
};
use central_storage::{AlarmUpdate, GuardedStatement, RowExpectation, Statement, StatementBatch};
use reqwest_websocket::WebSocket;
use workspace_ids::{ActorIdentityId, ThreadId};

pub(super) async fn check_activity_pages(
    socket: &mut WebSocket,
    scope: ThreadScope<'_>,
    activity: i64,
    later: &ThreadId,
    moved: &BoundSession,
) -> Result<()> {
    let org = scope.organization;
    let ws = scope.workspace;
    let first = thread_page(socket, org, ws, None, 1, 0xb_0210).await?;
    let [head] = first.threads.as_slice() else {
        return Err(format!("expected a single first thread: {first:?}").into());
    };
    let expected = BoardThreadCursor {
        last_activity_at_ms: activity,
        thread_id: scope.thread.clone(),
    };
    if &head.thread_id != scope.thread
        || head.post_count != 2
        || head.last_activity_at_ms != activity
        || head.last_post_preview.as_deref() != Some("Hello agent")
        || first.next.as_ref() != Some(&expected)
    {
        return Err(format!(
            "reply did not move original thread to front: {first:?}, wanted {expected:?}"
        )
        .into());
    }
    let second = thread_page(socket, org, ws, first.next, 1, 0xb_0211).await?;
    let [tail] = second.threads.as_slice() else {
        return Err(format!("expected one remaining thread: {second:?}").into());
    };
    let seat = tail
        .seated_actors
        .iter()
        .find(|seat| seat.actor_id.as_str() == moved.central_session_id.as_str())
        .ok_or("moved session has no seat")?;
    if &tail.thread_id != later
        || tail.last_activity_at_ms >= activity
        || second.next.is_some()
        || seat.identity
            != (PersonBoardIdentity::AgentSession {
                session: moved.address.clone(),
            })
        || seat.machine_id.as_ref() != Some(&moved.address.machine_id)
        || seat.session_id.as_ref() != Some(&moved.address.session_id)
        || seat.session_liveness != PersonSessionLiveness::Active
    {
        return Err(format!("wrong continuation or stale attachment: {second:?}").into());
    }
    Ok(())
}

fn unknown(seat: &PersonSeatedActor, id: &ActorIdentityId) -> bool {
    &seat.actor_id == id
        && seat.identity == (PersonBoardIdentity::Unknown {})
        && seat.display_name == "Unknown actor"
        && seat.session_liveness == PersonSessionLiveness::Offline
        && seat.machine_id.is_none()
        && seat.session_id.is_none()
}

pub(super) async fn check_history(
    fixture: &impl PortableSessionFixture,
    owner: &mut WebSocket,
    reader: &mut WebSocket,
    scope: ThreadScope<'_>,
    recipient: &ActorIdentityId,
) -> Result<()> {
    let org = scope.organization;
    let ws = scope.workspace;
    let person = owner_with_fresh_2fa(org, fixture.now_seconds())?;
    let PersonPostToThreadReply::Posted { post_id } = post(
        owner,
        scope,
        0xb_0220,
        "Historical",
        vec![recipient.clone()],
        0xb_0221,
    )
    .await?
    else {
        return Err("historical fixture post refused".into());
    };
    let author = person_actor(fixture, &person.id)
        .await?
        .ok_or("fixture author has no identity")?;
    let PersonPostToThreadReply::Posted { post_id: addressed } = post(
        reader,
        scope,
        0xb_0230,
        "Historical addressee",
        vec![author.clone()],
        0xb_0231,
    )
    .await?
    else {
        return Err("addressing the known author failed".into());
    };
    // Remove only the synthetic Central binding. The workspace retains the seat and the post.
    let change = |sql| GuardedStatement {
        statement: Statement {
            sql,
            args: vec![text(author.as_str())],
        },
        expect: RowExpectation::Exactly(1),
    };
    fixture
        .write(StatementBatch {
            statements: vec![
                change("DELETE FROM actor_persons WHERE actor_id=?1"),
                change("DELETE FROM actor_identities WHERE actor_id=?1"),
            ],
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    let threads = list_threads(reader, org, ws, 0xb_0222).await?;
    if !threads.threads.iter().any(|thread| {
        &thread.thread_id == scope.thread
            && thread
                .seated_actors
                .iter()
                .any(|seat| unknown(seat, &author))
    }) {
        return Err(format!("lost historical seat: {threads:?}").into());
    }
    let posts = list_posts(reader, scope, None, None, 100, 0xb_0223).await?;
    if !posts.posts.iter().any(|p| {
        p.post_id == post_id
            && p.author_actor_id == author
            && p.author_identity == (PersonBoardIdentity::Unknown {})
    }) || !posts.actors.iter().any(|seat| unknown(seat, &author))
    {
        return Err(format!("lost historical author: {posts:?}").into());
    }
    let page = inbox(reader, org, Some(ws), None, 100, 0xb_0224).await?;
    if !page.items.iter().any(|p| {
        !p.read
            && p.post_id == post_id
            && p.author_actor_id == author
            && p.author_identity == (PersonBoardIdentity::Unknown {})
    }) {
        return Err(format!("lost inbox item: {page:?}").into());
    }
    let refused = post(
        reader,
        scope,
        0xb_0225,
        "cannot address",
        vec![author.clone()],
        0xb_0226,
    )
    .await?;
    if refused
        != (PersonPostToThreadReply::Refused {
            reason: PersonBoardRefusalReason::InvalidAddressee {},
        })
    {
        return Err(format!("historical address result: {refused:?}").into());
    }

    let incomplete = change(
        "INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) \
         VALUES (?1,'session','2026-12-01T00:00:00Z','2026-12-01T00:00:00Z')",
    );
    fixture
        .write(StatementBatch {
            statements: vec![incomplete],
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    let threads = list_threads(reader, org, ws, 0xb_0227).await?;
    assert!(threads.threads.iter().any(|thread| {
        &thread.thread_id == scope.thread
            && thread
                .seated_actors
                .iter()
                .any(|seat| unknown(seat, &author))
    }));
    let posts = list_posts(reader, scope, None, None, 100, 0xb_0228).await?;
    assert!(posts.posts.iter().any(|post| post.post_id == post_id
        && post.author_actor_id == author
        && post.author_identity == (PersonBoardIdentity::Unknown {})));
    assert!(
        posts
            .posts
            .iter()
            .any(|post| post.post_id == addressed && post.addressees.contains(&author))
    );
    assert_eq!(
        posts
            .actors
            .iter()
            .filter(|seat| unknown(seat, &author))
            .count(),
        1
    );
    let page = inbox(reader, org, Some(ws), None, 100, 0xb_0229).await?;
    assert!(page.items.iter().any(|post| !post.read
        && post.post_id == post_id
        && post.author_actor_id == author
        && post.author_identity == (PersonBoardIdentity::Unknown {})));
    let restore_person = GuardedStatement {
        statement: Statement {
            sql: "INSERT INTO actor_persons(actor_id,person_id,created_at,updated_at) \
                  SELECT actor_id,?2,created_at,updated_at FROM actor_identities WHERE actor_id=?1",
            args: vec![text(author.as_str()), text(&person.id)],
        },
        expect: RowExpectation::Exactly(1),
    };
    fixture
        .write(StatementBatch {
            statements: vec![
                change("UPDATE actor_identities SET actor_kind='person' WHERE actor_id=?1"),
                restore_person,
            ],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
}
