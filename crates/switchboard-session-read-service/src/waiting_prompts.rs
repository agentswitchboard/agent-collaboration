//! The waiting list a reader is told (R58, R72): read from the log at the same cut as the reply
//! it rides in, so a prompt whose placement is in the log at or before that cut is never shown.

use std::num::NonZeroU32;

use switchboard_session_calls::{WaitingPromptState, WaitingPromptSummary};
use switchboard_session_log::{AdmittedPart, SessionLogStoreError, WaitingEntry, WaitingState};
use switchboard_session_payloads::{BoundedText, bounded_display_alias};

/// The most bytes of a waiting prompt's text a reply carries as its preview.
const PREVIEW_MAX_BYTES: usize = 256;

pub(crate) fn summary(entry: &WaitingEntry) -> Result<WaitingPromptSummary, SessionLogStoreError> {
    Ok(WaitingPromptSummary {
        reason: entry.hold_reason,
        request_id: entry.request_id.clone(),
        version: NonZeroU32::new(entry.version)
            .ok_or(SessionLogStoreError::InvalidRow("entry_version"))?,
        order: NonZeroU32::new(entry.order)
            .ok_or(SessionLogStoreError::InvalidRow("queue_order"))?,
        state: match entry.state {
            WaitingState::Queued => WaitingPromptState::Queued,
            WaitingState::Paused => match entry.hold_reason {
                Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent) => {
                    WaitingPromptState::MayHaveBeenSent
                }
                Some(reason)
                    if reason.kind()
                        == switchboard_session_payloads::WaitingReasonKind::CannotBeSent =>
                {
                    WaitingPromptState::CannotBeSent
                }
                _ => WaitingPromptState::Paused,
            },
        },
        preview: preview(&entry.prompt.parts),
        display_alias: entry
            .prompt
            .display_alias
            .as_deref()
            .map(bounded_display_alias),
    })
}

fn preview(parts: &[AdmittedPart]) -> BoundedText {
    let text: String = parts
        .iter()
        .map(|part| match part {
            AdmittedPart::Text { text } => text.as_str(),
            AdmittedPart::ByReference { preview, .. } => preview.as_str(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    if text.len() <= PREVIEW_MAX_BYTES {
        return BoundedText::whole(text);
    }
    let mut end = PREVIEW_MAX_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let full = u64::try_from(text.len()).unwrap_or(u64::MAX);
    let kept = text.get(..end).unwrap_or_default().to_owned();
    BoundedText::cut(kept.clone(), full.into()).unwrap_or_else(|_| BoundedText::whole(kept))
}
