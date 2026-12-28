//! How a command ends, and the answer to "what happened to request X" (R62).
//!
//! A caller who may not drive the session, or may not see it, gets the one `Refused` with no
//! content, and nothing is written (R70, D43). Every other answer names the session's address.

use std::num::NonZeroU32;

use switchboard_session_payloads::{
    CommandReceiptState, CommandRefusalCode, ItemId, LargeBodyRef, StageId, TurnId,
};
use workspace_ids::{
    CentralSessionId, HistoryId, RequestId, RouterRunId, SessionId, SessionReadAddress,
};

use crate::object_reader::{wire_enum, wire_object, wire_string_enum};
use crate::read_contract_version::ReadContractVersion;
use crate::read_endings::UnavailableReason;

wire_enum! {
    /// The reply to a command.
    pub enum CommandResponse {
        AttachmentStored {attachment_id:switchboard_session_payloads::AttachmentId, bytes:u64, expires_at_ms:u64},
        /// The command was decided for this session.
        Answered { address: SessionReadAddress, request_id: RequestId, ending: CommandEnding },
        /// The one refusal: says nothing about the session (R70).
        Refused,
        /// The Router cannot decide commands now; nothing was admitted.
        Unavailable { reason: UnavailableReason },
    }
}

wire_string_enum! {
    /// What the sender can do next after a refusal (R64, R65, R73).
    pub enum CommandNextMove {
        /// Read the session again and send again.
        RefreshAndResend,
        /// A turn runs: steer it or queue.
        SteerOrQueue,
        /// No turn runs: send a new prompt.
        SendNewPrompt,
        /// Queue the prompt instead.
        QueuePrompt,
        /// Ask what happened again later.
        AskAgainLater,
        /// Send the prompt in pieces.
        SendInPieces,
        /// Send again under a new request id.
        NewRequestId,
        /// Send the missing prompt first.
        SendMissingFirst,
        /// Nothing the sender can do changes this.
        Nothing,
    }
}

wire_enum! {
    /// How a command was decided.
    pub enum CommandEnding {
        CompactionStarted { event_number: u64, turn_id: TurnId },
        Closed { event_number: u64 },
        Reopened { event_number: u64 },
        Archived { event_number: u64 },
        /// Saved as received; it acts at once (R61).
        Received { event_number: u64 },
        /// Saved in the waiting list (R66).
        Queued { event_number: u64, order: NonZeroU32, version: NonZeroU32 },
        /// Handed to the agent and placed in the history as a new turn.
        Started { event_number: u64, turn_id: TurnId, item_id: ItemId },
        /// Handed to the agent into the running turn.
        Steered { event_number: u64, turn_id: TurnId, item_id: ItemId },
        /// Claimed and handed on, but the agent's answer was lost: it may have happened, and
        /// it is never sent again (R61).
        MayHaveHappened { event_number: u64 },
        /// The stop for the named turn was recorded and sent (R68).
        StopRequested { event_number: u64, turn_id: TurnId },
        /// The disk cannot write: the stop was sent once and is not recorded (D46).
        StopRequestedRecordingUnavailable { turn_id: TurnId },
        /// A waiting entry changed (R67).
        QueueChanged { event_number: u64, change: QueueChange },
        /// The entry is claimed; being delivered does not mean delivered (R67).
        BeingDelivered { target_request_id: RequestId },
        /// The entry is already placed in the history (R67).
        AlreadyPlaced { target_request_id: RequestId },
        /// The Router's title changed (R75).
        Renamed { event_number: u64, title: String },
        /// A new session forked from this one, registered with Central (R76).
        Forked { event_number: u64, child: ForkedSession },
        /// Refused with the reason; `event_number` names the recorded refusal, when the
        /// refusal could be recorded (R62).
        Refused {
            reason: CommandRefusalCode,
            next: CommandNextMove,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            event_number: Option<u64>,
            /// For an out-of-order prompt, the sequence the Router expects next (R69).
            #[serde(default, skip_serializing_if = "Option::is_none")]
            expected_sequence: Option<u64>,
        },
    }
}

wire_enum! {
    /// What a queue change did.
    pub enum QueueChange {
        Deleted,
        /// The entry's prompt returns to the composer, once, after the event (R67), whole: a
        /// body kept by reference comes back as its reference, readable by the body range read.
        PulledBack { parts: Vec<PulledBackPart> },
        /// The entry was released to run now (R66).
        Released,
        /// Every paused entry runs again.
        Resumed,
    }
}

wire_enum! {
    /// One part of a pulled-back prompt, in order, as it was admitted (R67, R78).
    pub enum PulledBackPart {
        Attachment {attachment_id:switchboard_session_payloads::AttachmentId, media_type:String,name:String,bytes:u64},
        /// Text the prompt carried inline.
        Text { text: String },
        /// A body kept in the log's body store: its preview and the reference that reads the
        /// whole body back (R78).
        ByReference { preview: String, body_ref: LargeBodyRef },
    }
}

wire_object! {
    /// The session a fork made: Router-made ids, the same workspace and Mac (R76, D44).
    pub struct ForkedSession {
        pub session_id: SessionId,
        pub central_session_id: CentralSessionId,
        pub history_id: HistoryId,
    }
}

wire_object! {
    /// "What happened to request X?" Only its sender, holding drive, may ask (R62).
    pub struct RequestStatusRequest {
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
        pub request_id: RequestId,
    }
}

wire_enum! {
    /// The reply to a status question.
    pub enum RequestStatusResponse {
        Answered { address: SessionReadAddress, outcome: RequestStatusOutcome },
        Refused,
        Unavailable { reason: UnavailableReason },
    }
}

wire_string_enum! {
    /// How a request on record stands (R62): its newest receipt, read so that a claim with
    /// nothing after it is "may have happened" and a placement is never "ran".
    pub enum RequestStanding {
        Received,
        Queued,
        Paused,
        MayHaveHappened,
        Placed,
        SeenAtAgent,
        Ended,
        FailedBeforeEffect,
        Refused,
        Cancelled,
        PulledBack,
        Expired,
    }
}

impl RequestStanding {
    /// How a request whose newest receipt is `state` stands. A claim is unresolved; a
    /// resume or a retirement never ends a request's own record.
    #[must_use]
    pub const fn from_receipt(state: CommandReceiptState) -> Self {
        match state {
            CommandReceiptState::Received => Self::Received,
            CommandReceiptState::Queued | CommandReceiptState::Resumed => Self::Queued,
            CommandReceiptState::Paused => Self::Paused,
            CommandReceiptState::Claimed => Self::MayHaveHappened,
            CommandReceiptState::Placed => Self::Placed,
            CommandReceiptState::SeenAtAgent => Self::SeenAtAgent,
            CommandReceiptState::Ended => Self::Ended,
            CommandReceiptState::FailedBeforeEffect => Self::FailedBeforeEffect,
            CommandReceiptState::Refused | CommandReceiptState::Retired => Self::Refused,
            CommandReceiptState::Cancelled => Self::Cancelled,
            CommandReceiptState::PulledBack => Self::PulledBack,
            CommandReceiptState::Expired => Self::Expired,
        }
    }
}

wire_string_enum! {
    /// Why a stage ended before it was admitted.
    pub enum StageEndReason {
        Stop,
        Cancel,
        Expiry,
        RestartSweep,
        StatusQuestion,
    }
}

wire_enum! {
    /// One of the four honest answers (R62). Unreachable is the asker's own: no answer came.
    pub enum RequestStatusOutcome {
        /// The receipt's event number and the request's state. A claim with nothing after it
        /// reads as `may_have_happened`; placed never reads as ran.
        OnRecord {
            event_number: u64,
            standing: RequestStanding,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            refusal: Option<CommandRefusalCode>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            waiting_reason: Option<switchboard_session_payloads::WaitingReason>,
        },
        /// No receipt; final. The request id is now retired and refused forever.
        NotAdmitted {
            request_id: RequestId,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            stage_id: Option<StageId>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            stage_end_reason: Option<StageEndReason>,
            router_run_id: RouterRunId,
            confirmed_through: u64,
        },
        /// Nothing can be concluded now; ask again.
        CannotTellYet,
        /// A stop under this request id may have been sent while the disk could not write;
        /// unknown, and final as unknown (D46).
        StopMayHaveBeenSent,
    }
}
