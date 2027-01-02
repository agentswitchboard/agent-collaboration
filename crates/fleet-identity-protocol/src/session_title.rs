//! A session's display title as its Router projects it to central
//! (`sessions/DEL-22`, R57), and the ordered update that changes it.
//!
//! Titles are ordered per attachment: the Router numbers each update of one
//! session's title with a [`TitleSequence`], and central stores an update only
//! when its number is greater than the stored one, on the session's current
//! attachment. A registration's title is stored at [`TitleSequence::ZERO`], and
//! a reattachment to another Router resets the stored number to zero.

use crate::AttachmentGeneration;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize};
use std::borrow::Cow;
use workspace_ids::CentralSessionId;

/// The most UTF-8 bytes one title may carry (R57; R32's display cap).
pub const SESSION_TITLE_MAX_BYTES: usize = 1024;

/// A session title: 1 to [`SESSION_TITLE_MAX_BYTES`] UTF-8 bytes without NUL.
/// An oversized title is refused with [`SessionTitleError::TooLong`], never
/// shortened.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(extend("minLength" = 1, "x-maxUtf8Bytes" = 1024, "pattern" = r"^[^\u0000]+$"))]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct SessionTitle(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionTitleError {
    #[error("a session title must not be empty")]
    Empty,
    #[error("a session title must be at most 1024 UTF-8 bytes")]
    TooLong,
    #[error("a session title must not contain NUL")]
    ContainsNul,
}

impl SessionTitle {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SessionTitle {
    type Error = SessionTitleError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() {
            Err(SessionTitleError::Empty)
        } else if value.len() > SESSION_TITLE_MAX_BYTES {
            Err(SessionTitleError::TooLong)
        } else if value.contains('\0') {
            Err(SessionTitleError::ContainsNul)
        } else {
            Ok(Self(value))
        }
    }
}

impl std::str::FromStr for SessionTitle {
    type Err = SessionTitleError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value.to_owned())
    }
}

impl From<SessionTitle> for String {
    fn from(title: SessionTitle) -> Self {
        title.0
    }
}

/// The order of one session's title updates within one attachment: a
/// non-negative exact JSON integer (0..=2^53-1).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize)]
#[serde(transparent)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct TitleSequence(
    #[cfg_attr(
        all(feature = "wire-export", not(target_arch = "wasm32")),
        specta(type = specta_typescript::Number)
    )]
    u64,
);

impl TitleSequence {
    /// The number a registration's title, or a fresh attachment, starts at.
    pub const ZERO: Self = Self(0);
    pub const MAX: u64 = 9_007_199_254_740_991;

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    #[must_use]
    pub const fn as_i64(self) -> i64 {
        self.0.cast_signed()
    }

    /// The number after this one, or `None` at the largest.
    #[must_use]
    pub const fn next(self) -> Option<Self> {
        if self.0 < Self::MAX {
            Some(Self(self.0 + 1))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("a title sequence must be an exact JSON integer in 0..=2^53-1")]
pub struct InvalidTitleSequence;

impl TryFrom<u64> for TitleSequence {
    type Error = InvalidTitleSequence;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        (value <= Self::MAX)
            .then_some(Self(value))
            .ok_or(InvalidTitleSequence)
    }
}

impl TryFrom<i64> for TitleSequence {
    type Error = InvalidTitleSequence;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        u64::try_from(value)
            .map_err(|_| InvalidTitleSequence)
            .and_then(Self::try_from)
    }
}

impl<'de> Deserialize<'de> for TitleSequence {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        Self::try_from(u64::deserialize(decoder)?).map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for TitleSequence {
    fn schema_name() -> Cow<'static, str> {
        "TitleSequence".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({"type":"integer","minimum":0,"maximum":9007199254740991_u64})
    }
}

named_wire_record! {
    /// A Router's update of one of its sessions' titles. The machine and
    /// enrollment come from the authenticated link; the session must be
    /// attached to them at `attachment_generation`.
    pub struct UpdateSessionTitle as "UpdateSessionTitle"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub session_id: CentralSessionId,
        pub attachment_generation: AttachmentGeneration,
        pub title_seq: TitleSequence,
        pub title: SessionTitle,
        /// Absent metadata leaves the previous value intact.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub working_folder: Option<crate::SessionWorkingFolder>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub summary: Option<crate::SessionSummaryText>,
    }
}

named_wire_record! {
    pub enum UpdateSessionTitleReply as "UpdateSessionTitleReply"
    [tag = "result", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        /// Central stored the title at `title_seq`.
        Applied { title_seq: TitleSequence },
        /// Central already holds a title numbered `current_title_seq` or
        /// later, and changed nothing. A Router whose rejected title is still
        /// its newest sends it again numbered after `current_title_seq`; one
        /// that has a newer title already discards the rejected one.
        StaleTitleSeq { current_title_seq: TitleSequence },
        /// The session is attached to this machine under another enrollment
        /// or attachment generation; nothing changed.
        AttachmentSuperseded {},
        /// The session has ended or its enrollment ended; nothing changed.
        SessionEnded {},
        /// This machine holds no such session, including one that moved to
        /// another machine; nothing changed.
        NoSuchSession {},
    }
}

#[cfg(test)]
#[path = "session_title_test.rs"]
mod tests;
