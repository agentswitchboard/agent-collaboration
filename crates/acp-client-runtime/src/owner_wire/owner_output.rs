//! Drain the ordered ACP writer and settle each original response.

#[cfg(feature = "test-observation")]
use super::FixtureDispatchPoint;
use super::concurrent_prompt_turns::{ConcurrentPromptTurns, ReleasedTerminal, SteerRpcEnd};
use super::prompt_terminal::PromptTerminal;
use super::writer_reply_signals::{WriterReplySignals, error_reply_lost};
use super::{AcpFrame, ResponseKind};
use crate::{acp_transport::OrderedOutput, owner_session_open::OwnerOpenConfiguration};
#[cfg(feature = "test-observation")]
use agent_client_protocol::UntypedMessage;
use agent_client_protocol::{Agent, ConnectionTo, Error, schema::v1::ErrorCode};
use provider_session_machines::{
    harness_lifecycle::CloseFact,
    session_owner::{DispatchAuthorization, DispatchResult, WireOutcome},
    session_turn_machine::TurnId,
};
use std::sync::Arc;
use switchboard_harness_contracts::{
    AuthorizationTarget, CloseUncertainty, SteerIdlePolicy, WorkReply,
};
use tokio::sync::mpsc;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

pub(crate) struct OwnerAcpOutput {
    pub(super) output: mpsc::Receiver<OrderedOutput<AcpFrame>>,
    pub(crate) settings: Arc<std::sync::Mutex<crate::provider_settings_ingress::SettingsIngress>>,
    pub(super) restore_updates: Arc<crate::owner_restore_updates::RestoreUpdates>,
    #[cfg(feature = "test-observation")]
    pub(super) drain_pause: Option<super::owner_opening_test_control::AsyncBarrier>,
}

impl OwnerAcpOutput {
    #[cfg(test)]
    pub(crate) fn buffer_next_close_reply_for_test(
        &mut self,
        behavior: &dyn crate::ProviderBehavior,
    ) {
        self.buffer_close_outcome_for_test(Ok(serde_json::json!({})), behavior);
    }

    #[cfg(test)]
    pub(crate) fn buffer_close_outcome_for_test(
        &mut self,
        reply: Result<serde_json::Value, Error>,
        behavior: &dyn crate::ProviderBehavior,
    ) {
        let next = self
            .output
            .try_recv()
            .expect("the real writer accepted a close frame");
        let AcpFrame::Request {
            correlation: correlation @ ResponseKind::Close { .. },
            ..
        } = next.frame
        else {
            panic!("expected an exact close request");
        };
        correlation.complete(
            Some(reply),
            false,
            behavior,
            &ConcurrentPromptTurns::default(),
        );
    }

    #[cfg(test)]
    pub(crate) fn hold_next_frame_for_test(&mut self) -> impl Send + use<> {
        self.output
            .try_recv()
            .expect("the exact offered frame remains in custody")
    }

    pub(crate) async fn run(
        mut self,
        connection: ConnectionTo<Agent>,
        configuration: OwnerOpenConfiguration,
        shutdown: CancellationToken,
        transport_ending: CancellationToken,
    ) {
        let signals = WriterReplySignals::new(shutdown.child_token(), transport_ending);
        let replies = TaskTracker::new();
        let turns = Arc::new(ConcurrentPromptTurns::default());
        loop {
            let next = tokio::select! {
                biased;
                () = signals.shutdown.cancelled() => break,
                next = self.output.recv() => next,
            };
            let Some(OrderedOutput { frame, run }) = next else {
                break;
            };
            match frame {
                AcpFrame::Open(open) => open.start(
                    run,
                    &connection,
                    &configuration,
                    &replies,
                    signals.clone(),
                    self.restore_updates.clone(),
                ),
                AcpFrame::Cancel(notification) => {
                    if connection.send_notification(notification).is_err() {
                        tracing::debug!("ACP cancel could not leave the ordered writer");
                    }
                }
                #[cfg(feature = "test-observation")]
                AcpFrame::FixtureStopWriter => {
                    self.output.close();
                    break;
                }
                #[cfg(feature = "test-observation")]
                AcpFrame::FixturePauseWriter {
                    before_dequeue,
                    during_drain,
                } => {
                    self.drain_pause = Some(during_drain);
                    before_dequeue.pause().await;
                }
                #[cfg(feature = "test-observation")]
                AcpFrame::FixtureDispatchFence(point, complete) => {
                    let after = match point {
                        FixtureDispatchPoint::Cancel => "session/cancel",
                        FixtureDispatchPoint::Restore => "session/load",
                    };
                    let result = UntypedMessage::new(
                        "fixture/orderedDispatchFence",
                        serde_json::json!({"after":after}),
                    )
                    .and_then(|fence| connection.send_notification(fence));
                    let _fixture_gone = complete.send(result);
                }
                AcpFrame::Request {
                    message,
                    correlation,
                } => {
                    let behavior = configuration.behavior.clone();
                    #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
                    let witness = match &correlation {
                        ResponseKind::Prompt { authorization, .. }
                        | ResponseKind::Steer { authorization, .. } => {
                            Some((authorization.clone(), message.method.clone()))
                        }
                        ResponseKind::ConcurrentSteer { .. }
                        | ResponseKind::Close { .. }
                        | ResponseKind::Setting(_) => None,
                    };
                    // A steer by concurrent prompt goes out only while its
                    // turn is still running on the wire.
                    let Some(mut correlation) = correlation.enter_turn(&turns) else {
                        continue;
                    };
                    if let ResponseKind::Prompt {
                        quota: Some(turn), ..
                    } = &mut correlation
                    {
                        turn.capture(&replies).await;
                    }
                    let (request, tracked) = if let ResponseKind::Setting(setting) = &correlation
                        && let Some(session) = message
                            .params()
                            .get("sessionId")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    {
                        // Hold only across synchronous enqueue and id registration.
                        let mut ledger = self
                            .settings
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let request = connection.send_request(message);
                        let id = request.id().clone();
                        ledger.register(id.clone(), session);
                        drop(ledger);
                        let guard = crate::provider_settings_ingress::PendingSetting::new(
                            &self.settings,
                            id,
                        );
                        setting.guard_wait(guard.clone());
                        (request, Some(guard))
                    } else {
                        (connection.send_request(message), None)
                    };
                    #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
                    if let Some((authorization, method)) = witness {
                        crate::work_call_observation::record_frame_id(
                            &authorization,
                            &method,
                            request.id(),
                        );
                    }
                    let request = request.block_task();
                    let signals = signals.clone();
                    let connection = connection.clone();
                    let turns = Arc::clone(&turns);
                    #[cfg(feature = "test-observation")]
                    let reply_test_wire = configuration.reply_test_wire.clone();
                    replies.spawn(async move {
                        #[cfg(feature = "test-observation")]
                        if let Some(wire) = reply_test_wire {
                            wire.before_taken_reply_for_test().await;
                        }
                        let (response, connection_lost) =
                            ResponseKind::read_reply(request, &signals.shutdown, |error| {
                                signals.transport_ended(connection.is_incoming_closed(), error)
                            })
                            .await;
                        if let (Some(guard), ResponseKind::Setting(setting)) =
                            (tracked, &mut correlation)
                        {
                            setting.reports = guard.take();
                        }
                        correlation.complete(response, connection_lost, behavior.as_ref(), &turns);
                    });
                }
            }
        }
        self.drain_unsent(&signals.shutdown).await;
        replies.close();
        replies.wait().await;
    }

    pub(crate) async fn drain_unsent(&mut self, shutdown: &CancellationToken) {
        self.output.close();
        shutdown.cancel();
        #[cfg(feature = "test-observation")]
        if let Some(pause) = self.drain_pause.take() {
            pause.pause().await;
        }
        while let Some(OrderedOutput { run, frame }) = self.output.recv().await {
            match frame {
                AcpFrame::Open(open) => {
                    if let super::OpenRequest::Restore { tap, .. } = &open.request {
                        self.restore_updates.reply_settled(run, tap);
                    }
                    open.respond.unsent();
                }
                AcpFrame::Request { correlation, .. } => correlation.complete_unsent(),
                AcpFrame::Cancel(_) => {}
                #[cfg(feature = "test-observation")]
                AcpFrame::FixtureDispatchFence(_, receipt) => {
                    let _fixture_gone = receipt.send(Err(Error::internal_error()));
                }
                #[cfg(feature = "test-observation")]
                AcpFrame::FixtureStopWriter | AcpFrame::FixturePauseWriter { .. } => {}
            }
        }
    }
}

impl ResponseKind {
    fn complete_unsent(self) {
        match self {
            Self::Prompt {
                authorization,
                completion,
                ..
            }
            | Self::Steer {
                authorization,
                completion,
                ..
            } => {
                completion.send(WorkReply::Dispatch(DispatchResult::DefinitelyUnsent(
                    authorization,
                )));
            }
            Self::Close { run, completion } => completion.send(CloseFact::NotOffered { run }),
            Self::Setting(setting) => setting.settle_unsent(),
            // Admitted only as its frame is sent, so it is never unsent.
            Self::ConcurrentSteer { .. } => {}
        }
    }

    /// Records the turn's prompt RPCs as the writer sends them. A steer by
    /// concurrent prompt is admitted only while an RPC of its turn is still
    /// outstanding; otherwise its turn has ended and it is answered here,
    /// unsent, and `None` is returned.
    fn enter_turn(self, turns: &ConcurrentPromptTurns) -> Option<Self> {
        match self {
            Self::Prompt {
                ref authorization,
                turn,
                ..
            } => {
                turns.primary_sent((transport_run(authorization), turn));
                Some(self)
            }
            Self::Steer {
                authorization,
                idle,
                completion,
                wire: crate::SteerWire::ConcurrentPrompt,
                ..
            } => {
                let AuthorizationTarget::ExistingTurn { turn } = authorization.target else {
                    completion.send(WorkReply::Dispatch(steer_prompt_required(
                        authorization,
                        idle,
                    )));
                    return None;
                };
                let key = (transport_run(&authorization), turn);
                match turns.admit_steer(key, authorization, completion) {
                    Ok(ticket) => Some(Self::ConcurrentSteer { ticket }),
                    Err((authorization, completion)) => {
                        completion.send(WorkReply::Dispatch(steer_prompt_required(
                            authorization,
                            idle,
                        )));
                        None
                    }
                }
            }
            Self::Steer {
                pickup: Some(ref pickup),
                ..
            } => {
                pickup.sent();
                Some(self)
            }
            other => Some(other),
        }
    }

    pub(super) async fn read_reply(
        request: impl std::future::Future<Output = Result<serde_json::Value, Error>>,
        shutdown: &CancellationToken,
        incoming_lost: impl FnOnce(&Error) -> bool,
    ) -> (Option<Result<serde_json::Value, Error>>, bool) {
        let response = tokio::select! {
            biased;
            reply = request => Some(reply),
            () = shutdown.cancelled() => None,
        };
        let connection_lost = response.as_ref().is_none_or(|reply| {
            reply
                .as_ref()
                .is_err_and(|error| error_reply_lost(shutdown, error, incoming_lost))
        });
        (response, connection_lost)
    }

    pub(super) fn complete(
        self,
        reply: Option<Result<serde_json::Value, Error>>,
        connection_lost: bool,
        behavior: &dyn crate::ProviderBehavior,
        turns: &ConcurrentPromptTurns,
    ) {
        // An error from a connection already known to be ending is
        // missing peer evidence. Completed results stay intact.
        let reply = if connection_lost { None } else { reply };
        match self {
            Self::Prompt {
                authorization,
                turn,
                compact,
                quota,
                reader,
                completion,
            } => {
                let key = (transport_run(&authorization), turn);
                if connection_lost {
                    turns.primary_lost(key);
                    completion.send(WorkReply::ConnectionLost);
                } else {
                    let lost_session = match &reply {
                        Some(Err(error)) => behavior
                            .prompt_error_means_session_lost(error.code.into(), &error.message),
                        _ => None,
                    };
                    if let Some((terminal, reader)) = turns.primary_settled(
                        key,
                        PromptTerminal::new(turn, compact, authorization, reply, completion)
                            .with_quota(quota)
                            .with_lost_session(lost_session),
                        reader,
                    ) {
                        terminal.route(reader);
                    }
                }
            }
            Self::ConcurrentSteer { ticket } => {
                let end = match reply {
                    Some(Err(error))
                        if behavior.steer_error_means_waiting_for_answer(
                            error.code.into(),
                            &error.message,
                        ) =>
                    {
                        SteerRpcEnd::WaitsForAnswer
                    }
                    Some(reply) => SteerRpcEnd::Replied(reply),
                    None => SteerRpcEnd::ConnectionLost,
                };
                match turns.steer_ended(ticket, end) {
                    Some(ReleasedTerminal::Route { terminal, reader }) => terminal.route(reader),
                    Some(ReleasedTerminal::ConnectionLost(terminal)) => terminal.connection_lost(),
                    None => {}
                }
            }
            Self::Setting(setting) => {
                setting.settle(reply, connection_lost, behavior);
            }
            Self::Steer {
                authorization,
                idle,
                completion,
                pickup,
                ..
            } => {
                if let Some(Ok(body)) = &reply
                    && super::steer_pickup::pending_reply(body)
                {
                    if let Some(pickup) = pickup {
                        pickup.queued(authorization, completion);
                    } else {
                        completion.send(WorkReply::Dispatch(DispatchResult::SteerFinished {
                            authorization,
                            outcome: WireOutcome::Unknown,
                        }));
                    }
                    return;
                }
                completion.send(WorkReply::Dispatch(settle_steer_reply(
                    authorization,
                    idle,
                    reply,
                )));
            }
            Self::Close { run, completion } => {
                let fact = match reply {
                    Some(Ok(_)) => CloseFact::Closed { run },
                    Some(Err(error)) if definite_refusal(&error) => {
                        CloseFact::RefusedStillLive { run }
                    }
                    Some(Err(_)) => CloseFact::Unknown {
                        run,
                        cause: CloseUncertainty::EffectUnconfirmed,
                    },
                    None => CloseFact::Unknown {
                        run,
                        cause: CloseUncertainty::ReplyLost,
                    },
                };
                completion.send(fact);
            }
        }
    }
}

fn settle_steer_reply(
    authorization: DispatchAuthorization,
    idle: SteerIdlePolicy,
    reply: Option<Result<serde_json::Value, Error>>,
) -> DispatchResult {
    match reply {
        Some(Ok(reply)) => match reply.get("outcome").and_then(serde_json::Value::as_str) {
            Some("startedNewTurn") => DispatchResult::SteerStartedNewTurn {
                authorization,
                turn: TurnId(Uuid::now_v7()),
            },
            Some("promptRequired") => steer_prompt_required(authorization, idle),
            Some("injected") => DispatchResult::SteerFinished {
                authorization,
                outcome: WireOutcome::Confirmed(()),
            },
            Some("failed") => DispatchResult::SteerFinished {
                authorization,
                outcome: WireOutcome::Refused,
            },
            _ => DispatchResult::SteerInvalidReply(authorization),
        },
        Some(Err(error)) if definite_refusal(&error) => DispatchResult::SteerFinished {
            authorization,
            outcome: WireOutcome::Refused,
        },
        _ => DispatchResult::SteerFinished {
            authorization,
            outcome: WireOutcome::Unknown,
        },
    }
}

/// A steer that found no running turn: the caller's idle policy says whether
/// the owner may prompt in its place, or the steer is refused.
fn steer_prompt_required(
    authorization: DispatchAuthorization,
    idle: SteerIdlePolicy,
) -> DispatchResult {
    match idle {
        SteerIdlePolicy::AllowOwnerPrompt => DispatchResult::PromptRequired {
            authorization,
            replacement_turn: TurnId(Uuid::now_v7()),
        },
        SteerIdlePolicy::Refuse => DispatchResult::SteerNeedsPrompt(authorization),
    }
}

/// The ordered transport route an authorization was issued for.
fn transport_run(authorization: &DispatchAuthorization) -> crate::acp_transport::TransportRun {
    crate::acp_transport::TransportRun {
        incarnation: authorization.incarnation,
        generation: authorization.run,
    }
}

pub(super) fn definite_refusal(error: &Error) -> bool {
    !agent_client_protocol::is_incoming_transport_closed(error)
        && matches!(
            error.code,
            ErrorCode::MethodNotFound
                | ErrorCode::InvalidParams
                | ErrorCode::AuthRequired
                | ErrorCode::ResourceNotFound
        )
}
