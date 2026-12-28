//! Drive the same seeded mailbox over each host's original machine socket.
use super::{
    BoundSession, Future, MACHINE_B, PortableSessionFixture, Result, SqlValue, Statement,
    StatementBatch, WebSocket, assert_no_pending_frames, install_owner_and_member_floors,
    receive_delivery, register_ordinary, text, utc, uuid_key,
};
use central_storage::{AlarmUpdate, GuardedStatement, RowExpectation};
use workspace_model::{
    ChangeEvent, ChangePosition, ItemRef,
    central_mail::{MessageBody, MessageSender, NoticeItem},
};

pub trait WelcomeFixture: PortableSessionFixture {
    fn resume_parked(
        &self,
        socket: &mut WebSocket,
        machine: &super::MachineHandle,
        field: &str,
    ) -> impl Future<Output = Result<()>>;
    fn first_scan(
        &self,
        token: &str,
    ) -> impl Future<Output = Result<(usize, bool, Option<String>)>>;
    fn inject(
        &self,
        ids: Vec<workspace_ids::MessageId>,
        remote: bool,
        count: usize,
    ) -> impl Future<Output = Result<()>>;
    fn admissions(&self) -> impl Future<Output = Result<usize>>;
    // Only the hibernating host has a persisted socket record to inspect.
    fn check_persisted_retries_cleared(&self) -> impl Future<Output = Result<()>>;
}

pub async fn recipient(fixture: &impl PortableSessionFixture) -> Result<BoundSession> {
    let machine = fixture.machine_a()?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut socket = fixture.connect_machine(&machine.bearer, &[]).await?;
    register_ordinary(
        &mut socket,
        &fixture.organization_id()?,
        &fixture.workspace_id()?,
        &machine,
        "welcome-recipient",
        0xc050,
    )
    .await
}

pub async fn write_rows(
    fixture: &impl PortableSessionFixture,
    sql: &'static str,
    args: Vec<SqlValue>,
    count: u64,
) -> Result<()> {
    fixture
        .write(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement { sql, args },
                expect: RowExpectation::Exactly(count),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
}

pub async fn seed_notices(
    fixture: &impl PortableSessionFixture,
    target: &BoundSession,
    first: u32,
    count: u32,
    eligible: bool,
) -> Result<()> {
    let workspace = if eligible {
        fixture.workspace_id()?
    } else {
        uuid_key(0xf301).parse()?
    };
    let change = uuid_key(0xf302);
    let thread: workspace_ids::ThreadId = uuid_key(0xf303).parse()?;
    let body = MessageBody::Notice {
        items: vec![NoticeItem {
            workspace_id: workspace.clone(),
            thread_id: Some(thread.clone()),
            change_id: change.parse()?,
            position: ChangePosition::try_from(1_u64)?,
            item: ItemRef::Thread(thread.clone()),
            actor: target.central_session_id.as_str().parse()?,
            event: ChangeEvent::Posted,
        }],
    };
    let timestamp = |seconds| -> Result<SqlValue> {
        Ok(text(
            &utc(seconds)?.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        ))
    };
    write_rows(fixture,
        "WITH RECURSIVE ids(n) AS (VALUES(?1) UNION ALL SELECT n+1 FROM ids WHERE n<?2)
        INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,source_change_id,recipient_actor,source_workspace_id,source_thread_id,created_at,updated_at,delivery_window_ends_at,target_central_session_id)
        SELECT printf('019f0000-0000-7000-8000-%012x',n),?3,?4,?5,'notice',replace(?6,?7,printf('019f0000-0000-7000-8001-%012x',n)),'queued',printf('019f0000-0000-7000-8001-%012x',n),?8,?9,?10,?11,?11,?12,?8 FROM ids",
        vec![SqlValue::Integer(i64::from(first).try_into()?),SqlValue::Integer(i64::from(first+count-1).try_into()?),
            text(&serde_json::to_string(&MessageSender::Central)?),text(target.address.machine_id.as_str()),text(&serde_json::to_string(&target.address)?),
            text(&serde_json::to_string(&body)?),text(&change),text(target.central_session_id.as_str()),text(workspace.as_str()),text(thread.as_str()),
            timestamp(fixture.now_seconds())?,timestamp(fixture.now_seconds()+3600)?],u64::from(count)).await
}

pub async fn expect_range(socket: &mut WebSocket, range: impl Iterator<Item = u32>) -> Result<()> {
    for index in range {
        let (message, _) = receive_delivery(socket).await?;
        assert_eq!(message.message_id().as_str(), uuid_key(index));
    }
    Ok(())
}

pub async fn corrupt_boundary(fixture: &impl PortableSessionFixture) -> Result<()> {
    let target = recipient(fixture).await?;
    seed_notices(fixture, &target, 1, 506, true).await?;
    write_rows(
        fixture,
        "UPDATE mail_messages SET body='{' WHERE message_id=?1",
        vec![text(&uuid_key(1))],
        1,
    )
    .await?;
    write_rows(
        fixture,
        "UPDATE mail_messages SET sender='{' WHERE message_id=?1",
        vec![text(&uuid_key(250))],
        1,
    )
    .await?;
    let mut socket = fixture
        .connect_machine(&fixture.machine_a()?.bearer, &[])
        .await?;
    expect_range(&mut socket, (2..250).chain(251..=506)).await?;
    assert_no_pending_frames(&mut socket).await
}

pub async fn corrupt_senders(fixture: &impl PortableSessionFixture) -> Result<()> {
    let target = recipient(fixture).await?;
    let other = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf401), true)
        .await?;
    let mut sender = fixture.connect_machine(&other.bearer, &[]).await?;
    let session = register_ordinary(
        &mut sender,
        &fixture.organization_id()?,
        &fixture.workspace_id()?,
        &other,
        "damaged-label",
        0xf403,
    )
    .await?;
    seed_notices(fixture, &target, 1, 4, true).await?;
    for (index, actor) in [
        (1, uuid_key(0xf405)),
        (3, session.central_session_id.to_string()),
    ] {
        let bad = MessageSender::Actor(actor.parse()?);
        write_rows(
            fixture,
            "UPDATE mail_messages SET sender=?1 WHERE message_id=?2",
            vec![text(&serde_json::to_string(&bad)?), text(&uuid_key(index))],
            1,
        )
        .await?;
    }
    write_rows(
        fixture,
        "UPDATE login_machines SET label='' WHERE machine_id=?1",
        vec![text(MACHINE_B)],
        1,
    )
    .await?;
    let mut socket = fixture
        .connect_machine(&fixture.machine_a()?.bearer, &[])
        .await?;
    expect_range(&mut socket, [2, 4].into_iter()).await?;
    assert_no_pending_frames(&mut socket).await
}

pub async fn capped_scan(fixture: &impl WelcomeFixture) -> Result<()> {
    let target = recipient(fixture).await?;
    seed_notices(fixture, &target, 1, 1050, false).await?;
    seed_notices(fixture, &target, 1051, 3, true).await?;
    assert_eq!(
        fixture.first_scan(&fixture.machine_a()?.bearer).await?,
        (0, false, Some(uuid_key(1000)))
    );
    fixture
        .inject(vec![uuid_key(1052).parse()?], false, 1)
        .await?;
    let mut socket = fixture
        .connect_machine(&fixture.machine_a()?.bearer, &[])
        .await?;
    expect_range(&mut socket, 1051..=1053).await?;
    assert_no_pending_frames(&mut socket).await?;
    assert_eq!(
        fixture.admissions().await?,
        3,
        "failed Central row must be rescanned before live offer"
    );
    Ok(())
}

async fn renew(fixture: &impl WelcomeFixture, socket: &mut WebSocket) -> Result<()> {
    let machine = fixture.machine_a()?;
    crate::approval_link_scenarios::renew(socket, fixture.refresh_machine(&machine).await?).await
}

pub(super) async fn wait_for_admissions(
    fixture: &impl WelcomeFixture,
    socket: &mut WebSocket,
    minimum: usize,
) -> Result<()> {
    for _ in 0..64 {
        if fixture.admissions().await? >= minimum {
            break;
        }
        tokio::task::yield_now().await;
        assert_no_pending_frames(socket).await?;
    }
    Ok(())
}

async fn exercise_retry_gate(fixture: &impl WelcomeFixture, socket: &mut WebSocket) -> Result<()> {
    let before = fixture.admissions().await?;
    for _ in 0..5 {
        renew(fixture, socket).await?;
        assert_eq!(
            fixture.admissions().await?,
            before,
            "early renewal spent an attempt"
        );
    }
    fixture.advance(2).await?;
    // A second heartbeat also detects an offer queued just after the first Pong.
    for _ in 0..2 {
        assert_no_pending_frames(socket).await?;
        assert_eq!(fixture.admissions().await?, before, "Ping spent an attempt");
    }
    renew(fixture, socket).await
}

pub async fn idle_renewal(fixture: &impl WelcomeFixture) -> Result<()> {
    let target = recipient(fixture).await?;
    seed_notices(fixture, &target, 1, 2, true).await?;
    fixture.inject(vec![uuid_key(1).parse()?], true, 1).await?;
    let mut socket = fixture
        .connect_machine(&fixture.machine_a()?.bearer, &[])
        .await?;
    expect_range(&mut socket, std::iter::once(2)).await?;
    fixture.advance(540).await?;
    assert_eq!(fixture.admissions().await?, 1);
    renew(fixture, &mut socket).await?;
    expect_range(&mut socket, std::iter::once(1)).await?;
    assert_no_pending_frames(&mut socket).await
}

pub async fn retry_notices(
    fixture: &impl WelcomeFixture,
    count: u32,
    persistent: bool,
) -> Result<()> {
    let target = recipient(fixture).await?;
    seed_notices(fixture, &target, 0, count + 1, true).await?;
    let ids = (1..=count)
        .map(|n| uuid_key(n).parse())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    fixture
        .inject(
            ids,
            true,
            if persistent {
                10000
            } else {
                usize::try_from(count)?
            },
        )
        .await?;
    let mut socket = fixture
        .connect_machine(&fixture.machine_a()?.bearer, &[])
        .await?;
    expect_range(&mut socket, std::iter::once(0)).await?;
    assert_eq!(fixture.admissions().await?, usize::try_from(count)?);
    exercise_retry_gate(fixture, &mut socket).await?;
    if !persistent {
        expect_range(&mut socket, 1..=count).await?;
        return assert_no_pending_frames(&mut socket).await;
    }
    for (pass, delay) in [(1, 0), (2, 10), (3, 30)] {
        if delay > 0 {
            fixture.advance(delay).await?;
            renew(fixture, &mut socket).await?;
        }
        let minimum = usize::try_from(count)? * (pass + 1);
        wait_for_admissions(fixture, &mut socket, minimum).await?;
        assert_eq!(
            fixture.admissions().await?,
            minimum,
            "expected one full pass per deadline"
        );
        assert_no_pending_frames(&mut socket).await?;
    }
    let after_three = fixture.admissions().await?;
    assert_eq!(after_three, 160);
    for _ in 0..3 {
        fixture.advance(60).await?;
        renew(fixture, &mut socket).await?;
        assert_no_pending_frames(&mut socket).await?;
        assert_eq!(fixture.admissions().await?, after_three);
    }
    fixture.check_persisted_retries_cleared().await
}

#[path = "welcome_drains.rs"]
mod welcome_drains;
pub use welcome_drains::{
    deferred_direct, live_admission, moved_notices, parked_initial, saturated_return,
};

#[path = "mail_query_scenarios.rs"]
pub mod queries;
#[path = "receipt_batch_scenarios.rs"]
pub mod receipts;
#[path = "wake_closed_reattach_scenarios.rs"]
pub mod wake_closed_reattach;
#[path = "wake_not_known_scenarios.rs"]
pub mod wake_not_known;
