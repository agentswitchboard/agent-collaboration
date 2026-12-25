//! Workspace notice recovery, driven through each host's real stores and clock.
use crate::ConformanceResult as Result;
use central_storage::{SqlValue, StoreFailure};
use chrono::Duration;
use workspace_model::{ActorIdentityId, ThreadId, Timestamp, WorkspaceId};

mod backlog;
pub mod open_windows;
pub use backlog::{WAITING_PAGE_SKIPS, idle_hour, retired_workspace, waiting_without_timer};

#[expect(
    async_fn_in_trait,
    reason = "Both hosts run on the owning test runtime."
)]
pub trait NoticeHost {
    fn workspace(&self) -> &WorkspaceId;
    fn now(&self) -> Timestamp;
    async fn thread_pair(&self) -> (ThreadId, ThreadId);
    async fn bind(&self, name: &str) -> ActorIdentityId;
    async fn post(&self, thread: &ThreadId, request: u32) -> u64;
    async fn post_observing_first_page(
        &self,
        thread: &ThreadId,
        request: u32,
        check: impl AsyncFnOnce(),
    ) -> u64;
    async fn rows(&self, sql: &'static str, args: Vec<SqlValue>) -> Vec<Vec<SqlValue>>;
    async fn central(&self, sql: &'static str, args: Vec<SqlValue>);
    async fn workspace_write(&self, sql: &'static str, args: Vec<SqlValue>, expected: u64);
    async fn reject_commit(&self);
    async fn drain(&self) -> std::result::Result<(u64, usize, usize), StoreFailure>;
    async fn fire(&self, at: Timestamp);
    async fn rearm(&self, at: Timestamp);
    async fn alarm(&self) -> Option<i64>;
    async fn advance_idle_to(&self, at: Timestamp);
    async fn dispatch(&self, at: Timestamp);
    /// Waits until the work after every reply so far has ended.
    async fn settle(&self);
    async fn counters(&self) -> (u64, u64, u64);
}

fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}
fn stamp(at: Timestamp) -> SqlValue {
    text(at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}
fn integer(value: i64) -> Result<SqlValue> {
    Ok(SqlValue::Integer(value.try_into()?))
}
async fn cursor(host: &impl NoticeHost) -> Result<u64> {
    let rows = host
        .rows(
            "SELECT drained_through_position FROM mail_workspace_drains WHERE workspace_id=?",
            vec![text(host.workspace())],
        )
        .await;
    let [row] = rows.as_slice() else {
        return Err("expected one drain".into());
    };
    let [SqlValue::Integer(position)] = row.as_slice() else {
        return Err("missing drain position".into());
    };
    Ok(position.get().try_into()?)
}

async fn join(host: &impl NoticeHost, thread: &ThreadId, actor: &ActorIdentityId, n: u32) {
    host.workspace_write(
        "INSERT INTO workspace_thread_members(thread_member_id,thread_id,actor_identity_id,member_role,notifications,created_at,updated_at,created_position)
         SELECT ?,thread_id,?,'observer',1,created_at,updated_at,(SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_thread_members)
         FROM workspace_threads WHERE thread_id=?",
        vec![text(format!("019f0000-0000-7000-8100-{n:012x}")), text(actor), text(thread)], 1).await;
}

async fn pending(host: &impl NoticeHost, thread: &ThreadId, n: u32, at: Timestamp) {
    let post = format!("019f0000-0000-7000-8200-{n:012x}");
    host.workspace_write(
        "INSERT INTO workspace_posts(post_id,thread_id,author,body,addressees,created_at,updated_at,created_position)
         SELECT ?,thread_id,creator,'Pending','[]',?2,?2,(SELECT MAX(position)+1 FROM workspace_changes)
         FROM workspace_threads WHERE thread_id=?3",
        vec![text(&post),stamp(at),text(thread)],1).await;
    host.workspace_write(
        "INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,created_at,updated_at)
         SELECT ?,created_position,'posted','post',post_id,thread_id,author,created_at,updated_at FROM workspace_posts WHERE post_id=?",
        vec![text(change_id(n)),text(post)],1).await;
}

fn change_id(n: u32) -> String {
    format!("019f0000-0000-7000-8300-{n:012x}")
}

async fn windows(host: &impl NoticeHost) -> Vec<Vec<SqlValue>> {
    host.rows("SELECT w.recipient_actor,i.change_id FROM mail_notification_windows w LEFT JOIN mail_notification_window_items i USING(window_id)",vec![]).await
}

async fn queued(host: &impl NoticeHost) -> Vec<Vec<SqlValue>> {
    host.rows("SELECT i.recipient_actor,i.thread_id,i.change_id FROM mail_notice_items i JOIN mail_messages m USING(message_id)
        WHERE m.message_kind='notice' AND m.state='queued' AND i.workspace_id=?",vec![text(host.workspace())]).await
}

const GONE: &str = "019f0000-0000-7000-8000-00000000f001";

pub async fn across_threads(host: &impl NoticeHost) -> Result<()> {
    let (first, other) = host.thread_pair().await;
    let one = host.bind("first-recipient").await;
    let two = host.bind("second-recipient").await;
    join(host, &first, &GONE.parse()?, 1).await;
    join(host, &first, &one, 2).await;
    join(host, &other, &two, 3).await;
    let before = cursor(host).await?;
    let posted = host.post(&first, 9903).await;
    let after_first = cursor(host).await?;
    let later = host.post(&other, 9904).await;
    let after_other = cursor(host).await?;
    let planned = windows(host).await;
    host.fire(host.now() + Duration::minutes(15)).await;
    let delivered = queued(host).await;
    eprintln!(
        "two-thread drain before={before} first={posted} after_first={after_first} second={later} after_second={after_other} windows={} queued={}",
        planned.len(),
        delivered.len()
    );
    assert_eq!((after_first, after_other), (posted, later));
    assert_eq!(delivered.len(), 2);
    assert_eq!(planned.len(), 2);
    for (actor, thread) in [(one, first), (two, other)] {
        assert!(
            delivered
                .iter()
                .any(|row| row.starts_with(&[text(&actor), text(&thread)]))
        );
    }
    Ok(())
}

pub async fn mixed_recipients(host: &impl NoticeHost) -> Result<()> {
    let (thread, _) = host.thread_pair().await;
    let first = host.bind("good").await;
    let second = host.bind("broken-title").await;
    let contradiction = host.bind("contradiction").await;
    let cadence = host.bind("cadence").await;
    let admission = host.bind("admission").await;
    let denied = host.bind("denied").await;
    let missing_session: ActorIdentityId = "019f0000-0000-7000-8000-00000000f002".parse()?;
    let missing_person: ActorIdentityId = "019f0000-0000-7000-8000-00000000f003".parse()?;
    let person: ActorIdentityId = "019f0000-0000-7000-8000-00000000f004".parse()?;
    for (actor, kind) in [
        (&missing_session, "session"),
        (&missing_person, "person"),
        (&person, "person"),
    ] {
        host.central("INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?1,?2,?3,?3)",vec![text(actor),text(kind),stamp(host.now())]).await;
    }
    host.central(
        "INSERT INTO actor_persons(actor_id,person_id,created_at,updated_at) VALUES (?1,?1,?2,?2)",
        vec![text(&person), stamp(host.now())],
    )
    .await;
    host.central(
        "UPDATE actor_machine_sessions SET title='' WHERE central_session_id=?",
        vec![text(&second)],
    )
    .await;
    host.central(
        "UPDATE actor_identities SET actor_kind='person' WHERE actor_id=?",
        vec![text(&contradiction)],
    )
    .await;
    host.central(
        "UPDATE actor_identities SET notice_cadence='bad' WHERE actor_id=?",
        vec![text(&cadence)],
    )
    .await;
    host.central("INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES ('broken','Broken','active',?1,?1)",vec![stamp(host.now())]).await;
    host.central(
        "UPDATE actor_machine_sessions SET workspace_id='broken' WHERE central_session_id=?",
        vec![text(&admission)],
    )
    .await;
    host.central("UPDATE actor_machine_sessions SET current_machine_id='019f0000-0000-7000-8000-00000000f005' WHERE central_session_id=?",vec![text(&denied)]).await;
    for (n, actor) in [
        &first,
        &second,
        &GONE.parse()?,
        &missing_session,
        &missing_person,
        &contradiction,
        &cadence,
        &admission,
        &person,
        &denied,
    ]
    .into_iter()
    .enumerate()
    {
        join(host, &thread, actor, u32::try_from(n)?).await;
    }
    let start = cursor(host).await?;
    let boundary = host.now() - Duration::hours(24);
    pending(host, &thread, 1, boundary).await;
    pending(host, &thread, 2, boundary + Duration::milliseconds(1)).await;
    host.reject_commit().await;
    assert_eq!(host.drain().await, Err(StoreFailure::Unavailable));
    assert_eq!(cursor(host).await?, start);
    assert!(windows(host).await.is_empty());
    let result = host.drain().await?;
    assert_eq!(result, (start + 2, 2, 2));
    assert_eq!(host.drain().await?, (start + 2, 0, 0));
    let items = windows(host).await;
    assert_eq!(items.len(), 2);
    for actor in [&first, &second] {
        assert!(items.contains(&vec![text(actor), text(change_id(2))]));
    }
    host.fire(host.now() + Duration::minutes(15)).await;
    let mail = queued(host).await;
    assert_eq!(mail.len(), 2);
    for actor in [&first, &second] {
        assert!(mail.contains(&vec![text(actor), text(&thread), text(change_id(2))]));
    }
    Ok(())
}

pub async fn prepare_failed_read(host: &impl NoticeHost) -> Result<u64> {
    let (thread, _) = host.thread_pair().await;
    for n in 1..=2 {
        join(host, &thread, &host.bind(&format!("retry-{n}")).await, n).await;
    }
    let before = cursor(host).await?;
    pending(host, &thread, 1, host.now()).await;
    Ok(before)
}

pub async fn check_failed_read(
    host: &impl NoticeHost,
    before: u64,
    failure: StoreFailure,
) -> Result<()> {
    assert_eq!(host.drain().await, Err(failure));
    assert_eq!(cursor(host).await?, before);
    assert!(windows(host).await.is_empty());
    assert!(queued(host).await.is_empty());
    Ok(())
}

pub async fn retry_read(host: &impl NoticeHost, before: u64) -> Result<()> {
    assert_eq!(host.drain().await?, (before + 1, 2, 0));
    assert_eq!(cursor(host).await?, before + 1);
    assert_eq!(windows(host).await.len(), 2);
    host.fire(host.now() + Duration::minutes(15)).await;
    assert_eq!(queued(host).await.len(), 2);
    Ok(())
}

pub async fn old_changes_and_cancellation(host: &impl NoticeHost, action: &str) -> Result<()> {
    let (thread, _) = host.thread_pair().await;
    let actor = host.bind("cancel-old").await;
    join(host, &thread, &actor, 1).await;
    host.post(&thread, 9910).await;
    host.fire(host.now() + Duration::minutes(15)).await;
    assert_eq!(queued(host).await.len(), 1);
    let start = cursor(host).await?;
    let old = stamp(host.now() - Duration::hours(25));
    host.workspace_write("INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,created_at,updated_at)
        SELECT ?1,(SELECT MAX(position)+1 FROM workspace_changes),'posted','post',?2,thread_id,creator,?3,?3 FROM workspace_threads WHERE thread_id=?4",
        vec![text(change_id(1)),text(change_id(11)),old.clone(),text(&thread)],1).await;
    host.workspace_write("INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,created_at,updated_at)
        SELECT ?1,(SELECT MAX(position)+1 FROM workspace_changes),'updated','thread',?2,?2,creator,?3,?3 FROM workspace_threads WHERE thread_id=?4",
        vec![text(change_id(2)),text(change_id(12)),old.clone(),text(&thread)],1).await;
    host.workspace_write("INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,subject_actor,created_at,updated_at)
        SELECT ?1,(SELECT MAX(position)+1 FROM workspace_changes),?2,'thread',thread_id,thread_id,creator,?3,?4,?4 FROM workspace_threads WHERE thread_id=?5",
        vec![text(change_id(3)),text(action),text(&actor),old,text(&thread)],1).await;
    assert_eq!(host.drain().await?, (start + 3, 0, 0));
    assert_eq!(cursor(host).await?, start + 3);
    assert!(windows(host).await.is_empty());
    assert!(queued(host).await.is_empty());
    assert_eq!(
        host.rows(
            "SELECT state FROM mail_messages WHERE recipient_actor=? AND message_kind='notice'",
            vec![text(actor)]
        )
        .await,
        [[text("cancelled")]]
    );
    Ok(())
}

pub async fn recent_page(host: &impl NoticeHost) -> Result<()> {
    let (thread, _) = host.thread_pair().await;
    for index in 1..=8 {
        join(
            host,
            &thread,
            &host.bind(&format!("recipient-{index}")).await,
            index,
        )
        .await;
    }
    join(host, &thread, &GONE.parse()?, 9).await;
    let start = cursor(host).await?;
    host.workspace_write("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<250)
        INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,created_at,updated_at)
        SELECT printf('019f0000-0000-7000-8700-%012x',n),?1+n,'updated','thread',thread_id,thread_id,creator,?2,?2
        FROM seq CROSS JOIN workspace_threads WHERE thread_id=?3",vec![integer(i64::try_from(start)?)?,stamp(host.now()),text(&thread)],250).await;
    let (_, reads, writes) = host.counters().await;
    eprintln!("recent page drain start");
    let result = host.drain().await;
    eprintln!("recent page drain finish");
    let (_, after_reads, after_writes) = host.counters().await;
    eprintln!(
        "recent page rows_returned={} rows_affected={}",
        after_reads - reads,
        after_writes - writes
    );
    assert_eq!(result?, (start + 250, 2000, 0));
    assert_eq!(windows(host).await.len(), 2000);
    Ok(())
}

enum Membership {
    Eligible,
    Missing,
    Unreadable,
}

pub struct NoticePageCase {
    members: Vec<Membership>,
    ages_ms: Vec<i64>,
    cut: usize,
}

const DAY_MS: i64 = 86_400_000;

/// Both hosts supply inclusive Hegel draws so the conformance crate needs no test engine.
pub fn draw_notice_pages(
    mut index: impl FnMut(usize) -> usize,
    mut age_ms: impl FnMut(i64, i64) -> i64,
) -> NoticePageCase {
    let mut members: Vec<_> = (0..index(5))
        .map(|_| match index(2) {
            0 => Membership::Eligible,
            1 => Membership::Missing,
            _ => Membership::Unreadable,
        })
        .collect();
    members.insert(index(members.len()), Membership::Eligible);

    // Choose two distinct age groups with equal weight. When the edge is
    // selected, take the endpoint opposite the other change's eligibility.
    let (recent, old) = match index(2) {
        0 => (age_ms(0, DAY_MS - 1), age_ms(DAY_MS, 2 * DAY_MS)),
        1 => (DAY_MS - 1, age_ms(DAY_MS, 2 * DAY_MS)),
        _ => (age_ms(0, DAY_MS - 1), DAY_MS),
    };
    let mut ages_ms: Vec<_> = (0..index(6))
        .map(|_| match index(2) {
            0 => age_ms(0, DAY_MS - 1),
            1 => age_ms(DAY_MS - 1, DAY_MS),
            _ => age_ms(DAY_MS, 2 * DAY_MS),
        })
        .collect();
    ages_ms.insert(index(ages_ms.len()), recent);
    ages_ms.insert(index(ages_ms.len()), old);
    let cut = index(ages_ms.len());
    NoticePageCase {
        members,
        ages_ms,
        cut,
    }
}

/// Move the fixed 250-row boundary through the generated changes using filler
/// that has no thread or addressees. Compare the entire multiset after each page.
pub async fn generated_pages(host: &impl NoticeHost, case: NoticePageCase) -> Result<()> {
    let NoticePageCase {
        members,
        ages_ms,
        cut,
    } = case;
    let (thread, _) = host.thread_pair().await;
    let mut good = Vec::new();
    for (index, kind) in members.iter().enumerate() {
        let actor = match kind {
            Membership::Missing => format!("019f0000-0000-7000-8800-{index:012x}").parse()?,
            Membership::Unreadable | Membership::Eligible => {
                let id = host.bind(&format!("generated-{index}")).await;
                if matches!(kind, Membership::Unreadable) {
                    host.central(
                        "UPDATE actor_identities SET notice_cadence='bad' WHERE actor_id=?",
                        vec![text(&id)],
                    )
                    .await;
                } else {
                    good.push(id.clone());
                }
                id
            }
        };
        join(host, &thread, &actor, u32::try_from(index)?).await;
    }
    let start = cursor(host).await?;
    let padding = 250 - u32::try_from(cut)?;
    host.workspace_write("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<?1)
        INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,actor,created_at,updated_at)
        SELECT printf('019f0000-0000-7000-8900-%012x',n),?2+n,'updated','area',area_id,creator,?3,?3
        FROM seq CROSS JOIN workspace_threads WHERE thread_id=?4",
        vec![integer(i64::from(padding))?,integer(start.try_into()?)?,stamp(host.now()),text(&thread)],u64::from(padding)).await;
    let mut expected = Vec::new();
    for (i, age) in ages_ms.iter().enumerate() {
        let number = u32::try_from(i)?;
        pending(
            host,
            &thread,
            number,
            host.now() - Duration::milliseconds(*age),
        )
        .await;
        if *age < DAY_MS {
            for actor in &good {
                expected.push((i, vec![text(actor), text(change_id(number))]));
            }
        }
    }
    assert!(
        !expected.is_empty(),
        "case must require at least one delivery"
    );
    assert!(
        expected.len() < good.len() * ages_ms.len(),
        "case must exclude at least one expired change"
    );
    let end = start + u64::from(padding) + u64::try_from(ages_ms.len())?;
    let mut through = start;
    while through < end {
        let next = (through + 250).min(end);
        assert_eq!(host.drain().await?.0, next);
        assert_eq!(cursor(host).await?, next);
        through = next;
        let seen = usize::try_from(through - start - u64::from(padding))?;
        let expected_count = expected.partition_point(|(i, _)| *i < seen);
        let actual = windows(host).await;
        assert_eq!(actual.len(), expected_count);
        for (_, item) in expected.iter().take(expected_count) {
            assert!(actual.contains(item), "{item:?}");
        }
    }
    eprintln!(
        "checked eligible={} missing={} unreadable={} recent={} expired={} cut={cut}",
        good.len(),
        members
            .iter()
            .filter(|m| matches!(m, Membership::Missing))
            .count(),
        members
            .iter()
            .filter(|m| matches!(m, Membership::Unreadable))
            .count(),
        ages_ms.iter().filter(|age| **age < DAY_MS).count(),
        ages_ms.iter().filter(|age| **age >= DAY_MS).count()
    );
    Ok(())
}
