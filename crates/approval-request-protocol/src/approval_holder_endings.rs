//! Deliverable endings carry only the answer and cancellation of their request kind.
use crate::approval_wire_codec::{approval_wire_record, approval_wire_union};
use workspace_ids::ApprovalRequestId;

use crate::{
    Answer, CancelReason, DecidedBy, Ending, HolderStopCause, InvalidAnswer, InvalidApprovalEnding,
    OfferedOptionId, ProviderAnswer, ProviderStopCause, QuestionAnswer, Raise,
    RequestContentsDigest, RequestKind, StopRequest, check_answer,
};

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum HolderEnding<AcceptedAnswer, Cancellation> {
    Decided {
        answer: AcceptedAnswer,
        by: DecidedBy,
    },
    Cancelled {
        reason: Cancellation,
    },
    TimedOut {},
}
}

approval_wire_union! {
#[derive(Clone, Copy, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ProviderCancellation {
    Stopped { cause: ProviderStopCause },
    RequesterGone {},
    SessionEnded {},
    EnrollmentEnded {},
}
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum PrivateEnding {
    ProviderApproval { ending: HolderEnding<OfferedOptionId, ProviderCancellation> },
    ProviderQuestion { ending: HolderEnding<QuestionAnswer, ProviderCancellation> },
}
}

impl PrivateEnding {
    pub fn from_raise(raise: &Raise, ending: Ending) -> Result<Self, InvalidApprovalEnding> {
        if let Ending::Decided { answer, by } = &ending {
            check_decision_actor(raise, &answer.clone().into(), by)?;
        }
        match raise {
            Raise::ProviderApproval { .. } | Raise::ToolRequest { .. } => {
                Ok(Self::ProviderApproval {
                    ending: project_ending(ending, take_approval, ProviderCancellation::try_from)?,
                })
            }
            Raise::ProviderQuestion { .. } => Ok(Self::ProviderQuestion {
                ending: project_ending(ending, take_question, ProviderCancellation::try_from)?,
            }),
        }
    }

    pub fn check_bound_raise(&self, raise: &Raise) -> Result<(), InvalidApprovalEnding> {
        let kind = match self {
            Self::ProviderApproval {
                ending: HolderEnding::Cancelled { .. },
            } => RequestKind::ProviderApproval,
            Self::ProviderQuestion {
                ending: HolderEnding::Cancelled { .. },
            } => RequestKind::ProviderQuestion,
            Self::ProviderApproval {
                ending: HolderEnding::Decided { .. } | HolderEnding::TimedOut {},
            }
            | Self::ProviderQuestion {
                ending: HolderEnding::Decided { .. } | HolderEnding::TimedOut {},
            } => {
                let expected = Self::from_raise(raise, self.clone().into_ending())?;
                return (*self == expected)
                    .then_some(())
                    .ok_or(InvalidApprovalEnding::BindingMismatch);
            }
        };
        (raise.kind() == kind)
            .then_some(())
            .ok_or(InvalidApprovalEnding::BindingMismatch)
    }

    #[must_use]
    pub fn into_ending(self) -> Ending {
        match self {
            Self::ProviderApproval { ending } => ending.into_ending(
                |option_id| ProviderAnswer::Approval { option_id },
                ProviderCancellation::into_reason,
            ),
            Self::ProviderQuestion { ending } => ending.into_ending(
                |answer| ProviderAnswer::Question { answer },
                ProviderCancellation::into_reason,
            ),
        }
    }
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub struct DeliverEndingRequest {
    request_id: ApprovalRequestId,
    contents_digest: RequestContentsDigest,
    ending: PrivateEnding,
}
}

/// A decision produced by checking an admitted destination and the current factor.
#[derive(Debug)]
pub struct AcceptedApprovalDecision(DeliverEndingRequest);

impl AcceptedApprovalDecision {
    pub(crate) fn from_admitted(
        raise: &Raise,
        answer: Answer,
        actor: DecidedBy,
    ) -> Result<Self, InvalidApprovalEnding> {
        let answer = match answer {
            Answer::Approval { option_id } => ProviderAnswer::Approval { option_id },
            Answer::Question { answer } => ProviderAnswer::Question { answer },
        };
        Ok(Self(DeliverEndingRequest::from_raise(
            raise,
            Ending::Decided { answer, by: actor },
        )?))
    }
}

impl DeliverEndingRequest {
    /// Carry a checked decision to the holder for the same immutable Raise.
    pub fn from_decision(
        raise: &Raise,
        decision: AcceptedApprovalDecision,
    ) -> Result<Self, InvalidApprovalEnding> {
        let frame = decision.0;
        frame.check_bound_raise(raise)?;
        Ok(frame)
    }

    #[must_use]
    pub fn request_id(&self) -> &ApprovalRequestId {
        &self.request_id
    }

    #[must_use]
    pub fn contents_digest(&self) -> &RequestContentsDigest {
        &self.contents_digest
    }

    #[must_use]
    pub fn ending(&self) -> &PrivateEnding {
        &self.ending
    }

    #[must_use]
    pub fn into_ending(self) -> Ending {
        self.ending.into_ending()
    }

    pub fn from_raise(raise: &Raise, ending: Ending) -> Result<Self, InvalidApprovalEnding> {
        Ok(Self {
            request_id: raise.request_id().clone(),
            contents_digest: raise.contents_digest()?,
            ending: PrivateEnding::from_raise(raise, ending)?,
        })
    }

    /// Author a typed cancellation for the exact Raise named by a Stop.
    pub fn from_stop(raise: &Raise, stop: &StopRequest) -> Result<Self, InvalidApprovalEnding> {
        let StopRequest::Provider {
            request_id,
            router_run,
            contents_digest: stop_digest,
            cause,
        } = stop;
        let contents_digest = raise.contents_digest()?;
        if request_id != raise.request_id()
            || router_run != raise.router_run()
            || stop_digest != &contents_digest
        {
            return Err(InvalidApprovalEnding::BindingMismatch);
        }
        let reason = ProviderCancellation::Stopped { cause: *cause };
        let ending = match raise.kind() {
            RequestKind::ProviderApproval => PrivateEnding::ProviderApproval {
                ending: HolderEnding::Cancelled { reason },
            },
            RequestKind::ProviderQuestion => PrivateEnding::ProviderQuestion {
                ending: HolderEnding::Cancelled { reason },
            },
        };
        Ok(Self {
            request_id: request_id.clone(),
            contents_digest,
            ending,
        })
    }

    /// Check the holder's exact frozen Raise and its selected answer before handover.
    pub fn check_bound_raise(&self, raise: &Raise) -> Result<(), InvalidApprovalEnding> {
        if &self.request_id != raise.request_id()
            || self.contents_digest != raise.contents_digest()?
        {
            return Err(InvalidApprovalEnding::BindingMismatch);
        }
        self.ending.check_bound_raise(raise)
    }
}

impl<AcceptedAnswer, Cancellation> HolderEnding<AcceptedAnswer, Cancellation> {
    fn into_ending(
        self,
        answer_for_kind: impl FnOnce(AcceptedAnswer) -> ProviderAnswer,
        cancellation_for_kind: impl FnOnce(Cancellation) -> CancelReason,
    ) -> Ending {
        match self {
            Self::Decided { answer, by } => Ending::Decided {
                answer: answer_for_kind(answer),
                by,
            },
            Self::Cancelled { reason } => Ending::Cancelled {
                reason: cancellation_for_kind(reason),
            },
            Self::TimedOut {} => Ending::TimedOut {},
        }
    }
}

fn project_ending<AcceptedAnswer, Cancellation>(
    ending: Ending,
    answer_for_kind: impl FnOnce(ProviderAnswer) -> Option<AcceptedAnswer>,
    cancellation_for_kind: impl FnOnce(CancelReason) -> Result<Cancellation, InvalidApprovalEnding>,
) -> Result<HolderEnding<AcceptedAnswer, Cancellation>, InvalidApprovalEnding> {
    match ending {
        Ending::Decided { answer, by } => {
            let answer = answer_for_kind(answer)
                .ok_or(InvalidApprovalEnding::Answer(InvalidAnswer::WrongKind {}))?;
            Ok(HolderEnding::Decided { answer, by })
        }
        Ending::Cancelled { reason } => Ok(HolderEnding::Cancelled {
            reason: cancellation_for_kind(reason)?,
        }),
        Ending::TimedOut {} => Ok(HolderEnding::TimedOut {}),
    }
}

fn admits_session_answer(raise: &Raise, answer: &Answer) -> bool {
    match (raise, answer) {
        (Raise::ProviderApproval { offer, .. }, Answer::Approval { option_id }) => offer
            .options()
            .as_slice()
            .iter()
            .any(|option| &option.id == option_id && option.admits_session_answer()),
        (Raise::ToolRequest { offer, .. }, Answer::Approval { option_id }) => offer
            .options()
            .as_slice()
            .iter()
            .any(|option| &option.id == option_id && option.admits_session_answer()),
        (Raise::ProviderQuestion { .. }, Answer::Question { .. }) => true,
        (Raise::ProviderApproval { .. } | Raise::ToolRequest { .. }, Answer::Question { .. })
        | (Raise::ProviderQuestion { .. }, Answer::Approval { .. }) => false,
    }
}

pub(crate) fn check_decision_actor(
    raise: &Raise,
    answer: &Answer,
    actor: &DecidedBy,
) -> Result<(), InvalidApprovalEnding> {
    let offer = raise.offer_view();
    check_answer(&offer, answer).map_err(InvalidApprovalEnding::Answer)?;
    if matches!(actor, DecidedBy::ApprovalLease { .. })
        && !matches!(answer, Answer::Approval { option_id } if raise.unique_allow_once_option() == Some(option_id))
    {
        return Err(InvalidApprovalEnding::IneligibleDecider);
    }
    if let DecidedBy::Session { session } = actor
        && (raise.requesting_session() == session || !admits_session_answer(raise, answer))
    {
        return Err(InvalidApprovalEnding::IneligibleDecider);
    }
    Ok(())
}

fn take_approval(answer: ProviderAnswer) -> Option<OfferedOptionId> {
    match answer {
        ProviderAnswer::Approval { option_id } => Some(option_id),
        ProviderAnswer::Question { .. } => None,
    }
}

fn take_question(answer: ProviderAnswer) -> Option<QuestionAnswer> {
    match answer {
        ProviderAnswer::Question { answer } => Some(answer),
        ProviderAnswer::Approval { .. } => None,
    }
}

impl TryFrom<CancelReason> for ProviderCancellation {
    type Error = InvalidApprovalEnding;
    fn try_from(reason: CancelReason) -> Result<Self, Self::Error> {
        Ok(match reason {
            CancelReason::Stopped { cause } => Self::Stopped {
                cause: provider_stop_cause(cause),
            },
            CancelReason::RequesterGone {} => Self::RequesterGone {},
            CancelReason::SessionEnded {} => Self::SessionEnded {},
            CancelReason::EnrollmentEnded {} => Self::EnrollmentEnded {},
        })
    }
}

/// Every holder stop cause is a provider's since the held call was retired
/// (`initiative/D120`).
const fn provider_stop_cause(cause: HolderStopCause) -> ProviderStopCause {
    match cause {
        HolderStopCause::TurnStopped => ProviderStopCause::TurnStopped,
        HolderStopCause::AskReplaced => ProviderStopCause::AskReplaced,
        HolderStopCause::AskWithdrawn => ProviderStopCause::AskWithdrawn,
        HolderStopCause::SessionClosed => ProviderStopCause::SessionClosed,
        HolderStopCause::ProviderConnectionLost => ProviderStopCause::ProviderConnectionLost,
        HolderStopCause::HolderRefusedLocally => ProviderStopCause::HolderRefusedLocally,
    }
}

impl ProviderCancellation {
    fn into_reason(self) -> CancelReason {
        match self {
            ProviderCancellation::Stopped { cause } => CancelReason::Stopped {
                cause: cause.holder_cause(),
            },
            ProviderCancellation::RequesterGone {} => CancelReason::RequesterGone {},
            ProviderCancellation::SessionEnded {} => CancelReason::SessionEnded {},
            ProviderCancellation::EnrollmentEnded {} => CancelReason::EnrollmentEnded {},
        }
    }
}
