//! Exact decimal text for a Router-issued epoch or position.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// The position parser returns this when text cannot represent a Router-issued epoch or position.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum DecimalPositionError {
    #[error("decimal text is empty")]
    Empty,
    #[error("decimal text must contain only ASCII digits")]
    NonDecimal,
    #[error("decimal text has a leading zero")]
    LeadingZero,
    #[error("decimal text exceeds the maximum u64 value")]
    OutOfRange,
}

fn parse_decimal(value: &str) -> Result<u64, DecimalPositionError> {
    if value.is_empty() {
        return Err(DecimalPositionError::Empty);
    }
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(DecimalPositionError::NonDecimal);
    }
    if value.len() > 1 && value.starts_with('0') {
        return Err(DecimalPositionError::LeadingZero);
    }
    value.parse().map_err(|_| DecimalPositionError::OutOfRange)
}

// The schema accepts exactly the texts the reader accepts: canonical decimal digits of a u64.
// Same construction as `switchboard-session-payloads`' `DecimalCount`, whose builder is private.
fn canonical_u64_decimal_pattern() -> String {
    let maximum = u64::MAX.to_string();
    // All shorter canonical values fit; full-length alternatives either equal
    // the maximum or first differ at a digit that is smaller.
    let mut alternatives = vec![
        "0".to_owned(),
        format!("[1-9][0-9]{{0,{}}}", maximum.len() - 2),
    ];
    let mut prefix = String::new();
    for (index, ceiling) in maximum.bytes().enumerate() {
        let floor = if index == 0 { b'1' } else { b'0' };
        if ceiling > floor {
            let lower = char::from(floor);
            let upper = char::from(ceiling - 1);
            let digit = if lower == upper {
                lower.to_string()
            } else {
                format!("[{lower}-{upper}]")
            };
            let remaining = maximum.len() - index - 1;
            alternatives.push(format!("{prefix}{digit}[0-9]{{{remaining}}}"));
        }
        prefix.push(char::from(ceiling));
    }
    alternatives.push(maximum);
    format!(r"^(?:{})$(?![\s\S])", alternatives.join("|"))
}

macro_rules! decimal_position_number {
    ($(#[$attribute:meta])* $name:ident) => {
        $(#[$attribute])*
        #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(try_from = "String", into = "String")]
        #[schemars(extend("pattern" = canonical_u64_decimal_pattern(), "maxLength" = 20))]
        pub struct $name(u64);

        impl $name {
            /// Returns the exact supplied number.
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }
        }

        impl FromStr for $name {
            type Err = DecimalPositionError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                parse_decimal(value).map(Self)
            }
        }

        impl TryFrom<String> for $name {
            type Error = DecimalPositionError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                value.parse()
            }
        }

        impl From<u64> for $name {
            fn from(value: u64) -> Self {
                Self(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0.to_string()
            }
        }
    };
}

decimal_position_number!(
    /// The issuing Router's epoch for the history to which a watch position belongs.
    HistoryEpoch
);
decimal_position_number!(
    /// The issuing Router's exact position within the history of a session.
    IssuedPosition
);
