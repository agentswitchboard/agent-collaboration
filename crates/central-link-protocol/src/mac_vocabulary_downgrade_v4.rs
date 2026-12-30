//! Downgrade rules for Macs that cannot read a message that waits seven days
//! (messages R10): they accept at most fifteen minutes of time left, and have no
//! word for a message that still waits.

#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use std::num::NonZeroU32;

use workspace_model::central_mail::{MessageBody, MessageOutcome};

use crate::{DataFrame, DeliveryMessage};

/// The first vocabulary that reads `MessageOutcome::StillWaiting` and a
/// `timeLeft` above fifteen minutes.
pub(super) const STILL_WAITING_VOCABULARY: u16 = 4;

/// The longest `timeLeft` an older Mac's reader accepts, in milliseconds.
const OLDER_MAC_MAX_TIME_LEFT: NonZeroU32 = match NonZeroU32::new(900_000) {
    Some(limit) => limit,
    None => NonZeroU32::MIN,
};

pub(super) fn adapt_data_frame_below_still_waiting(frame: &DataFrame) -> Option<DataFrame> {
    match frame {
        DataFrame::Deliver {
            message,
            sender,
            time_left,
            target_generation,
        } => {
            let shorter = time_left.map(|left| left.at_most(OLDER_MAC_MAX_TIME_LEFT));
            let older_message = older_delivery_message(message);
            if shorter == *time_left && older_message.is_none() {
                return None;
            }
            Some(DataFrame::Deliver {
                message: older_message.map_or_else(|| message.clone(), Box::new),
                sender: sender.clone(),
                time_left: shorter,
                target_generation: *target_generation,
            })
        }
        DataFrame::Welcome { .. }
        | DataFrame::Reply { .. }
        | DataFrame::RequestStatusReply { .. }
        | DataFrame::ReceiptResults { .. }
        | DataFrame::CentralCallReply { .. }
        | DataFrame::CallMac { .. }
        | DataFrame::MachineTokenRenewal { .. }
        | DataFrame::TicketAuthorityRefused(_)
        | DataFrame::RevocationSyncChunk(_)
        | DataFrame::RevocationPush(_)
        | DataFrame::RevocationSyncReady(_)
        | DataFrame::MacCapabilities(_)
        | DataFrame::Request { .. }
        | DataFrame::Batch { .. }
        | DataFrame::RequestStatus { .. }
        | DataFrame::Receipts { .. }
        | DataFrame::CallCentral { .. }
        | DataFrame::MacCallReply { .. }
        | DataFrame::RenewMachineToken { .. }
        | DataFrame::SubscribeChanges { .. }
        | DataFrame::ChangesSubscribed { .. }
        | DataFrame::CentralChanged { .. }
        | DataFrame::SubscribeTicketAuthority(_) => None,
    }
}

fn older_delivery_message(message: &DeliveryMessage) -> Option<DeliveryMessage> {
    let DeliveryMessage::System(record) = message else {
        return None;
    };
    let MessageBody::DeliveryOutcome {
        message_id,
        request_id,
        outcome,
    } = &record.body
    else {
        return None;
    };
    let outcome = older_outcome(*outcome)?;
    let mut updated = record.clone();
    updated.body = MessageBody::DeliveryOutcome {
        message_id: message_id.clone(),
        request_id: request_id.clone(),
        outcome,
    };
    Some(DeliveryMessage::System(updated))
}

/// The closest words an older Mac has: both say delivery is not confirmed. That
/// Mac still words the first one as an ending, which the rollout order covers by
/// upgrading Macs before Central.
fn older_outcome(outcome: MessageOutcome) -> Option<MessageOutcome> {
    match outcome {
        MessageOutcome::StillWaiting {
            arrived_at: None, ..
        } => Some(MessageOutcome::DeliveryNotConfirmed),
        MessageOutcome::StillWaiting {
            arrived_at: Some(arrived_at),
            ..
        } => Some(MessageOutcome::DeliveredSeenNotConfirmed { arrived_at }),
        MessageOutcome::Refused { .. }
        | MessageOutcome::DeliveryNotConfirmed
        | MessageOutcome::DeliveredSeenNotConfirmed { .. } => None,
    }
}
