//! Negotiated Mac wire vocabulary and egress reader selection.
//!
//! Every frame Central sends to a Mac passes through `encode_central_egress`,
//! which adapts frames for `EgressReader::Mac(vocabulary)` before checking the
//! egress byte budget. Person links (`EgressReader::Person`) are sent unchanged.

#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

#[path = "mac_vocabulary/downgrade_v7.rs"]
mod below_seven;
#[path = "mac_vocabulary_downgrade_v3.rs"]
mod below_three;
#[path = "mac_vocabulary_downgrade.rs"]
mod downgrade;
#[path = "vocabulary/mac_vocabulary_schedule_compatibility.rs"]
mod schedule_compatibility;
#[path = "vocabulary/mac_vocabulary_wake_compatibility.rs"]
mod wake_compatibility;

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::LinkFrame;

/// HTTP upgrade request header carrying the Mac's wire vocabulary number.
pub const MAC_VOCABULARY_HEADER: &str = "x-switchboard-mac-vocabulary";

/// How new a Mac's `ToRouter` wire vocabulary is.
///
/// `0` is what `v0.1.256` reads. Increment `CURRENT` by one on the first
/// release that adds a word or field to a frame towards a Mac, store the new
/// snapshot under `snapshots/mac-vocabulary-<N>.json`, and add downgrade rules
/// in `mac_vocabulary_downgrade.rs` for every older number.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(transparent)]
pub struct MacVocabulary(u16);

impl MacVocabulary {
    /// What `v0.1.256` Macs can read.
    pub const V0: Self = Self(0);
    /// What `v0.1.257` Macs can read (adds closed-session words and replies).
    pub const V1: Self = Self(1);
    pub const V2: Self = Self(2);
    pub const V3: Self = Self(3);
    pub const V5: Self = Self(5);
    pub const V6: Self = Self(6);
    pub const V7: Self = Self(7);
    pub const V8: Self = Self(8);
    /// The newest Mac vocabulary this Central knows.
    pub const CURRENT: Self = Self::V8;

    /// Build a vocabulary from a known number (clamped to [`Self::CURRENT`]).
    #[must_use]
    pub const fn new(number: u16) -> Self {
        if number <= Self::CURRENT.0 {
            Self(number)
        } else {
            Self::CURRENT
        }
    }

    #[must_use]
    pub const fn number(self) -> u16 {
        self.0
    }

    #[must_use]
    pub const fn is_zero(&self) -> bool {
        self.0 == 0
    }

    /// Header value sent by a Mac on `/link` upgrade.
    #[must_use]
    pub fn header_value(self) -> String {
        self.0.to_string()
    }

    /// Shared reader for both Tokio and Cloudflare hosts over every header value
    /// received for [`MAC_VOCABULARY_HEADER`].
    ///
    /// Accepts strictly one header value consisting solely of ASCII digits
    /// `0..=9`, clamped to [`Self::CURRENT`] (including values too long for
    /// `u16`). Anything else — missing, empty, signed, padded, non-digit, or
    /// repeated headers (including Cloudflare's comma-joined `"1, 1"`) — reads
    /// as [`Self::V0`].
    #[must_use]
    pub fn from_header_values(values: &[&str]) -> Self {
        let [raw] = values else {
            return Self::V0;
        };
        if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
            return Self::V0;
        }
        match raw.parse::<u16>() {
            Ok(number) => Self::new(number),
            // Non-empty ASCII digits that overflow u16 exceed u16::MAX >= CURRENT.
            Err(_) => Self::CURRENT,
        }
    }
}

/// Who reads an outbound Central frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EgressReader {
    /// A Mac connection with its negotiated vocabulary number.
    Mac(MacVocabulary),
    /// A person connection (`/ws/web` or `/ws/cli`); frames are sent unchanged.
    Person,
}

pub(crate) fn adapt_for_reader<'a>(
    frame: &'a LinkFrame,
    reader: EgressReader,
) -> Result<Cow<'a, LinkFrame>, crate::ProtocolError> {
    let EgressReader::Mac(vocabulary) = reader else {
        return Ok(Cow::Borrowed(frame));
    };
    let mut current = Cow::Borrowed(frame);
    if vocabulary < MacVocabulary::V8
        && let LinkFrame::Data(crate::DataFrame::CentralCallReply { result, .. }) = frame
        && matches!(
            result.as_ref(),
            crate::TypedCallResult::Answered {
                reply: crate::CentralCallReply::PromoteEphemeralSession(_)
            }
        )
    {
        return Err(crate::ProtocolError::VocabularyTooOld {
            required: 8,
            reader: vocabulary.number(),
        });
    }
    if vocabulary < MacVocabulary::V8
        && let LinkFrame::Data(data) = frame
    {
        schedule_compatibility::check(data, vocabulary.number())?;
        if let Some(adapted) = wake_compatibility::older_wake_reply(data, vocabulary.number())? {
            current = Cow::Owned(LinkFrame::Data(adapted));
        }
    }
    if vocabulary < MacVocabulary::V7
        && let LinkFrame::Data(data) = current.as_ref()
        && let Some(adapted) = below_seven::adapt_data_frame_below_7(data, vocabulary.number())?
    {
        current = Cow::Owned(LinkFrame::Data(adapted));
    }
    if vocabulary < MacVocabulary::V6
        && let LinkFrame::Data(crate::DataFrame::CallMac { request, .. }) = current.as_ref()
        && matches!(request.as_ref(), crate::MacCall::MachineChangeNotice(_))
    {
        return Err(crate::ProtocolError::VocabularyTooOld {
            required: 6,
            reader: vocabulary.number(),
        });
    }
    if vocabulary < MacVocabulary::V3
        && let LinkFrame::Data(data) = current.as_ref()
        && let Some(adapted) = below_three::adapt_data_frame_below_3(data, vocabulary.number())?
    {
        current = Cow::Owned(LinkFrame::Data(adapted));
    }
    if let Some(older) = downgrade::adapt_link_frame(&current, vocabulary) {
        return Ok(Cow::Owned(older));
    }
    Ok(current)
}

#[cfg(test)]
#[path = "mac_vocabulary_schema_test.rs"]
mod schema_tests;

#[cfg(test)]
#[path = "mac_vocabulary_downgrade_test.rs"]
mod downgrade_tests;

#[cfg(test)]
#[path = "mac_vocabulary_v2_downgrade_test.rs"]
mod v2_downgrade_tests;
