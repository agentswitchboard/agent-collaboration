//! A prompt larger than one call, sent in pieces (daemon-gateway-tui D18, R60, R78).
//!
//! Begin reserves room and answers "staging", never "received"; nothing is in the log until
//! finalize verifies the length and the hash, flushes the body and writes the receipt.

use std::num::NonZeroU64;

use switchboard_session_payloads::{Sha256Hex, StageId, TurnId};
use workspace_ids::{RequestId, SessionReadAddress};

use crate::command_call::{ExpectedIdleState, PromptSettings};
use crate::command_reply::CommandResponse;
use crate::object_reader::{wire_enum, wire_object};
use crate::read_contract_version::ReadContractVersion;

/// The largest piece one append carries (daemon-gateway-tui D18).
pub const STAGE_PIECE_MAX_BYTES: usize = 16 * 1024;

wire_enum! {
    /// Which verb a staged prompt is sent with; `Auto` is resolved at finalize (R74).
    pub enum StagedVerb {
        Attachment,
        Auto,
        ExplicitStart { expected_idle_state: ExpectedIdleState },
        ExplicitSteer { target_turn_id: TurnId },
        Queue,
    }
}

wire_object! {
    /// The manifest a stage begins with: everything the receipt will name (R60).
    pub struct BeginStageRequest {
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
        pub request_id: RequestId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub display_alias: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub sender_sequence: Option<NonZeroU64>,
        pub expires_at_ms: u64,
        pub verb: StagedVerb,
        #[serde(default,skip_serializing_if="Vec::is_empty")]
        pub attachments:Vec<switchboard_session_payloads::AttachmentId>,
        pub settings: PromptSettings,
        /// The body's whole encoded length in bytes.
        pub encoded_len: NonZeroU64,
        pub sha256_hex: Sha256Hex,
        pub media_type: String,
        pub name: String,
        /// Whether the body is text the person typed or pasted (searchable, R78).
        pub is_text: bool,
    }
}

wire_object! {
    /// One piece at its exact byte offset.
    pub struct AppendStagePieceRequest {
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
        pub stage_id: StageId,
        pub offset: u64,
        pub piece: String,
    }
}

wire_object! {
    /// Finish the stage: verify, flush the body, write the receipt.
    pub struct FinalizeStageRequest {
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
        pub stage_id: StageId,
    }
}

wire_object! {
    /// Give the stage up; it can never be admitted later.
    pub struct CancelStageRequest {
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
        pub stage_id: StageId,
    }
}

wire_enum! {
    /// The reply to begin, append and cancel. "Staging" is not "received" (R60).
    pub enum StageResponse {
        AttachmentStored {attachment_id:switchboard_session_payloads::AttachmentId, bytes:u64, expires_at_ms:u64},
        Staging {
            address: SessionReadAddress,
            stage_id: StageId,
            expires_at_ms: u64,
            received_bytes: u64,
        },
        /// The stage is gone; nothing of it is in the log.
        Cancelled { address: SessionReadAddress, stage_id: StageId },
        /// The command was decided instead, as a whole command would be: a repeat of a
        /// request on record, or a refusal.
        Command { response: CommandResponse },
    }
}

/// The reply to finalize: the command's own reply.
pub type FinalizeStageResponse = CommandResponse;
