use super::{
    EventSinkClosed, ExternalProviderRuntimeError, HistoryReplayFuture, Mutex, MutexGuard,
    ProviderSettingsUpdate, SessionEvent, SessionEventSink, SessionLifecycleFact,
    SessionObservation, SkillView, StreamTurn, TurnId, TypedItemFact,
};
pub(crate) enum StreamFact {
    Event(SessionEvent),
    Item(TypedItemFact),
    Catalogue(ProviderSettingsUpdate),
    Skills(session_event_model::ProviderOffers),
}

/// The lifecycle facts a live reader reports for one flush of `run` in `turn`, in order.
/// Each run of events and typed item changes goes as one stream flush, so the owner admits
/// and publishes it as one batch; a catalogue or skills change keeps its place between them.
pub(crate) fn live_facts(
    facts: Vec<StreamFact>,
    run: provider_session_machines::SessionGeneration,
    turn: Option<TurnId>,
) -> Vec<SessionLifecycleFact> {
    let mut lifecycle = Vec::new();
    let mut observations = Vec::new();
    let flush = |observations: &mut Vec<SessionObservation>, lifecycle: &mut Vec<_>| {
        if !observations.is_empty() {
            lifecycle.push(SessionLifecycleFact::StreamFlush {
                run,
                turn: StreamTurn::Observed(turn),
                observations: std::mem::take(observations),
            });
        }
    };
    for fact in facts {
        match fact {
            StreamFact::Event(event) => observations.push(SessionObservation::Event(event)),
            StreamFact::Item(fact) => observations.push(SessionObservation::Item(fact)),
            StreamFact::Catalogue(update) => {
                flush(&mut observations, &mut lifecycle);
                lifecycle.push(SessionLifecycleFact::CatalogueObserved { run, update });
            }
            StreamFact::Skills(view) => {
                flush(&mut observations, &mut lifecycle);
                lifecycle.push(SessionLifecycleFact::SkillView { run, view });
            }
        }
    }
    flush(&mut observations, &mut lifecycle);
    lifecycle
}

#[derive(Default)]
pub(crate) struct ProjectionBuffer {
    facts: Mutex<Vec<StreamFact>>,
    commands: Option<std::sync::Weak<dyn SessionEventSink>>,
}

impl ProjectionBuffer {
    pub(crate) fn with_commands(commands: Option<std::sync::Weak<dyn SessionEventSink>>) -> Self {
        Self {
            commands,
            ..Self::default()
        }
    }
    pub(super) fn facts(&self) -> MutexGuard<'_, Vec<StreamFact>> {
        self.facts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn take(&self) -> Vec<StreamFact> {
        std::mem::take(&mut self.facts())
    }
}

impl SessionEventSink for ProjectionBuffer {
    fn publish_command_list(&self, id: &str, names: &[String]) {
        if let Some(sink) = self.commands.as_ref().and_then(std::sync::Weak::upgrade) {
            sink.publish_command_list(id, names);
        }
    }
    fn publish_skill_view(&self, _: &str, view: SkillView) -> Result<(), EventSinkClosed> {
        self.publish_offers("", view.into())
    }

    fn publish_offers(
        &self,
        _: &str,
        view: session_event_model::ProviderOffers,
    ) -> Result<(), EventSinkClosed> {
        self.facts().push(StreamFact::Skills(view));
        Ok(())
    }

    fn begin_history_replay(&self, _: &str) -> HistoryReplayFuture<'_> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn publish(&self, _: &str, event: SessionEvent) -> Result<(), EventSinkClosed> {
        self.facts().push(StreamFact::Event(event));
        Ok(())
    }

    fn publish_typed_item(&self, _: &str, fact: TypedItemFact) -> Result<(), EventSinkClosed> {
        self.facts().push(StreamFact::Item(fact));
        Ok(())
    }
}

pub struct ReplayedSessionFacts {
    /// The history's events and typed item changes, in the order the projection made
    /// them: an item's turn is the turn the events around it start and end.
    pub history: Vec<SessionObservation>,
    pub skills: Option<session_event_model::ProviderOffers>,
    pub completeness: switchboard_harness_contracts::ReplayCompleteness,
}

impl ReplayedSessionFacts {
    /// A load's projected history, as the restore reports it. A catalogue change cannot be
    /// part of a replay.
    pub(crate) fn from_projected(
        facts: Vec<StreamFact>,
        completeness: switchboard_harness_contracts::ReplayCompleteness,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        let mut result = Self {
            history: Vec::new(),
            skills: None,
            completeness,
        };
        for fact in facts {
            match fact {
                StreamFact::Event(event) => result.history.push(SessionObservation::Event(event)),
                StreamFact::Item(fact) => result.history.push(SessionObservation::Item(fact)),
                StreamFact::Skills(view) => result.skills = Some(view),
                StreamFact::Catalogue(_) => {
                    return Err(ExternalProviderRuntimeError::HistoryReplayUnavailable);
                }
            }
        }
        Ok(result)
    }
}
