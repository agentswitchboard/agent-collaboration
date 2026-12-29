use crate::approval_values::{
    ApprovalOfferTooLarge, Description, OLDER_MAC_DESCRIPTION_MAX_CHARACTERS,
    OLDER_MAC_LABEL_MAX_CHARACTERS, OLDER_MAC_MAX_OFFERED_OPTIONS, OLDER_MAC_MAX_OPTION_ORDINAL,
    QUESTION_OFFER_MAX_BYTES, Subject, Title, chars_within, encoded_json_bytes,
};
use crate::approval_wire_codec::{approval_wire_record, approval_wire_union, decode_named_map};
use crate::offered_options::OfferedOptions;
use crate::question_fields::QuestionFields;
use crate::{ApprovalDigestError, RequestContentsDigest, ToolRequestOffer};
use serde::{Deserialize, Serialize};
use workspace_ids::{ApprovalRequestId, CentralSessionId, RouterRunId};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum RequestKind {
    ProviderApproval,
    ProviderQuestion,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum Raise {
    ProviderApproval {
        request_id: ApprovalRequestId,
        holder: ProviderHolder,
        offer: ApprovalOffer,
    },
    #[serde(rename = "providerToolRequest")]
    ToolRequest {
        request_id: ApprovalRequestId,
        holder: ProviderHolder,
        offer: ToolRequestOffer,
    },
    ProviderQuestion {
        request_id: ApprovalRequestId,
        holder: ProviderHolder,
        offer: QuestionOffer,
    },
}

impl<'de> Deserialize<'de> for Raise {
    fn deserialize<Input: serde::Deserializer<'de>>(
        deserializer: Input,
    ) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum NamedArms {
            ProviderApproval {
                request_id: ApprovalRequestId,
                holder: ProviderHolder,
                offer: ApprovalOffer,
            },
            #[serde(rename = "providerToolRequest")]
            ToolRequest {
                request_id: ApprovalRequestId,
                holder: ProviderHolder,
                offer: ToolRequestOffer,
            },
            ProviderQuestion {
                request_id: ApprovalRequestId,
                holder: ProviderHolder,
                offer: QuestionOffer,
            },
        }

        let raise = match decode_named_map::<NamedArms, _>(deserializer)? {
            NamedArms::ProviderApproval {
                request_id,
                holder,
                offer,
            } => Self::ProviderApproval {
                request_id,
                holder,
                offer,
            },
            NamedArms::ToolRequest {
                request_id,
                holder,
                offer,
            } => Self::ToolRequest {
                request_id,
                holder,
                offer,
            },
            NamedArms::ProviderQuestion {
                request_id,
                holder,
                offer,
            } => Self::ProviderQuestion {
                request_id,
                holder,
                offer,
            },
        };
        // Raise is only incoming wire ingress (stored rows live as OfferView),
        // so enforce the new size rule here without locking out stored 0.1.257 rows.
        raise
            .check_new_offer_size()
            .map_err(serde::de::Error::custom)?;
        Ok(raise)
    }
}

impl Raise {
    /// Checks that a newly raised offer fits within its single-message size budget.
    pub fn check_new_offer_size(&self) -> Result<(), ApprovalOfferTooLarge> {
        match self {
            Self::ProviderApproval { .. } | Self::ToolRequest { .. } => Ok(()),
            Self::ProviderQuestion { offer, .. } => offer.check_new_size(),
        }
    }
    pub const fn router_run(&self) -> &RouterRunId {
        match self {
            Self::ProviderApproval { holder, .. }
            | Self::ToolRequest { holder, .. }
            | Self::ProviderQuestion { holder, .. } => &holder.router_run,
        }
    }

    /// Every request is raised by a live provider session (`initiative/D120`).
    #[must_use]
    pub const fn requesting_session(&self) -> &CentralSessionId {
        match self {
            Self::ProviderApproval { holder, .. }
            | Self::ToolRequest { holder, .. }
            | Self::ProviderQuestion { holder, .. } => &holder.session_id,
        }
    }

    /// Both legacy and current offers must bind a lease ending to exactly one single-use allow.
    #[must_use]
    pub fn unique_allow_once_option(&self) -> Option<&crate::OfferedOptionId> {
        let options = match self {
            Self::ProviderApproval { offer, .. } => offer.options(),
            Self::ToolRequest { offer, .. } => offer.options(),
            Self::ProviderQuestion { .. } => return None,
        };
        let mut eligible = options.as_slice().iter().filter(|option| {
            option.effect == crate::OptionEffect::Allow
                && matches!(option.lasts, crate::OptionLifetime::ThisRequest {})
        });
        let first = eligible.next()?;
        eligible.next().is_none().then_some(&first.id)
    }

    pub fn contents_digest(&self) -> Result<RequestContentsDigest, ApprovalDigestError> {
        RequestContentsDigest::from_wire(self)
    }

    #[must_use]
    pub const fn kind(&self) -> RequestKind {
        match self {
            Self::ProviderApproval { .. } | Self::ToolRequest { .. } => {
                RequestKind::ProviderApproval
            }
            Self::ProviderQuestion { .. } => RequestKind::ProviderQuestion,
        }
    }

    #[must_use]
    pub const fn request_id(&self) -> &ApprovalRequestId {
        match self {
            Self::ProviderApproval { request_id, .. }
            | Self::ToolRequest { request_id, .. }
            | Self::ProviderQuestion { request_id, .. } => request_id,
        }
    }

    #[must_use]
    pub fn offer_view(&self) -> OfferView {
        match self {
            Self::ProviderApproval { offer, .. } => OfferView::ProviderApproval {
                offer: offer.clone(),
            },
            Self::ToolRequest { offer, .. } => OfferView::ToolRequest {
                offer: offer.clone(),
            },
            Self::ProviderQuestion { offer, .. } => OfferView::ProviderQuestion {
                offer: offer.clone(),
            },
        }
    }
}

approval_wire_union! {
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
pub enum OfferView {
    ProviderApproval { offer: ApprovalOffer },
    #[serde(rename = "providerToolRequest")]
    ToolRequest { offer: ToolRequestOffer },
    ProviderQuestion { offer: QuestionOffer },
}
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ProviderHolder {
    pub session_id: CentralSessionId,
    pub router_run: RouterRunId,
}
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InvalidApprovalOffer {
    #[error(
        "legacy approval description exceeds {OLDER_MAC_DESCRIPTION_MAX_CHARACTERS} characters"
    )]
    DescriptionTooLong,
    #[error("legacy approval offer must carry 1 to {OLDER_MAC_MAX_OFFERED_OPTIONS} options")]
    TooManyOptions,
    #[error("legacy approval option ID exceeds {OLDER_MAC_MAX_OPTION_ORDINAL}")]
    OptionIdOutOfRange,
    #[error("legacy approval option label exceeds {OLDER_MAC_LABEL_MAX_CHARACTERS} characters")]
    OptionLabelTooLong,
}

/// Legacy `0.1.257` approval offer, kept for reading stored rows, older Macs,
/// and the `vocabulary < 2` fallback. Never sent by a current Mac.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ApprovalOffer {
    title: Title,
    description: Option<Description>,
    subject: Option<Subject>,
    options: OfferedOptions,
}

impl ApprovalOffer {
    pub fn new(
        title: Title,
        description: Option<Description>,
        subject: Option<Subject>,
        options: OfferedOptions,
    ) -> Result<Self, InvalidApprovalOffer> {
        if description
            .as_ref()
            .is_some_and(|desc| !chars_within(desc.as_str(), OLDER_MAC_DESCRIPTION_MAX_CHARACTERS))
        {
            return Err(InvalidApprovalOffer::DescriptionTooLong);
        }
        if options.as_slice().len() > OLDER_MAC_MAX_OFFERED_OPTIONS {
            return Err(InvalidApprovalOffer::TooManyOptions);
        }
        for option in options.as_slice() {
            if option.id.get() > OLDER_MAC_MAX_OPTION_ORDINAL {
                return Err(InvalidApprovalOffer::OptionIdOutOfRange);
            }
            if !chars_within(option.label.as_str(), OLDER_MAC_LABEL_MAX_CHARACTERS) {
                return Err(InvalidApprovalOffer::OptionLabelTooLong);
            }
        }
        Ok(Self {
            title,
            description,
            subject,
            options,
        })
    }

    #[must_use]
    pub const fn title(&self) -> &Title {
        &self.title
    }

    #[must_use]
    pub const fn description(&self) -> Option<&Description> {
        self.description.as_ref()
    }

    #[must_use]
    pub const fn subject(&self) -> Option<&Subject> {
        self.subject.as_ref()
    }

    #[must_use]
    pub const fn options(&self) -> &OfferedOptions {
        &self.options
    }
}

impl<'de> Deserialize<'de> for ApprovalOffer {
    fn deserialize<Input: serde::Deserializer<'de>>(
        deserializer: Input,
    ) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedFields {
            title: Title,
            description: Option<Description>,
            subject: Option<Subject>,
            options: OfferedOptions,
        }

        let fields: NamedFields = decode_named_map(deserializer)?;
        Self::new(
            fields.title,
            fields.description,
            fields.subject,
            fields.options,
        )
        .map_err(serde::de::Error::custom)
    }
}

/// Question offer bounded by [`QUESTION_OFFER_MAX_BYTES`] encoded JSON bytes so
/// the question and its [`crate::QuestionAnswer`] fit together in one link
/// message and list page.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct QuestionOffer {
    prompt: Description,
    fields: QuestionFields,
}

impl QuestionOffer {
    pub fn new(prompt: Description, fields: QuestionFields) -> Result<Self, ApprovalOfferTooLarge> {
        let offer = Self { prompt, fields };
        offer.check_new_size()?;
        Ok(offer)
    }

    /// Checks that a newly constructed or incoming question fits within
    /// [`QUESTION_OFFER_MAX_BYTES`] so it and its answer always fit one page.
    pub fn check_new_size(&self) -> Result<(), ApprovalOfferTooLarge> {
        let bytes = encoded_json_bytes(self);
        if bytes > QUESTION_OFFER_MAX_BYTES {
            return Err(ApprovalOfferTooLarge {
                bytes,
                maximum: QUESTION_OFFER_MAX_BYTES,
            });
        }
        Ok(())
    }

    #[must_use]
    pub const fn prompt(&self) -> &Description {
        &self.prompt
    }

    #[must_use]
    pub const fn fields(&self) -> &QuestionFields {
        &self.fields
    }
}

impl<'de> Deserialize<'de> for QuestionOffer {
    fn deserialize<Input: serde::Deserializer<'de>>(
        deserializer: Input,
    ) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedFields {
            prompt: Description,
            fields: QuestionFields,
        }

        // Stored 0.1.257 rows had only character/count caps and could exceed
        // QUESTION_OFFER_MAX_BYTES when heavily JSON-escaped, so decoding accepts
        // any structurally valid QuestionOffer; new raises check `check_new_size`.
        let fields: NamedFields = decode_named_map(deserializer)?;
        Ok(Self {
            prompt: fields.prompt,
            fields: fields.fields,
        })
    }
}
