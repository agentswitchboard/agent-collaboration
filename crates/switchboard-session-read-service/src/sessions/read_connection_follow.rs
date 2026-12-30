//! Attach a live stream and hold its private lease through the last frame.
use super::{
    AdmittedAuthority, AdmittedFollow, AdmittedSession, Arc, AuthorizedEnd,
    AuthorizedSessionEnding, Ended, FollowFrom, FollowRelease, FollowRequest, FollowStart,
    HistoryId, ReadConnection, ReadFollow, SessionLogHistoryId, SessionLogKey, SessionPosition,
    StartAgainReason, StreamEnding, UnavailableReason, VerifiedReadPrincipal, unavailable_reason,
};
impl ReadConnection {
    pub(super) async fn follow_now(
        &self,
        principal: &VerifiedReadPrincipal,
        request: FollowRequest,
    ) -> ReadFollow {
        let address = request.address.clone();
        let admitted_under = AdmittedAuthority::new();
        let admitted = match self
            .core
            .admit(
                principal,
                &address,
                request.read_version,
                request.side_lease_id.as_ref(),
                &admitted_under,
            )
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => {
                let (ending, release) = self.stream_ending(ended);
                return ReadFollow::ended(address, ending, release);
            }
        };
        // Release every later ending under the authority that admitted this follow.
        let ended = |ending| {
            ReadFollow::ended(address.clone(), ending, Some(self.release_under(&admitted)))
        };
        let max_bytes = usize::try_from(request.max_bytes.get()).unwrap_or(usize::MAX);
        let receipt_detail = self.receipt_detail(principal, &admitted, request.read_version);
        let waiting_changes = self
            .core
            .waits
            .as_ref()
            .filter(|_| receipt_detail.shows_reasons())
            .map(|port| port.subscribe(&admitted.entry.log_key));
        let join = match crate::follow_stream::FollowJoin::capture(
            &self.core.writer,
            &admitted.entry.log_key,
            max_bytes,
            &self.core.gate,
        )
        .await
        {
            Ok(join) => join,
            Err(ending) => return ended(ending),
        };
        let cut = &join.cut;
        let Ok(wire_history) = cut.history_id.as_str().parse::<HistoryId>() else {
            return ended(StreamEnding::Unavailable(
                UnavailableReason::StoreUnavailable,
            ));
        };
        let from = match self
            .follow_from(
                &admitted.entry.log_key,
                &request.start,
                &wire_history,
                cut.durable_head,
            )
            .await
        {
            Ok(from) => from,
            Err(ending) => return ended(ending),
        };
        let Some((_, side_guard)) = self
            .core
            .directory
            .side_access(
                &admitted.entry,
                principal.person_id(),
                request.side_lease_id.as_ref(),
                self.core.clock.clone(),
                true,
            )
            .await
        else {
            return ended(StreamEnding::Refused);
        };
        ReadFollow::start(AdmittedFollow {
            side_guard,
            waiting_changes,
            receipt_detail,
            writer: Arc::clone(&self.core.writer),
            gate: Arc::clone(&self.core.gate),
            clock: Arc::clone(&self.core.clock),
            fence: admitted.fence,
            address,
            wire_history,
            join,
            from,
            max_bytes,
            limits: self.core.limits,
        })
    }

    fn release_under(&self, admitted: &AdmittedSession) -> FollowRelease {
        FollowRelease {
            gate: Arc::clone(&self.core.gate),
            fence: admitted.fence.clone(),
        }
    }

    /// A follow that ended at admission: an ending after authorization keeps its authority.
    fn stream_ending(&self, ended: Ended) -> (StreamEnding, Option<FollowRelease>) {
        match ended {
            Ended::Refused => (StreamEnding::Refused, None),
            Ended::BeforeLookup(reason) => (StreamEnding::Unavailable(reason), None),
            Ended::Authorized(end) => {
                let AuthorizedEnd { ending, fence } = *end;
                let ending = match ending {
                    AuthorizedSessionEnding::StartAgain { reason, .. } => {
                        StreamEnding::StartAgain(reason)
                    }
                    AuthorizedSessionEnding::Unavailable { reason, .. } => {
                        StreamEnding::Unavailable(reason)
                    }
                    AuthorizedSessionEnding::Success { .. }
                    | AuthorizedSessionEnding::CancelledOrTimedOut { .. } => {
                        StreamEnding::CancelledOrTimedOut
                    }
                };
                let release = FollowRelease {
                    gate: Arc::clone(&self.core.gate),
                    fence,
                };
                (ending, Some(release))
            }
        }
    }

    /// Where a follow of `session` starts, checked against the join's history and head.
    async fn follow_from(
        &self,
        session: &SessionLogKey,
        start: &FollowStart,
        current: &HistoryId,
        head: u64,
    ) -> Result<FollowFrom, StreamEnding> {
        let position_unknown = StreamEnding::StartAgain(StartAgainReason::PositionUnknown);
        match start {
            FollowStart::AfterPage { history_id, as_of }
            | FollowStart::AfterPosition {
                position:
                    SessionPosition::SavedHistory {
                        history_id,
                        event: as_of,
                    },
            } => {
                if history_id != current {
                    return Err(self.other_history(session, history_id).await);
                }
                if as_of.get() > head {
                    return Err(position_unknown);
                }
                Ok(FollowFrom::After(as_of.get()))
            }
            FollowStart::AfterPosition {
                position:
                    SessionPosition::InMemoryRun {
                        router_run_id,
                        event,
                    },
            } => {
                if *router_run_id != self.core.router_run_id {
                    return Err(StreamEnding::StartAgain(StartAgainReason::RunRestarted));
                }
                if event.get() > head {
                    return Err(position_unknown);
                }
                Ok(FollowFrom::After(event.get()))
            }
            FollowStart::BaselineAsOf { as_of } => match as_of {
                Some(as_of) if as_of.get() > head => Err(position_unknown),
                Some(as_of) => Ok(FollowFrom::Baseline(as_of.get())),
                None => Ok(FollowFrom::Baseline(head)),
            },
        }
    }

    /// A reader named a history other than the session's current one: one of this session's
    /// replaced histories, or unknown. Another session's history, replaced or not, reads as
    /// unknown, so a follow learns nothing about a session it does not follow.
    async fn other_history(&self, session: &SessionLogKey, named: &HistoryId) -> StreamEnding {
        let Some(named) = SessionLogHistoryId::from_wire(named.as_str()) else {
            return StreamEnding::StartAgain(StartAgainReason::PositionUnknown);
        };
        match self.core.writer.history_standing(session, &named).await {
            Ok(Some(standing)) if standing.replaced => {
                StreamEnding::StartAgain(StartAgainReason::HistoryReplaced)
            }
            Ok(_) => StreamEnding::StartAgain(StartAgainReason::PositionUnknown),
            Err(error) => StreamEnding::Unavailable(unavailable_reason(error)),
        }
    }
}
