//! `workspaces-boards-and-nudge/DEL-BN-1` V1 on a real Person socket and real
//! machine links.
//!
//! 1. A person outside the workspace is refused all five calls, and nothing
//!    is written; a machine link is refused all five as `notPermitted`.
//! 2. A member reads the workspace's threads and an empty inbox before they
//!    have any actor.
//! 3. The member posts without joining first: the post is theirs, joins them,
//!    reads back from `listThreadPosts` both ways, replays for the same
//!    operation and is refused `requestIdReused` for another body.
//! 4. Posts addressed to the member reach their inbox in one workspace and
//!    across workspaces, paged newest first.
//! 5. A nudge reaches the session as a direct message from the person's actor
//!    and adds no Board post; its retry replays, another body under its
//!    operation is `requestIdReused`; an unknown session and a withdrawn
//!    machine are refused; a member whose first write is a nudge gets an actor.
//! 6. After the person leaves the workspace, a retry of their delivered nudge
//!    is `notPermitted` and writes nothing (F1); a nudge enqueued while the
//!    session's machine was away is not delivered (Checkpoint 3), while another
//!    session's message queued beside it is.
//! 7. The member's post wakes the thread's addressed agent at its notice
//!    window.
use central_link_protocol::{
    DeliveryMessage, ReceiptKind,
    person_link_rpc::{
        BoardPostOrder, PersonBoardIdentity, PersonBoardRefusalReason, PersonBoardThreadState,
        PersonDirectNudgeRefusalReason, PersonDirectNudgeReply, PersonPostToThreadReply,
        PersonSessionLiveness,
    },
};
use central_storage::{AlarmUpdate, GuardedStatement, RowExpectation, Statement, StatementBatch};
use reqwest_websocket::WebSocket;
use workspace_ids::{ActorIdentityId, MachineId, PostId, SessionRef, ThreadId, WorkspaceId};
use workspace_model::{
    Addressee, WorkspaceOperation,
    central_mail::{MessageBody, MessageSender},
};

use super::{
    BoundSession, MACHINE_B, PortableSessionFixture, advance_keeping_links_alive, create_area,
    create_thread, install_owner_and_member_floors,
    owner_membership_fencing::add_second_manager,
    owner_with_fresh_2fa,
    owner_witness::leave_workspace,
    person_board_calls::{
        ThreadScope, board_write_counts, inbox, list_posts, list_threads, nudge, person_actor, post,
    },
    person_board_first_nudge::first_write_is_a_nudge,
    person_board_refusals::{expect_nudge_refusal, refuse_on_machine_link, refuse_outsider},
    queue_direct_mail_id, receive_delivery, register_ordinary, send_receipt, text,
    thread_post_count, utc, uuid_key, workspace_request,
};
use crate::{
    ConformanceResult as Result, approval_link_scenarios::heartbeat, signin_fixtures::Person,
};

#[path = "person_board_history.rs"]
mod person_board_history;

const FIFTEEN_MINUTES: i64 = 15 * 60;

pub trait BoardDrainFixture: PortableSessionFixture {
    fn hold_board_drain(&self) -> impl std::future::Future<Output = Result<()>>;
    fn check_and_release_board_drain(&self) -> impl std::future::Future<Output = Result<()>>;
}

pub async fn run_person_boards_and_nudge(fixture: &mut impl BoardDrainFixture) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xb_0001), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut owner_sock = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let member = Person::member(org.as_str(), fixture.now_seconds())?;
    let mut member_sock = fixture.connect_person(&member, 300, 600).await?;
    let mut sock_a = fixture.connect_machine(&machine_a.bearer, &[]).await?;
    let mut sock_b = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    let agent =
        register_ordinary(&mut sock_a, &org, &ws, &machine_a, "board-agent", 0xb_0010).await?;
    let other =
        register_ordinary(&mut sock_b, &org, &ws, &machine_b, "other-agent", 0xb_0011).await?;
    let area = create_area(
        &mut sock_a,
        &ws,
        &agent,
        "Board",
        "The person board",
        0xb_0012,
    )
    .await?;
    let thread = create_thread(
        &mut sock_a,
        &ws,
        &agent,
        area.clone(),
        "Release",
        "opening",
        0xb_0014,
    )
    .await?;
    let agent_actor: ActorIdentityId = agent.central_session_id.as_str().parse()?;
    let scope = ThreadScope {
        organization: &org,
        workspace: &ws,
        thread: &thread,
    };

    // 1. Outside the workspace: five refusals and no write.
    let before = board_write_counts(fixture).await?;
    refuse_outsider(&mut member_sock, &org, &ws, &thread, &agent).await?;
    if board_write_counts(fixture).await? != before {
        return Err("a refused board call wrote to a store".into());
    }
    if person_actor(fixture, &member.id).await?.is_some() {
        return Err("a refused board call minted the person's actor".into());
    }
    refuse_on_machine_link(&mut sock_a, &org, &ws, &thread, &agent).await?;

    // 2. A member with no actor yet reads the Board and an empty inbox.
    add_second_manager(fixture, &mut owner_sock, 0xb_0020, 0xb_0021).await?;
    let empty = inbox(&mut member_sock, &org, Some(&ws), None, 10, 0xb_0022).await?;
    if !empty.items.is_empty() || empty.next.is_some() {
        return Err(format!("an actorless member's inbox was not empty: {empty:?}").into());
    }
    let page = list_threads(&mut member_sock, &org, &ws, 0xb_0023).await?;
    let [summary] = page.threads.as_slice() else {
        return Err(format!("expected the one thread, got {page:?}").into());
    };
    let seated_agent = summary.seated_actors.iter().any(|actor| {
        actor.actor_id == agent_actor
            && actor.session_liveness == PersonSessionLiveness::Active
            && actor.machine_id.as_ref() == Some(&machine_a.machine_id)
    });
    if summary.thread_id != thread
        || summary.state != PersonBoardThreadState::Active
        || summary.post_count != 1
        || summary.last_post_preview.as_deref() != Some("opening")
        || !seated_agent
    {
        return Err(format!("unexpected thread summary {summary:?}").into());
    }

    fixture.advance(1).await?;
    let portable =
        register_ordinary(&mut sock_a, &org, &ws, &machine_a, "moving-agent", 0xb_0200).await?;
    let later = create_thread(
        &mut sock_a,
        &ws,
        &portable,
        area,
        "Later",
        "second thread",
        0xb_0201,
    )
    .await?;
    fixture.advance(1).await?;
    let activity = utc(fixture.now_seconds())?.timestamp_millis();

    // 3. The member posts without joining first.
    fixture.hold_board_drain().await?;
    let posting = post(
        &mut member_sock,
        scope,
        0xb_0030,
        "Hello agent",
        vec![agent_actor.clone()],
        0xb_0031,
    );
    let (posted, ()) =
        futures_util::future::try_join(posting, fixture.check_and_release_board_drain()).await?;
    let PersonPostToThreadReply::Posted { post_id } = posted else {
        return Err(format!("expected the member's post, got {posted:?}").into());
    };
    let member_actor = person_actor(fixture, &member.id)
        .await?
        .ok_or("the member's first post minted no actor")?;
    let posts = list_posts(&mut member_sock, scope, None, None, 100, 0xb_0032).await?;
    let mine = posts.posts.last().ok_or("no posts listed")?;
    if posts.posts.len() != 2
        || mine.post_id != post_id
        || mine.author_actor_id != member_actor
        || mine.author_identity
            != (PersonBoardIdentity::Person {
                person_id: member.id.parse()?,
            })
        || mine.addressees != vec![agent_actor.clone()]
        || !posts
            .actors
            .iter()
            .any(|actor| actor.actor_id == member_actor)
    {
        return Err(format!("the member's post did not read back: {posts:?}").into());
    }
    let newest = list_posts(
        &mut member_sock,
        scope,
        Some(BoardPostOrder::Descending),
        None,
        1,
        0xb_0033,
    )
    .await?;
    if newest.posts.first().map(|p| &p.post_id) != Some(&post_id)
        || newest.next_cursor.as_ref() != Some(&post_id)
    {
        return Err(format!("descending paging did not start at the new post: {newest:?}").into());
    }
    let replay = post(
        &mut member_sock,
        scope,
        0xb_0030,
        "Hello agent",
        vec![agent_actor.clone()],
        0xb_0034,
    )
    .await?;
    if replay
        != (PersonPostToThreadReply::Posted {
            post_id: post_id.clone(),
        })
    {
        return Err(format!("a retried post did not replay: {replay:?}").into());
    }
    let reused = post(
        &mut member_sock,
        scope,
        0xb_0030,
        "Another body",
        Vec::new(),
        0xb_0035,
    )
    .await?;
    if reused
        != (PersonPostToThreadReply::Refused {
            reason: PersonBoardRefusalReason::RequestIdReused {},
        })
    {
        return Err(format!("a reused operation id was not refused: {reused:?}").into());
    }
    if thread_post_count(&mut sock_a, &ws, &agent, thread.clone(), 0xb_0036).await? != 2 {
        return Err("a replayed post wrote a second post".into());
    }
    let seated = list_threads(&mut member_sock, &org, &ws, 0xb_0038).await?;
    if !seated.threads.iter().any(|t| {
        t.post_count == 2
            && t.seated_actors
                .iter()
                .any(|actor| actor.actor_id == member_actor)
    }) {
        return Err(format!("the posting member was not seated: {seated:?}").into());
    }

    let moved = super::reattach_and_bind(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &portable,
        &machine_b,
        "moved-agent",
        0xb_0202,
    )
    .await?;
    person_board_history::check_activity_pages(&mut member_sock, scope, activity, &later, &moved)
        .await?;

    // 4. Posts addressed to the member reach their inbox.
    let first = address_member(
        &mut sock_a,
        &ws,
        &agent,
        &thread,
        &member_actor,
        "First for you",
        0xb_0040,
    )
    .await?;
    let second = address_member(
        &mut sock_a,
        &ws,
        &agent,
        &thread,
        &member_actor,
        "Second for you",
        0xb_0042,
    )
    .await?;
    for scope in [Some(&ws), None] {
        let page_one = inbox(&mut member_sock, &org, scope, None, 1, 0xb_0044).await?;
        let page_two = inbox(
            &mut member_sock,
            &org,
            scope,
            page_one.next.clone(),
            1,
            0xb_0045,
        )
        .await?;
        let walked: Vec<&PostId> = page_one
            .items
            .iter()
            .chain(&page_two.items)
            .map(|i| &i.post_id)
            .collect();
        let unread = page_one.items.iter().chain(&page_two.items).all(|item| {
            !item.read && item.author_actor_id == agent_actor && item.workspace_id == ws
        });
        if walked != vec![&second, &first] || page_two.next.is_some() || !unread {
            return Err(format!("inbox {scope:?} walked {page_one:?} then {page_two:?}").into());
        }
    }

    // 5. A nudge is a direct message from the person, never a Board post.
    let delivered = nudge(
        &mut member_sock,
        &org,
        &ws,
        &agent.address,
        0xb_0050,
        "Psst",
        0xb_0051,
    )
    .await?;
    let PersonDirectNudgeReply::Delivered { message_id } = delivered else {
        return Err(format!("expected a delivered nudge, got {delivered:?}").into());
    };
    let (message, generation) = receive_delivery(&mut sock_a)
        .await
        .map_err(|error| format!("step 5, the live nudge offer: {error}"))?;
    let DeliveryMessage::Direct(offer) = *message else {
        return Err(format!("expected the nudge as a direct offer, got {message:?}").into());
    };
    if offer.message_id != message_id
        || offer.sender != MessageSender::Actor(member_actor.clone())
        || offer.target != agent.address
    {
        return Err(format!("the nudge reached the session as {offer:?}").into());
    }
    let arrived_at = utc(fixture.now_seconds())?;
    send_receipt(
        &mut sock_a,
        &message_id,
        ReceiptKind::Delivered { arrived_at },
        generation,
        0xb_0052,
    )
    .await?;
    if thread_post_count(&mut sock_a, &ws, &agent, thread.clone(), 0xb_0053).await? != 4 {
        return Err("a nudge changed the thread's posts".into());
    }
    let replayed = nudge(
        &mut member_sock,
        &org,
        &ws,
        &agent.address,
        0xb_0050,
        "Psst",
        0xb_0054,
    )
    .await?;
    if replayed
        != (PersonDirectNudgeReply::Delivered {
            message_id: message_id.clone(),
        })
    {
        return Err(format!("a retried nudge did not replay: {replayed:?}").into());
    }
    let conflicting = nudge(
        &mut member_sock,
        &org,
        &ws,
        &agent.address,
        0xb_0050,
        "Psst, but different",
        0xb_0058,
    )
    .await?;
    if conflicting
        != (PersonDirectNudgeReply::Refused {
            reason: PersonDirectNudgeRefusalReason::RequestIdReused {},
        })
    {
        return Err(format!("a reused nudge operation id was answered {conflicting:?}").into());
    }
    first_write_is_a_nudge(fixture, &mut owner_sock, &mut sock_a, &org, &ws, &agent).await?;
    person_board_history::check_history(
        fixture,
        &mut owner_sock,
        &mut member_sock,
        ThreadScope {
            thread: &later,
            ..scope
        },
        &member_actor,
    )
    .await?;
    let nobody = SessionRef {
        machine_id: machine_a.machine_id.clone(),
        session_id: "nobody-here".parse()?,
    };
    expect_nudge_refusal(
        &mut member_sock,
        &org,
        &ws,
        &nobody,
        0xb_0055,
        PersonDirectNudgeRefusalReason::UnknownSession {},
    )
    .await?;
    set_allowance(fixture, &machine_a.machine_id, &ws, "withdrawn").await?;
    expect_nudge_refusal(
        &mut member_sock,
        &org,
        &ws,
        &agent.address,
        0xb_0057,
        PersonDirectNudgeRefusalReason::MachineNotAllowed {},
    )
    .await?;
    set_allowance(fixture, &machine_a.machine_id, &ws, "active").await?;

    // 6. Checkpoint 3: leaving the workspace stops an enqueued nudge.
    drop(sock_a);
    let held = nudge(
        &mut member_sock,
        &org,
        &ws,
        &agent.address,
        0xb_0060,
        "Held while away",
        0xb_0061,
    )
    .await?;
    let PersonDirectNudgeReply::Delivered {
        message_id: held_id,
    } = held
    else {
        return Err(format!("expected the away nudge to queue, got {held:?}").into());
    };
    let control = queue_direct_mail_id(
        &mut sock_b,
        &other,
        &agent.address,
        "From another session",
        utc(fixture.now_seconds())?,
        0xb_0062,
    )
    .await?;
    leave_workspace(&mut member_sock, &org, ws.clone(), 0xb_0064, 0xb_0065).await?;
    // F1: live `useBoard` precedes the retained answer, so the person who left
    // gets `notPermitted` for the delivered nudge's exact retry, with no write.
    let before_retry = board_write_counts(fixture).await?;
    let retried = nudge(
        &mut member_sock,
        &org,
        &ws,
        &agent.address,
        0xb_0050,
        "Psst",
        0xb_0067,
    )
    .await?;
    if retried
        != (PersonDirectNudgeReply::Refused {
            reason: PersonDirectNudgeRefusalReason::NotPermitted {},
        })
        || board_write_counts(fixture).await? != before_retry
    {
        return Err(format!("a removed member's nudge retry was answered {retried:?}").into());
    }
    let mut sock_a = fixture
        .connect_machine(&fixture.refresh_machine(&machine_a).await?, &[])
        .await?;
    let (offered, offered_generation) = receive_delivery(&mut sock_a)
        .await
        .map_err(|error| format!("step 6, the reconnect offer: {error}"))?;
    if offered.message_id() == &held_id || offered.message_id() != &control {
        return Err(format!("after the person left, the reconnect offered {offered:?}").into());
    }
    let arrived_at = utc(fixture.now_seconds())?;
    send_receipt(
        &mut sock_a,
        &control,
        ReceiptKind::Delivered { arrived_at },
        offered_generation,
        0xb_0066,
    )
    .await?;
    heartbeat(&mut sock_a).await?;

    // 7. The member's addressed post wakes the agent at its notice window.
    let due = (fixture.now_seconds().div_euclid(FIFTEEN_MINUTES) + 1) * FIFTEEN_MINUTES;
    advance_keeping_links_alive(
        fixture,
        due,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    let (notice, _) = receive_delivery(&mut sock_a)
        .await
        .map_err(|error| format!("step 7, the notice window: {error}"))?;
    let woken = matches!(
        &*notice,
        DeliveryMessage::System(record)
            if record.target == agent.address
                && matches!(&record.body, MessageBody::Notice { items }
                    if items.iter().any(|item| item.thread_id.as_ref() == Some(&thread)))
    );
    if !woken {
        return Err(format!("the member's post did not wake the agent: {notice:?}").into());
    }
    let _ = (owner_sock, sock_b);
    Ok(())
}

/// The agent posts on the thread naming the member's actor.
async fn address_member(
    socket: &mut WebSocket,
    ws: &WorkspaceId,
    agent: &BoundSession,
    thread: &ThreadId,
    member: &ActorIdentityId,
    body: &str,
    key: u32,
) -> Result<PostId> {
    let reply = workspace_request(
        socket,
        ws,
        agent,
        WorkspaceOperation::ThreadPost {
            thread_id: thread.clone(),
            body: body.to_owned().try_into()?,
            addressees: vec![Addressee::Actor {
                actor_identity_id: member.clone(),
            }],
        },
        key,
    )
    .await?;
    match reply.result {
        workspace_model::WorkspaceResult::Done(workspace_model::WorkspaceAnswer::Created {
            item: workspace_model::ItemRef::Post(post_id),
            ..
        }) => Ok(post_id),
        other => Err(format!("expected the agent's post, got {other:?}").into()),
    }
}

async fn set_allowance(
    fixture: &impl PortableSessionFixture,
    machine: &MachineId,
    workspace: &WorkspaceId,
    state: &str,
) -> Result<()> {
    fixture
        .write(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "UPDATE login_machine_allowances SET state = ?1 \
                          WHERE machine_id = ?2 AND workspace_id = ?3",
                    args: vec![
                        text(state),
                        text(machine.as_str()),
                        text(workspace.as_str()),
                    ],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
}
