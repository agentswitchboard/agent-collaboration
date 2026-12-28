//! How every session read call ends, and the one reply envelope the session-targeted calls share.
//!
//! A refusal is structurally empty: it carries no address, reason or position, so a
//! nonexistent, unauthorized, revoked, local-only, malformed or unsupported-version
//! request is answered with the same bytes.

use std::num::NonZeroU32;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use switchboard_session_payloads::BoundedText;
use workspace_ids::{MachineId, RequestId, SessionReadAddress};

use crate::object_reader::{deserialize_object, wire_enum, wire_object, wire_string_enum};

wire_string_enum! {
    /// Why an authorized reader must take a fresh cut instead of continuing.
    pub enum StartAgainReason {
        /// The page pin passed its fixed expiry.
        PinExpired,
        /// The session history the reader named was replaced.
        HistoryReplaced,
        /// The in-memory run the reader's position belongs to has ended.
        RunRestarted,
        /// The session moved to another attachment generation.
        AttachmentChanged,
        /// The Router never issued the position the reader named in this history.
        PositionUnknown,
    }
}

wire_string_enum! {
    /// Why an authorized read cannot be answered now; the reader may retry later.
    pub enum UnavailableReason {
        /// The Router is repairing its saved session log and serves no reads until it finishes.
        Recovering,
        /// The saved session log cannot be read.
        StoreUnavailable,
        /// The Router cannot check the caller's standing with the authority right now.
        AuthorityUnavailable,
    }
}

wire_enum! {
    /// How an authorized, session-targeted read ended. Each carries the full read address.
    pub enum AuthorizedSessionEnding {
        Success { address: SessionReadAddress },
        StartAgain { address: SessionReadAddress, reason: StartAgainReason },
        Unavailable { address: SessionReadAddress, reason: UnavailableReason },
        CancelledOrTimedOut { address: SessionReadAddress },
    }
}

wire_enum! {
    /// How a session-targeted read ended. `Refused` says nothing about the session.
    pub enum SessionReadEnding {
        Refused,
        Authorized { ending: AuthorizedSessionEnding },
    }
}

wire_enum! {
    /// How a machine-wide or not-yet-targeted read ended. It never names a session.
    pub enum MachineReadEnding {
        Success,
        Refused,
        Unavailable { machine_id: MachineId, reason: UnavailableReason },
        CancelledOrTimedOut { machine_id: MachineId },
    }
}

wire_enum! {
    /// An authorized request that named something inside the session the Router cannot answer.
    pub enum SessionTargetError {
        /// The first item the page must hold does not fit the caller's byte budget.
        ItemTooLarge { needed_bytes: NonZeroU32 },
        /// The search hit's item was removed, or its history replaced, since the search.
        HitExpired,
    }
}

wire_string_enum! {
    /// Whether a waiting prompt runs when its turn comes, or waits until someone acts.
    pub enum WaitingPromptState {
        /// It runs, first in first out, when the running turn ends (R66).
        Queued,
        /// It waits until someone sends it or resumes the queue: after a stop (D37), after a
        /// restart (D35), or while Central cannot be asked (R70).
        Paused,
        CannotBeSent,
        MayHaveBeenSent,
    }
}

wire_object! {
    /// A prompt waiting in the session's queue, with the id and version a change must name
    /// (R58, R67, R72). Read from the log at the same cut as the reply it rides in.
    pub struct WaitingPromptSummary {
        pub request_id: RequestId,
        pub version: NonZeroU32,
        pub order: NonZeroU32,
        pub state: WaitingPromptState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub reason: Option<switchboard_session_payloads::WaitingReason>,
        pub preview: BoundedText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub display_alias: Option<String>,
    }
}

/// The reply to a session-targeted read call carrying the body type `Body`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SessionCallResponse<Body> {
    /// The call was answered for this address.
    Ok {
        address: SessionReadAddress,
        waiting_prompts: Vec<WaitingPromptSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unreadable_waiting: Option<NonZeroU32>,
        body: Body,
    },
    /// The call was authorized but named something inside the session the Router cannot answer.
    TargetError {
        address: SessionReadAddress,
        error: SessionTargetError,
    },
    /// The session-targeted call ended without a body.
    Ending { ending: SessionReadEnding },
    /// The call ended before the Router looked the session up.
    PreTargetEnding { ending: MachineReadEnding },
}

impl<'de, Body: Deserialize<'de>> Deserialize<'de> for SessionCallResponse<Body> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum Wire<Body> {
            Ok {
                address: SessionReadAddress,
                waiting_prompts: Vec<WaitingPromptSummary>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                unreadable_waiting: Option<NonZeroU32>,
                body: Body,
            },
            TargetError {
                address: SessionReadAddress,
                error: SessionTargetError,
            },
            Ending {
                ending: SessionReadEnding,
            },
            PreTargetEnding {
                ending: MachineReadEnding,
            },
        }

        Ok(match deserialize_object(deserializer)? {
            Wire::Ok {
                address,
                waiting_prompts,
                unreadable_waiting,
                body,
            } => Self::Ok {
                address,
                waiting_prompts,
                unreadable_waiting,
                body,
            },
            Wire::TargetError { address, error } => Self::TargetError { address, error },
            Wire::Ending { ending } => Self::Ending { ending },
            Wire::PreTargetEnding { ending } => Self::PreTargetEnding { ending },
        })
    }
}
