use super::{HubEvent, SessionEvent, SessionEventHub, SessionState, TurnObservation, TurnOutcome};
use session_event_model::StopReason;
use std::sync::Arc;

fn ended() -> SessionEvent {
    SessionEvent::TurnEnded {
        turn_id: "wanted".into(),
        outcome: TurnOutcome::Ended {
            stop_reason: StopReason::EndTurn,
            local_cause: None,
        },
    }
}
fn state(state: SessionState) -> SessionEvent {
    SessionEvent::StateChanged { state }
}

#[tokio::test]
async fn lag_recovers_the_terminal_result_before_and_across_close() {
    for close in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let store = switchboard_session_store::ProviderOperationStore::open(
            &root.path().join("operations.sqlite"),
        )
        .await
        .unwrap();
        let (hub, joined) = collaboration_service::provider_hub_fixture(
            Arc::new(tokio::sync::Mutex::new(store)),
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            1,
        );
        let session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000001","endpointId":"claude-local"},
        "sessionId":"observation"
        }))
        .unwrap();
        hub.publish(session.clone(), state(SessionState::Idle))
            .await
            .unwrap();
        let attached = joined.attach(session.clone()).await.unwrap();
        let mut observation = TurnObservation::new(joined.as_ref(), session.clone(), attached);
        for _ in 0..64 {
            hub.publish(session.clone(), state(SessionState::Idle))
                .await
                .unwrap();
        }
        hub.publish(session.clone(), ended()).await.unwrap();
        if close {
            hub.publish(session, state(SessionState::Closed))
                .await
                .unwrap();
        }
        assert!(matches!(
            observation.ended("wanted").await,
            Some(TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                ..
            })
        ));
        assert_eq!(observation.reattaches_without_progress, 0);
    }
}
#[tokio::test]
async fn resync_and_disconnect_inspect_the_new_snapshot_or_stop_on_inactive_state() {
    for (resync, has_result, terminal) in [
        (true, true, SessionState::Closed),
        (false, true, SessionState::Closed),
        (true, false, SessionState::Closed),
        (true, false, SessionState::Unloaded),
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = switchboard_session_store::ProviderOperationStore::open(
            &root.path().join("operations.sqlite"),
        )
        .await
        .unwrap();
        let (hub, joined) = collaboration_service::provider_hub_fixture(
            Arc::new(tokio::sync::Mutex::new(store)),
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            1,
        );
        let session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000001","endpointId":"claude-local"},
        "sessionId":"observation"
        }))
        .unwrap();
        hub.publish(session.clone(), state(SessionState::Idle))
            .await
            .unwrap();
        let mut attached = joined.attach(session.clone()).await.unwrap();
        // Deliver just the control frame or EOF from the old subscription.
        let (sender, receiver) = tokio::sync::broadcast::channel(1);
        attached.receiver = receiver;
        if has_result {
            hub.publish(session.clone(), ended()).await.unwrap();
        }
        hub.publish(session.clone(), state(terminal)).await.unwrap();
        if resync {
            sender
                .send(HubEvent {
                    sequence: 2,
                    event: SessionEvent::ResyncRequired {
                        replay_epoch: attached.epoch + 1,
                    },
                })
                .unwrap();
        }
        drop(sender);
        let mut observation = TurnObservation::new(joined.as_ref(), session, attached);
        assert_eq!(observation.ended("wanted").await.is_some(), has_result);
    }
}

struct ChangingEpoch {
    next: std::sync::atomic::AtomicU64,
    progress: bool,
    same_epoch_lag: Option<bool>,
}

impl SessionEventHub for ChangingEpoch {
    fn attach(
        &self,
        _: message_board::SessionRef,
    ) -> collaboration_contracts::HubFuture<'_, collaboration_contracts::SessionEventAttachment>
    {
        let epoch = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert!(epoch < 14, "reattach did not stop");
        let (sender, receiver) = tokio::sync::broadcast::channel(1);
        if let Some(lag) = self.same_epoch_lag {
            // A closed channel can still contain stale data. Two writes also force Lagged.
            for _ in 0..=usize::from(lag) {
                sender
                    .send(HubEvent {
                        sequence: 0,
                        event: state(SessionState::Idle),
                    })
                    .unwrap();
            }
        } else {
            sender
                .send(HubEvent {
                    sequence: 2,
                    event: SessionEvent::ResyncRequired {
                        replay_epoch: epoch + 1,
                    },
                })
                .unwrap();
        }
        let snapshot = if self.progress {
            vec![HubEvent {
                sequence: 1,
                event: if epoch == 12 {
                    ended()
                } else {
                    state(SessionState::Idle)
                },
            }]
        } else {
            Vec::new()
        };
        Box::pin(std::future::ready(Ok(
            collaboration_contracts::SessionEventAttachment {
                snapshot,
                receiver,
                epoch: if self.same_epoch_lag.is_some() {
                    0
                } else {
                    epoch
                },
                latest_issued_sequence: 2,
            },
        )))
    }

    fn skill_view(
        &self,
        _: message_board::SessionRef,
        _: std::path::PathBuf,
    ) -> collaboration_contracts::HubFuture<'_, collaboration_contracts::SkillViewAttachment> {
        Box::pin(std::future::ready(Err(
            collaboration_contracts::SessionEventHubError::Unavailable,
        )))
    }
    fn sessions(
        &self,
        _: message_board::SessionEndpointRef,
    ) -> collaboration_contracts::HubFuture<'_, Vec<collaboration_contracts::HubSessionSummary>>
    {
        Box::pin(std::future::ready(Err(
            collaboration_contracts::SessionEventHubError::Unavailable,
        )))
    }
    fn state(
        &self,
        _: message_board::SessionRef,
    ) -> collaboration_contracts::HubFuture<'_, SessionState> {
        Box::pin(std::future::ready(Err(
            collaboration_contracts::SessionEventHubError::Unavailable,
        )))
    }
}

#[tokio::test]
async fn only_consecutive_resyncs_without_progress_stop_observation() {
    for (progress, same_epoch_lag) in [
        (false, None),
        (true, None),
        (false, Some(true)),
        (false, Some(false)),
    ] {
        let hub = ChangingEpoch {
            next: Default::default(),
            progress,
            same_epoch_lag,
        };
        let session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000001","endpointId":"claude-local"},
            "sessionId":"observation"
        })).unwrap();
        let attached = hub.attach(session.clone()).await.unwrap();
        let mut observation = TurnObservation::new(&hub, session, attached);
        assert_eq!(observation.ended("wanted").await.is_some(), progress);
        assert_eq!(
            hub.next.load(std::sync::atomic::Ordering::Relaxed),
            if progress { 13 } else { 9 }
        );
    }
}
