//! Capture draft changes in live publication order. Only owned values cross the lock boundary.

use switchboard_session_log::{DraftPart, SessionLogHistoryId, SessionLogKey};
use switchboard_session_payloads::ItemId;

use super::{LivePart, LivePartKind};
use crate::{DraftJournalWriter, DraftPartKey};

pub(super) enum DraftSyncAction {
    Note {
        key: DraftPartKey,
        history: SessionLogHistoryId,
        attempt: u32,
        text: String,
    },
    ForgetItem {
        session: SessionLogKey,
        item_id: ItemId,
    },
    ForgetSession {
        session: SessionLogKey,
    },
}

impl DraftSyncAction {
    pub(super) fn dispatch(self, journal: &DraftJournalWriter) {
        match self {
            Self::Note {
                key,
                history,
                attempt,
                text,
            } => journal.note_text(key, &history, attempt, &text),
            Self::ForgetItem { session, item_id } => journal.forget_item(&session, &item_id),
            Self::ForgetSession { session } => journal.forget_session(&session),
        }
    }
}

pub(super) struct DraftChanges<'a> {
    pub(super) session: &'a SessionLogKey,
    pub(super) actions: &'a mut Option<Vec<DraftSyncAction>>,
}

impl DraftChanges<'_> {
    pub(super) fn note(
        &mut self,
        history: Option<&SessionLogHistoryId>,
        item_id: &ItemId,
        part: &LivePart,
    ) {
        let (Some(history), Some(actions)) = (history, self.actions.as_mut()) else {
            return;
        };
        if part.text.is_empty() {
            return;
        }
        actions.push(DraftSyncAction::Note {
            key: DraftPartKey {
                session_key: self.session.clone(),
                item_id: item_id.clone(),
                part: match part.kind {
                    LivePartKind::Text => DraftPart::Text,
                    LivePartKind::ToolOutput => DraftPart::ToolOutput,
                },
            },
            history: history.clone(),
            attempt: part.revision,
            text: part.text.clone(),
        });
    }

    pub(super) fn forget_item(&mut self, item_id: &ItemId) {
        let Some(actions) = self.actions.as_mut() else {
            return;
        };
        actions.push(DraftSyncAction::ForgetItem {
            session: self.session.clone(),
            item_id: item_id.clone(),
        });
    }
}
