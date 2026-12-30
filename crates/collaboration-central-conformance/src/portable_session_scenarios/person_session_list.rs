//! `sessions/DEL-22` V21 on a real Person socket and real machine links
//! (R57): a person lists only sessions in workspaces where their active
//! membership grants `ReadSessions`, on machines whose allowance into that
//! workspace is active, with the newest title the Router projected, across
//! reordered updates, a Router reconnect and a move to another machine; and
//! paging by whole reply frames leaks nothing after a membership or allowance
//! is taken away between pages.
//!
//! The parity walk exercises scoping, projected titles, literal filtering
//! and byte-limited paging across revocation. The unreadable-row walk
//! checks both person and machine views of the same stored sessions.
#[path = "person/person_session_control.rs"]
mod person_session_control;
#[path = "unreadable_session_lists.rs"]
pub mod unreadable_session_lists;

use central_link_protocol::{
    CentralLinkRpc, DataFrame, FrameDirection, LINK_MAX_EGRESS_TEXT_BYTES, LinkFrame,
    TypedCallResult, decode_text,
    person_link_rpc::{
        ListPersonSessions, ListPersonSessionsRpc, PersonSessionCursor, PersonSessionPage,
        PersonSessionState,
    },
    session_lifecycle_rpc::{RegisterFleetSessionRpc, UpdateSessionTitleRpc},
};
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
};
use fleet_identity_protocol::{
    AttachmentGeneration, HarnessKind, OrganizationId, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterMode, SessionCreator, SessionKind, SessionTitle,
    TitleSequence, UpdateSessionTitle, UpdateSessionTitleReply,
};
use fleet_rpc::Envelope;
use reqwest_websocket::{Message, WebSocket};
use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};

use super::{
    BoundSession, MACHINE_B, MACHINE_C, MachineHandle, PortableSessionFixture, call_central,
    install_owner_and_member_floors,
    owner_membership_fencing::add_second_manager,
    owner_with_fresh_2fa,
    owner_witness::{join_as_owner, leave_workspace, send_person_call},
    reattach_and_bind, text, uuid_key,
};
use crate::{
    ConformanceResult as Result, fixture_link_reader::read_fixture_frame, signin_fixtures::Person,
};

/// Sessions registered for the paging walk.
const PAGED_SESSIONS: u32 = 100;
/// Paged sessions registered at one fixture second.
const PAGED_PER_GROUP: u32 = 25;

pub async fn run_person_session_list_parity_and_revocation(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xd2201), true)
        .await?;
    let machine_c = fixture
        .enroll_machine(MACHINE_C, &uuid_key(0xd2202), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut owner_sock = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    add_second_manager(fixture, &mut owner_sock, 0xd2203, 0xd2204).await?;
    let member = Person::member(org.as_str(), fixture.now_seconds())?;
    let mut member_sock = fixture.connect_person(&member, 300, 600).await?;
    let mut sock_a = fixture.connect_machine(&machine_a.bearer, &[]).await?;
    let mut sock_b = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    crate::approval_link_scenarios::announce_mac_calls(
        &mut sock_b,
        vec![central_link_protocol::MacCallKind::ControlSession],
    )
    .await?;
    let mut sock_c = fixture.connect_machine(&machine_c.bearer, &[]).await?;

    // 2. Titles.
    let alpha = register_titled(
        &mut sock_a,
        &org,
        &ws,
        &machine_a,
        "alpha",
        Some("Alpha registered"),
        0xd2210,
    )
    .await?;
    let bravo = register_with_mode(
        RegisterMode::Ephemeral { recovery: false },
        &mut sock_b,
        &org,
        &ws,
        &machine_b,
        "bravo",
        Some("Bravo 50%_done"),
        0xd2211,
    )
    .await?;
    expect_title(
        &mut sock_a,
        &org,
        &alpha,
        2,
        "Alpha two",
        0xd2212,
        applied(2)?,
    )
    .await?;
    expect_title(
        &mut sock_a,
        &org,
        &alpha,
        1,
        "Alpha one",
        0xd2213,
        stale(2)?,
    )
    .await?;
    // The Router reconnects and counts from 1 again: Central answers its
    // number and the same title, numbered past it, applies.
    drop(sock_a);
    let mut sock_a = fixture
        .connect_machine(&fixture.refresh_machine(&machine_a).await?, &[])
        .await?;
    expect_title(
        &mut sock_a,
        &org,
        &alpha,
        1,
        "Alpha three",
        0xd2214,
        stale(2)?,
    )
    .await?;
    expect_title(
        &mut sock_a,
        &org,
        &alpha,
        3,
        "Alpha three",
        0xd2215,
        applied(3)?,
    )
    .await?;
    // The move to C resets the number: C's first update applies; A's late
    // update fails the attachment fence, and A, no longer holding the
    // session, reads it as one that does not exist.
    let alpha_on_c = reattach_and_bind(
        fixture,
        &mut owner_sock,
        &mut sock_c,
        &alpha,
        &machine_c,
        "alpha-on-c",
        0xd2220,
    )
    .await?;
    expect_title(
        &mut sock_c,
        &org,
        &alpha_on_c,
        1,
        "Alpha moved 50%_done",
        0xd2224,
        applied(1)?,
    )
    .await?;
    expect_title(
        &mut sock_a,
        &org,
        &alpha,
        9,
        "Alpha late",
        0xd2225,
        UpdateSessionTitleReply::NoSuchSession {},
    )
    .await?;

    side_visibility::check(&mut member_sock, &mut sock_b, &org, &alpha, &bravo).await?;
    // 1. Scoping. Positive control first: both machines are allowed, so the
    //    member sees both sessions.
    let both = list(&mut member_sock, &org, None, None, 100, 0xd2229).await?;
    let mut both_ids: Vec<_> = both
        .sessions
        .iter()
        .map(|s| s.central_session_id.clone())
        .collect();
    both_ids.sort();
    let mut expected_both = vec![
        alpha.central_session_id.clone(),
        bravo.central_session_id.clone(),
    ];
    expected_both.sort();
    if both_ids != expected_both {
        return Err(format!("expected both allowed sessions, got {both:?}").into());
    }
    // Each row carries its current attachment's generation: the moved
    // session's second attachment, and bravo's first.
    let moved_generation = AttachmentGeneration::try_from(2_u64)?;
    if alpha_on_c.generation != moved_generation {
        return Err(format!("the move answered generation {:?}", alpha_on_c.generation).into());
    }
    for listed in &both.sessions {
        let expected = if listed.central_session_id == alpha.central_session_id {
            moved_generation
        } else {
            AttachmentGeneration::INITIAL
        };
        let expected_summary = if listed.central_session_id == alpha.central_session_id {
            "Summary for Alpha moved 50%_done"
        } else {
            "At registration"
        };
        if listed.working_folder.as_ref().map(|folder| folder.as_str()) != Some("/fixture/project")
            || listed.summary.as_ref().map(|summary| summary.as_str()) != Some(expected_summary)
        {
            return Err(format!("missing or stale display metadata: {listed:?}").into());
        }
        if listed.attachment_generation != expected {
            return Err(format!("expected generation {expected:?}, got {listed:?}").into());
        }
    }
    person_session_control::close_and_reopen(&mut member_sock, &mut sock_b, &org, &ws, &bravo)
        .await?;
    // Then withdraw B, and the Owner leaves the workspace.
    set_allowance(fixture, &machine_b.machine_id, &ws, "withdrawn").await?;
    person_session_control::require_close_denied(&mut member_sock, &org, &ws, &bravo, 0xd4107)
        .await?;
    leave_workspace(&mut owner_sock, &org, ws.clone(), 0xd2230, 0xd2231).await?;
    let page = list(&mut member_sock, &org, None, None, 100, 0xd2232).await?;
    let [listed] = page.sessions.as_slice() else {
        return Err(format!("expected only the allowed session, got {page:?}").into());
    };
    if listed.central_session_id != alpha.central_session_id
        || listed.read_address != alpha_on_c.address
        || listed.attachment_generation != moved_generation
        || listed.title.as_ref().map(SessionTitle::as_str) != Some("Alpha moved 50%_done")
        || listed.session_state != PersonSessionState::Active
        || listed.agent_program != HarnessKind::Codex
        || listed.workspace_id != ws
        || page.next.is_some()
    {
        return Err(format!("unexpected member listing: {page:?}").into());
    }
    person_session_control::require_close_denied(&mut owner_sock, &org, &ws, &alpha_on_c, 0xd4106)
        .await?;
    let owner_page = list(&mut owner_sock, &org, None, None, 100, 0xd2233).await?;
    if !owner_page.sessions.is_empty() || owner_page.next.is_some() {
        return Err(format!("a non-member Owner listed sessions: {owner_page:?}").into());
    }

    // 3. Filter: literal wildcards, and unreadable equals unknown.
    for (filter, expected, key) in [
        ("0%_d", 1, 0xd2240),
        ("moved", 1, 0xd2241),
        ("a%e", 0, 0xd2242),
        ("Bravo", 0, 0xd2243),
        ("no such title", 0, 0xd2244),
    ] {
        let found = list(&mut member_sock, &org, Some(filter), None, 100, key).await?;
        if found.sessions.len() != expected || found.next.is_some() {
            return Err(format!("filter {filter:?} answered {found:?}").into());
        }
    }

    // Restore the enrolled owner's standing before creating the paging population.
    join_as_owner(&mut owner_sock, &org, ws.clone(), 0xd2263, 0xd2264).await?;
    // 4. Paging by whole reply frames, in four registration groups a second
    //    apart.
    let mut paged = Vec::new();
    for n in 0..PAGED_SESSIONS {
        if n % PAGED_PER_GROUP == 0 {
            fixture.advance(1).await?;
        }
        let agent = format!("{}{n:06}", "\"".repeat(4090));
        let title = format!("{}{n:06}", "\u{1}".repeat(1018));
        paged.push(
            register_titled(
                &mut sock_a,
                &org,
                &ws,
                &machine_a,
                &agent,
                Some(&title),
                0xd3000 + n,
            )
            .await?,
        );
    }
    let expected = mix_registration_times(fixture, &paged, &alpha).await?;
    let mut walked: Vec<CentralSessionId> = Vec::new();
    let mut after = None;
    let mut pages = 0;
    loop {
        let page = list(
            &mut member_sock,
            &org,
            None,
            after.clone(),
            100,
            0xd2250 + pages,
        )
        .await?;
        pages += 1;
        walked.extend(page.sessions.iter().map(|s| s.central_session_id.clone()));
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    // The walk is compared as returned: exactly the stored order, newest
    // registration first and ties by id, highest first.
    if pages < 2 || walked != expected {
        return Err(format!(
            "paging walked {} sessions in {pages} pages, not the stored order of {}: \
             walked {walked:?}, expected {expected:?}",
            walked.len(),
            expected.len()
        )
        .into());
    }

    // A withdrawn allowance between pages: page 2 holds nothing on A.
    let first = list(&mut member_sock, &org, None, None, 100, 0xd2260).await?;
    let next = first.next.clone().ok_or("the first page must continue")?;
    set_allowance(fixture, &machine_a.machine_id, &ws, "withdrawn").await?;
    let second = list(&mut member_sock, &org, None, Some(next), 100, 0xd2261).await?;
    let only_alpha = matches!(
        second.sessions.as_slice(),
        [only] if only.central_session_id == alpha.central_session_id
            && only.read_address.machine_id != machine_a.machine_id
    );
    if !only_alpha || second.next.is_some() {
        return Err(format!("page 2 after withdrawing A leaked: {second:?}").into());
    }
    set_allowance(fixture, &machine_a.machine_id, &ws, "active").await?;

    // A removed membership between pages: page 2 is empty.
    let first = list(&mut member_sock, &org, None, None, 100, 0xd2262).await?;
    let next = first.next.clone().ok_or("the first page must continue")?;
    leave_workspace(&mut member_sock, &org, ws.clone(), 0xd2265, 0xd2266).await?;
    let second = list(&mut member_sock, &org, None, Some(next), 100, 0xd2267).await?;
    if !second.sessions.is_empty() || second.next.is_some() {
        return Err(format!("page 2 after leaving leaked: {second:?}").into());
    }
    person_session_control::seal_and_refuse_reopen(
        &mut owner_sock,
        &mut sock_c,
        &org,
        &ws,
        &alpha_on_c,
    )
    .await?;
    Ok(())
}

pub(super) async fn register_titled(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    machine: &MachineHandle,
    agent_session: &str,
    title: Option<&str>,
    key: u32,
) -> Result<BoundSession> {
    register_with_mode(
        RegisterMode::Initial {},
        socket,
        organization,
        workspace,
        machine,
        agent_session,
        title,
        key,
    )
    .await
}

#[path = "side_sessions/side_visibility.rs"]
mod side_visibility;

#[expect(
    clippy::too_many_arguments,
    reason = "Same machine-link fixture with an explicit registration mode."
)]
async fn register_with_mode(
    mode: RegisterMode,
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    machine: &MachineHandle,
    agent_session: &str,
    title: Option<&str>,
    key: u32,
) -> Result<BoundSession> {
    let raw = call_central::<RegisterFleetSessionRpc>(
        socket,
        organization.clone(),
        RegisterFleetSession {
            agent_session_id: agent_session.parse()?,
            workspace_id: Some(workspace.clone()),
            agent_program: HarnessKind::Codex,
            session_kind: SessionKind::Ordinary {},
            creator: SessionCreator::RouterOperator {},
            mode,
            title: title.map(str::parse).transpose()?,
            working_folder: title.map(|_| "/fixture/project".parse()).transpose()?,
            summary: title.map(|_| "At registration".parse()).transpose()?,
        },
        key,
    )
    .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("expected answered register reply, got {raw:?}").into());
    };
    let envelope = RegisterFleetSessionRpc::take_reply(reply).ok_or("unexpected register reply")?;
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        secret,
    } = envelope.body
    else {
        return Err(format!("register refused: {:?}", envelope.body).into());
    };
    Ok(BoundSession {
        central_session_id,
        address,
        enrollment_id: machine.enrollment_id.clone(),
        generation: AttachmentGeneration::INITIAL,
        secret,
    })
}

pub(super) fn applied(seq: u64) -> Result<UpdateSessionTitleReply> {
    Ok(UpdateSessionTitleReply::Applied {
        title_seq: TitleSequence::try_from(seq)?,
    })
}

pub(super) fn stale(current: u64) -> Result<UpdateSessionTitleReply> {
    Ok(UpdateSessionTitleReply::StaleTitleSeq {
        current_title_seq: TitleSequence::try_from(current)?,
    })
}

pub(super) async fn expect_title(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    session: &BoundSession,
    seq: u64,
    title: &str,
    key: u32,
    expected: UpdateSessionTitleReply,
) -> Result<()> {
    let raw = call_central::<UpdateSessionTitleRpc>(
        socket,
        organization.clone(),
        UpdateSessionTitle {
            session_id: session.central_session_id.clone(),
            attachment_generation: session.generation,
            title_seq: TitleSequence::try_from(seq)?,
            title: title.parse()?,
            working_folder: None,
            summary: Some(format!("Summary for {title}").try_into()?),
        },
        key,
    )
    .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("expected answered title update, got {raw:?}").into());
    };
    let envelope = UpdateSessionTitleRpc::take_reply(reply).ok_or("unexpected title reply")?;
    if envelope.body != expected {
        return Err(format!(
            "title update {seq} {title:?}: expected {expected:?}, got {:?}",
            envelope.body
        )
        .into());
    }
    Ok(())
}

/// One answered list call; its whole reply frame must fit the link.
pub(super) async fn list(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    title_contains: Option<&str>,
    after: Option<PersonSessionCursor>,
    limit: u16,
    key: u32,
) -> Result<PersonSessionPage> {
    let request = ListPersonSessions {
        title_contains: title_contains.map(str::parse).transpose()?,
        after,
        limit: limit.try_into()?,
        include_extended_metadata: true,
    };
    let (page, _) = list_page(socket, organization, request, key).await?;
    Ok(page)
}

async fn list_page(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    request: ListPersonSessions,
    key: u32,
) -> Result<(PersonSessionPage, String)> {
    let correlation = send_person_call(
        socket,
        ListPersonSessionsRpc::request(Envelope {
            target: organization.clone(),
            body: request,
        }),
        key,
    )
    .await?;
    let next = read_fixture_frame(socket, "person session list reply")
        .await?
        .ok_or("person socket closed before the session list reply")??;
    let Message::Text(wire) = next else {
        return Err(format!("expected a text session list reply, got {next:?}").into());
    };
    if wire.len() > LINK_MAX_EGRESS_TEXT_BYTES {
        return Err(format!("session list frame of {} bytes passed the link", wire.len()).into());
    }
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = decode_text(&wire, FrameDirection::ToRouter)?
    else {
        return Err(format!("unexpected session list wire: {wire:.200}").into());
    };
    if correlation_id != correlation {
        return Err("session list correlation mismatch".into());
    }
    let TypedCallResult::Answered { reply } = *result else {
        return Err(format!("expected an answered session list, got {result:?}").into());
    };
    let envelope = ListPersonSessionsRpc::take_reply(reply).ok_or("unexpected list reply")?;
    if &envelope.target != organization {
        return Err("session list answered another organization".into());
    }
    Ok((envelope.body, wire))
}

#[path = "sessions/session_list_order.rs"]
mod session_list_order;
use session_list_order::mix_registration_times;

/// A person moved `machine`'s allowance into `workspace` to `state`.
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
