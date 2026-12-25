//! One choice history shared by every worker that can open the same session.
use super::{
    LaneRequest, SessionStoreError, SessionStoreGuard, SessionStoreSettlement, SessionStoreWrite,
};
use collaboration_protocol::SessionRef;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
};
use switchboard_session_store_contracts::{ConfirmedSessionChoice, ProviderSessionResumeInputs};
use tokio_util::sync::CancellationToken;

#[path = "session_choice_shutdown.rs"]
mod shutdown;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ChoiceKind {
    Model,
    Effort,
    Mode,
}

impl ChoiceKind {
    const ORDER: [Self; 3] = [Self::Model, Self::Effort, Self::Mode];
    fn name(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Effort => "effort",
            Self::Mode => "mode",
        }
    }
}

#[derive(Clone)]
enum Progress {
    Pending(String),
    Saved(String),
    Refused(SessionStoreError),
}

#[derive(Clone)]
struct Choice {
    number: u128,
    offered_at_ms: i64,
    progress: Progress,
}

#[derive(Default)]
struct History {
    next_number: u128,
    sessions: BTreeMap<SessionRef, BTreeMap<ChoiceKind, Choice>>,
}

#[derive(Clone, Default)]
pub struct UnsavedChoiceBook(Arc<Mutex<History>>);

#[derive(Clone, Copy)]
pub(super) struct ChoiceOffer {
    kind: ChoiceKind,
    number: u128,
}

impl UnsavedChoiceBook {
    fn history(&self) -> MutexGuard<'_, History> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    // Register only after admission. A replacement can then see a choice even
    // if the original worker has not reached its queue entry yet.
    pub(super) fn offer(
        &self,
        target: &SessionRef,
        request: &LaneRequest,
        offered_at_ms: i64,
    ) -> Option<ChoiceOffer> {
        let LaneRequest::Write(write) = request else {
            return None;
        };
        let (kind, value) = match write {
            SessionStoreWrite::SaveMode(value) => (ChoiceKind::Mode, value),
            SessionStoreWrite::SaveChoice(ConfirmedSessionChoice::Model(value)) => {
                (ChoiceKind::Model, value)
            }
            SessionStoreWrite::SaveChoice(ConfirmedSessionChoice::Effort(value)) => {
                (ChoiceKind::Effort, value)
            }
            _ => return None,
        };
        let mut history = self.history();
        history.next_number += 1;
        let number = history.next_number;
        let choices = history.sessions.entry(target.clone()).or_default();
        if kind == ChoiceKind::Model {
            choices.remove(&ChoiceKind::Effort);
        }
        choices.insert(
            kind,
            Choice {
                number,
                offered_at_ms,
                progress: Progress::Pending(value.clone()),
            },
        );
        Some(ChoiceOffer { kind, number })
    }

    pub(super) fn receipt(
        &self,
        target: &SessionRef,
        offer: ChoiceOffer,
    ) -> Result<SessionStoreSettlement, SessionStoreError> {
        let history = self.history();
        let choices = history
            .sessions
            .get(target)
            .ok_or(SessionStoreError::CommitOutcomeUnknown)?;
        let latest = choices.get(&offer.kind).or_else(|| {
            if offer.kind == ChoiceKind::Effort {
                choices.get(&ChoiceKind::Model)
            } else {
                None
            }
        });
        match latest.map(|choice| &choice.progress) {
            Some(Progress::Saved(_)) if offer.kind == ChoiceKind::Mode => {
                Ok(SessionStoreSettlement::ModeSaved)
            }
            Some(Progress::Saved(_)) => Ok(SessionStoreSettlement::ChoiceSaved),
            Some(Progress::Refused(error)) => Err(*error),
            Some(Progress::Pending(_)) | None => Err(SessionStoreError::CommitOutcomeUnknown),
        }
    }

    pub(super) fn overlay(
        &self,
        target: &SessionRef,
        resume: &mut ProviderSessionResumeInputs,
        activation: bool,
    ) {
        let history = self.history();
        let Some(choices) = history.sessions.get(target) else {
            return;
        };
        for (kind, choice) in choices {
            let value = match &choice.progress {
                Progress::Pending(value) => value,
                Progress::Saved(value) if activation => value,
                Progress::Saved(_) | Progress::Refused(_) => continue,
            };
            match kind {
                ChoiceKind::Model => {
                    resume.requested_model = Some(value.clone());
                    resume.requested_effort = None;
                }
                ChoiceKind::Effort => resume.requested_effort = Some(value.clone()),
                ChoiceKind::Mode => resume.requested_mode = Some(value.clone()),
            }
        }
    }

    fn pending(&self, target: &SessionRef, kind: ChoiceKind) -> Option<Choice> {
        let history = self.history();
        let choices = history.sessions.get(target)?;
        if kind == ChoiceKind::Effort
            && choices
                .get(&ChoiceKind::Model)
                .is_some_and(|choice| matches!(choice.progress, Progress::Pending(_)))
        {
            return None;
        }
        choices
            .get(&kind)
            .filter(|choice| matches!(choice.progress, Progress::Pending(_)))
            .cloned()
    }

    // The caller keeps the store guard for the entire pass. Never hold the
    // synchronous book lock over SQLite or replace an intervening newer offer.
    pub(super) async fn retry(
        &self,
        store: &mut dyn SessionStoreGuard,
        target: &SessionRef,
        own: Option<ChoiceOffer>,
        stop_now: Option<&CancellationToken>,
    ) {
        for kind in ChoiceKind::ORDER {
            if stop_now.is_some_and(CancellationToken::is_cancelled) {
                break;
            }
            let Some(Choice {
                number,
                offered_at_ms: at,
                progress: Progress::Pending(value),
            }) = self.pending(target, kind)
            else {
                continue;
            };
            let result = match kind {
                ChoiceKind::Mode => store.record_session_mode(target, &value, at).await,
                ChoiceKind::Model => {
                    store
                        .record_session_choice(
                            target,
                            ConfirmedSessionChoice::Model(value.clone()),
                            at,
                        )
                        .await
                }
                ChoiceKind::Effort => {
                    store
                        .record_session_choice(
                            target,
                            ConfirmedSessionChoice::Effort(value.clone()),
                            at,
                        )
                        .await
                }
            };
            let progress = match result {
                Ok(()) => Progress::Saved(value),
                Err(SessionStoreError::CommitOutcomeUnknown) => continue,
                Err(error) => {
                    if own.is_none_or(|offer| offer.number != number) {
                        tracing::warn!(name: "session_choice_retry_refused", session_id = %String::from(target.session_id.clone()), setting = kind.name(), store_error = ?error, "session choice retry refused");
                    }
                    Progress::Refused(error)
                }
            };
            if let Some(current) = self
                .history()
                .sessions
                .get_mut(target)
                .and_then(|choices| choices.get_mut(&kind))
                && current.number == number
            {
                current.progress = progress;
            }
        }
    }

    pub(super) fn has_pending(&self, target: &SessionRef) -> bool {
        self.history().sessions.get(target).is_some_and(|choices| {
            choices
                .values()
                .any(|choice| matches!(choice.progress, Progress::Pending(_)))
        })
    }
}
