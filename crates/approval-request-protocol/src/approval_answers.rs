use serde::{Deserialize, Serialize};

use crate::approval_values::{
    OfferedOptionId, QUESTION_ANSWER_MAX_BYTES, QuestionAnswerTooLarge, QuestionFieldId,
    QuestionNumber, encoded_json_bytes,
};
use crate::approval_wire_codec::{approval_wire_record, approval_wire_union};

approval_wire_union! {
/// The two answer kinds a parent session can send or receive.
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum ProviderAnswer {
    Approval { option_id: OfferedOptionId },
    Question { answer: QuestionAnswer },
}
}

impl From<ProviderAnswer> for Answer {
    fn from(answer: ProviderAnswer) -> Self {
        match answer {
            ProviderAnswer::Approval { option_id } => Self::Approval { option_id },
            ProviderAnswer::Question { answer } => Self::Question { answer },
        }
    }
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum Answer {
    Approval { option_id: OfferedOptionId },
    Question { answer: QuestionAnswer },
}
}

impl Answer {
    /// Checks that a newly submitted answer fits within [`QUESTION_ANSWER_MAX_BYTES`].
    pub fn check_new_size(&self) -> Result<(), QuestionAnswerTooLarge> {
        match self {
            Self::Approval { .. } => Ok(()),
            Self::Question { answer } => answer.check_new_size(),
        }
    }
}

/// All field answers of one question.
///
/// New answers built through [`Self::new`] (and accepted by Central on new
/// decide calls via [`QuestionAnswer::check_new_size`]) are bounded by
/// [`QUESTION_ANSWER_MAX_BYTES`]. Deserialization accepts arbitrarily large
/// stored `0.1.257` answers so existing rows always remain readable.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct QuestionFieldAnswers(Vec<QuestionFieldAnswer>);

impl QuestionFieldAnswers {
    pub fn new(fields: Vec<QuestionFieldAnswer>) -> Result<Self, QuestionAnswerTooLarge> {
        let answers = Self(fields);
        answers.check_new_size()?;
        Ok(answers)
    }

    pub fn check_new_size(&self) -> Result<(), QuestionAnswerTooLarge> {
        #[derive(Serialize)]
        struct AnsweredEnvelope<'a> {
            kind: &'static str,
            fields: &'a [QuestionFieldAnswer],
        }
        let bytes = encoded_json_bytes(&AnsweredEnvelope {
            kind: "answered",
            fields: &self.0,
        });
        if bytes > QUESTION_ANSWER_MAX_BYTES {
            return Err(QuestionAnswerTooLarge {
                bytes,
                maximum: QUESTION_ANSWER_MAX_BYTES,
            });
        }
        Ok(())
    }

    #[must_use]
    pub fn as_slice(&self) -> &[QuestionFieldAnswer] {
        &self.0
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<QuestionFieldAnswer> {
        self.0
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, QuestionFieldAnswer> {
        self.0.iter()
    }
}

impl From<QuestionFieldAnswers> for Vec<QuestionFieldAnswer> {
    fn from(fields: QuestionFieldAnswers) -> Self {
        fields.0
    }
}

impl IntoIterator for QuestionFieldAnswers {
    type Item = QuestionFieldAnswer;
    type IntoIter = std::vec::IntoIter<QuestionFieldAnswer>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a QuestionFieldAnswers {
    type Item = &'a QuestionFieldAnswer;
    type IntoIter = std::slice::Iter<'a, QuestionFieldAnswer>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum QuestionAnswer {
    Answered { fields: QuestionFieldAnswers },
    Declined {},
}
}

impl QuestionAnswer {
    pub fn answered(fields: Vec<QuestionFieldAnswer>) -> Result<Self, QuestionAnswerTooLarge> {
        Ok(Self::Answered {
            fields: QuestionFieldAnswers::new(fields)?,
        })
    }

    #[must_use]
    pub const fn declined() -> Self {
        Self::Declined {}
    }

    /// Checks that a newly submitted question answer fits within [`QUESTION_ANSWER_MAX_BYTES`].
    pub fn check_new_size(&self) -> Result<(), QuestionAnswerTooLarge> {
        match self {
            Self::Answered { fields } => fields.check_new_size(),
            Self::Declined {} => Ok(()),
        }
    }
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct QuestionFieldAnswer {
    pub field_id: QuestionFieldId,
    pub value: QuestionAnswerValue,
}
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum QuestionAnswerValue {
    SelectedOptions { selected_option_ids: Vec<OfferedOptionId> },
    Text { value: String },
    Number { value: QuestionNumber },
    Boolean { value: bool },
}
}
