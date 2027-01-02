use super::*;

#[tokio::test]
async fn all_five_calls_answer_a_saved_session_that_no_agent_runs() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("saved", Some(&a), false).await;
    rig.save(&session, finished("one", 1, "kingfisher")).await;
    let connection = rig.connect();

    let inspect = connection
        .inspect(&reader, inspect_request(&session.address))
        .await;
    let page = body_of(newest_page(&connection, &reader, &session, 5).await);
    let waits = connection
        .waiting_approvals(
            &reader,
            WaitingApprovalsRequest {
                side_lease_id: None,
                address: session.address.clone(),
                pin_id: page.pin_id.clone(),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    let search = connection
        .search(
            &reader,
            SearchRequest {
                side_lease_id: None,
                machine_id: rig.machine_id(),
                selector: SearchSelector::Words {
                    words: "kingfisher".parse().expect("words"),
                },
                limit: limit(10),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    let mut follow = connection
        .follow(
            &reader,
            FollowRequest {
                side_lease_id: None,
                address: session.address.clone(),
                start: FollowStart::AfterPage {
                    history_id: page.history_id.clone(),
                    as_of: page.as_of,
                },
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    rig.save(&session, finished("two", 2, "heron")).await;
    let first = follow.next_frame().await.expect("frame");

    assert!(matches!(inspect, SessionCallResponse::Ok { .. }));
    assert_eq!(page.items.len(), 1);
    assert!(matches!(waits, SessionCallResponse::Ok { .. }));
    assert!(matches!(search, SearchResponse::Ok { body } if body.hits.len() == 1));
    assert!(matches!(first, FollowFrame::Event { position, .. }
        if matches!(position, switchboard_session_calls::SessionPosition::SavedHistory { event, .. } if event.get() == 2)));
}

/// A follow attempt dropped before its end frame keeps only what the reader applied; a
/// superseded attempt's late reply is ignored.
#[tokio::test]
async fn a_dropped_attempt_resumes_from_what_was_applied_and_a_late_reply_is_ignored() {
    struct Scripted(std::collections::VecDeque<FollowFrame>);
    impl FollowFrames for Scripted {
        fn next_frame(&mut self) -> impl Future<Output = Option<FollowFrame>> + Send {
            std::future::ready(self.0.pop_front())
        }
    }
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session: TestSession = rig.add_session("attempts", Some(&a), true).await;
    for index in 1..=3 {
        rig.save(&session, finished(&format!("i{index}"), index, "text"))
            .await;
    }
    let connection = rig.connect();
    let mut live = connection
        .follow(
            &reader,
            FollowRequest {
                side_lease_id: None,
                address: session.address.clone(),
                start: FollowStart::AfterPage {
                    history_id: body_of(newest_page(&connection, &reader, &session, 1).await)
                        .history_id,
                    as_of: 0_u64.into(),
                },
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    let offered: Vec<FollowFrame> = vec![
        live.next_frame().await.expect("1"),
        live.next_frame().await.expect("2"),
        live.next_frame().await.expect("3"),
    ];
    // The link drops after three offered frames; the reader applied only the first two.
    let mut reader_state = FollowReader::default();
    let mut applied = 0;
    let outcome = reader_state
        .run(&mut Scripted(offered.into_iter().collect()), |_| {
            applied += 1;
            applied <= 2
        })
        .await;
    assert_eq!(outcome, FollowAttemptOutcome::Dropped);
    let FollowStart::AfterPosition { position } = reader_state.resume_start() else {
        panic!("resumes after a position");
    };
    let mut resumed = connection
        .follow(
            &reader,
            FollowRequest {
                side_lease_id: None,
                address: session.address.clone(),
                start: FollowStart::AfterPosition { position },
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    assert!(
        matches!(
            resumed.next_frame().await,
            Some(FollowFrame::Event { position: switchboard_session_calls::SessionPosition::SavedHistory { event, .. }, .. })
                if event.get() == 3
        ),
        "the event offered but not applied is sent again"
    );

    let mut attempts = ReadAttempts::default();
    let first = attempts.begin();
    let second = attempts.begin();
    assert_eq!(attempts.accept(first, "late reply"), None);
    assert_eq!(
        attempts.accept(second, "current reply"),
        Some("current reply")
    );
}
