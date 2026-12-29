//! Whole-request tool approval offers: carried as sent by the agent, bounded
//! only by the link's single-message size budget (`APPROVAL_OFFER_MAX_BYTES`).

use serde::{Deserialize, Serialize};

use crate::{
    APPROVAL_OFFER_MAX_BYTES, ApprovalOfferTooLarge, OfferedOptions,
    approval_values::encoded_json_bytes,
    approval_wire_codec::{approval_wire_record, approval_wire_union, decode_named_map},
};

/// Tool category reported by the agent; used for icon and heading only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    Other,
}

approval_wire_union! {
/// Raw tool input carried as exact JSON text so floats, big numbers and arrays
/// stay lossless across digesting, storage and TypeScript.
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ToolInput {
    Reported { json: String },
    NotReported {},
}
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ProposedChange {
    pub path: String,
    pub old_text: Option<String>,
    pub new_text: String,
}
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct Location {
    pub path: String,
    pub line: Option<u32>,
}
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum AttachmentKind {
    Image,
    Audio,
    Resource,
    Terminal,
}

approval_wire_record! {
[deny_unknown_fields]
#[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct Attachment {
    pub kind: AttachmentKind,
    pub name: Option<String>,
    #[cfg_attr(
        all(feature = "wire-export", not(target_arch = "wasm32")),
        specta(type = Option<specta_typescript::Number<u64>>)
    )]
    pub size: Option<u64>,
}
}

/// Unchecked fields used to construct a [`ToolRequestOffer`] through its
/// single size-checked constructor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolRequestOfferFields {
    pub title: String,
    pub tool: Option<String>,
    pub kind: ToolKind,
    pub input: ToolInput,
    pub changes: Vec<ProposedChange>,
    pub texts: Vec<String>,
    pub locations: Vec<Location>,
    pub attachments: Vec<Attachment>,
    pub options: OfferedOptions,
}

/// Complete tool permission request as sent by the agent, guaranteed to fit
/// within [`APPROVAL_OFFER_MAX_BYTES`] encoded JSON bytes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ToolRequestOffer {
    title: String,
    tool: Option<String>,
    kind: ToolKind,
    input: ToolInput,
    changes: Vec<ProposedChange>,
    texts: Vec<String>,
    locations: Vec<Location>,
    attachments: Vec<Attachment>,
    options: OfferedOptions,
}

impl ToolRequestOffer {
    pub fn new(fields: ToolRequestOfferFields) -> Result<Self, ApprovalOfferTooLarge> {
        let offer = Self {
            title: fields.title,
            tool: fields.tool,
            kind: fields.kind,
            input: fields.input,
            changes: fields.changes,
            texts: fields.texts,
            locations: fields.locations,
            attachments: fields.attachments,
            options: fields.options,
        };
        let bytes = encoded_json_bytes(&offer);
        if bytes > APPROVAL_OFFER_MAX_BYTES {
            return Err(ApprovalOfferTooLarge {
                bytes,
                maximum: APPROVAL_OFFER_MAX_BYTES,
            });
        }
        Ok(offer)
    }

    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    #[must_use]
    pub fn tool(&self) -> Option<&str> {
        self.tool.as_deref()
    }

    #[must_use]
    pub const fn kind(&self) -> ToolKind {
        self.kind
    }

    #[must_use]
    pub const fn input(&self) -> &ToolInput {
        &self.input
    }

    #[must_use]
    pub fn changes(&self) -> &[ProposedChange] {
        &self.changes
    }

    #[must_use]
    pub fn texts(&self) -> &[String] {
        &self.texts
    }

    #[must_use]
    pub fn locations(&self) -> &[Location] {
        &self.locations
    }

    #[must_use]
    pub fn attachments(&self) -> &[Attachment] {
        &self.attachments
    }

    #[must_use]
    pub const fn options(&self) -> &OfferedOptions {
        &self.options
    }

    #[must_use]
    pub fn into_fields(self) -> ToolRequestOfferFields {
        ToolRequestOfferFields {
            title: self.title,
            tool: self.tool,
            kind: self.kind,
            input: self.input,
            changes: self.changes,
            texts: self.texts,
            locations: self.locations,
            attachments: self.attachments,
            options: self.options,
        }
    }
}

impl<'de> Deserialize<'de> for ToolRequestOffer {
    fn deserialize<Input: serde::Deserializer<'de>>(
        deserializer: Input,
    ) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedFields {
            title: String,
            tool: Option<String>,
            kind: ToolKind,
            input: ToolInput,
            changes: Vec<ProposedChange>,
            texts: Vec<String>,
            locations: Vec<Location>,
            attachments: Vec<Attachment>,
            options: OfferedOptions,
        }

        let fields: NamedFields = decode_named_map(deserializer)?;
        Self::new(ToolRequestOfferFields {
            title: fields.title,
            tool: fields.tool,
            kind: fields.kind,
            input: fields.input,
            changes: fields.changes,
            texts: fields.texts,
            locations: fields.locations,
            attachments: fields.attachments,
            options: fields.options,
        })
        .map_err(serde::de::Error::custom)
    }
}
