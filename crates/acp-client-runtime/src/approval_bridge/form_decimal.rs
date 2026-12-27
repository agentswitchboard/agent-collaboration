//! Exact ASCII decimal parsing, ordering, display, and lossless JSON number encoding
//! for ACP form elicitation bounds and person answers.

use std::{cmp::Ordering, fmt};

/// Normalized exact decimal value. Zero is always non-negative (`negative == false`,
/// `whole == "0"`, `fraction == ""`), so `-0`, `-0.0`, `0`, and `0.00` compare equal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ExactDecimal {
    negative: bool,
    whole: String,
    fraction: String,
}

/// Why an exact decimal could not be encoded as the target JSON number kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NumberEncodeError {
    IntegerOutOfRange,
    NonFiniteFloat,
}

impl ExactDecimal {
    /// Parses a decimal spelling (`[-]<digits>[.<digits>]`) without rounding or overflow.
    #[must_use]
    pub(crate) fn parse(spelling: &str) -> Option<Self> {
        let (negative, unsigned) = match spelling.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, spelling),
        };
        let (whole_raw, fraction_raw) = match unsigned.split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (unsigned, None),
        };
        if !is_ascii_digits(whole_raw) {
            return None;
        }
        if let Some(fraction) = fraction_raw
            && !is_ascii_digits(fraction)
        {
            return None;
        }
        let whole_trimmed = whole_raw.trim_start_matches('0');
        let whole = if whole_trimmed.is_empty() {
            "0".to_owned()
        } else {
            whole_trimmed.to_owned()
        };
        let fraction = fraction_raw
            .map(|raw| raw.trim_end_matches('0').to_owned())
            .unwrap_or_default();
        let negative = negative && !(whole == "0" && fraction.is_empty());
        Some(Self {
            negative,
            whole,
            fraction,
        })
    }

    /// Exact decimal for an `i64`, including `i64::MIN` and values above `2^53`.
    #[must_use]
    pub(crate) fn from_i64(value: i64) -> Self {
        Self {
            negative: value < 0,
            whole: value.unsigned_abs().to_string(),
            fraction: String::new(),
        }
    }

    /// Shortest decimal spelling for a finite `f64` (so `0.1_f64` becomes `"0.1"`
    /// and `-0.0_f64` normalizes to `"0"`). Returns `None` for NaN or infinity.
    #[must_use]
    pub(crate) fn from_finite_f64(value: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        if value == 0.0 {
            return Some(Self {
                negative: false,
                whole: "0".to_owned(),
                fraction: String::new(),
            });
        }
        Self::parse(&value.to_string())
    }

    #[must_use]
    pub(crate) const fn is_whole(&self) -> bool {
        self.fraction.is_empty()
    }

    #[must_use]
    pub(crate) fn is_zero(&self) -> bool {
        !self.negative && self.whole == "0" && self.fraction.is_empty()
    }

    #[must_use]
    pub(crate) fn to_i64(&self) -> Option<i64> {
        if !self.is_whole() {
            return None;
        }
        self.to_string().parse::<i64>().ok()
    }

    #[must_use]
    pub(crate) fn to_u64(&self) -> Option<u64> {
        if !self.is_whole() || self.negative {
            return None;
        }
        self.whole.parse::<u64>().ok()
    }

    /// Encodes this decimal as a `serde_json::Number`:
    /// - For an integer field, produces an exact JSON integer (`i64`, matching ACP's
    ///   `ElicitationContentValue::Integer(i64)`), failing rather than rounding if it
    ///   exceeds `i64`.
    /// - For a number field, uses exact `i64`/`u64` whenever the value is a whole number
    ///   in range (preserving e.g. `9007199254740993`), and otherwise parses to a finite
    ///   `f64` (preserving shortest decimals like `0.1`).
    pub(crate) fn to_json_number(
        &self,
        raw_spelling: &str,
        is_integer: bool,
    ) -> Result<serde_json::Number, NumberEncodeError> {
        if is_integer {
            return self
                .to_i64()
                .map(serde_json::Number::from)
                .ok_or(NumberEncodeError::IntegerOutOfRange);
        }
        if self.is_zero() {
            return Ok(serde_json::Number::from(0_u64));
        }
        if self.is_whole() {
            if let Some(signed) = self.to_i64() {
                return Ok(serde_json::Number::from(signed));
            }
            if let Some(unsigned) = self.to_u64() {
                return Ok(serde_json::Number::from(unsigned));
            }
        }
        raw_spelling
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .ok_or(NumberEncodeError::NonFiniteFloat)
    }

    fn cmp_magnitude(&self, other: &Self) -> Ordering {
        self.whole
            .len()
            .cmp(&other.whole.len())
            .then_with(|| self.whole.cmp(&other.whole))
            .then_with(|| self.fraction.cmp(&other.fraction))
    }
}

impl fmt::Display for ExactDecimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.negative {
            f.write_str("-")?;
        }
        f.write_str(&self.whole)?;
        if !self.fraction.is_empty() {
            f.write_str(".")?;
            f.write_str(&self.fraction)?;
        }
        Ok(())
    }
}

impl PartialOrd for ExactDecimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ExactDecimal {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => self.cmp_magnitude(other),
            (true, true) => other.cmp_magnitude(self),
        }
    }
}

fn is_ascii_digits(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
#[path = "form_decimal_test.rs"]
mod tests;
