//! Client results and the authority at delivery while one forced group is in flight.
use crate::support::{
    Rig, TestSession, body_of, finished, limit, newest_page, person, reply, ticket_reader,
    workspace,
};
use crate::v22_pages_against_live_writer::{follow_from, saved_events_through};
use std::sync::{Arc, Mutex, mpsc};
use switchboard_session_calls::{
    FollowFrame, FollowStart, PageRequest, PageSelector, ReadContractVersion, SearchRequest,
    SearchResponse, SearchSelector, SessionCallResponse, SessionReadEnding,
};
use switchboard_session_log::{
    SessionLogFaultPoint, SessionLogKey, SessionLogSessionInput, SessionRegistrationBinding,
};
use switchboard_session_ports::{
    FollowFrames, GuardedSessionReadPort, ReleaseGuard, SessionReadPort,
};
use switchboard_session_read_service::SessionDirectoryEntry;
use workspace_ids::{AttachmentGeneration, SessionReadAddress};

type Pause = (tokio::sync::oneshot::Sender<()>, mpsc::Receiver<()>);

async fn rig_with_commit_gate() -> (Rig, Arc<Mutex<Option<Pause>>>) {
    let gate: Arc<Mutex<Option<Pause>>> = Arc::default();
    let probe = gate.clone();
    let rig = Rig::configured(Default::default(), move |store| {
        store.with_probe(Box::new(move |point| {
            if point == SessionLogFaultPoint::BeforeCommit
                && let Some((reached, release)) = probe.lock().expect("probe").take()
            {
                let _ = reached.send(());
                let _ = release.recv();
            }
        }))
    })
    .await;
    (rig, gate)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn page_and_follow_wait_for_a_registered_sessions_first_save() {
    read_during_registration(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn page_and_follow_wait_for_the_first_workspace_binding() {
    read_during_registration(true).await;
}

async fn read_during_registration(log_exists: bool) {
    let (rig, gate) = rig_with_commit_gate().await;
    let workspace = workspace(1);
    let reader = ticket_reader(person(2), &[&workspace]);
    let session = TestSession {
        key: SessionLogKey::new("service/endpoint/first-save"),
        address: SessionReadAddress {
            machine_id: rig.machine_id(),
            session_id: "first-save".parse().expect("session"),
            attachment_generation: AttachmentGeneration::INITIAL,
        },
    };
    let input = SessionLogSessionInput {
        session_key: session.key.clone(),
        agent_kind: None,
        agent_session_id: None,
    };
    if log_exists {
        rig.writer
            .ensure_session(&input)
            .await
            .expect("unbound log");
    }
    rig.directory.put(
        session.address.session_id.clone(),
        SessionDirectoryEntry {
            workspace_id: Some(workspace.clone()),
            log_key: session.key.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
            running: true,
        },
    );
    let (entered, held) = tokio::sync::oneshot::channel();
    let (resume, allowed) = mpsc::channel();
    *gate.lock().expect("probe") = Some((entered, allowed));
    let saved = rig
        .writer
        .submit_events_with_registration(
            session.key.clone(),
            (!log_exists).then_some(input),
            Some(SessionRegistrationBinding {
                central_session_id: rig
                    .writer
                    .mint_event_id()
                    .as_str()
                    .parse()
                    .expect("central"),
                workspace_id: Some(workspace),
            }),
            vec![rig.writer.new_event(finished("first", 1, "committed"))],
        )
        .expect("submit");
    held.await.expect("before commit");

    let connection = rig.connect();
    let page = newest_page(&connection, &reader, &session, 3);
    let follow = async {
        let mut stream = follow_from(
            &connection,
            &reader,
            &session,
            FollowStart::BaselineAsOf { as_of: None },
            1 << 20,
        )
        .await;
        stream.next_frame().await.expect("first frame")
    };
    tokio::pin!(page, follow);
    // Keep both calls in flight while independent reads complete against the old state.
    let observe = async {
        for _ in 0..8 {
            let old = rig
                .writer
                .saved_head(&session.key)
                .await
                .expect("committed view");
            assert_eq!(old.is_some(), log_exists);
            assert!(old.is_none_or(|head| head.workspace_id.is_none()));
        }
    };
    tokio::pin!(observe);
    let mut early_page = None;
    let mut early_frame = None;
    loop {
        tokio::select! {
            biased;
            result = &mut page, if early_page.is_none() => early_page = Some(result),
            frame = &mut follow, if early_frame.is_none() => early_frame = Some(frame),
            () = &mut observe => break,
        }
    }
    resume.send(()).expect("resume");
    assert!(
        early_page.is_none() && early_frame.is_none(),
        "answered before commit: page={early_page:?}, follow={early_frame:?}"
    );
    let receipt = saved.await.expect("receipt").expect("saved");
    assert_eq!(receipt.durable_end(), Some(1));
    // Either call may be first in the writer's queue. Keep polling both.
    let (page, frame) = tokio::join!(page, follow);
    let page = body_of(page);
    assert_eq!(page.history_id.as_str(), receipt.history_id.as_str());
    assert_eq!(page.as_of.get(), 1);
    assert_eq!(page.items, [reply("first", 1, "committed")]);
    let FollowFrame::Baseline {
        history_id,
        as_of,
        items,
        ..
    } = frame
    else {
        panic!("expected baseline, got {frame:?}")
    };
    assert_eq!(history_id, page.history_id);
    assert_eq!(as_of, page.as_of);
    assert_eq!(items, page.items);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn page_search_follow_and_gap_repair_see_the_prior_workspace_until_the_save_is_forced() {
    let (rig, gate) = rig_with_commit_gate().await;
    let old = workspace(1);
    let session = rig.add_session("changing", Some(&old), true).await;
    let reader = ticket_reader(person(2), &[&old]);
    let connection = rig.connect();
    rig.save(&session, finished("first", 1, "heron one")).await;
    let first = body_of(newest_page(&connection, &reader, &session, 3).await);
    rig.save(&session, finished("second", 2, "heron two")).await;

    let prepare = || {
        connection.page_guarded(
            &reader,
            PageRequest {
                side_lease_id: None,
                address: session.address.clone(),
                selector: PageSelector::Newest,
                limit: limit(3),
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::SERVED,
            },
        )
    };
    let (
        _,
        ReleaseGuard::Fenced {
            barrier: before, ..
        },
    ) = prepare().await.into_parts()
    else {
        panic!("expected fence")
    };
    let (_, ReleaseGuard::Fenced { barrier: after, .. }) = prepare().await.into_parts() else {
        panic!("expected fence")
    };
    let head = rig
        .writer
        .head(&session.key)
        .await
        .expect("head")
        .expect("session");
    let (entered, held) = tokio::sync::oneshot::channel();
    let (resume, allowed) = mpsc::channel();
    *gate.lock().expect("probe") = Some((entered, allowed));
    let saved = rig
        .writer
        .submit_events_with_registration(
            session.key.clone(),
            None,
            Some(SessionRegistrationBinding {
                central_session_id: head.central_session_id.expect("registered"),
                workspace_id: Some(workspace(2)),
            }),
            vec![rig.writer.new_event(finished("third", 3, "heron unforced"))],
        )
        .expect("submit");
    held.await.expect("before commit");

    // Registration still names the old workspace. Way A releases the old view until commit.
    before
        .hand_over(Box::new(|| {}))
        .await
        .expect("prior binding");
    let current = body_of(newest_page(&connection, &reader, &session, 3).await);
    assert_eq!(current.as_of.get(), 2);
    assert_eq!(current.items.len(), 2);
    let hits = connection
        .search(
            &reader,
            SearchRequest {
                side_lease_id: None,
                machine_id: rig.machine_id(),
                selector: SearchSelector::Words {
                    words: "heron".parse().expect("search"),
                },
                limit: limit(5),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    assert!(matches!(hits,SearchResponse::Ok{body} if body.hits.len()==2));
    for (start, expected) in [
        (
            0,
            vec![(1, "heron one".to_owned()), (2, "heron two".to_owned())],
        ),
        (first.as_of.get(), vec![(2, "heron two".to_owned())]),
    ] {
        let mut stream = follow_from(
            &connection,
            &reader,
            &session,
            FollowStart::AfterPage {
                history_id: first.history_id.clone(),
                as_of: start.into(),
            },
            1 << 20,
        )
        .await;
        assert_eq!(saved_events_through(&mut stream, 2).await, expected);
    }
    let cut = rig
        .writer
        .durable_cut(&session.key, 1)
        .await
        .expect("gap")
        .expect("session");
    assert_eq!(cut.durable_end, 2);
    assert!(matches!(cut.events.as_slice(),[event] if event.event_number==2));
    resume.send(()).expect("resume");
    assert_eq!(
        saved
            .await
            .expect("receipt")
            .expect("committed")
            .durable_end(),
        Some(3)
    );
    assert!(
        after
            .hand_over(Box::new(|| panic!("stale delivery")))
            .await
            .is_err()
    );
    assert!(matches!(
        newest_page(&connection, &reader, &session, 3).await,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused
        }
    ));
    assert_eq!(
        rig.writer
            .saved_head(&session.key)
            .await
            .expect("head")
            .expect("session")
            .workspace_id,
        Some(workspace(2))
    );
}
