//! The real drain on both hosts, starting from committed workspace changes.
use super::{
    NoticeHost, Result, change_id, cursor, integer, join, pending, queued, stamp, text, windows,
};
use central_storage::SqlValue;
use chrono::Duration;
use workspace_model::{ActorIdentityId, ThreadId};

#[derive(Clone, Copy, Debug)]
pub enum Cancellation {
    Leave,
    Mute,
    Resolve,
}

async fn cancel(
    host: &impl NoticeHost,
    thread: &ThreadId,
    actor: &ActorIdentityId,
    action: Cancellation,
) {
    let (event, member) = match action {
        Cancellation::Leave => ("left", text(actor)),
        Cancellation::Mute => ("notificationsOff", text(actor)),
        Cancellation::Resolve => ("resolved", SqlValue::Null),
    };
    host.workspace_write(
        "INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,subject_actor,created_at,updated_at)
         SELECT ?1,(SELECT MAX(position)+1 FROM workspace_changes),?2,'thread',thread_id,thread_id,creator,?3,?4,?4
         FROM workspace_threads WHERE thread_id=?5",
        vec![text(change_id(90)),text(event),member,stamp(host.now()),text(thread)],1).await;
}

async fn window_id(host: &impl NoticeHost, actor: &ActorIdentityId) -> Result<String> {
    let rows = host
        .rows(
            "SELECT window_id FROM mail_notification_windows WHERE recipient_actor=?",
            vec![text(actor)],
        )
        .await;
    let [row] = rows.as_slice() else {
        return Err("expected one window".into());
    };
    let [SqlValue::Text(id)] = row.as_slice() else {
        return Err("expected a window id".into());
    };
    Ok(id.clone())
}

async fn mark_failed(host: &impl NoticeHost, window: &str) {
    host.central("INSERT INTO engine_work_attempts SELECT window_id,'notice_window',window_id,'failing',1,due_at,'corrupt_row','due_at',created_at,updated_at,NULL,created_at,updated_at FROM mail_notification_windows WHERE window_id=?",vec![text(window)]).await;
}

async fn assert_ownership(host: &impl NoticeHost, window: &str, present: bool) -> Result<()> {
    // Count each table separately: a join through the deleted owner hides orphans.
    let rows=host.rows("SELECT
        (SELECT count(*) FROM mail_notification_windows WHERE window_id=?1),
        (SELECT count(*) FROM engine_due_entries WHERE work_kind='notice_window' AND entry_role='item' AND subject_key=?1),
        (SELECT count(*) FROM engine_work_attempts WHERE machine_kind='notice_window' AND subject_key=?1)",
        vec![text(window)]).await;
    assert_eq!(
        rows,
        [vec![integer(i64::from(present))?; 3]],
        "window {window}"
    );
    Ok(())
}

async fn items(host: &impl NoticeHost, window: &str) -> Vec<Vec<SqlValue>> {
    host.rows("SELECT workspace_id,thread_id,change_id FROM mail_notification_window_items WHERE window_id=? ORDER BY change_id",vec![text(window)]).await
}

pub async fn cancellation_scope(
    host: &impl NoticeHost,
    action: Cancellation,
    keep_others: bool,
) -> Result<()> {
    let (target, other) = host.thread_pair().await;
    let member = host.bind("leaving-member").await;
    let peer = host.bind("same-thread").await;
    let bystander = host.bind("other-thread").await;
    join(host, &target, &member, 1).await;
    join(host, &target, &peer, 2).await;
    join(host, &other, &bystander, 3).await;
    if keep_others {
        join(host, &other, &member, 4).await;
    }
    pending(host, &target, 1, host.now()).await;
    pending(host, &other, 2, host.now()).await;
    let start = cursor(host).await?;
    let opened = host.drain().await?;
    assert_eq!(opened.0, start + 2);
    let mine = window_id(host, &member).await?;
    let theirs = window_id(host, &peer).await?;
    let untouched = window_id(host, &bystander).await?;
    for window in [&mine, &theirs, &untouched] {
        mark_failed(host, window).await;
        assert_ownership(host, window, true).await?;
    }
    let foreign = "019f0000-0000-7000-8900-000000000099";
    if keep_others {
        // Same thread key, different workspace. Only the window owns this fixture row.
        host.central("INSERT INTO mail_notification_window_items SELECT ?1,window_id,?2,?3,?4,created_at,updated_at FROM mail_notification_windows WHERE window_id=?5",
            vec![text(change_id(4)),text(foreign),text(&target),text(change_id(3)),text(&mine)]).await;
    }
    let peer_items = items(host, &theirs).await;
    let bystander_items = items(host, &untouched).await;
    assert_eq!(
        peer_items,
        [vec![
            text(host.workspace()),
            text(&target),
            text(change_id(1))
        ]]
    );
    assert_eq!(
        bystander_items,
        [vec![
            text(host.workspace()),
            text(&other),
            text(change_id(2))
        ]]
    );
    assert_eq!(
        items(host, &mine).await.len(),
        if keep_others { 3 } else { 1 }
    );

    cancel(host, &target, &member, action).await;
    assert_eq!(host.drain().await?.0, start + 3);

    assert_ownership(host, &mine, keep_others).await?;
    let retained = if keep_others {
        vec![
            vec![text(host.workspace()), text(&other), text(change_id(2))],
            vec![text(foreign), text(&target), text(change_id(3))],
        ]
    } else {
        vec![]
    };
    assert_eq!(items(host, &mine).await, retained);
    let resolved = matches!(action, Cancellation::Resolve);
    assert_ownership(host, &theirs, !resolved).await?;
    assert_eq!(
        items(host, &theirs).await,
        if resolved { vec![] } else { peer_items }
    );
    assert_ownership(host, &untouched, true).await?;
    assert_eq!(items(host, &untouched).await, bystander_items);
    Ok(())
}

#[derive(Clone, Copy, Debug)]
pub enum EmptyWindow {
    Scheduled,
    Stranded,
    StrandedWaiting,
    StrandedRetired,
}

pub async fn damaged_window(host: &impl NoticeHost, state: EmptyWindow) -> Result<()> {
    let (target, other) = host.thread_pair().await;
    let member = host.bind("damaged-member").await;
    join(host, &target, &member, 1).await;
    join(host, &other, &member, 2).await;
    host.post(&target, 9950).await;
    let id = window_id(host, &member).await?;
    host.central(
        "DELETE FROM mail_notification_window_items WHERE window_id=?",
        vec![text(&id)],
    )
    .await;
    let scheduled = matches!(state, EmptyWindow::Scheduled);
    if !matches!(state, EmptyWindow::Stranded) {
        mark_failed(host, &id).await;
        assert_ownership(host, &id, true).await?;
    }
    if matches!(state, EmptyWindow::StrandedRetired) {
        host.central(
            "UPDATE engine_work_attempts SET state='retired',next_try_at=NULL,retired_at=updated_at WHERE machine_kind='notice_window' AND subject_key=?",
            vec![text(&id)],
        ).await;
    }
    if !scheduled {
        host.central("DELETE FROM engine_due_entries WHERE work_kind='notice_window' AND entry_role='item' AND subject_key=?",vec![text(&id)]).await;
    }
    let record = match state {
        EmptyWindow::Scheduled | EmptyWindow::StrandedWaiting => text("failing"),
        EmptyWindow::StrandedRetired => text("retired"),
        EmptyWindow::Stranded => SqlValue::Null,
    };
    let owner = host.rows(
        "SELECT EXISTS(SELECT 1 FROM engine_due_entries WHERE work_kind='notice_window' AND entry_role='item' AND subject_key=?1),
                (SELECT state FROM engine_work_attempts WHERE machine_kind='notice_window' AND subject_key=?1)
         FROM mail_notification_windows WHERE window_id=?1",
        vec![text(&id)],
    ).await;
    assert_eq!(
        owner,
        [[integer(i64::from(scheduled))?, record]],
        "{state:?}"
    );
    assert!(items(host, &id).await.is_empty());
    let before = cursor(host).await?;
    cancel(host, &target, &member, Cancellation::Leave).await;
    assert_eq!(host.drain().await?.0, before + 1);
    assert_ownership(host, &id, scheduled).await?;
    if !scheduled {
        pending(host, &other, 7, host.now()).await;
        assert_eq!(host.drain().await?.1, 1);
        assert_ne!(window_id(host, &member).await?, id);
        host.fire(host.now() + Duration::minutes(15)).await;
        assert_eq!(
            queued(host).await,
            [vec![text(&member), text(&other), text(change_id(7))]]
        );
    }
    Ok(())
}

pub async fn cancel_on_opening_page(host: &impl NoticeHost) -> Result<()> {
    let (thread, _) = host.thread_pair().await;
    let actor = host.bind("same-page").await;
    join(host, &thread, &actor, 1).await;
    let before = cursor(host).await?;
    pending(host, &thread, 1, host.now()).await;
    cancel(host, &thread, &actor, Cancellation::Mute).await;
    assert_eq!(host.drain().await?, (before + 2, 1, 0));
    assert!(windows(host).await.is_empty());
    assert!(host.rows("SELECT subject_key FROM engine_due_entries WHERE work_kind='notice_window' AND entry_role='item'",vec![]).await.is_empty());
    host.fire(host.now() + Duration::minutes(15)).await;
    assert!(queued(host).await.is_empty());
    Ok(())
}
