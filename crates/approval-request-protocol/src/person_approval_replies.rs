//! Approval outcomes shared by the person socket and the signed routes.

use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    Answer, ApprovalRequestId, CentralTime, DecidedBy, GiverDecision, InvalidAnswer,
    InvalidApprovalEnding, RequestView,
};

macro_rules! reply_union {
    ($(#[$lint_note:meta])* $name:ident as $remote:literal {
         $($(#[$variant_note:meta])* $variant:ident { $($(#[$field_annotation:meta])* $field:ident: $ty:ty $(=> $reader:literal)?),* $(,)? }),+ $(,)?
    }) => {
        #[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
        #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
        #[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
        $(#[$lint_note])*
        pub enum $name { $($(#[$variant_note])* $variant { $($(#[$field_annotation])* $field: $ty),* }),+ }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
                #[derive(Deserialize)]
                #[serde(remote = $remote, tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
                $(#[$lint_note])*
                enum Arms { $($variant { $($(#[serde(deserialize_with = $reader)])? $field: $ty),* }),+ }

                Arms::deserialize(NamedReplyMap(input))
            }
        }
    };
}

// The remote enum reader and the public enum share their field and tag definitions.
struct NamedReplyMap<Input>(Input);

impl<'de, Input: Deserializer<'de>> Deserializer<'de> for NamedReplyMap<Input> {
    type Error = Input::Error;

    fn deserialize_any<Reader: serde::de::Visitor<'de>>(
        self,
        reader: Reader,
    ) -> Result<Reader::Value, Self::Error> {
        self.0.deserialize_map(reader)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct
        map struct enum identifier ignored_any
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ApprovalListFilter {
    Waiting,
    All,
}

fn required_cursor<'de, Input: Deserializer<'de>>(
    input: Input,
) -> Result<Option<ApprovalRequestId>, Input::Error> {
    Option::<ApprovalRequestId>::deserialize(input)
}

reply_union! {
    ApprovalListReply as "ApprovalListReply" {
        Page {
            items: Vec<RequestView>,
            #[serde(deserialize_with = "required_cursor")]
            #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = Option<ApprovalRequestId>))]
            next: Option<ApprovalRequestId> => "required_cursor",
        },
    }
}

reply_union! {
    #[cfg_attr(
        target_pointer_width = "64",
        expect(
            clippy::large_enum_variant,
            reason = "the request view is the reply's payload; boxing it would change every caller"
        )
    )]
    ApprovalReadReply as "ApprovalReadReply" {
        /// Window and ending timestamps are RFC 3339 CentralTime strings.
        Request { view: RequestView },
        NotVisible {},
    }
}

reply_union! {
    ApprovalDecideReply as "ApprovalDecideReply" {
        SavedDecision { decision: GiverDecision<Answer> },
        /// An actual saved decision. Its time is an RFC 3339 CentralTime string.
        AlreadyDecided { by: DecidedBy, at: CentralTime },
        /// The request ended before this answer, through expiry or holder/provider closure.
        TooLate {},
        Invalid { reason: ApprovalInvalidReason },
        NotVisible {},
        OperationConflict {},
    }
}

reply_union! {
    ApprovalInvalidReason as "ApprovalInvalidReason" {
        InvalidAnswer { reason: InvalidAnswer },
        InvalidApprovalEnding { reason: InvalidApprovalEnding },
    }
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ApprovalPageBudgetError {
    #[error("approval {request_id} ({bytes} bytes) cannot fit on an empty page")]
    RequestTooLarge {
        request_id: ApprovalRequestId,
        bytes: usize,
    },
    #[error("cannot encode the approval page within its byte budget")]
    Unencodable,
}

fn encoded_len(value: &impl Serialize) -> Result<usize, ApprovalPageBudgetError> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|_| ApprovalPageBudgetError::Unencodable)
}

impl ApprovalListReply {
    /// Whether `view` can fit on an empty page together with its reserved cursor.
    pub fn fits_on_empty_page(
        request_id: &ApprovalRequestId,
        view: &RequestView,
        budget_bytes: usize,
    ) -> Result<bool, ApprovalPageBudgetError> {
        let base = encoded_len(&Self::Page {
            items: Vec::new(),
            next: None,
        })?;
        let bytes = encoded_len(view)?;
        let cursor = encoded_len(request_id)?;
        Ok(base + bytes + cursor <= budget_bytes)
    }

    /// Entries are in descending request order. A filtered row still advances
    /// the cursor, while the first view that does not fit must be retried.
    pub fn fill_within(
        entries: Vec<(ApprovalRequestId, Option<RequestView>)>,
        more_fetched: bool,
        budget_bytes: usize,
    ) -> Result<Self, ApprovalPageBudgetError> {
        let mut used_bytes = encoded_len(&Self::Page {
            items: Vec::new(),
            next: None,
        })?;
        let mut items = Vec::with_capacity(entries.len());
        let mut last_visited_id = None;
        let mut budget_truncated = false;
        for (request_id, view) in entries {
            if let Some(view) = view {
                let bytes = encoded_len(&view)?;
                let needed = bytes + usize::from(!items.is_empty());
                // Reserve a full cursor even for the last candidate.
                if used_bytes + needed + encoded_len(&request_id)? > budget_bytes {
                    if items.is_empty() {
                        return Err(ApprovalPageBudgetError::RequestTooLarge { request_id, bytes });
                    }
                    budget_truncated = true;
                    break;
                }
                used_bytes += needed;
                items.push(view);
            }
            last_visited_id = Some(request_id);
        }
        let has_more = budget_truncated || more_fetched;
        let next = if has_more { last_visited_id } else { None };
        let page = Self::Page { items, next };
        if encoded_len(&page)? > budget_bytes {
            return Err(ApprovalPageBudgetError::Unencodable);
        }
        Ok(page)
    }
}

#[cfg(test)]
#[path = "person_approval_replies_test.rs"]
mod tests;
