//! Pending choices belong to the FIFO writer, across owner handovers.
use super::{
    LaneRequest, SessionStoreError, SessionStoreGuard, SessionStoreLaneWriter,
    SessionStoreSettlement, SessionStoreWrite,
};
use collaboration_protocol::SessionRef;
use switchboard_session_store_contracts::{ConfirmedSessionChoice, ProviderSessionResumeInputs};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChoiceKind {
    Model,
    Effort,
    Mode,
}

struct PendingChoice {
    value: String,
    offered_at_ms: i64,
}

#[derive(Default)]
pub(super) struct UnsavedChoices {
    model: Option<PendingChoice>,
    effort: Option<PendingChoice>,
    mode: Option<PendingChoice>,
}

impl UnsavedChoices {
    fn slot(&mut self, kind: ChoiceKind) -> &mut Option<PendingChoice> {
        match kind {
            ChoiceKind::Model => &mut self.model,
            ChoiceKind::Effort => &mut self.effort,
            ChoiceKind::Mode => &mut self.mode,
        }
    }

    pub(super) fn overlay(&self, resume: &mut ProviderSessionResumeInputs) {
        if let Some(mode) = &self.mode {
            resume.requested_mode = Some(mode.value.clone());
        }
        if let Some(model) = &self.model {
            resume.requested_model = Some(model.value.clone());
            resume.requested_effort = None;
        }
        if let Some(effort) = &self.effort {
            resume.requested_effort = Some(effort.value.clone());
        }
    }

    async fn save(
        &mut self,
        store: &mut dyn SessionStoreGuard,
        target: &SessionRef,
        kind: ChoiceKind,
        choice: PendingChoice,
    ) -> Result<SessionStoreSettlement, SessionStoreError> {
        let at = choice.offered_at_ms;
        let result = match kind {
            ChoiceKind::Mode => store
                .record_session_mode(target, &choice.value, at)
                .await
                .map(|()| SessionStoreSettlement::ModeSaved),
            ChoiceKind::Model => store
                .record_session_choice(
                    target,
                    ConfirmedSessionChoice::Model(choice.value.clone()),
                    at,
                )
                .await
                .map(|()| SessionStoreSettlement::ChoiceSaved),
            // A later model write clears effort, even if its first attempt committed.
            ChoiceKind::Effort if self.model.is_some() => {
                Err(SessionStoreError::CommitOutcomeUnknown)
            }
            ChoiceKind::Effort => store
                .record_session_choice(
                    target,
                    ConfirmedSessionChoice::Effort(choice.value.clone()),
                    at,
                )
                .await
                .map(|()| SessionStoreSettlement::ChoiceSaved),
        };
        if matches!(result, Err(SessionStoreError::CommitOutcomeUnknown)) {
            *self.slot(kind) = Some(choice);
        }
        result
    }

    pub(super) async fn save_mode(
        &mut self,
        store: &mut dyn SessionStoreGuard,
        target: &SessionRef,
        value: String,
        offered_at_ms: i64,
    ) -> Result<SessionStoreSettlement, SessionStoreError> {
        self.save(
            store,
            target,
            ChoiceKind::Mode,
            PendingChoice {
                value,
                offered_at_ms,
            },
        )
        .await
    }

    pub(super) async fn save_choice(
        &mut self,
        store: &mut dyn SessionStoreGuard,
        target: &SessionRef,
        choice: ConfirmedSessionChoice,
        offered_at_ms: i64,
    ) -> Result<SessionStoreSettlement, SessionStoreError> {
        let (kind, value) = match choice {
            ConfirmedSessionChoice::Model(value) => (ChoiceKind::Model, value),
            ConfirmedSessionChoice::Effort(value) => (ChoiceKind::Effort, value),
        };
        self.save(
            store,
            target,
            kind,
            PendingChoice {
                value,
                offered_at_ms,
            },
        )
        .await
    }
}

impl SessionStoreLaneWriter {
    pub(super) async fn retry_before(&mut self, request: &LaneRequest) {
        let pending = &mut self.unsaved_choices;
        match request {
            LaneRequest::Write(SessionStoreWrite::SaveChoice(ConfirmedSessionChoice::Model(_))) => {
                pending.model = None;
                pending.effort = None;
            }
            LaneRequest::Write(SessionStoreWrite::SaveChoice(ConfirmedSessionChoice::Effort(
                _,
            ))) => pending.effort = None,
            LaneRequest::Write(SessionStoreWrite::SaveMode(_)) => pending.mode = None,
            _ => {}
        }
        self.retry_choices(false).await;
    }

    pub(super) async fn retry_choices(&mut self, closing: bool) {
        let pending = &mut self.unsaved_choices;
        if pending.model.is_none() && pending.effort.is_none() && pending.mode.is_none() {
            return;
        }
        let mut store = self.store.lock().await;
        for (kind, setting) in [
            (ChoiceKind::Model, "model"),
            (ChoiceKind::Effort, "effort"),
            (ChoiceKind::Mode, "mode"),
        ] {
            let Some(choice) = pending.slot(kind).take() else {
                continue;
            };
            if let Err(error) = pending
                .save(store.as_mut(), &self.target, kind, choice)
                .await
            {
                if error != SessionStoreError::CommitOutcomeUnknown {
                    tracing::warn!(
                        name: "session_choice_retry_refused",
                        session_id = %String::from(self.target.session_id.clone()),
                        setting,
                        store_error = ?error,
                        "session choice retry refused"
                    );
                } else if closing {
                    tracing::warn!(
                        name: "session_choice_pending_at_close",
                        session_id = %String::from(self.target.session_id.clone()),
                        setting,
                        store_error = ?error,
                        "session choice still pending at lane close"
                    );
                }
            }
        }
    }
}
