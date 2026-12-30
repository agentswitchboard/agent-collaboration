//! Track dispatch eligibility and the disposition of the accepted mark.
use provider_session_machines::session_owner::RecordingWait;

use super::{
    CancellationToken, ClockInstant, EffectOutcome, LaneDispatchKind, OperationId, OwnerAddress,
    OwnerCompletionPort, OwnerEvent, OwnerInput, OwnerTaskError, SessionOwnerStorage,
    SessionSnapshot, SessionStoreLane, SessionStoreOfferError, SessionStoreResult,
    SessionStoreTicket, lock, operation_id, store_effect, watch,
};

/// After this time whoever waits for a prompt that waits for the session log is told so, with
/// the reason, and the Router's own log says it once. Nothing ends by it (D204). 60 s, because an
/// ordinary slow save is over long before: a save counts as slow after 250 ms, unsaved work after
/// 1 s, and a busy file is tried again every 50 ms. And because a caller that waits for a whole
/// turn should not have to guess for longer. An earlier or later notice loses nothing.
pub(crate) const RECORDING_WAIT_NOTICE: std::time::Duration = std::time::Duration::from_secs(60);

fn dispatch_wait_id(clock: &dyn router_clock::RuntimeClock) -> uuid::Uuid {
    let now = clock.utc_now();
    uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        u64::try_from(now.timestamp()).unwrap_or_default(),
        now.timestamp_subsec_nanos(),
    ))
}

impl SessionOwnerStorage {
    fn park(&self, input: &OwnerInput) -> CancellationToken {
        let cancelled = CancellationToken::new();
        if let Some(previous) =
            lock(&self.parked_dispatches).insert(input.operation, cancelled.clone())
        {
            previous.cancel();
        }
        cancelled
    }

    /// Keeps a queued prompt unmarked until `current` ends, then has the owner ask again. The
    /// wait has no limit; a cancel, a close or a stop ends it.
    pub(crate) fn park_for_recording(
        &self,
        address: OwnerAddress,
        input: OwnerInput,
        wait: RecordingWait,
        current: impl Future<Output = ()> + Send + 'static,
        completions: &OwnerCompletionPort,
    ) -> Result<OwnerEvent, OwnerTaskError> {
        let completion = completions.reserve(address)?;
        let clock = self.lane.dispatch_clock();
        let attempt = dispatch_wait_id(clock.as_ref());
        let cancelled = self.park(&input);
        let ready_input = input.clone();
        self.tasks.spawn(async move {
            let began = clock.monotonic_now();
            let mut told = false;
            tokio::pin!(current);
            let ended = loop {
                let notice = async {
                    if told {
                        std::future::pending::<()>().await;
                    } else if !wait.needs_a_person() {
                        clock.sleep_until(began.after(RECORDING_WAIT_NOTICE)).await;
                    }
                };
                tokio::select! {
                    biased;
                    () = cancelled.cancelled() => break "cancelled",
                    () = &mut current => break "saved again",
                    () = notice => {
                        told = true;
                        tracing::warn!(
                            target: "session_access",
                            operation = %ready_input.operation,
                            reason = wait.waiting_reason(),
                            "a queued prompt waits for the session log"
                        );
                    }
                }
            };
            if told {
                tracing::info!(
                    target: "session_access",
                    operation = %ready_input.operation,
                    ended,
                    waited_ms = clock
                        .monotonic_now()
                        .saturating_duration_since(began)
                        .as_millis(),
                    "a queued prompt no longer waits for the session log"
                );
            }
            if !cancelled.is_cancelled() {
                completion.send(OwnerEvent::Store(SessionStoreResult::QueuedDispatchReady {
                    input: ready_input,
                    attempt,
                }));
            }
        });
        Ok(OwnerEvent::Store(SessionStoreResult::QueuedDispatchBusy {
            input,
            attempt,
            recording: Some(wait),
        }))
    }

    pub(super) fn report_dispatch(
        &self,
        address: OwnerAddress,
        input: OwnerInput,
        kind: LaneDispatchKind,
        deadline: Option<ClockInstant>,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let completion = completions.reserve(address)?;
        let operation = operation_id(input.operation)?;
        let lane = self.lane.clone();
        let mut changes = lane.subscribe_dispatch_eligibility();
        let snapshots = self.snapshots.clone();
        let offer = offer_dispatch(
            &lane, &snapshots, address, &operation, &input, kind, deadline,
        );
        #[cfg(any(test, feature = "test-support"))]
        if kind == LaneDispatchKind::QueuedPrompt {
            lane.notice_fixture_wait(
                crate::binding_store_fixture::BindingFixtureWait::QueuedDispatchOffered(
                    operation.clone(),
                ),
            );
        }
        if kind == LaneDispatchKind::QueuedPrompt
            && matches!(offer, Err(SessionStoreOfferError::DispatchBusy { .. }))
            && let Some(mut changes) = changes.take()
        {
            let attempt = dispatch_wait_id(lane.dispatch_clock().as_ref());
            let cancelled = self.park(&input);
            #[cfg(any(test, feature = "test-support"))]
            {
                use crate::binding_store_fixture::BindingFixtureWait;
                lane.notice_fixture_wait(BindingFixtureWait::QueuedDispatchParked);
                lane.notice_fixture_wait(BindingFixtureWait::QueuedDispatchObserved(
                    operation.clone(),
                ));
            }
            let ready_input = input.clone();
            self.tasks.spawn(async move {
                let ready = async {
                    // Subscribe before the original decision. An intervening
                    // release is visible either here or through changed().
                    while lane.waits_for_live_dispatch_blocker(
                        &operation,
                        kind,
                        ended_turn_for_dispatch(&snapshots, address, &ready_input, kind),
                    ) {
                        if changes.changed().await.is_err() {
                            return false;
                        }
                    }
                    true
                };
                tokio::select! {
                    biased;
                    () = cancelled.cancelled() => {},
                    ready = ready => if ready {
                        completion.send(OwnerEvent::Store(
                            SessionStoreResult::QueuedDispatchReady { input: ready_input, attempt }
                        ));
                    },
                }
            });
            return Ok(Some(OwnerEvent::Store(
                SessionStoreResult::QueuedDispatchBusy {
                    input,
                    attempt,
                    recording: None,
                },
            )));
        }
        if let Err(SessionStoreOfferError::EarlierOutcomeUnknown { operation }) = offer {
            return Ok(Some(OwnerEvent::Store(
                SessionStoreResult::DispatchBlockedByUnknown { input, operation },
            )));
        }
        let clock = lane.dispatch_clock();
        let wait_until = deadline.unwrap_or_else(|| {
            clock
                .monotonic_now()
                .after(crate::session_store_lane::STORE_WAIT)
        });
        self.tasks.spawn(async move {
            let mut offer = offer;
            if matches!(
                offer,
                Err(SessionStoreOfferError::DispatchBusy {
                    wait_for_eligibility: true,
                    ..
                })
            ) && let Some(mut changes) = changes
            {
                let waiting = async {
                    loop {
                        changes
                            .changed()
                            .await
                            .map_err(|_| SessionStoreOfferError::Stopped)?;
                        if clock.monotonic_now() >= wait_until {
                            return Err(SessionStoreOfferError::Stopped);
                        }
                        let reply = offer_dispatch(
                            &lane, &snapshots, address, &operation, &input, kind, deadline,
                        );
                        if !matches!(
                            reply,
                            Err(SessionStoreOfferError::DispatchBusy {
                                wait_for_eligibility: true,
                                ..
                            })
                        ) {
                            return reply;
                        }
                    }
                };
                offer = router_clock::timeout_at(clock.as_ref(), wait_until, waiting)
                    .await
                    .unwrap_or(Err(SessionStoreOfferError::Stopped));
                #[cfg(any(test, feature = "test-support"))]
                if offer.is_err() && clock.monotonic_now() >= wait_until {
                    lane.notice_fixture_wait(
                        crate::binding_store_fixture::BindingFixtureWait::DispatchWaitExpired(
                            operation.clone(),
                        ),
                    );
                }
            }
            let outcome = match offer {
                Ok(ticket) => store_effect(ticket.settlement().await),
                Err(SessionStoreOfferError::EarlierOutcomeUnknown { operation }) => {
                    completion.send(OwnerEvent::Store(
                        SessionStoreResult::DispatchBlockedByUnknown { input, operation },
                    ));
                    return;
                }
                Err(SessionStoreOfferError::DispatchBusy {
                    holder,
                    wait_for_eligibility: false,
                }) if kind == LaneDispatchKind::Prompt => {
                    #[cfg(any(test, feature = "test-support"))]
                    lane.notice_fixture_wait(
                        crate::binding_store_fixture::BindingFixtureWait::DirectDispatchBlocked(
                            operation,
                        ),
                    );
                    completion.send(OwnerEvent::Store(
                        SessionStoreResult::DispatchBlockedByLive { input, holder },
                    ));
                    return;
                }
                Err(_) => EffectOutcome::Failed,
            };
            let result = if kind == LaneDispatchKind::Steer {
                #[cfg(any(test, feature = "test-support"))]
                if outcome == EffectOutcome::Applied {
                    lane.hold_steer_mark_receipt(&operation).await;
                }
                SessionStoreResult::SteerDispatch { input, outcome }
            } else {
                SessionStoreResult::Dispatch { input, outcome }
            };
            completion.send(OwnerEvent::Store(result));
        });
        Ok(None)
    }
}

/// Only an observed end on this owner and generation can identify the
/// writer still settling the preceding turn. Recheck after each wake.
fn ended_turn_for_dispatch(
    snapshots: &watch::Receiver<SessionSnapshot>,
    address: OwnerAddress,
    input: &OwnerInput,
    kind: LaneDispatchKind,
) -> Option<uuid::Uuid> {
    match kind {
        LaneDispatchKind::Prompt | LaneDispatchKind::QueuedPrompt => {
            let snapshot = snapshots.borrow();
            snapshot
                .live_idle_ended_turn()
                .filter(|ended| snapshot.owner == address && ended.generation == input.generation)
                .map(|ended| ended.operation)
        }
        LaneDispatchKind::Steer | LaneDispatchKind::Undo => None,
    }
}

fn offer_dispatch(
    lane: &SessionStoreLane,
    snapshots: &watch::Receiver<SessionSnapshot>,
    address: OwnerAddress,
    operation: &OperationId,
    input: &OwnerInput,
    kind: LaneDispatchKind,
    deadline: Option<ClockInstant>,
) -> Result<SessionStoreTicket, SessionStoreOfferError> {
    let ended_turn = ended_turn_for_dispatch(snapshots, address, input, kind);
    let attempted = lane.offer_dispatch(
        address.incarnation,
        operation.clone(),
        input.clone(),
        kind,
        ended_turn,
        deadline,
    );
    #[cfg(any(test, feature = "test-support"))]
    if kind == LaneDispatchKind::Prompt && attempted.is_ok() {
        lane.notice_fixture_wait(
            crate::binding_store_fixture::BindingFixtureWait::DirectDispatchAccepted(
                operation.clone(),
            ),
        );
    }
    #[cfg(any(test, feature = "test-support"))]
    if kind == LaneDispatchKind::Prompt
        && matches!(
            attempted,
            Err(SessionStoreOfferError::DispatchBusy {
                wait_for_eligibility: true,
                ..
            })
        )
    {
        lane.notice_fixture_wait(
            crate::binding_store_fixture::BindingFixtureWait::DirectDispatchWaiting(
                operation.clone(),
            ),
        );
    }
    attempted
}

#[cfg(test)]
#[path = "session_owner_dispatch_mark_test.rs"]
mod tests;
