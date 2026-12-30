use super::{
    BridgeError, CancelDrainStart, CancelDrainWait, CancelReservationRefusal, CancelWaitBegin,
    ClaudeSdkOwnerBinding, DispatchAuthorization, DispatchResult, Drain, HandOverCheck,
    HandOverCommit, HandOverRefusal, HarnessBinding, HarnessContent, MacWaitCause, Method,
    OfferRefusal, Owner, PromptContent, ProviderSettingKind, ProviderWireFailureKind,
    ReplyAdmission, ReservedWorkReply, Route, RunRetirement, SettingObservation, SettingOffer,
    SettingValueId, State, SteerIdlePolicy, TakeBackRefusal, TurnId, Uuid, Value, WireOutcome,
    Work, WorkOfferRefusal, WorkReply, json, locked,
};
use crate::protocol::{Reply, wire_failure};
use crate::session_controls::validate_media;
use session_event_model::PromptEmbeddedSource;
use switchboard_harness_contracts::WriterState;
fn block(b: &PromptContent) -> Result<Value, WorkOfferRefusal> {
    validate_media(b).map_err(|_| WorkOfferRefusal::PreparationFailed)?;
    match b {
        PromptContent::Text { text } => Ok(json!({"type":"text","text":text.as_str()})),
        PromptContent::ResourceLink { uri, name, .. } => {
            Ok(json!({"type":"text","text":format!("{} ({})",name.as_str(),uri.as_str())}))
        }
        PromptContent::Image {
            mime_type, data, ..
        } => Ok(
            json!({"type":"image","source":{"type":"base64","media_type":mime_type.as_str(),"data":data.as_str()}}),
        ),
        PromptContent::EmbeddedResource {
            uri,
            source: PromptEmbeddedSource::Text(text),
            ..
        } => Ok(json!({
            "type":"text", "text":format!("Attached file ({}):\n{}", uri.as_str(),text.as_str())
        })),
        PromptContent::EmbeddedResource {
            source: PromptEmbeddedSource::Blob(data),
            ..
        } => Ok(json!({
            "type":"document", "source":{"type":"base64","media_type":"application/pdf","data":data.as_str()}
        })),
        PromptContent::Audio { .. } => Err(WorkOfferRefusal::PreparationFailed),
    }
}
fn offer_error(refusal: OfferRefusal) -> WorkOfferRefusal {
    match refusal {
        OfferRefusal::RouteUnavailable => WorkOfferRefusal::RouteUnavailable,
        OfferRefusal::Closing => WorkOfferRefusal::RouteClosing,
        OfferRefusal::OtherAuthorizationOffered => WorkOfferRefusal::OtherAuthorizationOffered,
        OfferRefusal::WorkDoesNotFitAuthorization => WorkOfferRefusal::WorkDoesNotFitAuthorization,
        OfferRefusal::AuthorizationSequenceOnRecord => {
            WorkOfferRefusal::AuthorizationSequenceOnRecord
        }
    }
}
impl Owner {
    fn offer(
        &self,
        key: DispatchAuthorization,
        turn: Option<TurnId>,
        mut work: Work,
    ) -> Result<(), WorkOfferRefusal> {
        if key.incarnation != self.address.incarnation {
            return Err(WorkOfferRefusal::RouteUnavailable);
        }
        let mut state = locked(&self.state);
        let route = state
            .routes
            .get(&self.run(key.run))
            .ok_or(WorkOfferRefusal::RouteUnavailable)?;
        work.params
            .as_object_mut()
            .ok_or(WorkOfferRefusal::PreparationFailed)?
            .insert("sessionId".into(), json!(route.settings.session_id));
        state
            .ledger
            .offer(key, turn, work)
            .map_err(|e| offer_error(e.refusal))
    }
    fn input(
        &self,
        key: DispatchAuthorization,
        turn: Option<TurnId>,
        content: HarnessContent<'_>,
        idle: bool,
        reply: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        let blocks = content
            .blocks()
            .iter()
            .map(block)
            .collect::<Result<Vec<_>, _>>()?;
        let slash_command = matches!(content.blocks().last(), Some(PromptContent::Text { text }) if text.as_str().starts_with('/'));
        let params = json!({
            "messageUuid": Uuid::now_v7(),
            "contentBlocks": blocks,
            "clientComposed": !slash_command && !matches!(content,HarnessContent::Compaction(_)),
            "isCompaction": matches!(content,HarnessContent::Compaction(_)),
            "allowStartWhenIdle": idle
        });
        self.offer(
            key,
            turn,
            Work {
                observed_work: false,
                reply,
                method: if turn.is_some() {
                    Method::Prompt
                } else {
                    Method::Steer
                },
                params,
                kind: None,
            },
        )
    }
}
pub(super) fn settle(route: &mut Route, key: DispatchAuthorization, result: Reply) {
    let Some(work) = route.pending.get(&key) else {
        return;
    };
    if matches!(work.method, Method::Prompt) && matches!(&result,Ok(v) if v["accepted"]==true) {
        return;
    }
    let Some(work) = route.pending.remove(&key) else {
        return;
    };
    let outcome = if let Some(kind) = work.kind {
        let observation = match result {
            Ok(value) => route.settings.confirm(kind, &value),
            Err(
                BridgeError::Unauthorized(_)
                | BridgeError::Refused(_)
                | BridgeError::NotRestored(_)
                | BridgeError::SessionNotFound(_)
                | BridgeError::AuthenticationRequired(_)
                | BridgeError::SettingsUnavailable(_),
            ) => SettingObservation::Refused {
                current: None,
                catalogue: None,
            },
            Err(
                BridgeError::InvalidFrame
                | BridgeError::Installation
                | BridgeError::NodeUnavailable
                | BridgeError::Unavailable
                | BridgeError::OutcomeUnknown(_),
            ) => SettingObservation::Unknown,
        };
        DispatchResult::SettingFinished {
            authorization: key,
            observation,
        }
    } else if matches!(work.method, Method::Steer) {
        match result.as_ref().ok().and_then(|v| v["outcome"].as_str()) {
            Some("needsPrompt") => DispatchResult::SteerNeedsPrompt(key),
            Some("waitsForAnswer") => DispatchResult::SteerWaitsForAnswer(key),
            Some("startedNewTurn") => DispatchResult::SteerStartedNewTurn {
                authorization: key,
                turn: TurnId(Uuid::now_v7()),
            },
            Some("enqueued") => DispatchResult::SteerFinished {
                authorization: key,
                outcome: WireOutcome::Confirmed(()),
            },
            _ => DispatchResult::SteerFinished {
                authorization: key,
                outcome: WireOutcome::Unknown,
            },
        }
    } else {
        let (kind, code) = match &result {
            Err(BridgeError::AuthenticationRequired(_)) => {
                (ProviderWireFailureKind::AuthenticationRequired, -32001)
            }
            Err(BridgeError::SessionNotFound(_)) => {
                (ProviderWireFailureKind::SessionNotFound, -32004)
            }
            // An active query may already have had an effect before it drifted.
            Err(BridgeError::Unauthorized(_)) => (ProviderWireFailureKind::Rejected, -32001),
            _ => (ProviderWireFailureKind::Rejected, -32000),
        };
        let detail = result
            .err()
            .map_or_else(|| "prompt not accepted".to_owned(), |e| e.to_string());
        DispatchResult::PromptFailed {
            authorization: key,
            failure: wire_failure(kind, code, &detail),
        }
    };
    work.reply.send(WorkReply::Dispatch(outcome));
}
impl<C> HarnessBinding for ClaudeSdkOwnerBinding<C> {
    fn offer_prompt(
        &self,
        a: DispatchAuthorization,
        t: TurnId,
        c: HarnessContent<'_>,
        r: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        self.owner.input(a, Some(t), c, false, r)
    }
    fn offer_steer(
        &self,
        a: DispatchAuthorization,
        c: HarnessContent<'_>,
        idle: SteerIdlePolicy,
        r: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        self.owner
            .input(a, None, c, idle == SteerIdlePolicy::AllowOwnerPrompt, r)
    }
    fn offer_setting(
        &self,
        a: DispatchAuthorization,
        kind: ProviderSettingKind,
        wanted: SettingValueId,
        reply: ReservedWorkReply,
    ) -> Result<SettingOffer, WorkOfferRefusal> {
        let full = kind == ProviderSettingKind::Mode && wanted.0 == "bypassPermissions";
        if full && !(self.owner.config.authorize_elevation)(&a) {
            return Err(WorkOfferRefusal::SettingValueNotOffered);
        }
        let params =
            json!({"kind":kind.as_str(),"value":wanted.0,"allowDangerouslySkipPermissions":full});
        self.owner.offer(
            a,
            None,
            Work {
                observed_work: false,
                reply,
                params,
                method: Method::SetSetting,
                kind: Some(kind),
            },
        )?;
        Ok(SettingOffer::Offered)
    }
    fn hand_over(
        &self,
        key: &DispatchAuthorization,
        still: &mut dyn FnMut() -> bool,
    ) -> Result<DispatchResult, HandOverRefusal> {
        let owner = &self.owner;
        if key.incarnation != owner.address.incarnation {
            return Err(HandOverRefusal::NoSuchOffer);
        }
        let mut state = locked(&owner.state);
        let State { ledger, routes, .. } = &mut *state;
        let checked = ledger
            .check_hand_over(key)
            .map_err(|_| HandOverRefusal::NoSuchOffer)?;
        let ready = match checked {
            HandOverCheck::Settled(result) => return Ok(result),
            HandOverCheck::Ready(ready) => ready,
        };
        let route = routes
            .get_mut(&owner.run(key.run))
            .ok_or(HandOverRefusal::WriterStopped)?;
        let permit = route.writer.reserve().map_err(|reason| match reason {
            WriterState::Full => HandOverRefusal::WriterFull,
            WriterState::Stopped => HandOverRefusal::WriterStopped,
        })?;
        let completion = route
            .completions
            .reserve_inline(key.clone())
            .ok_or(HandOverRefusal::WriterStopped)?;
        let mut frame = match ready.commit(still()) {
            HandOverCommit::Unsent(result) => return Ok(result),
            HandOverCommit::Send { frame, .. } => frame,
        };
        let params = frame.params.take();
        frame.params = json!({"messageUuid":params.get("messageUuid")});
        let response = permit.send(frame.method, params);
        route.pending.insert(key.clone(), frame);
        owner.config.tasks.spawn(async move {
            completion.send(response.await.unwrap_or_else(|_| {
                crate::protocol::warn_bridge("reply_lost", "bridge dropped its dispatch reply");
                Err(BridgeError::OutcomeUnknown(
                    "bridge dropped its reply".into(),
                ))
            }))
        });
        Ok(DispatchResult::Taken(key.clone()))
    }
    fn take_back(
        &mut self,
        key: &DispatchAuthorization,
    ) -> Result<DispatchResult, TakeBackRefusal> {
        if key.incarnation != self.owner.address.incarnation {
            return Err(TakeBackRefusal::NoRecord);
        }
        locked(&self.owner.state)
            .ledger
            .revoke(key)
            .ok_or(TakeBackRefusal::NoRecord)
    }
    fn begin_cancel(
        &mut self,
        a: DispatchAuthorization,
        reserve: &mut dyn FnMut() -> ReplyAdmission<WorkReply>,
        retired: RunRetirement,
    ) -> CancelDrainStart {
        if a.incarnation != self.owner.address.incarnation {
            return CancelDrainStart::Refused(CancelReservationRefusal::Stopped);
        }
        let Some(attachment) = (self.owner.config.approvals)() else {
            return CancelDrainStart::AlreadyDrained;
        };
        let drain = attachment.end(self.owner.run(a.run), None, MacWaitCause::TurnStopRequested);
        if drain.pending().is_empty() {
            return CancelDrainStart::AlreadyDrained;
        }
        let begun = locked(&self.owner.state)
            .cancel
            .begin(a.clone(), drain, reserve);
        match begun {
            CancelWaitBegin::Refused(e) => CancelDrainStart::Refused(e),
            CancelWaitBegin::Waiting { completion, drain } => {
                let state = self.owner.state.clone();
                self.owner.config.tasks.spawn(async move {
                    tokio::select! {
                        () = retired => { locked(&state).cancel.discard(&a); }
                        () = drain.wait() => completion.send(WorkReply::Dispatch(DispatchResult::CancelDrainFinished(a))),
                    }
                });
                CancelDrainStart::Waiting
            }
        }
    }
    fn send_cancel(&mut self, a: DispatchAuthorization, wait: CancelDrainWait) -> DispatchResult {
        let mut state = locked(&self.owner.state);
        let run = self.owner.run(a.run);
        let drain = state.cancel.take_report(&a, wait, Drain::pending);
        if a.incarnation == run.incarnation
            && a.matches_route(run.generation, state.ledger.current_turn(run))
            && let Some(r) = state.routes.get(&run)
            && r.writer
                .submit(
                    Method::Interrupt,
                    json!({"sessionId":r.settings.session_id}),
                )
                .is_ok()
        {
            DispatchResult::CancelTaken {
                authorization: a,
                drain,
            }
        } else {
            DispatchResult::DefinitelyUnsent(a)
        }
    }
}

#[cfg(test)]
#[path = "dispatch_test.rs"]
mod tests;
