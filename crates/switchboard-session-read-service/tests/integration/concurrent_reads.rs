//! Client results and the authority at delivery while one forced group is in flight.
use crate::support::{
    Rig, body_of, finished, limit, newest_page, person, ticket_reader, workspace,
};
use crate::v22_pages_against_live_writer::{follow_from, saved_events_through};
use std::sync::{Arc, Mutex, mpsc};
use switchboard_session_calls::{
    FollowStart, PageRequest, PageSelector, ReadContractVersion, SearchRequest, SearchResponse,
    SearchSelector, SessionCallResponse, SessionReadEnding,
};
use switchboard_session_log::{SessionLogFaultPoint, SessionRegistrationBinding};
use switchboard_session_ports::{GuardedSessionReadPort, ReleaseGuard, SessionReadPort};

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn page_search_follow_and_gap_repair_see_the_prior_workspace_until_the_save_is_forced() {
    type Pause = (tokio::sync::oneshot::Sender<()>, mpsc::Receiver<()>);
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
                address: session.address.clone(),
                selector: PageSelector::Newest,
                limit: limit(3),
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::FIRST,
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
                machine_id: rig.machine_id(),
                selector: SearchSelector::Words {
                    words: "heron".parse().expect("search"),
                },
                limit: limit(5),
                read_version: ReadContractVersion::FIRST,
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
