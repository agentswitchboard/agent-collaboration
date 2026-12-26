//! Only bounded display summaries survive the read that captures the live queue.
use std::{fmt, sync::Arc};
use switchboard_session_calls::WaitingPromptSummary;
use switchboard_session_log::{ItemCut, SessionLogHistoryId};

use crate::waiting_prompts::summary;

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct CapturedPosition {
    pub(crate) history_id: SessionLogHistoryId,
    pub(crate) cut: ItemCut,
    pub(crate) unreadable_waiting: Option<std::num::NonZeroU32>,
    pub(crate) waiting: Arc<[WaitingPromptSummary]>,
}

impl fmt::Debug for CapturedPosition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CapturedPosition")
            .field("history_id", &self.history_id)
            .field("cut", &self.cut)
            .field("waiting_count", &self.waiting.len())
            .finish()
    }
}

impl TryFrom<switchboard_session_log::CapturedPosition> for CapturedPosition {
    type Error = switchboard_session_log::SessionLogStoreError;

    fn try_from(capture: switchboard_session_log::CapturedPosition) -> Result<Self, Self::Error> {
        let waiting = capture
            .waiting
            .iter()
            .map(summary)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            history_id: capture.history_id,
            cut: capture.cut,
            unreadable_waiting: u32::try_from(capture.unreadable_request_ids.len())
                .ok()
                .and_then(std::num::NonZeroU32::new),
            waiting,
        })
    }
}
