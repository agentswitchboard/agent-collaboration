//! The provider side of one wait: who holds the one-shot reply, the local stops that
//! refuse or abandon it, and the fence that ends the wait's authority.

use approval_request_protocol::{
    DeliverEndingReply, DeliverEndingRequest, HolderStopCause, InvalidApprovalEnding,
    ProviderStopCause,
};
use state_machine_core::TransitionError;

use super::{
    Authority, CentralDuty, Custody, Effects, LocalNegative, ProviderReply, WaitEffect, WaitError,
    WaitRefusal, WaitState, WriterOutcome,
};

impl<Responder: Clone + Eq, Connection: Clone + Eq> WaitState<Responder, Connection> {
    pub(super) fn claim_available(&mut self, reply: ProviderReply) -> Result<(), WaitError> {
        let Custody::Available(responder) = &self.custody else {
            return Err(TransitionError::Stale);
        };
        self.custody = Custody::Claimed {
            responder: responder.clone(),
            reply,
        };
        Ok(())
    }

    pub(super) fn accept_ending<Enrollment>(
        &mut self,
        request: DeliverEndingRequest,
        effects: &mut Effects<Responder, Connection, Enrollment>,
    ) -> Result<DeliverEndingReply, WaitError> {
        if self.request_id.as_ref() != Some(request.request_id()) {
            return Err(TransitionError::Stale);
        }
        let Some(frozen) = self.frozen.as_ref() else {
            return Ok(DeliverEndingReply::NotHeld {});
        };
        let validation = if request.contents_digest() != &frozen.digest {
            Err(InvalidApprovalEnding::BindingMismatch)
        } else {
            request.ending().check_bound_raise(&frozen.body)
        };
        if let Err(reason) = validation {
            effects.push(WaitEffect::EndingConflict {
                request_id: request.request_id().clone(),
                reason,
            });
            return Ok(DeliverEndingReply::EndingDiffers {});
        }
        if let Some(claimed) = &self.claim {
            if claimed == &request {
                return Ok(DeliverEndingReply::Received {});
            }
            effects.push(WaitEffect::EndingConflict {
                request_id: request.request_id().clone(),
                reason: InvalidApprovalEnding::BindingMismatch,
            });
            return Ok(DeliverEndingReply::EndingDiffers {});
        }
        Ok(match self.central {
            CentralDuty::Unsent | CentralDuty::Refusing => DeliverEndingReply::HolderNotReady {},
            CentralDuty::Raising(_) | CentralDuty::WaitingForEnding => {
                self.claim_available(ProviderReply::CentralEnding(request.ending().clone()))?;
                self.preserve_raising_call();
                self.central = CentralDuty::Done;
                self.claim = Some(request);
                DeliverEndingReply::Received {}
            }
            CentralDuty::Stopping { .. } => DeliverEndingReply::StopOwed {},
            CentralDuty::AwaitingRaiseDisposition { .. } => {
                self.stop_after_raise_proven_by_ending();
                DeliverEndingReply::StopOwed {}
            }
            CentralDuty::Done => DeliverEndingReply::NotHeld {},
        })
    }

    pub(super) fn stop_locally<Enrollment>(
        &mut self,
        cause: HolderStopCause,
        effects: &mut Effects<Responder, Connection, Enrollment>,
    ) -> Result<(), WaitError> {
        if cause != HolderStopCause::HolderRefusedLocally
            && (!self.holds_place() || self.authority == Authority::Ended)
        {
            return Err(TransitionError::Stale);
        }
        match cause {
            HolderStopCause::ProviderConnectionLost => {
                self.abandon_reply(ProviderStopCause::ProviderConnectionLost, effects)
            }
            HolderStopCause::TurnStopped => self.refuse_provider(ProviderStopCause::TurnStopped),
            HolderStopCause::SessionClosed => {
                self.refuse_provider(ProviderStopCause::SessionClosed)
            }
            HolderStopCause::AskReplaced => self.refuse_provider(ProviderStopCause::AskReplaced),
            HolderStopCause::AskWithdrawn => Err(TransitionError::Stale),
            HolderStopCause::HolderRefusedLocally => Err(TransitionError::Domain(
                WaitRefusal::HolderRefusedLocallyRequiresRefusalSelection,
            )),
        }
    }

    fn refuse_provider(&mut self, cause: ProviderStopCause) -> Result<(), WaitError> {
        let reply = ProviderReply::LocalNegative(LocalNegative::Stopped(cause));
        match &self.central {
            CentralDuty::Unsent | CentralDuty::Raising(_) | CentralDuty::WaitingForEnding => {
                self.claim_available(reply)?;
                self.begin_stop(cause)?;
            }
            CentralDuty::Done if self.claim.is_some() => match &self.custody {
                Custody::Claimed {
                    responder,
                    reply: ProviderReply::CentralEnding(_),
                }
                | Custody::Permitted {
                    responder,
                    reply: ProviderReply::CentralEnding(_),
                } => {
                    self.custody = Custody::Claimed {
                        responder: responder.clone(),
                        reply,
                    };
                }
                Custody::Started(_) => {}
                Custody::Available(_)
                | Custody::Claimed { .. }
                | Custody::Permitted { .. }
                | Custody::Released
                | Custody::FencedAfterStart(_) => return Err(TransitionError::Stale),
            },
            CentralDuty::AwaitingRaiseDisposition { .. }
            | CentralDuty::Stopping { .. }
            | CentralDuty::Refusing
            | CentralDuty::Done => {
                return Err(TransitionError::Stale);
            }
        }
        Ok(())
    }

    pub(super) fn provider_withdrew<Enrollment>(
        &mut self,
        exact: &Responder,
        effects: &mut Effects<Responder, Connection, Enrollment>,
    ) -> Result<(), WaitError> {
        match &self.custody {
            Custody::Available(responder)
            | Custody::Claimed { responder, .. }
            | Custody::Permitted { responder, .. }
                if responder == exact => {}
            Custody::Started(responder) if responder == exact => return Ok(()),
            Custody::Available(_)
            | Custody::Claimed { .. }
            | Custody::Permitted { .. }
            | Custody::Started(_)
            | Custody::FencedAfterStart(_)
            | Custody::Released => {
                return Err(TransitionError::Stale);
            }
        }
        self.abandon_reply(ProviderStopCause::AskWithdrawn, effects)
    }

    fn abandon_reply<Enrollment>(
        &mut self,
        cause: ProviderStopCause,
        effects: &mut Effects<Responder, Connection, Enrollment>,
    ) -> Result<(), WaitError> {
        match self.central {
            CentralDuty::Unsent | CentralDuty::Raising(_) | CentralDuty::WaitingForEnding => {
                self.begin_stop(cause)?;
            }
            CentralDuty::AwaitingRaiseDisposition { .. }
            | CentralDuty::Stopping { .. }
            | CentralDuty::Refusing
            | CentralDuty::Done => {}
        }
        match &self.custody {
            Custody::Available(responder)
            | Custody::Claimed { responder, .. }
            | Custody::Permitted { responder, .. } => {
                effects.push(WaitEffect::ReleaseBinding {
                    responder: responder.clone(),
                });
                self.custody = Custody::Released;
            }
            Custody::Started(_) | Custody::FencedAfterStart(_) | Custody::Released => {}
        }
        Ok(())
    }

    pub(super) fn permit(
        &mut self,
        exact: &Responder,
        expected_reply: &ProviderReply,
    ) -> Result<(), WaitError> {
        let Custody::Claimed { responder, reply } = &self.custody else {
            return Err(TransitionError::Stale);
        };
        if responder != exact || reply != expected_reply {
            return Err(TransitionError::Stale);
        }
        self.custody = Custody::Permitted {
            responder: responder.clone(),
            reply: reply.clone(),
        };
        Ok(())
    }

    pub(super) fn start<Enrollment>(
        &mut self,
        exact: Responder,
        expected_reply: ProviderReply,
    ) -> Result<WaitEffect<Responder, Connection, Enrollment>, WaitError> {
        let Custody::Permitted { responder, reply } = &self.custody else {
            return Err(TransitionError::Stale);
        };
        if responder != &exact || reply != &expected_reply {
            return Err(TransitionError::Stale);
        }
        let reply = reply.clone();
        self.custody = Custody::Started(exact.clone());
        Ok(WaitEffect::Submit {
            responder: exact,
            reply,
        })
    }

    pub(super) fn withdraw<Enrollment>(
        &mut self,
        exact: Responder,
    ) -> Result<WaitEffect<Responder, Connection, Enrollment>, WaitError> {
        if !matches!(&self.custody, Custody::Claimed { responder, .. }
            | Custody::Permitted { responder, .. } if responder == &exact)
        {
            return Err(TransitionError::Stale);
        }
        self.custody = Custody::Released;
        Ok(WaitEffect::ReleaseBinding { responder: exact })
    }

    pub(super) fn complete<Enrollment>(
        &mut self,
        exact: Responder,
        outcome: WriterOutcome,
        effects: &mut Effects<Responder, Connection, Enrollment>,
    ) -> Result<(), WaitError> {
        match &self.custody {
            Custody::Started(responder) if responder == &exact => {
                effects.push(WaitEffect::ReleaseBinding {
                    responder: exact.clone(),
                });
            }
            Custody::FencedAfterStart(responder) if responder == &exact => {}
            Custody::Available(_)
            | Custody::Claimed { .. }
            | Custody::Permitted { .. }
            | Custody::Started(_)
            | Custody::FencedAfterStart(_)
            | Custody::Released => return Err(TransitionError::Stale),
        }
        self.custody = Custody::Released;
        effects.push(WaitEffect::WriterResolved {
            responder: exact,
            outcome,
        });
        Ok(())
    }

    pub(super) fn fence<Enrollment>(
        &mut self,
        effects: &mut Effects<Responder, Connection, Enrollment>,
    ) {
        self.authority = Authority::Ended;
        self.displaced_raise = None;
        self.earlier_raise_may_be_admitted = false;
        self.central = CentralDuty::Done;
        self.claim = None;
        self.frozen = None;
        self.custody = match std::mem::replace(&mut self.custody, Custody::Released) {
            Custody::Available(responder)
            | Custody::Claimed { responder, .. }
            | Custody::Permitted { responder, .. } => {
                effects.push(WaitEffect::ReleaseBinding { responder });
                Custody::Released
            }
            Custody::Started(responder) => {
                effects.push(WaitEffect::ReleaseBinding {
                    responder: responder.clone(),
                });
                Custody::FencedAfterStart(responder)
            }
            kept @ (Custody::FencedAfterStart(_) | Custody::Released) => kept,
        };
    }
}
