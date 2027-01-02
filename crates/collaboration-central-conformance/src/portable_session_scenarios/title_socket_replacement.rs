//! `sessions/DEL-22` R57 on real machine links: a title update still in
//! flight on a Router's socket when the same enrollment's replacement socket
//! connects never overwrites the replacement's title.
//!
//! The old socket's update is numbered far past anything the replacement
//! sends and is held at Central before its session turn. While it is held the
//! same enrollment reconnects; the replacement Router counts from 1, learns
//! Central's number from the stale answer and numbers its title past it. When
//! the held update resumes, its socket is no longer current. The test waits
//! until that handler has left Central's turn before reading anything back:
//! the old socket ends without an answer, Central keeps the replacement's
//! number, and a person reads the replacement's title.
use central_link_protocol::{
    CentralLinkRpc, DataFrame, LinkFrame, session_lifecycle_rpc::UpdateSessionTitleRpc,
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{SessionTitle, TitleSequence, UpdateSessionTitle};
use fleet_rpc::Envelope;
use reqwest_websocket::Message;

use super::{
    PortableSessionFixture, install_owner_and_member_floors,
    owner_membership_fencing::add_second_manager,
    owner_with_fresh_2fa,
    person_session_list::{applied, expect_title, list, register_titled, stale},
    send_machine_frame, text, uuid_key,
};
use crate::{
    ConformanceResult as Result, fixture_link_reader::read_fixture_frame, signin_fixtures::Person,
};

/// Central's pause before a session mutation takes the organization turn.
const BEFORE_SESSION_TURN: &str = "beforeSessionTransaction";
/// Central's pause once a machine link's call has left the organization
/// turn, answered or refused.
const AFTER_CALL: &str = "afterCentralCallDispatch";
const SUPERSEDED_TITLE: &str = "Title from the superseded socket";
const REPLACEMENT_TITLE: &str = "Title from the replacement socket";
/// The old socket's in-flight number, past every number the replacement sends.
const SUPERSEDED_SEQ: u64 = 9;

pub async fn run_title_update_across_same_enrollment_replacement(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut owner_sock = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    add_second_manager(fixture, &mut owner_sock, 0xd2701, 0xd2702).await?;
    let member = Person::member(org.as_str(), fixture.now_seconds())?;
    let mut member_sock = fixture.connect_person(&member, 300, 600).await?;

    let mut old_sock = fixture.connect_machine(&machine_a.bearer, &[]).await?;
    let session = register_titled(
        &mut old_sock,
        &org,
        &ws,
        &machine_a,
        "title-race",
        Some("Registered"),
        0xd2703,
    )
    .await?;
    expect_title(
        &mut old_sock,
        &org,
        &session,
        1,
        "Old one",
        0xd2704,
        applied(1)?,
    )
    .await?;

    // The old Router's newer title reaches Central and is held before its
    // session turn.
    fixture.hold_central(BEFORE_SESSION_TURN).await?;
    send_machine_frame(
        &mut old_sock,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: uuid_key(0xd2705).parse()?,
            request: Box::new(UpdateSessionTitleRpc::request(Envelope {
                target: org.clone(),
                body: UpdateSessionTitle {
                    session_id: session.central_session_id.clone(),
                    attachment_generation: session.generation,
                    title_seq: TitleSequence::try_from(SUPERSEDED_SEQ)?,
                    title: SUPERSEDED_TITLE.parse()?,
                    working_folder: None,
                    summary: None,
                },
            })),
        }),
    )
    .await?;
    tokio::select! {
        reached = fixture.until_held_central(BEFORE_SESSION_TURN) => reached?,
        early = read_fixture_frame(&mut old_sock, "old title update before the barrier") => {
            let _ = early?;
            return Err("the old title update left its socket before reaching the barrier".into());
        }
    }

    // The same enrollment reconnects while the old update is held. The
    // replacement Router counts from 1: Central answers its number, and the
    // replacement's newest title, numbered past it, applies.
    let mut new_sock = fixture
        .connect_machine(&fixture.refresh_machine(&machine_a).await?, &[])
        .await?;
    expect_title(
        &mut new_sock,
        &org,
        &session,
        1,
        REPLACEMENT_TITLE,
        0xd2706,
        stale(1)?,
    )
    .await?;
    expect_title(
        &mut new_sock,
        &org,
        &session,
        2,
        REPLACEMENT_TITLE,
        0xd2707,
        applied(2)?,
    )
    .await?;

    // The held update resumes on a socket that is no longer current. The
    // readbacks wait until that handler has left its central turn, so they
    // are ordered after any write it could make. Armed only now, so the
    // replacement's own updates above never stop here.
    fixture.hold_central(AFTER_CALL).await?;
    fixture.release_central(BEFORE_SESSION_TURN).await?;
    fixture.until_held_central(AFTER_CALL).await?;
    fixture.release_central(AFTER_CALL).await?;
    match read_fixture_frame(&mut old_sock, "superseded socket termination").await? {
        None | Some(Ok(Message::Close { .. }) | Err(_)) => {}
        Some(Ok(frame)) => {
            return Err(
                format!("the superseded socket answered after replacement: {frame:?}").into(),
            );
        }
    }

    // Central kept the replacement's number: the next replacement update one
    // past it applies, which a stored 9 would have refused.
    let stored = fixture
        .read(Statement {
            sql: "SELECT title, title_seq FROM actor_machine_sessions WHERE central_session_id = ?1",
            args: vec![text(session.central_session_id.as_str())],
        })
        .await?
        .rows;
    if stored
        != vec![vec![
            text(REPLACEMENT_TITLE),
            SqlValue::Integer(2_i64.try_into()?),
        ]]
    {
        return Err(format!("the superseded socket's title reached the store: {stored:?}").into());
    }
    expect_title(
        &mut new_sock,
        &org,
        &session,
        3,
        REPLACEMENT_TITLE,
        0xd2708,
        applied(3)?,
    )
    .await?;

    // A person reads the replacement's title.
    let page = list(&mut member_sock, &org, None, None, 100, 0xd2709).await?;
    let [listed] = page.sessions.as_slice() else {
        return Err(format!("expected the one session, got {page:?}").into());
    };
    if listed.central_session_id != session.central_session_id
        || listed.title.as_ref().map(SessionTitle::as_str) != Some(REPLACEMENT_TITLE)
    {
        return Err(format!("the person read another title: {page:?}").into());
    }
    Ok(())
}
