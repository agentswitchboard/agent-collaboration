//! The waiting list a reader is told (R58, R72): read from the log at the same cut as the reply
//! it rides in, so a prompt whose placement is in the log at or before that cut is never shown.

use std::num::NonZeroU32;

use switchboard_session_calls::{WaitingPromptState, WaitingPromptSummary};
use switchboard_session_log::{AdmittedPart, SessionLogStoreError, WaitingEntry, WaitingState};
use switchboard_session_payloads::BoundedText;

/// The most bytes of a waiting prompt's text a reply carries as its preview.
const PREVIEW_MAX_BYTES: usize = 256;
/// Bound the alias on read so a queued prompt cannot exhaust a page's entire budget.
const DISPLAY_ALIAS_MAX_BYTES: usize = 256;

pub(crate) fn summary(entry: &WaitingEntry) -> Result<WaitingPromptSummary, SessionLogStoreError> {
    Ok(WaitingPromptSummary {
        request_id: entry.request_id.clone(),
        version: NonZeroU32::new(entry.version)
            .ok_or(SessionLogStoreError::InvalidRow("entry_version"))?,
        order: NonZeroU32::new(entry.order)
            .ok_or(SessionLogStoreError::InvalidRow("queue_order"))?,
        state: match entry.state {
            WaitingState::Queued => WaitingPromptState::Queued,
            WaitingState::Paused => WaitingPromptState::Paused,
        },
        preview: preview(&entry.prompt.parts),
        display_alias: display_alias(entry.prompt.display_alias.as_deref()),
    })
}

fn display_alias(alias: Option<&str>) -> Option<String> {
    let alias = alias?;
    let end = alias.floor_char_boundary(DISPLAY_ALIAS_MAX_BYTES);
    alias.get(..end).map(str::to_owned)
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
