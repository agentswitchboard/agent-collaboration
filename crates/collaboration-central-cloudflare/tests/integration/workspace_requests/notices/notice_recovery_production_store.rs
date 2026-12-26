//! A damaged thread row stalls the drain for two days.
//! Once repaired, the workspace catches up despite the missing member identities.
use super::super::engine_v2_support as engine;
use super::*;
use collaboration_central_conformance::notice_recovery::NoticeHost;

const GONE_ONE: &str = "019a0000-0000-7000-8000-00000000f101";
const GONE_TWO: &str = "019a0000-0000-7000-8000-00000000f102";

fn whole(value: &SqlValue) -> i64 {
    let SqlValue::Integer(value) = value else {
        panic!("integer: {value:?}")
    };
    value.get()
}

async fn member(f: &Fixture, thread: &m::ThreadId, actor: &str, n: u32) {
    f.workspace_write(
        "INSERT INTO workspace_thread_members(thread_member_id,thread_id,actor_identity_id,member_role,notifications,created_at,updated_at,created_position)
         SELECT ?,thread_id,?,'observer',1,created_at,updated_at,(SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_thread_members) FROM workspace_threads WHERE thread_id=?",
        vec![text(format!("019a0000-0000-7000-8100-{n:012x}")), text(actor), text(thread)], 1).await;
}

async fn stored_post(f: &Fixture, thread: &m::ThreadId, n: u32) {
    let post = format!("019a0000-0000-7000-8200-{n:012x}");
    let at = engine::stamp(f.now());
    f.workspace_write(
        "INSERT INTO workspace_posts(post_id,thread_id,author,body,addressees,created_at,updated_at,created_position)
         SELECT ?,thread_id,creator,'Waiting','[]',?2,?2,(SELECT MAX(position)+1 FROM workspace_changes) FROM workspace_threads WHERE thread_id=?3",
        vec![text(&post), at, text(thread)], 1).await;
    f.workspace_write(
        "INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,created_at,updated_at)
         SELECT ?,created_position,'posted','post',post_id,thread_id,author,created_at,updated_at FROM workspace_posts WHERE post_id=?",
        vec![text(format!("019a0000-0000-7000-8300-{n:012x}")), text(post)], 1).await;
}

async fn position(f: &Fixture) -> i64 {
    whole(
        &f.rows(
            "SELECT drained_through_position FROM mail_workspace_drains WHERE workspace_id=?",
            vec![text(&f.workspace)],
        )
        .await[0][0],
    )
}

async fn attempt(f: &Fixture) -> Vec<Vec<SqlValue>> {
    f.rows("SELECT state,failure_count,last_failure,last_failure_detail,first_failed_at FROM engine_work_attempts WHERE machine_kind='workspace_drain' AND subject_key=?", vec![text(&f.workspace)]).await
}

async fn tick(f: &Fixture) -> m::Timestamp {
    let at = m::Timestamp::from_timestamp_millis(f.alarm().await.expect("alarm set")).unwrap();
    assert!(at > f.now(), "alarm does not advance: {at}");
    f.dispatch(at).await;
    at
}

/// The changes one drain covers at most.
const ONE_PAGE: i64 = 250;

/// The pages one event committed: the changes they covered and when they ran.
struct Page {
    after: i64,
    through: i64,
    /// How many changes this event may cover: one page for each drain it ran.
    limit: i64,
    at: m::Timestamp,
}

/// The announced change positions of one recipient, in order, and how many notices carried them.
async fn announced(f: &Fixture, actor: &str) -> (usize, Vec<i64>) {
    let mail = f.rows("SELECT message_id FROM mail_messages WHERE message_kind='notice' AND recipient_actor=?", vec![text(actor)]).await;
    let items = f.rows("SELECT json_extract(value,'$.position') FROM mail_messages, json_each(json_extract(body,'$.items')) WHERE message_kind='notice' AND recipient_actor=? ORDER BY 1", vec![text(actor)]).await;
    (mail.len(), items.iter().map(|row| whole(&row[0])).collect())
}

async fn workspace_rows(f: &Fixture, sql: &'static str, args: Vec<SqlValue>) -> Vec<Vec<SqlValue>> {
    engine::runtime(f)
        .await
        .inspect_workspace(&f.workspace, Statement { sql, args })
        .await
        .unwrap()
        .rows
}

/// What the rule allows: posts of one thread that were younger than the limit when their page ran.
async fn expected(f: &Fixture, thread: &m::ThreadId, pages: &[Page]) -> Vec<i64> {
    workspace_rows(f, "SELECT position,created_at FROM workspace_changes WHERE thread_id=? AND change_kind='posted' ORDER BY position", vec![text(thread)]).await
        .iter()
        .filter_map(|row| {
            let position = whole(&row[0]);
            let SqlValue::Text(at) = &row[1] else { panic!("change time") };
            let at: m::Timestamp = at.parse().unwrap();
            let page = pages.iter().find(|page| page.after < position && position <= page.through)?;
            (page.at - at < chrono::Duration::hours(24)).then_some(position)
        })
        .collect()
}

#[tokio::test]
async fn a_stuck_store_catches_up_and_announces_only_the_last_day() {
    const DAYS: i64 = 2;
    const POSTS: i64 = 750;
    let f = Fixture::new().await;
    let (first, second) = f.thread_pair().await;
    let blocker = f.thread(9930, f.area(9929).await).await;
    let one = f.bind("live-one").await;
    let two = f.bind("live-two").await;
    let ended = f.bind("ended").await;
    f.central("UPDATE actor_machine_sessions SET session_state='ended',settled_cause='ended_for_good',settled_at=updated_at WHERE central_session_id=?", vec![text(&ended)]).await;
    for (n, thread, actor) in [
        (1, &first, one.as_str()),
        (2, &first, GONE_ONE),
        (3, &first, ended.as_str()),
        (4, &second, two.as_str()),
        (5, &second, GONE_TWO),
    ] {
        member(&f, thread, actor, n).await;
    }

    // A thread row that cannot be decoded still stops its page, so the failing record
    // below is made by the workspace's own tries and not written by hand.
    f.workspace_write(
        "UPDATE workspace_threads SET state='damaged' WHERE thread_id=?",
        vec![text(&blocker)],
        1,
    )
    .await;
    let origin = position(&f).await;
    stored_post(&f, &blocker, 1).await;
    f.post(&first, 9940).await;
    let start = f.now();
    let mut made = 0;
    let mut tries = 0;
    while f.now() - start < chrono::Duration::days(DAYS) {
        tick(&f).await;
        tries += 1;
        while i64::from(made) < (f.now() - start).num_minutes() * POSTS / (DAYS * 1440) {
            made += 1;
            let thread = if made % 2 == 0 { &first } else { &second };
            stored_post(&f, thread, made + 1).await;
        }
    }
    assert_eq!(position(&f).await, origin);
    let record = attempt(&f).await;
    assert_eq!(record[0][0], text("failing"));
    // One try at each five-minute mark; other alarms in between do not count as tries.
    assert!(
        whole(&record[0][1]) >= DAYS * 288 - 2,
        "{record:?} after {tries} alarms"
    );
    let before = f.counters().await;
    for _ in 0..12 {
        tick(&f).await;
    }
    let after = f.counters().await;
    assert_eq!(after.0 - before.0, 12);
    eprintln!(
        "stuck: record={record:?}; idle hour tries=12 alarms=12 rows_returned={} rows_affected={}",
        after.1 - before.1,
        after.2 - before.2
    );

    f.workspace_write(
        "UPDATE workspace_threads SET state='open' WHERE thread_id=?",
        vec![text(&blocker)],
        1,
    )
    .await;
    let released = f.now();
    let mut pages: Vec<Page> = Vec::new();
    let mut units = f.counters().await.0;
    let mut fresh = None;
    let mut heard_after = None;
    while f.now() < released + chrono::Duration::hours(2) && f.alarm().await.is_some() {
        tick(&f).await;
        let ran = f.counters().await.0 - units;
        units += ran;
        note_page(&f, origin, &mut pages, released, ran).await;
        if fresh.is_none() && !pages.is_empty() {
            let posted = i64::try_from(f.post(&first, 9941).await).unwrap();
            fresh = Some((posted, f.now()));
            f.settle().await;
            // The write drains one page itself; the work after its reply counts as units.
            let ran = f.counters().await.0 - units;
            units += ran;
            note_page(&f, origin, &mut pages, released, ran + 1).await;
        }
        if let Some((posted, at)) = fresh
            && heard_after.is_none()
            && announced(&f, one.as_str()).await.1.contains(&posted)
        {
            heard_after = Some(f.now() - at);
        }
    }
    let newest = whole(
        &workspace_rows(&f, "SELECT MAX(position) FROM workspace_changes", vec![]).await[0][0],
    );
    assert_eq!(position(&f).await, newest);
    assert!(attempt(&f).await.is_empty());
    assert!(
        pages
            .iter()
            .all(|page| page.through - page.after <= page.limit)
    );
    let heard_after = heard_after.expect("the post made after the first drain was never announced");
    eprintln!(
        "caught up after {} min in {} pages; the new post was announced after {} min",
        (pages.last().unwrap().at - released).num_minutes(),
        pages.len(),
        heard_after.num_minutes()
    );
    for (name, thread, actor) in [
        ("live-one", &first, &one),
        ("live-two", &second, &two),
        ("ended", &first, &ended),
    ] {
        let (notices, positions) = announced(&f, actor.as_str()).await;
        eprintln!("{name}: notices={notices} items={}", positions.len());
        // The post made after the first drain joins the same 15-minute window.
        assert_eq!(notices, 1, "{name}");
        assert_eq!(positions, expected(&f, thread, &pages).await, "{name}");
    }
    for gone in [GONE_ONE, GONE_TWO] {
        assert_eq!(announced(&f, gone).await, (0, vec![]));
        assert!(
            f.rows(
                "SELECT 1 FROM mail_notification_windows WHERE recipient_actor=?",
                vec![text(gone)]
            )
            .await
            .is_empty()
        );
    }
    f.host.close().await;
}

async fn note_page(
    f: &Fixture,
    origin: i64,
    pages: &mut Vec<Page>,
    released: m::Timestamp,
    drained: u64,
) {
    let after = pages.last().map_or(origin, |page| page.through);
    let through = position(f).await;
    if through != after {
        eprintln!(
            "page at +{} min: {after} to {through}",
            (f.now() - released).num_minutes()
        );
        pages.push(Page {
            after,
            through,
            limit: ONE_PAGE * i64::try_from(drained).unwrap(),
            at: f.now(),
        });
    }
}
