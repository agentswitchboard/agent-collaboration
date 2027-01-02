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

struct AsyncYieldOnce<T> {
    yielded: bool,
    value: T,
}

impl<T: Copy + Unpin> Future for AsyncYieldOnce<T> {
    type Output = T;

    fn poll(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        if !self.yielded {
            self.yielded = true;
            cx.waker().wake_by_ref();
            return std::task::Poll::Pending;
        }
        std::task::Poll::Ready(self.value)
    }
}

struct AsyncSavedDeliverySource {
    source: switchboard_message_custody::recipient_sessions::SessionInventorySource,
    known_session: Option<SessionId>,
    hang_lookup: bool,
    saved_state: Arc<Mutex<switchboard_message_custody::recipient_sessions::SavedDelivery>>,
    lookup_started: Option<tokio::sync::watch::Sender<usize>>,
}

impl switchboard_message_custody::recipient_sessions::SessionInventory
    for AsyncSavedDeliverySource
{
    fn saved_delivery<'a>(
        &'a self,
        _id: &'a SessionId,
        _kind: switchboard_message_custody::recipient_sessions::DeliveryKind,
    ) -> switchboard_message_custody::recipient_sessions::SavedDeliveryRead<'a> {
        let value = *self.saved_state.lock().unwrap();
        Box::pin(AsyncYieldOnce {
            yielded: false,
            value,
        })
    }

    fn lookup_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> switchboard_message_custody::recipient_sessions::InventoryRead<'lookup> {
        use switchboard_message_custody::recipient_sessions::SessionInventoryAnswer;
        if self.hang_lookup {
            Box::pin(std::future::pending())
        } else {
            let matches = usize::from(self.known_session.as_ref() == Some(session_id));
            Box::pin(std::future::ready(SessionInventoryAnswer::Complete(
                matches,
            )))
        }
    }

    fn lookup_parts<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        _deadline: Option<ClockInstant>,
    ) -> Vec<switchboard_message_custody::recipient_sessions::SessionInventoryPart<'lookup>> {
        use switchboard_message_custody::recipient_sessions::{
            SessionInventoryAnswer, SessionInventoryPart,
        };
        if let Some(started) = &self.lookup_started {
            started.send_modify(|count| *count += 1);
        }
        vec![SessionInventoryPart {
            source: self.source,
            observed: SessionInventoryAnswer::AtLeast(0),
            read: self.lookup_session(session_id),
            on_timeout: None,
        }]
    }
}

async fn hung_codex_custody_fixture(
    saved_state: Arc<Mutex<switchboard_message_custody::recipient_sessions::SavedDelivery>>,
) -> (
    tempfile::TempDir,
    switchboard_message_custody::custody_link::CustodyLink,
    Arc<crate::batch_replay::ScriptedBatchLane>,
    Arc<ManualClock>,
    tokio::sync::watch::Receiver<usize>,
) {
    use switchboard_message_custody::{
        custody_link::CustodyLink,
        outbox_work::OutboxWork,
        recipient_sessions::{
            CombinedRecipientSessionDirectory, RecipientSessionSources, SavedDelivery,
            SessionInventorySource,
        },
    };

    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = crate::outbox_timing::manual_clock(START_MS);
    let target = recipient_session();
    let (codex_started_tx, codex_started_rx) = tokio::sync::watch::channel(0);
    let always_unrestricted = Arc::new(Mutex::new(SavedDelivery::Unrestricted));
    let directory = Arc::new(CombinedRecipientSessionDirectory::new(
        RecipientSessionSources {
            codex: Arc::new(AsyncSavedDeliverySource {
                source: SessionInventorySource::CodexCatalog,
                known_session: None,
                hang_lookup: true,
                saved_state: always_unrestricted.clone(),
                lookup_started: Some(codex_started_tx),
            }),
            managed_providers: Arc::new(AsyncSavedDeliverySource {
                source: SessionInventorySource::ManagedClaude,
                known_session: None,
                hang_lookup: false,
                saved_state,
                lookup_started: None,
            }),
            claude_terminal: Arc::new(AsyncSavedDeliverySource {
                source: SessionInventorySource::ClaudeTerminal,
                known_session: Some(target.session_id.clone()),
                hang_lookup: false,
                saved_state: always_unrestricted.clone(),
                lookup_started: None,
            }),
            antigravity_cli: Arc::new(AsyncSavedDeliverySource {
                source: SessionInventorySource::AntigravityCli,
                known_session: None,
                hang_lookup: false,
                saved_state: always_unrestricted,
                lookup_started: None,
            }),
        },
    ));
    let lane = Arc::new(crate::batch_replay::ScriptedBatchLane::new(
        crate::batch_replay::new_admission(target.machine_id.clone(), clock.clone()),
        clock.clone(),
        Default::default(),
    ));
    let outbox = OutboxWork::new(
        Box::new(crate::outbox_timing::open_outbox(&database).await),
        clock.clone(),
    )
    .with_session_proof(crate::fixture_session_proof::fixture_session_proof());
    let inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&database).await.unwrap()),
        target.machine_id,
        directory,
        clock.clone(),
    );
    let custody = CustodyLink::new(
        lane.clone(),
        clock.clone(),
        Arc::new(crate::batch_replay::NoFlushJitter),
        outbox,
        inbox,
    );
    (root, custody, lane, clock, codex_started_rx)
}

#[tokio::test]
async fn hung_codex_lookup_still_accepts_open_session_with_async_saved_delivery_through_custody_link()
 {
    use switchboard_message_custody::{
        custody_link::CustodyLinkObservation,
        recipient_sessions::{RECIPIENT_LOOKUP_BUDGET, SavedDelivery},
    };

    let saved_state = Arc::new(Mutex::new(SavedDelivery::Unrestricted));
    let (root, mut custody, lane, clock, mut codex_started) =
        hung_codex_custody_fixture(saved_state).await;
    let target = recipient_session();
    let connection = lane.admitted.borrow().clone().unwrap().connection;
    lane.push_event(LinkLaneEvent::Deliver {
        arrived_at: clock.utc_now(),
        connection: connection.clone(),
        offer: direct_offer(FIRST_MESSAGE, "hung codex open session"),
        sender: ResolvedSender::Central {},
    });

    let observe = tokio::spawn(async move {
        let observation = custody.observe_next_event().await.unwrap();
        (custody, observation)
    });

    codex_started.wait_for(|&c| c == 1).await.unwrap();
    clock
        .not_due_check_now(clock.monotonic_now().after(RECIPIENT_LOOKUP_BUDGET))
        .await;
    clock.advance(RECIPIENT_LOOKUP_BUDGET).unwrap();

    let (mut custody, observation) = observe.await.unwrap();
    assert_eq!(
        observation,
        CustodyLinkObservation::Delivery {
            connection,
            result: InboxOfferResult::Recorded {
                decision: InboxDecision::Accepted,
            },
        }
    );

    let waiting = custody.waiting_for_session(&target).await.unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].message_id.as_str(), FIRST_MESSAGE);
    let mut store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine_local.sqlite"))
            .await
            .unwrap(),
    );
    let receipts = store.pending_receipts().await.unwrap().healthy;
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].message_id.as_str(), FIRST_MESSAGE);
    assert_eq!(receipts[0].decision, InboxDecision::Accepted);
}

#[tokio::test]
async fn hung_codex_lookup_refuses_session_closed_during_lookup_with_async_saved_delivery_through_custody_link()
 {
    use switchboard_message_custody::{
        custody_link::CustodyLinkObservation,
        recipient_sessions::{RECIPIENT_LOOKUP_BUDGET, SavedDelivery},
    };

    let saved_state = Arc::new(Mutex::new(SavedDelivery::Unrestricted));
    let (root, mut custody, lane, clock, mut codex_started) =
        hung_codex_custody_fixture(saved_state.clone()).await;
    let target = recipient_session();
    let connection = lane.admitted.borrow().clone().unwrap().connection;
    lane.push_event(LinkLaneEvent::Deliver {
        arrived_at: clock.utc_now(),
        connection: connection.clone(),
        offer: direct_offer(SECOND_MESSAGE, "closed while codex hung"),
        sender: ResolvedSender::Central {},
    });

    let observe = tokio::spawn(async move {
        let observation = custody.observe_next_event().await.unwrap();
        (custody, observation)
    });

    // Wait until the initial lookup has polled saved_delivery (Unrestricted) and armed its
    // 10s deadline while Codex hangs, then close the session mid-lookup before the deadline fires.
    codex_started.wait_for(|&c| c == 1).await.unwrap();
    clock
        .not_due_check_now(clock.monotonic_now().after(RECIPIENT_LOOKUP_BUDGET))
        .await;
    *saved_state.lock().unwrap() = SavedDelivery::Closed;
    clock.advance(RECIPIENT_LOOKUP_BUDGET).unwrap();

    let (mut custody, observation) = observe.await.unwrap();
    assert_eq!(
        observation,
        CustodyLinkObservation::Delivery {
            connection,
            result: InboxOfferResult::Recorded {
                decision: InboxDecision::Refused {
                    reason: InboxRefusalReason::SessionClosed,
                },
            },
        }
    );

    assert!(
        custody
            .waiting_for_session(&target)
            .await
            .unwrap()
            .is_empty()
    );
    let mut store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine_local.sqlite"))
            .await
            .unwrap(),
    );
    let receipts = store.pending_receipts().await.unwrap().healthy;
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].message_id.as_str(), SECOND_MESSAGE);
    assert_eq!(
        receipts[0].decision,
        InboxDecision::Refused {
            reason: InboxRefusalReason::SessionClosed,
        }
    );
}
