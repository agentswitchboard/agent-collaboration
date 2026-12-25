//! Capture draft changes in live publication order. Only owned values cross the lock boundary.

use switchboard_session_log::{DraftPart, SessionLogHistoryId, SessionLogKey};
use switchboard_session_payloads::{ItemId, PartId};

use super::{LivePart, LivePartKind, LiveTextAddition, SessionLogLive};
use crate::{DraftJournalWriter, DraftPartKey};

pub(super) enum DraftSyncAction {
    Note {
        key: DraftPartKey,
        history: SessionLogHistoryId,
        attempt: u32,
        text: String,
    },
    Append {
        key: DraftPartKey,
        part_id: PartId,
        history: SessionLogHistoryId,
        attempt: u32,
        from_byte: usize,
        delta: String,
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
    pub(super) fn dispatch(self, journal: &DraftJournalWriter, live: &SessionLogLive) {
        match self {
            Self::Note {
                key,
                history,
                attempt,
                text,
            } => journal.note_text(key, &history, attempt, &text),
            Self::Append {
                key,
                part_id,
                history,
                attempt,
                from_byte,
                delta,
            } => {
                if !journal.append_text(key.clone(), &history, attempt, from_byte, &delta)
                    && let Some(text) = live.current_draft_text(&key, part_id, &history, attempt)
                {
                    journal.note_text(key, &history, attempt, &text);
                }
            }
            Self::ForgetItem { session, item_id } => journal.forget_item(&session, &item_id),
            Self::ForgetSession { session } => journal.forget_session(&session),
        }
    }
}

impl SessionLogLive {
    // A journal may discard a part after a refused save. Copy its prefix only
    // on that exceptional path, releasing sessions before calling the journal.
    fn current_draft_text(
        &self,
        key: &DraftPartKey,
        part_id: PartId,
        history: &SessionLogHistoryId,
        attempt: u32,
    ) -> Option<String> {
        let sessions = self.sessions();
        let session = sessions.get(&key.session_key)?;
        let part = session.parts.get(&(key.item_id.clone(), part_id))?;
        (session.history_id.as_ref() == Some(history) && part.visible && part.revision == attempt)
            .then(|| part.text.clone())
    }
}

pub(super) struct DraftChanges<'a> {
    pub(super) session: &'a SessionLogKey,
    pub(super) actions: &'a mut Vec<DraftSyncAction>,
    pub(super) current_gen: Option<u64>,
}

impl DraftChanges<'_> {
    pub(super) fn sync(
        &mut self,
        history: Option<&SessionLogHistoryId>,
        item_id: &ItemId,
        part: &mut LivePart,
        addition: Option<(&LiveTextAddition, usize)>,
    ) {
        let (Some(history), Some(generation)) = (history, self.current_gen) else {
            return;
        };
        if part.text.is_empty() {
            return;
        }
        let key = DraftPartKey {
            session_key: self.session.clone(),
            item_id: item_id.clone(),
            part: match part.kind {
                LivePartKind::Text => DraftPart::Text,
                LivePartKind::ToolOutput => DraftPart::ToolOutput,
            },
        };
        if part.draft_journal_gen == Some(generation)
            && let Some((addition, from_byte)) = addition
        {
            self.actions.push(DraftSyncAction::Append {
                key,
                part_id: addition.part_id.clone(),
                history: history.clone(),
                attempt: part.revision,
                from_byte,
                delta: addition.text.clone(),
            });
            return;
        }
        part.draft_journal_gen = Some(generation);
        self.actions.push(DraftSyncAction::Note {
            key,
            history: history.clone(),
            attempt: part.revision,
            text: part.text.clone(),
        });
    }

    pub(super) fn forget_item(&mut self, item_id: &ItemId) {
        if self.current_gen.is_none() {
            return;
        };
        self.actions.push(DraftSyncAction::ForgetItem {
            session: self.session.clone(),
            item_id: item_id.clone(),
        });
    }
}
