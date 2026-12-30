//! The checked envelope retained through lookup and local delivery retries.
use super::InboxCustodyError;
use central_link_protocol::{DeliveryMessage, DirectOfferBody, DirectOfferMessage, TimeLeft};
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    ResolvedSender, Timestamp,
    central_mail::{MessageBody, MessageRecord},
};

/// A custody offer assembled from a checked central Deliver frame and the local arrival time.
pub(crate) enum InboxOffer {
    Direct {
        message: Box<DirectOfferMessage>,
        time_left: TimeLeft,
        arrived_at: Timestamp,
        target_generation: Option<u64>,
        sender: Option<ResolvedSender>,
    },
    System {
        message: Box<MessageRecord>,
        arrived_at: Timestamp,
        target_generation: Option<u64>,
        sender: Option<ResolvedSender>,
    },
}

impl InboxOffer {
    pub(super) fn resolved_sender(&self) -> Option<&ResolvedSender> {
        match self {
            Self::Direct { sender, .. } | Self::System { sender, .. } => sender.as_ref(),
        }
    }

    /// Checks the message and duration pairing on the link boundary.
    pub(super) fn from_delivery(
        delivery: DeliveryMessage,
        time_left: Option<TimeLeft>,
        arrived_at: Timestamp,
        target_generation: Option<u64>,
        sender: Option<ResolvedSender>,
    ) -> Result<Self, InboxCustodyError> {
        match (delivery, time_left) {
            (DeliveryMessage::Direct(message), Some(time_left)) => Ok(Self::Direct {
                message: Box::new(message),
                time_left,
                arrived_at,
                target_generation,
                sender,
            }),
            // A board notice carries at least one change, as Central requires of the notices
            // it writes; an empty one is refused, never kept and told as activity.
            (DeliveryMessage::System(message), None)
                if matches!(
                    &message.body,
                    MessageBody::Notice { items } if !items.is_empty()
                ) || matches!(
                    message.body,
                    MessageBody::DeliveryOutcome { .. } | MessageBody::Wake { .. }
                ) =>
            {
                Ok(Self::System {
                    message: Box::new(message),
                    arrived_at,
                    target_generation,
                    sender,
                })
            }
            (DeliveryMessage::Direct(_), None) | (DeliveryMessage::System(_), _) => {
                Err(InboxCustodyError::InvalidOffer)
            }
        }
    }

    pub(super) fn target_generation(&self) -> Option<u64> {
        match self {
            Self::Direct {
                target_generation, ..
            }
            | Self::System {
                target_generation, ..
            } => *target_generation,
        }
    }

    pub(super) fn message_id(&self) -> &MessageId {
        match self {
            Self::Direct { message, .. } => &message.message_id,
            Self::System { message, .. } => &message.message_id,
        }
    }

    pub(super) fn target_session(&self) -> &SessionRef {
        match self {
            Self::Direct { message, .. } => &message.target,
            Self::System { message, .. } => &message.target,
        }
    }

    pub(super) fn arrived_at(&self) -> Timestamp {
        match self {
            Self::Direct { arrived_at, .. } | Self::System { arrived_at, .. } => *arrived_at,
        }
    }

    pub(super) fn record_to_keep(&self) -> (MessageRecord, Option<TimeLeft>) {
        match self {
            Self::Direct {
                message,
                time_left,
                arrived_at,
                ..
            } => {
                let DirectOfferBody::Direct {
                    body,
                    delivery,
                    reply_to,
                } = &message.body;
                // The direct wire record has no central timestamps. Its local
                // inbox record starts at the injected arrival time.
                (
                    MessageRecord {
                        message_id: message.message_id.clone(),
                        sender: message.sender.clone(),
                        target: message.target.clone(),
                        body: MessageBody::Direct {
                            body: body.clone(),
                            delivery: *delivery,
                            reply_to: reply_to.clone(),
                        },
                        state: message.state.clone(),
                        source: message.source.clone(),
                        created_at: *arrived_at,
                        updated_at: *arrived_at,
                    },
                    Some(*time_left),
                )
            }
            Self::System { message, .. } => ((**message).clone(), None),
        }
    }
}
