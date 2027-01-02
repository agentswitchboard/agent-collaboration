//! What a reader may see of a command's receipt events (R71, R80), and the reference a large
//! user message keeps to its full body (R78).
//!
//! A receipt event is a numbered event with no place among the messages. A reader who may
//! drive the session sees its state; a reader who may only read sees a step with no content,
//! so event numbers stay continuous without telling who sent what.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::decimal_count::DecimalCount;
use crate::item_identifiers::TurnId;
use crate::object_reader::{wire_object, wire_string_enum};

const UUID_V7_PATTERN: &str =
    "^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$";
const SHA256_HEX_PATTERN: &str = "^[0-9a-f]{64}$";

/// Why a Router-made id or a digest was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandTextError {
    NotUuidV7,
    NotSha256Hex,
}

impl fmt::Display for CommandTextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotUuidV7 => "not a canonical lower-case UUIDv7",
            Self::NotSha256Hex => "not 64 lower-case hex digits",
        })
    }
}

impl std::error::Error for CommandTextError {}

fn is_lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

fn check_uuid_v7(value: &str) -> Result<(), CommandTextError> {
    let bytes = value.as_bytes();
    let shaped = bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                is_lower_hex(*byte)
            }
        })
        && bytes.get(14) == Some(&b'7')
        && bytes.get(19).is_some_and(|byte| b"89ab".contains(byte));
    if shaped {
        Ok(())
    } else {
        Err(CommandTextError::NotUuidV7)
    }
}

fn check_sha256_hex(value: &str) -> Result<(), CommandTextError> {
    if value.len() == 64 && value.bytes().all(is_lower_hex) {
        Ok(())
    } else {
        Err(CommandTextError::NotSha256Hex)
    }
}

macro_rules! checked_text {
    ($(#[$attribute:meta])* $name:ident, $check:path, $pattern:expr) => {
        $(#[$attribute])*
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(try_from = "String", into = "String")]
        #[schemars(extend("pattern" = $pattern))]
        pub struct $name(String);

        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl FromStr for $name {
            type Err = CommandTextError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                $check(value)?;
                Ok(Self(value.to_owned()))
            }
        }

        impl TryFrom<String> for $name {
            type Error = CommandTextError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                $check(&value)?;
                Ok(Self(value))
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

checked_text!(AttachmentId, check_uuid_v7, UUID_V7_PATTERN);
checked_text!(
    /// The Router's UUIDv7 for one body kept by reference in the log's file store (R78).
    BodyBlobId,
    check_uuid_v7,
    UUID_V7_PATTERN
);
checked_text!(
    /// The Router's UUIDv7 for one prompt being sent in pieces (daemon-gateway-tui D18).
    StageId,
    check_uuid_v7,
    UUID_V7_PATTERN
);
checked_text!(
    /// A whole body's SHA-256, as 64 lower-case hex digits.
    Sha256Hex,
    check_sha256_hex,
    SHA256_HEX_PATTERN
);

wire_object! {
    /// Where the full body of a large user message is kept (R78): its blob, type, name, size,
    /// hash and its order among the message's parts. A reader verifies the whole body against
    /// the hash before using it (R79).
    pub struct LargeBodyRef {
        pub blob_id: BodyBlobId,
        pub media_type: String,
        pub name: String,
        pub full_bytes: DecimalCount,
        pub sha256_hex: Sha256Hex,
        pub part_order: u32,
    }
}

wire_string_enum! {
    /// Where a command stands, as its newest receipt event says (R62).
    #[derive(Copy, Hash)]
    pub enum CommandReceiptState {
        Received,
        Queued,
        Paused,
        Resumed,
        Claimed,
        Placed,
        SeenAtAgent,
        Ended,
        FailedBeforeEffect,
        Refused,
        Cancelled,
        PulledBack,
        Expired,
        Retired,
    }
}

wire_string_enum! {
    /// Why the Router refused a command it recorded, or would refuse it. A refusal for a
    /// caller who may not drive or may not see the session is never one of these: it is the
    /// one generic refusal and nothing is written (R70, D43).
    #[derive(Copy, Hash)]
    pub enum CommandRefusalCode {
        /// The request id was used before for other content, target, order or sender (R60).
        RequestIdConflict,
        /// The request id is on record as retired, not admitted (R62).
        RequestRetired,
        /// The request's own time ran out before it was admitted (R60).
        RequestExpired,
        /// A prompt from this sender arrived ahead of an earlier one (R69).
        OutOfOrder,
        /// The idle state the request named is older than A21 (R64).
        StateExpired,
        /// The session changed since the state the request named (R64).
        SessionStateChanged,
        SessionClosed,
        SessionArchived,
        /// A turn is running; steer or queue instead (R64).
        TurnRunning,
        /// No turn is running; send a new prompt (R65).
        NoRunningTurn,
        /// The named turn ended; send a new prompt (R65).
        TurnEnded,
        /// The agent cannot take text mid-turn; queue it instead (R65, R73, R74).
        SteerUnsupported,
        /// The waiting list is at its bound (A20).
        QueueFull,
        /// The named entry's version is not the current one (R67).
        VersionMismatch,
        /// The named turn already ended; the newer turn is untouched (R68).
        TurnAlreadyEnded,
        /// Recording is behind; no new work is admitted for this session (D41).
        RecordingBehind,
        /// A stop is not yet settled; no next turn starts (R68).
        StopNotSettled,
        /// The sender may no longer drive the session (R70).
        PermissionWithdrawn,
        /// The agent cannot fork (R76).
        ForkUnsupported,
        CompactUnsupported,
        SessionEnded,
        /// The Router could not create or keep the copy. A new request may succeed.
        ForkUnavailable,
        /// The agent or Central refused the new session.
        ForkRefused,
        /// No agent can rewind in M4 (R77).
        RewindUnsupported,
        /// An empty title would be made up automatically; name it (R75).
        EmptyTitle,
        /// Only the Router's own title is set; the agent's own rename is not (R73, R75).
        AgentRenameUnsupported,
        /// The prompt carries content or a setting the agent does not take (R73).
        ContentUnsupported,
        /// The prompt is larger than one call carries; send it in pieces (A22).
        PromptTooLarge,
        /// The stage was retired by a stop, a cancel, its expiry, a status question or a
        /// restart, or its pieces do not add up (R61).
        StageRetired,
        /// The pieces' length or hash differ from the manifest (R60).
        StageMismatch,
        /// The exact history could not be restored for the prompt (R64).
        HistoryNotRestored,
        /// A body kept by reference does not match its hash; nothing was delivered (R79).
        BodyHashMismatch,
        /// The named queued entry does not exist.
        UnknownEntry,
    }
}

impl CommandRefusalCode {
    /// The version 1 follower rejects a receipt containing an unknown refusal.
    #[must_use]
    pub const fn known_to_v1(self) -> bool {
        self.v1_mapping().0
    }

    /// The required reason for an older command reader. An operation with
    /// no version-one counterpart must be refused at the outer boundary.
    #[must_use]
    pub const fn for_v1_command(self) -> Option<Self> {
        self.v1_mapping().1
    }

    const fn v1_mapping(self) -> (bool, Option<Self>) {
        match self {
            Self::CompactUnsupported => (false, None),
            Self::SessionClosed | Self::SessionEnded | Self::SessionArchived => {
                (false, Some(Self::HistoryNotRestored))
            }
            Self::ForkUnavailable | Self::ForkRefused => (false, Some(Self::ForkUnsupported)),
            Self::RequestIdConflict
            | Self::RequestRetired
            | Self::RequestExpired
            | Self::OutOfOrder
            | Self::StateExpired
            | Self::SessionStateChanged
            | Self::TurnRunning
            | Self::NoRunningTurn
            | Self::TurnEnded
            | Self::SteerUnsupported
            | Self::QueueFull
            | Self::VersionMismatch
            | Self::TurnAlreadyEnded
            | Self::RecordingBehind
            | Self::StopNotSettled
            | Self::PermissionWithdrawn
            | Self::ForkUnsupported
            | Self::RewindUnsupported
            | Self::EmptyTitle
            | Self::AgentRenameUnsupported
            | Self::ContentUnsupported
            | Self::PromptTooLarge
            | Self::StageRetired
            | Self::StageMismatch
            | Self::HistoryNotRestored
            | Self::BodyHashMismatch
            | Self::UnknownEntry => (true, Some(self)),
        }
    }
}

wire_string_enum! {
    #[derive(Copy)]
    pub enum WaitingReason {
        TurnRunning, StopSettling, AccountSwitching, RecordingBehind, CentralUnavailable, TextUnreadable,
        Stopped, SessionClosed, Restarted, AgentGone, ConfirmNeeded, BehindHeld,
        ContentUnsupported, TextDamaged, SenderMayNotDrive, MayHaveBeenSent,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitingReasonKind {
    Passing,
    NeedsPerson,
    CannotBeSent,
}

impl WaitingReason {
    #[must_use]
    pub const fn kind(self) -> WaitingReasonKind {
        match self {
            Self::TurnRunning
            | Self::AccountSwitching
            | Self::StopSettling
            | Self::RecordingBehind
            | Self::CentralUnavailable
            | Self::TextUnreadable => WaitingReasonKind::Passing,
            Self::Stopped
            | Self::SessionClosed
            | Self::Restarted
            | Self::AgentGone
            | Self::ConfirmNeeded
            | Self::BehindHeld => WaitingReasonKind::NeedsPerson,
            Self::ContentUnsupported
            | Self::TextDamaged
            | Self::SenderMayNotDrive
            | Self::MayHaveBeenSent => WaitingReasonKind::CannotBeSent,
        }
    }
}

wire_object! {
    /// What a reader who may drive the session is told of one receipt event (R71): its
    /// state, the turn it named and, for a refusal, why. Never the prompt itself.
    pub struct CommandReceiptStatus {
        pub state: CommandReceiptState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub turn_id: Option<TurnId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub refusal: Option<CommandRefusalCode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub waiting_reason: Option<WaitingReason>,
    }
}

#[cfg(test)]
#[path = "command_receipt_test.rs"]
mod tests;
