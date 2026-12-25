//! The door's mark must cover a live edit even when it becomes the opening on replay.
use super::*;
use futures_util::FutureExt;
use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SourceItemKey, TypedItemFact,
};
use switchboard_session_events::{
    DurablePublicationOutcome, DurablePublisher, HeldSessionHistory,
    owner_inbox::{HubPublicationFact, HubPublicationStamp, InboxAppliedState},
};
use switchboard_session_payloads::{AssistantBody, BoundedText};

// The refusal is emitted synchronously after the individual rollback releases
// history and before the queue takes the next batch. Lock it in that gap.
struct HoldAfterRefusal {
    hub: Arc<ProviderSessionEventHub>,
    session: message_board::SessionRef,
    held: mpsc::UnboundedSender<HeldSessionHistory>,
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for HoldAfterRefusal {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() != "session_access" {
            return;
        }
        event.record(
            &mut |key: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                if key.name() == "reason" && format!("{value:?}") == "\"turnAlreadyStarted\"" {
                    let hold = self.hub.hold_history_for_test(self.session.clone());
                    let history = tokio::task::unconstrained(hold)
                        .now_or_never()
                        .expect("rollback released history");
                    assert!(self.held.send(history).is_ok());
                }
            },
        );
    }
}

fn draft(text: &str) -> HubPublicationFact {
    HubPublicationFact::Item(TypedItemFact::Drafted {
        correlation: ItemCorrelation {
            family: ItemFamily::AgentMessage,
            source_key: SourceItemKey::AgentNamed("reply".into()),
        },
        body: DraftItemBody::Assistant(AssistantBody::Message {
            text: BoundedText::whole(text),
        }),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    SecondStop,
    Resume,
    Gap,
    Age(u64),
    Success,
}

async fn exercise(scenario: Scenario) {
    let (setup, log, gate) = load_with_writer_gate(shared_controls()).await;
    let _reader = attach_after_load(&setup).await;
    let owner = setup.owner();
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let (inbox, worker) = setup.hub.owner_inbox(board.clone(), NonZeroUsize::MIN);
    assert!(worker.is_none());
    let incarnation = owner.snapshots().borrow().owner.incarnation.0;
    let InboxAppliedState::Live {
        last_applied_stamp: Some(last),
        ..
    } = inbox.applied_state(incarnation)
    else {
        panic!("loaded owner")
    };
    let publisher = DurablePublisher::for_hub_session(&setup.hub, &board, inbox);
    let stamp = |offset: u64| HubPublicationStamp {
        incarnation,
        sequence: last + offset,
    };
    let start = || {
        HubPublicationFact::Event(SessionEvent::TurnStarted {
            turn_id: "rollback".to_owned(),
            input_id: InputId::generate(),
        })
    };
    assert_eq!(
        publisher.publish_commit(stamp(1), vec![start()], 0).await,
        DurablePublicationOutcome::Shown
    );
    let (sender, mut lines) = mpsc::unbounded_channel();
    let (held, mut holds) = mpsc::unbounded_channel();
    let _subscriber = tracing::subscriber::set_default(
        tracing_subscriber::registry()
            .with(RecordEvents(sender))
            .with(HoldAfterRefusal {
                hub: setup.hub.clone(),
                session: board,
                held,
            }),
    );
    let clock = &setup.fixture.clock;
    let door = &setup.door;
    let paused = gate.hold();
    let (submitted, reached) = oneshot::channel();
    publisher.after_submit_for_test(move || submitted.send(()).unwrap());
    // No yield between commits. A duplicate start refuses the whole opening
    // batch without closing the item that the second batch updates.
    let mut opening = Vec::new();
    if scenario != Scenario::Success {
        opening.push(start());
    }
    opening.push(draft("one"));
    let first = publisher.publish_commit(stamp(2), opening, 0);
    let second = publisher.publish_commit(stamp(3), vec![draft("one two")], 0);
    let (finished, completion) = oneshot::channel();
    door.spawn_observer_for_test(async move {
        finished.send(second.await).unwrap();
    });
    reached.await.unwrap();
    assert_eq!(log.queued_requests_for_test(), 1);
    door.finish_agent_work().await;
    let stop_now = CancellationToken::new();
    let mut stop = Box::pin(door.finish_saves(&stop_now));
    assert!(futures_util::poll!(&mut stop).is_pending());
    let age = match scenario {
        Scenario::Age(seconds) => seconds,
        Scenario::Success => 10,
        _ => 0,
    };
    clock.advance(Duration::from_secs(age)).unwrap();
    if scenario == Scenario::Success {
        assert_eq!(publisher.saves().status().unsaved, 2);
    }
    drop(paused);
    assert_eq!(first.await, DurablePublicationOutcome::NotShown);
    let mut reports = Vec::new();
    if scenario != Scenario::Success {
        let history = held_by_test(holds.try_recv().expect("individual opening refused"));
        assert_eq!(publisher.saves().status().lost, 1);
        assert!(futures_util::poll!(&mut stop).is_pending());
        if scenario == Scenario::SecondStop {
            stop_now.cancel();
            within_steps(250_000, "second stop with replay still blocked", &mut stop).await;
        } else {
            if scenario == Scenario::Gap {
                assert!(
                    !door.shutdown_token_for_test().is_cancelled(),
                    "door left the record wait during rollback"
                );
            }
            if scenario == Scenario::Resume {
                clock.advance(Duration::from_secs(10)).unwrap();
                assert!(futures_util::poll!(&mut stop).is_pending());
            }
            if let Scenario::Age(seconds) = scenario {
                if seconds < 10 {
                    clock.advance(Duration::from_secs(10 - seconds)).unwrap();
                }
                within_steps(250_000, "age warning while replay is blocked", async {
                    loop {
                        let (_, line) = lines.recv().await.unwrap();
                        let late = line.contains("session record fell behind");
                        reports.push(line);
                        if late {
                            break;
                        }
                    }
                })
                .await;
            }
            drop(history);
            stop.await;
        }
    } else {
        stop.await;
    }
    assert_eq!(
        completion.await.unwrap(),
        DurablePublicationOutcome::NotShown
    );
    gate.finish().await;
    reports.extend(std::iter::from_fn(|| lines.try_recv().ok()).map(|(_, line)| line));
    let matching = |message: &str| {
        reports
            .iter()
            .filter(|line| line.contains(message))
            .collect::<Vec<_>>()
    };
    let status = publisher.saves().status();
    assert_eq!(status.unsaved, 0);
    publisher.saves().settled().await;
    let cut = log
        .durable_cut(publisher.session_key(), 0)
        .await
        .unwrap()
        .unwrap();
    let stopped = matching(LOST);
    if scenario == Scenario::SecondStop {
        assert_eq!(cut.events.len(), 1);
        assert_eq!(status.lost, 2);
        assert_eq!(stopped.len(), 1, "{reports:?}");
        assert!(
            stopped[0].contains(&format!("session_id={SCRIPTED_SESSION:?} "))
                && stopped[0].contains("waiting_publications=1 ")
                && stopped[0].contains("refused_publications=1 "),
            "{reports:?}"
        );
        return;
    }
    assert_eq!(cut.events.len(), 2);
    assert!(matches!(
        &cut.events[1].record.payload,
        SessionLogEventPayload::ItemOpened { .. }
    ));
    let live = log
        .capture_head_and_subscribe(publisher.session_key())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(live.open_parts.len(), 1);
    assert_eq!(live.open_parts[0].text, "one two");
    if scenario == Scenario::Success {
        assert_eq!(status, Default::default());
        assert!(stopped.is_empty());
        assert_eq!(matching("session record caught up").len(), 1, "{reports:?}");
    } else {
        assert_eq!(status.lost, 1);
        assert_eq!(stopped.len(), 1, "{reports:?}");
        assert!(
            stopped[0].contains("waiting_publications=0 ")
                && stopped[0].contains("refused_publications=1 ")
        );
    }
    if scenario == Scenario::Resume {
        let waiting = matching(WAITING);
        assert_eq!(waiting.len(), 1, "{reports:?}");
        assert!(waiting[0].contains("waiting_publications=1 "));
    }
    if let Scenario::Age(seconds) = scenario {
        let late = matching("session record fell behind");
        assert_eq!(late.len(), 1, "{reports:?}");
        assert!(
            late[0].contains(&format!("session_id={SCRIPTED_SESSION:?} "))
                && late[0].contains(&format!("oldest_unsaved_ms={} ", seconds.max(10) * 1000))
                && late[0].contains(if seconds < 10 {
                    "waiting_publications=1 "
                } else {
                    "waiting_publications=2 "
                }),
            "{reports:?}"
        );
    }
}

#[tokio::test]
async fn second_stop_counts_the_edit_and_ends_before_history_is_freed() {
    within_steps(2_000_000, "second stop", exercise(Scenario::SecondStop)).await;
}

#[tokio::test]
async fn ordinary_stop_waits_for_the_replayed_opening_and_text() {
    within_steps(2_000_000, "ordinary stop", exercise(Scenario::Resume)).await;
}

#[tokio::test]
async fn the_record_wait_stays_open_between_refusal_and_replay() {
    within_steps(2_000_000, "rollback gap", exercise(Scenario::Gap)).await;
}

#[tokio::test]
async fn rollback_save_reports_its_original_age_once_without_another_book_change() {
    for seconds in [3, 11] {
        within_steps(2_000_000, "original age", exercise(Scenario::Age(seconds))).await;
    }
}

#[tokio::test]
async fn ordinary_group_releases_the_live_edit_and_reports_caught_up_once() {
    within_steps(2_000_000, "live edit", exercise(Scenario::Success)).await;
}
