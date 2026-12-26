//! Negotiated Mac wire vocabulary and egress reader selection.
//!
//! Every frame Central sends to a Mac passes through `encode_central_egress`,
//! which adapts frames for `EgressReader::Mac(vocabulary)` before checking the
//! egress byte budget. Person links (`EgressReader::Person`) are sent unchanged.

#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

#[path = "mac_vocabulary_downgrade.rs"]
mod downgrade;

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
    /// The newest Mac vocabulary this Central knows.
    pub const CURRENT: Self = Self(1);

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

    #[cfg_attr(
        target_pointer_width = "64",
        expect(
            clippy::trivially_copy_pass_by_ref,
            reason = "Serde calls skip_serializing_if with a field reference"
        )
    )]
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
) -> Cow<'a, LinkFrame> {
    match reader {
        EgressReader::Person => Cow::Borrowed(frame),
        EgressReader::Mac(vocabulary) if vocabulary >= MacVocabulary::CURRENT => {
            Cow::Borrowed(frame)
        }
        EgressReader::Mac(vocabulary) => match downgrade::adapt_link_frame(frame, vocabulary) {
            Some(adapted) => Cow::Owned(adapted),
            None => Cow::Borrowed(frame),
        },
    }
}

#[cfg(test)]
#[path = "mac_vocabulary_schema_test.rs"]
mod schema_tests;

#[cfg(test)]
#[path = "mac_vocabulary_downgrade_test.rs"]
mod downgrade_tests;
