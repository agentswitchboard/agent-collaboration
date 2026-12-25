//! A stuck drain resumes from its own published alarm, without a manual drain.
use super::{GONE, NoticeHost, Result, cursor, integer, join, queued, stamp, text, windows};
use central_storage::SqlValue;
use chrono::Duration;
use workspace_model::{ActorIdentityId, Timestamp, central_mail::MessageBody};

async fn attempt(host: &impl NoticeHost) -> Vec<Vec<SqlValue>> {
    host.rows("SELECT state,failure_count FROM engine_work_attempts WHERE machine_kind='workspace_drain' AND subject_key=?",vec![text(host.workspace())]).await
}

async fn seed_attempt(host: &impl NoticeHost, retired: bool) -> Result<Timestamp> {
    let mark = Timestamp::from_timestamp((host.now().timestamp().div_euclid(300) + 1) * 300, 0)
        .ok_or("mark")?;
    let last = mark - Duration::minutes(5);
    let first = last - Duration::days(if retired { 60 } else { 19 });
    let (state, next, end) = if retired {
        ("retired", SqlValue::Null, stamp(last))
    } else {
        ("failing", stamp(mark), SqlValue::Null)
    };
    host.central("INSERT INTO engine_work_attempts(attempt_id,machine_kind,subject_key,state,failure_count,next_try_at,last_failure,last_failure_detail,first_failed_at,last_failed_at,retired_at,created_at,updated_at)
        VALUES ('019f0000-0000-7000-8600-000000000001','workspace_drain',?1,?2,5400,?3,'corrupt_row','missing actor identity',?4,?5,?6,?4,?5)",
        vec![text(host.workspace()),text(state),next,stamp(first),stamp(last),end]).await;
    host.rearm(first).await;
    assert_eq!(attempt(host).await, [[text(state), integer(5400)?]]);
    Ok(mark)
}

pub async fn retired_workspace(host: &impl NoticeHost) -> Result<()> {
    let (thread, _) = host.thread_pair().await;
    join(host, &thread, &host.bind("retired-member").await, 1).await;
    let start = cursor(host).await?;
    let mark = seed_attempt(host, true).await?;
    let before = attempt(host).await;
    assert!(host.post(&thread, 9905).await > start);
    host.fire(mark).await;
    assert_eq!(attempt(host).await, before);
    assert_eq!(cursor(host).await?, start);
    assert!(windows(host).await.is_empty());
    assert!(queued(host).await.is_empty());
    Ok(())
}

async fn mail_positions(host: &impl NoticeHost, actor: &ActorIdentityId) -> Result<Vec<u64>> {
    let messages = host.rows("SELECT body FROM mail_messages WHERE message_kind='notice' AND state='queued' AND recipient_actor=? ORDER BY created_at",vec![text(actor)]).await;
    let mut positions = Vec::new();
    let mut sizes = Vec::new();
    for row in &messages {
        let [SqlValue::Text(body)] = row.as_slice() else {
            return Err("missing body".into());
        };
        let MessageBody::Notice { items } = serde_json::from_str(body)? else {
            return Err("wrong body".into());
        };
        sizes.push(items.len());
        positions.extend(items.into_iter().map(|item| item.position.get()));
    }
    eprintln!("notices={} items={sizes:?}", messages.len());
    positions.sort_unstable();
    Ok(positions)
}

pub async fn idle_hour(host: &impl NoticeHost, include_history: bool) -> Result<()> {
    let (first, second) = host.thread_pair().await;
    let one = host.bind("live-one").await;
    let two = host.bind("live-two").await;
    let ended = host.bind("ended").await;
    host.central("UPDATE actor_machine_sessions SET session_state='ended',settled_cause='ended_for_good',settled_at=updated_at WHERE central_session_id=?",vec![text(&ended)]).await;
    let gone = GONE.parse()?;
    for (n, thread, actor) in [
        (1, &first, &one),
        (2, &first, &gone),
        (3, &first, &ended),
        (4, &second, &two),
        (5, &second, &gone),
    ] {
        join(host, thread, actor, n).await;
    }
    let base = cursor(host).await?;
    host.workspace_write("WITH RECURSIVE seq(n) AS (SELECT ?1+1 UNION ALL SELECT n+1 FROM seq WHERE n<939)
        INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,actor,created_at,updated_at)
        SELECT printf('019f0000-0000-7000-8400-%012x',n),n,'updated','area',area_id,creator,?2,?2 FROM seq CROSS JOIN workspace_threads WHERE thread_id=?3",
        vec![integer(base.try_into()?)?,stamp(host.now()-Duration::days(20)),text(&first)],939-base).await;
    host.central(
        "UPDATE mail_workspace_drains SET drained_through_position=939 WHERE workspace_id=?",
        vec![text(host.workspace())],
    )
    .await;
    // Forty recent posts. The oldest of them stays inside the threshold throughout recovery.
    host.workspace_write("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<750),
        history AS (SELECT n,strftime('%Y-%m-%dT%H:%M:%fZ', ?1, printf('-%d seconds', (750-n)*2192)) AS at FROM seq)
        INSERT INTO workspace_posts(post_id,thread_id,author,body,addressees,created_at,updated_at,created_position)
        SELECT printf('019f0000-0000-7000-8500-%012x',n),thread_id,creator,'Waiting','[]',at,at,939+n
        FROM history JOIN workspace_threads ON thread_id=CASE n%2 WHEN 1 THEN ?2 ELSE ?3 END",
        vec![stamp(host.now()),text(&first),text(&second)],750).await;
    host.workspace_write("INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,created_at,updated_at)
        SELECT printf('019f0000-0000-7000-8601-%012x',created_position),created_position,'posted','post',post_id,thread_id,author,created_at,updated_at
        FROM workspace_posts WHERE created_position>939",vec![],750).await;
    let start = host.now();
    let mark = seed_attempt(host, false).await?;
    assert_eq!(cursor(host).await?, 939);
    assert_eq!(host.alarm().await, Some(mark.timestamp_millis()));
    let mut pages = Vec::new();
    let mut totals = (0, 0, 0, 0);
    let mut through = 939;
    while let Some(ms) = host.alarm().await {
        let at = Timestamp::from_timestamp_millis(ms).ok_or("alarm time")?;
        if at > start + Duration::hours(1) {
            break;
        }
        assert!(at > host.now(), "alarm failed to advance at {at}");
        let (tries, reads, writes) = host.counters().await;
        host.dispatch(at).await;
        let after = host.counters().await;
        totals.0 += after.0 - tries;
        totals.1 += after.1 - reads;
        totals.2 += after.2 - writes;
        totals.3 += 1;
        let position = cursor(host).await?;
        if position != through {
            through = position;
            pages.push(position);
            eprintln!(
                "commit through={position} seconds={}",
                (at - start).num_seconds()
            );
        }
    }
    eprintln!(
        "hour include_history={include_history} tries={} rows_returned={} rows_affected={} alarms={} through={through}",
        totals.0, totals.1, totals.2, totals.3
    );
    assert_eq!(pages, [1189, 1439, 1689]);
    assert_eq!(totals.0, 3);
    assert!(attempt(host).await.is_empty());
    let from = if include_history { 940 } else { 1650 };
    for (name, actor, parity) in [("live-one", &one, 0), ("live-two", &two, 1)] {
        eprintln!("session {name}");
        let expected: Vec<u64> = (from..=1689).filter(|p| p % 2 == parity).collect();
        assert_eq!(mail_positions(host, actor).await?, expected);
    }
    let posted_at = host.now();
    let new = host.post(&first, 9906).await;
    assert_eq!(new, 1690);
    let due = Timestamp::from_timestamp_millis(host.alarm().await.ok_or("new post not armed")?)
        .ok_or("bad time")?;
    host.dispatch(due).await;
    assert_eq!(mail_positions(host, &one).await?.last(), Some(&new));
    eprintln!("fresh notice seconds={}", (due - posted_at).num_seconds());
    Ok(())
}
