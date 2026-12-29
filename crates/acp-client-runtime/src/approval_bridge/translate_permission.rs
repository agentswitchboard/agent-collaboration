//! Whole-request translation for ACP `session/request_permission` asks:
//! everything the agent sent is carried as-is in a `ToolRequestOffer` (or
//! refused with `UncarriableAsk::TooLarge` if the encoded offer exceeds
//! `APPROVAL_OFFER_MAX_BYTES`), including raw JSON for any field or list entry
//! the protocol schema could not read or silently truncated.
//!
//! Deliberately not carried: provider/local ids (`tool_call_id`, `terminal_id`,
//! `option_id`), a media type beside an address (on images, links, and embedded
//! resources), `status`, `rawOutput`, `annotations`, `_meta`, the ACP
//! `sessionUpdate` envelope tag (`tool_call` / `tool_call_update`), and any
//! top-level `toolCall` duplicate equal to `rawInput` (such as `args`). Raw
//! fallback content entries replace `image`/`audio` `data` and
//! `resource.resource.blob` strings with their decoded byte count.

use std::collections::BTreeSet;

use agent_client_protocol::schema::v1::{
    ContentBlock, EmbeddedResourceResource, PermissionOptionId, PermissionOptionKind,
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    SelectedPermissionOutcome, ToolCallContent, ToolKind as AcpToolKind,
};
use approval_request_protocol::{
    Attachment, AttachmentKind, HolderEnding, Label, Location, MAX_OFFERED_OPTIONS, OfferedOption,
    OfferedOptionId, OfferedOptions, OptionEffect, OptionLifetime, ProposedChange, ToolInput,
    ToolKind, ToolRequestOffer, ToolRequestOfferFields,
};
use switchboard_approval_ports::{
    ProviderAskEnding, ProviderAskOffer, ReplyKind, UncarriableAsk, UncarriableShape,
};

use super::{
    IncomingPermissionRequest, ReplyTranslationFault, incoming_permission::decoded_base64_bytes,
};

#[cfg(test)]
#[path = "translate_tool_request_test.rs"]
mod tool_request_tests;

/// Per-wait 1-to-1 ordinal lookup mapping protocol `OfferedOptionId` back to ACP `PermissionOptionId`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PermissionReplyTable {
    option_ids: Vec<PermissionOptionId>,
}

impl PermissionReplyTable {
    #[must_use]
    pub fn option_for(&self, id: &OfferedOptionId) -> Option<&PermissionOptionId> {
        let index = usize::from(id.get()).checked_sub(1)?;
        self.option_ids.get(index)
    }
}

/// Translates an ACP tool permission request whole into a `ToolRequestOffer`
/// and its 1-to-1 ordinal-to-`PermissionOptionId` reply table.
pub fn translate_permission_request(
    request: &RequestPermissionRequest,
) -> Result<(ProviderAskOffer, PermissionReplyTable), UncarriableAsk> {
    translate_permission_with_unreadable(request, &[])
}

/// Translates an incoming ACP tool permission request whole, appending any
/// unreadable or lossy raw fields/entries to `texts` after the readable texts
/// in the order sent so they count toward `APPROVAL_OFFER_MAX_BYTES`.
pub fn translate_incoming_permission_request(
    incoming: &IncomingPermissionRequest,
) -> Result<(ProviderAskOffer, PermissionReplyTable), UncarriableAsk> {
    translate_permission_with_unreadable(&incoming.request, &incoming.unreadable_parts)
}

fn translate_permission_with_unreadable(
    request: &RequestPermissionRequest,
    unreadable_parts: &[String],
) -> Result<(ProviderAskOffer, PermissionReplyTable), UncarriableAsk> {
    let invalid = || UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape);
    if request.options.is_empty() {
        return Err(UncarriableAsk::InvalidOffer(UncarriableShape::NoOptions));
    }
    if request.options.len() > MAX_OFFERED_OPTIONS {
        return Err(UncarriableAsk::InvalidOffer(
            UncarriableShape::TooManyOptions {
                count: request.options.len(),
                maximum: MAX_OFFERED_OPTIONS,
            },
        ));
    }

    let fields = &request.tool_call.fields;
    let title = fields
        .title
        .clone()
        .or_else(|| fields.name.clone())
        .unwrap_or_else(|| "Agent permission request".to_owned());
    let tool = fields.name.clone();
    let kind = map_tool_kind(fields.kind);
    let input = match &fields.raw_input {
        Some(raw_input) => ToolInput::Reported {
            json: serde_json::to_string(raw_input).map_err(|_| invalid())?,
        },
        None => ToolInput::NotReported {},
    };

    let mut changes = Vec::new();
    let mut texts = Vec::new();
    let mut attachments = Vec::new();
    for item in fields.content.as_deref().unwrap_or(&[]) {
        match item {
            ToolCallContent::Diff(diff) => changes.push(ProposedChange {
                path: diff.path.to_string_lossy().into_owned(),
                old_text: diff.old_text.clone(),
                new_text: diff.new_text.clone(),
            }),
            ToolCallContent::Content(content) => {
                match &content.content {
                    ContentBlock::Text(text) => texts.push(text.text.clone()),
                    ContentBlock::Image(image) => attachments.push(Attachment {
                        kind: AttachmentKind::Image,
                        name: image.uri.clone().filter(|uri| !uri.is_empty()).or_else(|| {
                            (!image.mime_type.is_empty()).then(|| image.mime_type.clone())
                        }),
                        size: Some(decoded_base64_bytes(&image.data)),
                    }),
                    ContentBlock::Audio(audio) => attachments.push(Attachment {
                        kind: AttachmentKind::Audio,
                        name: (!audio.mime_type.is_empty()).then(|| audio.mime_type.clone()),
                        size: Some(decoded_base64_bytes(&audio.data)),
                    }),
                    ContentBlock::ResourceLink(link) => {
                        let base = match (link.name.is_empty(), link.uri.is_empty()) {
                            (false, false) if link.name != link.uri => {
                                Some(format!("{} ({})", link.name, link.uri))
                            }
                            (false, _) => Some(link.name.clone()),
                            (true, false) => Some(link.uri.clone()),
                            (true, true) => None,
                        };
                        let title = link
                            .title
                            .as_deref()
                            .filter(|title| !title.is_empty() && *title != link.name);
                        let name = match (title, base) {
                            (Some(title), Some(base)) if title != base => {
                                Some(format!("{title} \u{2013} {base}"))
                            }
                            (Some(title), _) => Some(title.to_owned()),
                            (None, base) => base,
                        };
                        if let Some(description) = link
                            .description
                            .as_deref()
                            .filter(|description| !description.is_empty())
                        {
                            texts.push(description.to_owned());
                        }
                        attachments.push(Attachment {
                            kind: AttachmentKind::Resource,
                            name,
                            size: link.size.and_then(|size| u64::try_from(size).ok()),
                        });
                    }
                    ContentBlock::Resource(embedded) => match &embedded.resource {
                        EmbeddedResourceResource::TextResourceContents(text) => {
                            texts.push(text.text.clone());
                            attachments.push(Attachment {
                                kind: AttachmentKind::Resource,
                                name: (!text.uri.is_empty()).then(|| text.uri.clone()),
                                size: u64::try_from(text.text.len()).ok(),
                            });
                        }
                        EmbeddedResourceResource::BlobResourceContents(blob) => {
                            attachments.push(Attachment {
                                kind: AttachmentKind::Resource,
                                name: (!blob.uri.is_empty()).then(|| blob.uri.clone()),
                                size: Some(decoded_base64_bytes(&blob.blob)),
                            });
                        }
                        _ => return Err(invalid()),
                    },
                    _ => return Err(invalid()),
                }
            }
            // R13: terminal_id is provider-local and never leaves the Mac.
            ToolCallContent::Terminal(_) => attachments.push(Attachment {
                kind: AttachmentKind::Terminal,
                name: None,
                size: None,
            }),
            _ => return Err(invalid()),
        }
    }

    let locations = fields
        .locations
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|location| Location {
            path: location.path.to_string_lossy().into_owned(),
            line: location.line,
        })
        .collect();

    let mut seen_ids = BTreeSet::new();
    let mut offered = Vec::with_capacity(request.options.len());
    let mut option_ids = Vec::with_capacity(request.options.len());

    for (index, option) in request.options.iter().enumerate() {
        let raw_id = option.option_id.0.as_ref();
        if raw_id.is_empty() {
            return Err(UncarriableAsk::InvalidOffer(
                UncarriableShape::UnsupportedDetail {
                    detail: "an option has an empty id".to_owned(),
                },
            ));
        }
        if !seen_ids.insert(raw_id) {
            return Err(UncarriableAsk::InvalidOffer(
                UncarriableShape::UnsupportedDetail {
                    detail: format!("duplicate option id \"{raw_id}\""),
                },
            ));
        }
        let ordinal = u8::try_from(index + 1)
            .ok()
            .and_then(|value| OfferedOptionId::new(value).ok())
            .ok_or_else(invalid)?;
        let label = Label::new(option.name.clone()).map_err(|_| invalid())?;
        let (effect, lasts) = match option.kind {
            PermissionOptionKind::AllowOnce => {
                (OptionEffect::Allow, OptionLifetime::ThisRequest {})
            }
            PermissionOptionKind::RejectOnce => {
                (OptionEffect::Decline, OptionLifetime::ThisRequest {})
            }
            // "Always" options never guess retention duration or storage from labels.
            PermissionOptionKind::AllowAlways => {
                (OptionEffect::Allow, OptionLifetime::NotVerified {})
            }
            PermissionOptionKind::RejectAlways => {
                (OptionEffect::Decline, OptionLifetime::NotVerified {})
            }
            _ => return Err(invalid()),
        };
        offered.push(OfferedOption {
            id: ordinal,
            label,
            effect,
            lasts,
        });
        option_ids.push(option.option_id.clone());
    }

    texts.extend(unreadable_parts.iter().cloned());

    let options = OfferedOptions::new(offered).map_err(|_| invalid())?;
    let offer = ToolRequestOffer::new(ToolRequestOfferFields {
        title,
        tool,
        kind,
        input,
        changes,
        texts,
        locations,
        attachments,
        options,
    })
    .map_err(|too_large| UncarriableAsk::TooLarge {
        bytes: too_large.bytes,
        maximum: too_large.maximum,
    })?;

    Ok((
        ProviderAskOffer::ToolRequest { offer },
        PermissionReplyTable { option_ids },
    ))
}

const fn map_tool_kind(kind: Option<AcpToolKind>) -> ToolKind {
    match kind {
        Some(AcpToolKind::Read) => ToolKind::Read,
        Some(AcpToolKind::Edit) => ToolKind::Edit,
        Some(AcpToolKind::Delete) => ToolKind::Delete,
        Some(AcpToolKind::Move) => ToolKind::Move,
        Some(AcpToolKind::Search) => ToolKind::Search,
        Some(AcpToolKind::Execute) => ToolKind::Execute,
        Some(AcpToolKind::Think) => ToolKind::Think,
        Some(AcpToolKind::Fetch) => ToolKind::Fetch,
        Some(AcpToolKind::SwitchMode) => ToolKind::SwitchMode,
        Some(AcpToolKind::Other) | None | Some(_) => ToolKind::Other,
    }
}

/// Encodes a started custody reply back into the exact ACP `RequestPermissionResponse`.
pub fn encode_permission_reply(
    table: &PermissionReplyTable,
    reply: ReplyKind,
) -> Result<RequestPermissionResponse, ReplyTranslationFault> {
    let outcome = match reply {
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { ending }) => match ending {
            HolderEnding::Decided { answer, .. } => {
                let agent_id = table
                    .option_for(&answer)
                    .ok_or(ReplyTranslationFault::UnknownOptionOrdinal)?
                    .clone();
                RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(agent_id))
            }
            HolderEnding::Cancelled { .. } | HolderEnding::TimedOut {} => {
                RequestPermissionOutcome::Cancelled
            }
        },
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion { .. }) => {
            return Err(ReplyTranslationFault::WrongEndingKind);
        }
        ReplyKind::LocalRefusal(_) => RequestPermissionOutcome::Cancelled,
    };
    Ok(RequestPermissionResponse::new(outcome))
}
