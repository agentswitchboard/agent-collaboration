use super::{
    Admitted, CommandEnding, CommandRefusalCode, SessionCommandService, Sha256Hex, unrecorded,
};
use crate::{
    command_core::OwnerState,
    saved_answer::{pulled_back_target, queued_parts, saved_answer},
};
use switchboard_session_payloads::CommandReceiptState;
impl SessionCommandService {
    /// A repeat's saved answer, a refusal of a reused id, or `None` for a new request.
    pub(super) async fn repeat(
        &self,
        state: &OwnerState,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
    ) -> Option<CommandEnding> {
        // D46: a stop sent once unrecorded answers its own repeat the same and sends nothing;
        // anything else under its id is a conflict.
        if let Some(stop) = state.unrecorded_stops.get(request_id) {
            return Some(
                if stop.sender == admitted.person && stop.content_sha256 == *digest {
                    CommandEnding::StopRequestedRecordingUnavailable {
                        turn_id: stop.turn_id.clone(),
                    }
                } else {
                    unrecorded(CommandRefusalCode::RequestIdConflict)
                },
            );
        }
        let receipt = match self
            .core
            .writer
            .receipt(&admitted.log_key, request_id)
            .await
        {
            Ok(receipt) => receipt?,
            Err(_) => return Some(unrecorded(CommandRefusalCode::RecordingBehind)),
        };
        if receipt.state == CommandReceiptState::Retired {
            return Some(unrecorded(CommandRefusalCode::RequestRetired));
        }
        if receipt.sender_person_id != admitted.person.as_str()
            || receipt.content_sha256.as_deref() != Some(digest.as_str())
        {
            return Some(unrecorded(CommandRefusalCode::RequestIdConflict));
        }

        let behind = || unrecorded(CommandRefusalCode::RecordingBehind);
        let writer = &self.core.writer;
        let Ok(events) = writer.request_events(&admitted.log_key, request_id).await else {
            return Some(behind());
        };
        let Ok(waiting) = writer.waiting_prompts(&admitted.log_key).await else {
            return Some(behind());
        };
        let target = pulled_back_target(&events);
        let parts = if let Some(id) = &target {
            let Ok(queued) = writer.request_events(&admitted.log_key, id).await else {
                return Some(behind());
            };
            queued_parts(&queued)
        } else {
            None
        };
        Some(
            saved_answer(&events, &waiting.entries, parts).unwrap_or_else(|| {
                if target.is_some() {
                    behind()
                } else {
                    CommandEnding::Received {
                        event_number: receipt.receipt_event_number,
                    }
                }
            }),
        )
    }
}
