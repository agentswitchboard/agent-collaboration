//! The model a keep-warm override is specific to. A harness names its models
//! loosely (`Claude-Opus-4.5`, ` gpt-5 `), so Central keys overrides by one
//! normalized form: trimmed, ASCII lower-case, 1 to 128 characters, with no
//! whitespace or control character inside.

/// The longest model key Central stores, in characters.
pub const KEEP_WARM_MODEL_KEY_MAX_CHARS: usize = 128;

/// A normalized model id. Two spellings of one model produce the same key.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct KeepWarmModelKey(String);

/// Why a model id cannot be a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeepWarmModelRefusal {
    /// Nothing is left once surrounding whitespace is trimmed.
    Empty,
    /// More than [`KEEP_WARM_MODEL_KEY_MAX_CHARS`] characters.
    TooLong,
    /// Whitespace or a control character inside the id.
    InvalidCharacter,
    /// Stored or wire text that is not already in normalized form.
    NotNormalized,
}

impl KeepWarmModelKey {
    /// The key for a model id as a person or a harness wrote it.
    pub fn normalize(raw: &str) -> Result<Self, KeepWarmModelRefusal> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(KeepWarmModelRefusal::Empty);
        }
        if trimmed.chars().count() > KEEP_WARM_MODEL_KEY_MAX_CHARS {
            return Err(KeepWarmModelRefusal::TooLong);
        }
        if trimmed
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(KeepWarmModelRefusal::InvalidCharacter);
        }
        Ok(Self(trimmed.to_ascii_lowercase()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::str::FromStr for KeepWarmModelKey {
    type Err = KeepWarmModelRefusal;

    /// Accepts only text already in normalized form, as stored rows and the
    /// wire carry it; anything else is refused, never rewritten.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let key = Self::normalize(text)?;
        if key.0 == text {
            Ok(key)
        } else {
            Err(KeepWarmModelRefusal::NotNormalized)
        }
    }
}

#[cfg(test)]
#[path = "keep_warm_model_test.rs"]
mod tests;
