//! Reused item and part identifiers must never carry text across histories.
use super::{
    FollowEnd, FollowFrame, FollowStart, LivePartKind, LiveTextAddition, Rig, TestSession,
    after_page, append, check_stream, event, finished, follow_from, joining, next, open_item,
    owner, text_of,
};

#[tokio::test]
async fn two_replacements_during_a_join_skip_the_intermediate_history() {
    let rig = Rig::open().await;
    let session = rig.add_session("three", None, true).await;
    rig.save(&session, finished("same", 1, "first")).await;
    let held = rig.gate.follow_join_hold().hold().await;
    let task = joining(
        &rig,
        &session,
        FollowStart::BaselineAsOf {
            as_of: Some(1_u64.into()),
        },
        1 << 20,
    )
    .await;
    rig.writer
        .replace_history(&session.key, false)
        .await
        .expect("second");
    rig.save(&session, finished("same", 1, "second")).await;
    rig.save(&session, finished("other", 2, "stale")).await;
    let history = rig
        .writer
        .replace_history(&session.key, false)
        .await
        .expect("third");
    rig.save(&session, finished("same", 1, "third")).await;
    rig.save(&session, finished("other", 2, "replay")).await;
    drop(held);
    let mut stream = task.await.expect("joined");
    rig.save(&session, finished("next", 3, "live")).await;
    let FollowFrame::Baseline {
        history_id,
        items,
        as_of,
        ..
    } = next(&mut stream).await
    else {
        panic!("third baseline")
    };
    assert_eq!(history_id.as_str(), history.as_str());
    assert_eq!(as_of.get(), 1);
    assert!(matches!(items.as_slice(),[item] if text_of(item)=="third"));
    event(&mut stream, 2, "replay").await;
    event(&mut stream, 3, "live").await;
}

#[tokio::test]
async fn first_join_after_restart_never_splices_old_bytes_into_the_reused_part() {
    let rig = Rig::open().await;
    let session = rig.add_session("reuse", None, true).await;
    rig.save(&session, finished("seed", 1, "seed")).await;
    let rig = rig.restart(true).await;
    assert!(
        rig.writer
            .subscribe_live(&session.key)
            .expect("unbound")
            .history_id
            .is_none()
    );
    let held = rig.gate.follow_join_hold().hold().await;
    let task = joining(
        &rig,
        &session,
        FollowStart::BaselineAsOf { as_of: None },
        1 << 20,
    )
    .await;
    open_item(&rig, &session).await;
    append(&rig, &session, 0, "old");
    let history = rig
        .writer
        .replace_history(&session.key, false)
        .await
        .expect("replace");
    open_item(&rig, &session).await;
    append(&rig, &session, 0, "fresh");
    drop(held);
    let mut stream = task.await.expect("joined");
    rig.save(&session, finished("reply", 2, "final")).await;
    assert!(
        matches!(next(&mut stream).await, FollowFrame::Baseline{history_id,as_of,..} if history_id.as_str()==history.as_str() && as_of.get()==1)
    );
    let addition = next(&mut stream).await;
    assert!(
        matches!(&addition,FollowFrame::TextAddition{from_byte:0,part_revision:1,text,..} if text=="fresh"),
        "{addition:?}"
    );
    event(&mut stream, 2, "final").await;
}

use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) enum Window {
    Restart,
    ReplacementWithRevision,
}

#[derive(Debug, Default)]
pub(super) struct WindowCounts {
    restart: AtomicUsize,
    replacement: AtomicUsize,
    baseline: AtomicUsize,
    second_revision: AtomicUsize,
}

impl WindowCounts {
    pub(super) fn record(&self, window: Window) {
        match window {
            Window::Restart => {
                self.restart.fetch_add(1, Ordering::Relaxed);
            }
            Window::ReplacementWithRevision => {
                self.replacement.fetch_add(1, Ordering::Relaxed);
                self.baseline.fetch_add(1, Ordering::Relaxed);
                self.second_revision.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub(super) fn assert_covered(&self) {
        eprintln!("inside held joins {self:?}");
        for count in [
            &self.restart,
            &self.replacement,
            &self.baseline,
            &self.second_revision,
        ] {
            assert!(count.load(Ordering::Relaxed) > 0);
        }
    }
}

pub(super) async fn restart_while_joining(rig: Rig, session: &TestSession, through: u64) -> Window {
    let from = after_page(&rig, session).await;
    let held = rig.gate.follow_join_hold().hold().await;
    let joining_old = joining(&rig, session, from.clone(), 1 << 20).await;
    let rig = rig.restart(true).await;
    assert!(!joining_old.is_finished());
    rig.save(session, finished("restart", 4, "restarted")).await;
    drop(held);
    // The old run can no longer release a frame. Rejoin from the same saved page.
    let mut old = joining_old.await.expect("old join ended");
    assert!(matches!(
        next(&mut old).await,
        FollowFrame::End {
            end: FollowEnd::Refused,
            ..
        }
    ));
    let mut follow = follow_from(&rig.connect(), &owner(), session, from, 1 << 20).await;
    let file = rig
        .writer
        .durable_cut(&session.key, through)
        .await
        .expect("read")
        .expect("file");
    assert_eq!(file.durable_end, through + 1);
    assert_eq!(file.events.len(), 1);
    check_stream(&mut follow, &file.events, through, None).await;
    Window::Restart
}

pub(super) async fn replace_while_joining(
    rig: &Rig,
    session: &TestSession,
    split: usize,
) -> Window {
    let held = rig.gate.follow_join_hold().hold().await;
    let task = joining(
        rig,
        session,
        FollowStart::BaselineAsOf {
            as_of: Some(1_u64.into()),
        },
        1 << 20,
    )
    .await;
    rig.writer
        .replace_history(&session.key, false)
        .await
        .expect("replacement");
    rig.save(session, finished("seed", 1, "new history")).await;
    open_item(rig, session).await;
    append(rig, session, 0, "obsolete");
    rig.writer
        .begin_live_part(
            &session.key,
            &"reply".parse().expect("item"),
            &"text".parse().expect("part"),
            LivePartKind::Text,
            2,
        )
        .expect("revise");
    let revised = "fresh";
    let add = |offset: usize, bytes: &str| {
        rig.writer
            .append_live_text(
                &session.key,
                LiveTextAddition {
                    item_id: "reply".parse().expect("item"),
                    part_id: "text".parse().expect("part"),
                    part_revision: 2,
                    from_byte: u32::try_from(offset).expect("offset"),
                    text: bytes.to_owned(),
                },
            )
            .expect("append new revision")
    };
    let (prefix, suffix) = revised.split_at(split);
    add(0, prefix);
    assert_eq!(rig.gate.follow_join_hold().waiting(), 1);
    drop(held);
    let mut stream = task.await.expect("baseline joined");
    add(split, suffix);
    rig.save(session, finished("reply", 2, "done")).await;
    rig.save(session, finished("sentinel", 3, "last")).await;
    let file = rig
        .writer
        .durable_cut(&session.key, 0)
        .await
        .expect("read")
        .expect("file");
    assert_eq!(file.events.len(), 4);
    let FollowFrame::Baseline {
        history_id,
        as_of,
        items,
        ..
    } = next(&mut stream).await
    else {
        panic!("baseline")
    };
    assert_eq!(history_id.as_str(), file.history_id.as_str());
    assert_eq!(as_of.get(), 1);
    assert_eq!(items.len(), 1);
    assert_eq!(items.first(), file.events[0].record.payload.item());
    check_stream(&mut stream, &file.events, 1, Some((2, revised))).await;
    Window::ReplacementWithRevision
}

#[tokio::test]
async fn a_turn_without_items_from_another_program_survives_the_join_and_restart_interrupts_it() {
    use super::{SessionLogEventPayload, SessionPosition};
    use crate::support::{body_of, limit, newest_page};
    use switchboard_session_calls::{
        FollowRequest, PageRequest, PageSelector, ReadContractVersion as Version,
    };
    use switchboard_session_ports::SessionReadPort;
    let rig = Rig::open().await;
    let session = rig.add_session("other-agent", None, true).await;
    let turn_id: switchboard_session_payloads::TurnId = "external".parse().expect("turn");
    let start = after_page(&rig, &session).await;
    // No command, receipt or item. This start races the reader's subscription.
    rig.save(
        &session,
        SessionLogEventPayload::TurnStarted {
            turn_id: turn_id.clone(),
        },
    )
    .await;
    let mut stream = follow_from(&rig.connect(), &owner(), &session, start, 1 << 20).await;
    assert!(
        matches!(next(&mut stream).await, FollowFrame::Event{record,position: SessionPosition::SavedHistory{event,..},..}
        if event.get()==1 && serde_json::to_value(&record.payload).expect("payload")==serde_json::json!({"kind":"turnChanged","turnId":"external","state":"running"}))
    );
    drop(stream);
    let connection = rig.connect();
    let page = body_of(newest_page(&connection, &owner(), &session, 1).await);
    assert_eq!(page.open_turn_id.as_ref(), Some(&turn_id));
    assert!(page.items.is_empty());
    let old = body_of(
        connection
            .page(
                &owner(),
                PageRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    read_version: Version::V1,
                    selector: PageSelector::Newest,
                    limit: limit(1),
                    max_bytes: limit(1 << 20),
                },
            )
            .await,
    );
    assert!(
        serde_json::to_value(old)
            .expect("v1 page")
            .get("openTurnId")
            .is_none()
    );
    let mut old_follow = connection
        .follow(
            &owner(),
            FollowRequest {
                side_lease_id: None,
                address: session.address.clone(),
                start: FollowStart::BaselineAsOf { as_of: None },
                max_bytes: limit(1 << 20),
                read_version: Version::V1,
            },
        )
        .await;
    let old_frame = next(&mut old_follow).await;
    assert!(matches!(old_frame, FollowFrame::Baseline { .. }));
    assert!(
        serde_json::to_value(old_frame)
            .expect("v1 baseline")
            .get("openTurnId")
            .is_none()
    );
    drop((old_follow, connection));
    let rig = rig.restart(true).await;
    let mut stream = follow_from(
        &rig.connect(),
        &owner(),
        &session,
        FollowStart::BaselineAsOf {
            as_of: Some(page.as_of),
        },
        1 << 20,
    )
    .await;
    assert!(
        matches!(next(&mut stream).await,FollowFrame::Baseline{open_turn_id:Some(id),items,..} if id==turn_id && items.is_empty())
    );
    assert!(
        matches!(next(&mut stream).await, FollowFrame::Event{record,position: SessionPosition::SavedHistory{event,..},..}
        if event.get()==2 && serde_json::to_value(&record.payload).expect("payload")==serde_json::json!({"kind":"turnChanged","turnId":"external","state":"interrupted"}))
    );
    assert!(
        body_of(newest_page(&rig.connect(), &owner(), &session, 1).await)
            .open_turn_id
            .is_none()
    );
}

#[tokio::test]
async fn only_the_newest_page_exposes_the_open_turn() {
    use super::SessionLogEventPayload;
    use crate::support::{body_of, limit, newest_page};
    use switchboard_session_calls::{PageRequest, PageSelector, ReadContractVersion, SearchHitRef};
    use switchboard_session_ports::SessionReadPort;
    let rig = Rig::open().await;
    let session = rig.add_session("pages", None, true).await;
    rig.save(
        &session,
        SessionLogEventPayload::TurnStarted {
            turn_id: "turn-1".parse().expect("turn"),
        },
    )
    .await;
    let revision = rig.save(&session, finished("one", 1, "first")).await;
    rig.save(&session, finished("two", 2, "second")).await;
    let connection = rig.connect();
    let page = body_of(newest_page(&connection, &owner(), &session, 1).await);
    assert!(page.open_turn_id.is_some());
    for selector in [
        PageSelector::OlderThan {
            pin_id: page.pin_id.clone(),
            before: 2.into(),
        },
        PageSelector::NewerThan {
            pin_id: page.pin_id.clone(),
            after: 1.into(),
        },
        PageSelector::Around {
            target: SearchHitRef {
                history_id: page.history_id,
                item_id: "one".parse().expect("item"),
                place: 1.into(),
                revision: revision.into(),
            },
        },
    ] {
        let body = body_of(
            connection
                .page(
                    &owner(),
                    PageRequest {
                        side_lease_id: None,
                        address: session.address.clone(),
                        selector,
                        limit: limit(1),
                        max_bytes: limit(1 << 20),
                        read_version: ReadContractVersion::V2,
                    },
                )
                .await,
        );
        assert!(!body.items.is_empty());
        assert!(
            serde_json::to_value(body)
                .expect("body")
                .get("openTurnId")
                .is_none()
        );
    }
}
