use crate::approval_wire_codec::approval_wire_record;
use serde::{Deserialize, Serialize};

pub const TITLE_MAX_CHARACTERS: usize = 200;
pub const DESCRIPTION_MAX_CHARACTERS: usize = 2_000;
pub const SUBJECT_MAX_CHARACTERS: usize = 500;
pub const LABEL_MAX_CHARACTERS: usize = 200;
/// Exact reader limits enforced by shipped `v0.1.256` and `v0.1.257` Macs.
pub const OLDER_MAC_TITLE_MAX_CHARACTERS: usize = TITLE_MAX_CHARACTERS;
pub const OLDER_MAC_DESCRIPTION_MAX_CHARACTERS: usize = DESCRIPTION_MAX_CHARACTERS;
pub const OLDER_MAC_LABEL_MAX_CHARACTERS: usize = LABEL_MAX_CHARACTERS;
pub const OLDER_MAC_MAX_OPTION_ORDINAL: u8 = 16;
pub const OLDER_MAC_MAX_OFFERED_OPTIONS: usize = OLDER_MAC_MAX_OPTION_ORDINAL as usize;
pub const OLDER_MAC_MAX_FIELD_ORDINAL: u8 = 32;
pub const OLDER_MAC_MAX_QUESTION_FIELDS: usize = OLDER_MAC_MAX_FIELD_ORDINAL as usize;

pub(crate) fn chars_within(text: &str, maximum: usize) -> bool {
    text.chars().take(maximum + 1).count() <= maximum
}
/// How long an approval request waits for an answer.
pub const APPROVAL_WINDOW_HOURS: i64 = 1;

/// Maximum encoded JSON size of an approval offer (`D204`).
///
/// Central's WebSocket links close with `1009` (`MessageTooBig`) on any text
/// frame over 1 MiB (`1,048,576` bytes). Subtracting 8 KiB leaves room for the
/// 14-byte masked WebSocket header, the 4 KiB link/RPC envelope budget
/// (`APPROVAL_PAGE_BODY_BUDGET_BYTES`), and the largest `RequestView` +
/// `ApprovalListReply::Page` wrapper around a single offer.
pub const APPROVAL_OFFER_MAX_BYTES: usize = 1024 * 1024 - 8 * 1024;

/// Maximum encoded JSON size of one [`crate::QuestionAnswer`] (`D204`).
///
/// A question and its answer appear together in an ended `RequestView` and in
/// `ApprovalListReply`, so this share is reserved out of
/// [`APPROVAL_OFFER_MAX_BYTES`] to keep every answered question listable for
/// its full 60-day retention window.
pub const QUESTION_ANSWER_MAX_BYTES: usize = 128 * 1024;

/// Maximum encoded JSON size of one [`crate::QuestionOffer`] (`D204`):
/// [`APPROVAL_OFFER_MAX_BYTES`] less the [`QUESTION_ANSWER_MAX_BYTES`] reserved
/// for its answer.
pub const QUESTION_OFFER_MAX_BYTES: usize = APPROVAL_OFFER_MAX_BYTES - QUESTION_ANSWER_MAX_BYTES;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("approval offer is {bytes} encoded JSON bytes, exceeding the {maximum}-byte limit")]
pub struct ApprovalOfferTooLarge {
    pub bytes: usize,
    pub maximum: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("question answer is {bytes} encoded JSON bytes, exceeding the {maximum}-byte limit")]
pub struct QuestionAnswerTooLarge {
    pub bytes: usize,
    pub maximum: usize,
}

pub(crate) fn encoded_json_bytes(value: &impl Serialize) -> usize {
    serde_json::to_vec(value)
        .map(|encoded| encoded.len())
        .unwrap_or(usize::MAX)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InvalidApprovalText {
    #[error("{field} cannot be empty")]
    Empty { field: &'static str },
    #[error("{field} exceeds {maximum} characters")]
    TooLong { field: &'static str, maximum: usize },
}

fn validate_text(
    value: &str,
    field: &'static str,
    maximum: Option<usize>,
    nonempty: bool,
) -> Result<(), InvalidApprovalText> {
    if nonempty && value.is_empty() {
        return Err(InvalidApprovalText::Empty { field });
    }
    if let Some(maximum) = maximum
        && value.chars().take(maximum + 1).count() > maximum
    {
        return Err(InvalidApprovalText::TooLong { field, maximum });
    }
    Ok(())
}

macro_rules! approval_text {
    ($name:ident, $maximum:expr, $nonempty:expr) => {
        #[derive(
            Clone,
            Debug,
            Eq,
            Hash,
            Ord,
            PartialEq,
            PartialOrd,
            Serialize,
            Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(try_from = "String", into = "String")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, InvalidApprovalText> {
                Self::try_from(value.into())
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidApprovalText;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                validate_text(&value, stringify!($name), $maximum, $nonempty)?;
                Ok(Self(value))
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

approval_text!(Title, Some(TITLE_MAX_CHARACTERS), false);
approval_text!(Description, None, false);
approval_text!(Subject, Some(SUBJECT_MAX_CHARACTERS), false);
approval_text!(Label, None, false);
const MAX_OPTION_ORDINAL: u8 = u8::MAX;
const MAX_FIELD_ORDINAL: u8 = u8::MAX;
pub const MAX_OFFERED_OPTIONS: usize = MAX_OPTION_ORDINAL as usize;
pub const MAX_QUESTION_FIELDS: usize = MAX_FIELD_ORDINAL as usize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("approval ordinal {value} must be between 1 and {maximum}")]
pub struct InvalidApprovalOrdinal {
    value: u8,
    maximum: u8,
}

macro_rules! approval_ordinal {
    ($name:ident, $maximum:expr) => {
        #[derive(
            Clone,
            Debug,
            Eq,
            Hash,
            Ord,
            PartialEq,
            PartialOrd,
            Serialize,
            Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(try_from = "u8", into = "u8")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        pub struct $name(u8);

        impl $name {
            pub fn new(value: u8) -> Result<Self, InvalidApprovalOrdinal> {
                Self::try_from(value)
            }

            #[must_use]
            pub const fn get(&self) -> u8 {
                self.0
            }
        }

        impl TryFrom<u8> for $name {
            type Error = InvalidApprovalOrdinal;

            fn try_from(value: u8) -> Result<Self, Self::Error> {
                if (1..=$maximum).contains(&value) {
                    Ok(Self(value))
                } else {
                    Err(InvalidApprovalOrdinal {
                        value,
                        maximum: $maximum,
                    })
                }
            }
        }

        impl From<$name> for u8 {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

approval_ordinal!(OfferedOptionId, MAX_OPTION_ORDINAL);
approval_ordinal!(QuestionFieldId, MAX_FIELD_ORDINAL);

pub type CentralTime = chrono::DateTime<chrono::Utc>;

approval_wire_record! {
    [deny_unknown_fields]
    #[derive(Clone, Copy, Debug, Eq, PartialEq, schemars::JsonSchema)]
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    struct ApprovalWindowFields {
        raised_at: CentralTime,
        deadline: CentralTime,
    }
}

/// The immutable first-save time and exact one-hour deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "ApprovalWindowFields", into = "ApprovalWindowFields")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ApprovalWindow(ApprovalWindowFields);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InvalidApprovalWindow {
    #[error("the one-hour approval deadline is out of range")]
    DeadlineOutOfRange,
    #[error("the approval deadline must be exactly one hour after first save")]
    DeadlineMismatch,
}

impl ApprovalWindow {
    pub fn from_first_save(raised_at: CentralTime) -> Result<Self, InvalidApprovalWindow> {
        let deadline = raised_at
            .checked_add_signed(chrono::Duration::hours(APPROVAL_WINDOW_HOURS))
            .ok_or(InvalidApprovalWindow::DeadlineOutOfRange)?;
        Ok(Self(ApprovalWindowFields {
            raised_at,
            deadline,
        }))
    }

    pub fn new(
        raised_at: CentralTime,
        deadline: CentralTime,
    ) -> Result<Self, InvalidApprovalWindow> {
        let window = Self::from_first_save(raised_at)?;
        if window.deadline() == deadline {
            Ok(window)
        } else {
            Err(InvalidApprovalWindow::DeadlineMismatch)
        }
    }

    #[must_use]
    pub const fn raised_at(self) -> CentralTime {
        self.0.raised_at
    }

    #[must_use]
    pub const fn deadline(self) -> CentralTime {
        self.0.deadline
    }
}

impl TryFrom<ApprovalWindowFields> for ApprovalWindow {
    type Error = InvalidApprovalWindow;

    fn try_from(fields: ApprovalWindowFields) -> Result<Self, Self::Error> {
        Self::new(fields.raised_at, fields.deadline)
    }
}

impl From<ApprovalWindow> for ApprovalWindowFields {
    fn from(window: ApprovalWindow) -> Self {
        window.0
    }
}

/// An exact ASCII decimal spelling. The wire transports the string unchanged.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct QuestionNumber(String);

pub const MAX_QUESTION_NUMBER_LENGTH: usize = 40;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InvalidQuestionNumber {
    #[error("a question number can contain at most {MAX_QUESTION_NUMBER_LENGTH} characters")]
    TooLong,
    #[error("a question number must use the approved decimal spelling")]
    InvalidSpelling,
}

impl QuestionNumber {
    pub fn new(spelling: impl Into<String>) -> Result<Self, InvalidQuestionNumber> {
        Self::try_from(spelling.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for QuestionNumber {
    type Error = InvalidQuestionNumber;

    fn try_from(spelling: String) -> Result<Self, Self::Error> {
        if spelling.len() > MAX_QUESTION_NUMBER_LENGTH {
            return Err(InvalidQuestionNumber::TooLong);
        }
        let digits = spelling.strip_prefix('-').unwrap_or(&spelling);
        let (whole, fraction) = match digits.split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (digits, None),
        };
        if spelling == "-0"
            || !is_decimal_digits(whole)
            || (whole.starts_with('0') && whole.len() > 1)
            || fraction.is_some_and(|fraction| !is_decimal_digits(fraction))
        {
            return Err(InvalidQuestionNumber::InvalidSpelling);
        }
        Ok(Self(spelling))
    }
}

impl From<QuestionNumber> for String {
    fn from(value: QuestionNumber) -> Self {
        value.0
    }
}

fn is_decimal_digits(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|digit| digit.is_ascii_digit())
}
