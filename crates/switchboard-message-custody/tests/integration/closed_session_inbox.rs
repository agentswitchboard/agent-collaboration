use super::*;

#[tokio::test]
async fn close_drains_only_the_notice_and_preserves_the_accepted_body_across_restart() {
    use switchboard_machine_core_store::{DirectHandoff, HandoffReceiptState, NotSeenReason};
    use workspace_ids::AdmittedLocalSession;
    use workspace_model::central_mail::MessageBody;

    let (root, mut custody, lane, clock) = crate::batch_limits::limits_fixture().await;
    let path = root.path().join("machine_local.sqlite");
    let target = recipient_session();
    let connection = lane.admitted.borrow().clone().unwrap().connection;
    lane.push_event(LinkLaneEvent::Deliver {
        arrived_at: clock.utc_now(),
        connection,
        offer: direct_offer(FIRST_MESSAGE, "kept before close"),
        sender: ResolvedSender::Central {},
    });
    custody.observe_next_event().await.unwrap();
    let (observed, _events) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(ObserveTask(observed)));
    let caller = AdmittedLocalSession::admitted_by_local_session_directory(target.clone());
    let original = calls.waiting_for_session(target.clone()).await.unwrap();
    assert_eq!(original.len(), 1);
    assert_eq!(original[0].message_id.as_str(), FIRST_MESSAGE);
    assert!(
        matches!(&original[0].body, MessageBody::Direct { body, .. } if body.as_str() == "kept before close")
    );

    let mut observer = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    for read in 0..2 {
        calls
            .stop_waiting_notices_for_closed_session(target.clone())
            .await
            .unwrap();
        assert!(
            calls
                .waiting_for_session(target.clone())
                .await
                .unwrap()
                .is_empty()
        );
        if read == 0 {
            let retained = observer.scan_direct_handoffs().await.unwrap();
            assert_eq!(retained.healthy.len(), 1);
            assert_eq!(
                retained.healthy[0].handoff,
                DirectHandoff::NotSeen {
                    reason: Some(NotSeenReason::SessionClosed)
                }
            );
        }
        assert_eq!(
            calls
                .read_inbox(caller.clone(), 20)
                .await
                .unwrap()
                .messages(),
            original
        );
    }
    group.request_stop();
    group.join().await.unwrap();
    drop(calls);
    drop(observer);

    // A newly opened worker sees the same SQLite custody but updated session standing.
    let directory = Arc::new(ScriptedDirectory(Mutex::new(
        RecipientSessionAnswer::SessionClosed,
    )));
    let mut inbox = open_recipient(&path, directory.clone(), clock.clone()).await;
    assert_eq!(
        inbox
            .receive_offer(direct_offer(FIRST_MESSAGE, "duplicate"), clock.utc_now())
            .await
            .unwrap(),
        InboxOfferResult::AlreadyDecided {
            decision: InboxDecision::Accepted
        }
    );
    assert_eq!(
        inbox
            .receive_offer(
                direct_offer_for_generation(SECOND_MESSAGE, target.clone(), "after close", 3),
                clock.utc_now()
            )
            .await
            .unwrap(),
        InboxOfferResult::Recorded {
            decision: InboxDecision::Refused {
                reason: InboxRefusalReason::SessionClosed
            }
        }
    );
    let replacement = new_connection(clock.clone());
    let frame = inbox.prepare_receipts(&replacement).await.unwrap().unwrap();
    let (correlation, receipts) = decode_receipts(&frame);
    assert_eq!(
        receipts
            .iter()
            .filter(|receipt| {
                receipt.message_id.as_str() == FIRST_MESSAGE
                    && matches!(receipt.kind, ReceiptKind::Seen { .. })
            })
            .count(),
        1
    );
    let refused = receipts
        .iter()
        .find(|receipt| receipt.message_id.as_str() == SECOND_MESSAGE)
        .unwrap();
    assert_eq!(
        refused.kind,
        ReceiptKind::Refused {
            reason: MessageRefusal::SessionClosed
        }
    );
    assert_eq!(
        refused.target_generation.map(|generation| generation.get()),
        Some(3)
    );
    let results = vec![ReceiptResult::Recorded; receipts.len()];
    inbox
        .settle_receipts(
            frame,
            Some(&replacement),
            answer_receipts(&clock, correlation, results),
        )
        .await
        .unwrap();
    assert!(
        inbox
            .prepare_receipts(&replacement)
            .await
            .unwrap()
            .is_none()
    );
    drop(inbox);

    directory.set_answer(RecipientSessionAnswer::KnownOnce);
    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    assert_eq!(
        store
            .direct_inbox_messages(&target, 20)
            .await
            .unwrap()
            .healthy,
        original
    );
    assert!(
        store
            .message_for(&SECOND_MESSAGE.parse().unwrap())
            .await
            .unwrap()
            .healthy
            .is_none()
    );
    let retained = store.scan_direct_handoffs().await.unwrap();
    assert_eq!(retained.healthy.len(), 1);
    assert!(matches!(
        retained.healthy[0].handoff,
        DirectHandoff::Seen {
            receipt: HandoffReceiptState::Recorded,
            ..
        }
    ));
    assert!(
        store
            .scan_waiting_notice_handoffs()
            .await
            .unwrap()
            .healthy
            .is_empty()
    );
    drop(store);
    let mut reopened = open_recipient(&path, directory, clock.clone()).await;
    assert_eq!(
        reopened
            .receive_offer(direct_offer(THIRD_MESSAGE, "after reopen"), clock.utc_now())
            .await
            .unwrap(),
        InboxOfferResult::Recorded {
            decision: InboxDecision::Accepted
        }
    );
    let next = reopened.waiting_for_session(&target).await.unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].message_id.as_str(), THIRD_MESSAGE);
}
