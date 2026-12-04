//! The person link's Switchboard bot calls.
//!
//! Read operations (`GetBot`, `ListBots`, `ListInternalSessions`, `ListBotApprovals`) retry
//! normally and surface read errors. Mutating operations carry a caller- or CLI-minted
//! `request_id` and preserve write progress: once the first write has been sent to the socket,
//! any unanswered disconnect or refusal of a reconnect replay returns
//! [`SwitchboardBotOutcome::PossiblyApplied`] carrying the original `request_id` so the caller
//! can safely retry without losing idempotency certainty.
use central_link_protocol::{
    LinkCallRefusal,
    person_link_rpc::{SwitchboardBotOperation, SwitchboardBotRefusal, SwitchboardBotResult},
};
use workspace_ids::RequestId;

use super::{Answered, CallFailure, PersonLinkClient, WriteProgress};
use crate::{
    PersonLinkError,
    connection_machine::{PersonCall, PersonReply},
};

/// Result of one Switchboard bot call on the person link.
#[derive(Debug, Eq, PartialEq)]
pub enum SwitchboardBotOutcome {
    /// Central answered the call definitively (or returned an authoritative replay from its
    /// idempotency ledger).
    Reply(SwitchboardBotResult),
    /// Central explicitly refused the first (and only) attempt at the link layer; nothing changed.
    Refused { reason: LinkCallRefusal },
    /// A mutating call was written to the socket and no definitive answer returned for that first
    /// attempt. Central may already have applied it; retry with the same `request_id`.
    PossiblyApplied {
        request_id: RequestId,
        cause: PersonLinkError,
    },
}

impl PersonLinkClient {
    /// Execute a Switchboard bot read or mutation over the person link.
    pub async fn switchboard_bot(
        &mut self,
        operation: SwitchboardBotOperation,
    ) -> Result<SwitchboardBotOutcome, PersonLinkError> {
        let Some(request_id) = operation.mutation_request_id().cloned() else {
            let reply = self
                .call(PersonCall::SwitchboardBot(operation))
                .await
                .map_err(CallFailure::read_error)?;
            let PersonReply::SwitchboardBot(result) = reply else {
                return Err(PersonLinkError::Protocol);
            };
            return Ok(SwitchboardBotOutcome::Reply(*result));
        };

        let answered = self
            .call_with_progress(PersonCall::SwitchboardBot(operation))
            .await;
        bot_mutation_outcome(request_id, answered)
    }
}

fn bot_mutation_outcome(
    request_id: RequestId,
    reply: Result<Answered, CallFailure>,
) -> Result<SwitchboardBotOutcome, PersonLinkError> {
    match reply {
        Ok(Answered {
            reply: PersonReply::SwitchboardBot(result),
            write_progress: WriteProgress::Replay,
        }) if matches!(
            *result,
            SwitchboardBotResult::Refused {
                refusal: SwitchboardBotRefusal::PersonCallerRequired {}
            }
        ) =>
        {
            Ok(SwitchboardBotOutcome::PossiblyApplied {
                request_id,
                cause: PersonLinkError::ReplayRefused(LinkCallRefusal::NotPermitted),
            })
        }
        Ok(Answered {
            reply: PersonReply::SwitchboardBot(result),
            ..
        }) => Ok(SwitchboardBotOutcome::Reply(*result)),
        Ok(_) => Ok(SwitchboardBotOutcome::PossiblyApplied {
            request_id,
            cause: PersonLinkError::Protocol,
        }),
        Err(failure @ CallFailure::BeforeWrite(_)) => Err(failure.read_error()),
        // Central answered the only attempt with a link refusal, so nothing changed.
        Err(CallFailure::AfterFirstWrite(PersonLinkError::CallRefused(reason))) => {
            Ok(SwitchboardBotOutcome::Refused { reason })
        }
        // A refusal on a replay answers only the replay; the prior attempt may have committed.
        Err(CallFailure::AfterReplay(PersonLinkError::CallRefused(reason))) => {
            Ok(SwitchboardBotOutcome::PossiblyApplied {
                request_id,
                cause: PersonLinkError::ReplayRefused(reason),
            })
        }
        Err(CallFailure::AfterFirstWrite(cause) | CallFailure::AfterReplay(cause)) => {
            Ok(SwitchboardBotOutcome::PossiblyApplied { request_id, cause })
        }
    }
}

#[cfg(test)]
#[path = "bot_calls_test.rs"]
mod tests;
