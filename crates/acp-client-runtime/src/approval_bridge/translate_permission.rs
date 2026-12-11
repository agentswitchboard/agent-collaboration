//! Translation for Claude and Cursor `session/request_permission` asks: the
//! options are carried losslessly, and the display text is bounded to its fields.

use std::collections::BTreeSet;

use agent_client_protocol::schema::v1::{
    PermissionOptionId, PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome,
};
use approval_request_protocol::{
    ApprovalOffer, DESCRIPTION_MAX_CHARACTERS, Description, HolderEnding, Label,
    MAX_OFFERED_OPTIONS, OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect,
    OptionLifetime, SUBJECT_MAX_CHARACTERS, Subject, TITLE_MAX_CHARACTERS, Title,
};
use session_event_model::ApprovalSubject;
use switchboard_approval_ports::{
    ProviderAskEnding, ProviderAskOffer, ReplyKind, UncarriableAsk, UncarriableShape,
};

use super::ReplyTranslationFault;
use crate::approval_presentation::reviewed_approval_fields_untruncated;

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

/// Translates an ACP tool permission request into a reviewed, bounded `ProviderAskOffer`
/// and its 1-to-1 ordinal-to-`PermissionOptionId` reply table.
pub fn translate_permission_request(
    request: &RequestPermissionRequest,
) -> Result<(ProviderAskOffer, PermissionReplyTable), UncarriableAsk> {
    let invalid = || UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape);
    if request.options.is_empty() || request.options.len() > MAX_OFFERED_OPTIONS {
        return Err(invalid());
    }

    // An agent may name a whole shell command in its title (claude-agent-acp
    // does), so display text is clipped to its field's maximum rather than
    // refusing an ordinary long command; the description carries the command
    // up to its own, larger, maximum.
    let reviewed = reviewed_approval_fields_untruncated(&request.tool_call);
    let title = Title::new(clip_display_text(reviewed.title, TITLE_MAX_CHARACTERS))
        .map_err(|_| invalid())?;
    let description = reviewed
        .description
        .map(|text| Description::new(clip_display_text(text, DESCRIPTION_MAX_CHARACTERS)))
        .transpose()
        .map_err(|_| invalid())?;
    let subject = reviewed
        .subject
        .as_ref()
        .map(|subject| {
            // R13: provider tool-call ids stay Mac-local and never enter the Central subject.
            let text = match subject {
                ApprovalSubject::ToolCall { tool_call } => {
                    format!("{}: {}", tool_call.kind, tool_call.title)
                }
                ApprovalSubject::Command { command, cwd } => {
                    format!("{command} ({cwd})")
                }
                ApprovalSubject::Plan { plan_item_id, .. } => format!("plan:{plan_item_id}"),
            };
            Subject::new(clip_display_text(text, SUBJECT_MAX_CHARACTERS))
        })
        .transpose()
        .map_err(|_| invalid())?;

    let mut seen_ids = BTreeSet::new();
    let mut offered = Vec::with_capacity(request.options.len());
    let mut option_ids = Vec::with_capacity(request.options.len());

    for (index, option) in request.options.iter().enumerate() {
        let raw_id = option.option_id.0.as_ref();
        if raw_id.is_empty() || !seen_ids.insert(raw_id) {
            return Err(invalid());
        }
        let ordinal = u8::try_from(index + 1)
            .ok()
            .and_then(|value| OfferedOptionId::new(value).ok())
            .ok_or_else(invalid)?;
        // Option labels are never silently truncated; an overlong label is refused as uncarriable.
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

    let options = OfferedOptions::new(offered).map_err(|_| invalid())?;
    Ok((
        ProviderAskOffer::ProviderApproval {
            offer: ApprovalOffer {
                title,
                description,
                subject,
                options,
            },
        },
        PermissionReplyTable { option_ids },
    ))
}

/// Marks display text the bridge shortened to fit its approval field.
const CLIPPED_MARKER: char = '…';

/// `text` unchanged when it fits `maximum` characters; otherwise its first
/// `maximum - 1` characters followed by `…`, so the reviewer sees it was cut.
fn clip_display_text(text: String, maximum: usize) -> String {
    if text.chars().nth(maximum).is_none() {
        return text;
    }
    let mut clipped: String = text.chars().take(maximum.saturating_sub(1)).collect();
    clipped.push(CLIPPED_MARKER);
    clipped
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
