//! Committed presentation facts carried into a publication rebase.

use super::{OwnerRejection, OwnerResult, OwnerTransition};
use crate::provider_settings_catalog::ProviderSettingsUpdate;
use crate::session_lifecycle_machine::{LoadAttempt, RestoreVia};
use crate::session_owner::{
    AcceptedRunSettings, ObservedRunActivity, PublicationFact, RunAttempt, SessionLifecycle,
    SessionOwnerState, SessionProjection, SessionPublication,
};
use crate::session_turn_machine::{SessionTurn, TurnId};
use crate::{ProviderSettingKind, ProviderSettingsCatalog, SessionGeneration};
use session_event_model::{
    CapabilityReport, PendingInteraction, PendingInteractions, SessionEvent, SessionSettings,
    SessionState, SkillView, TypedItemFact,
};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::session_owner) struct OwnerProjection {
    capabilities: Option<CapabilityReport>,
    settings: Option<SessionSettings>,
    pub(super) skills: SkillView,
    offered_commands: Vec<session_event_model::OfferedCommand>,
    pending: BTreeMap<String, PendingInteraction>,
}

impl Default for OwnerProjection {
    fn default() -> Self {
        Self {
            capabilities: None,
            settings: None,
            skills: SkillView::Unknown,
            offered_commands: Vec::new(),
            pending: BTreeMap::new(),
        }
    }
}

impl SessionOwnerState {
    pub(super) fn project_snapshot(&self, turn: SessionTurn) -> SessionProjection {
        let projection = &self.ports.projection;
        let state = match self.lifecycle() {
            SessionLifecycle::NotLoaded { .. } | SessionLifecycle::Loading { .. } => {
                SessionState::Unloaded
            }
            SessionLifecycle::Live { .. } | SessionLifecycle::Closing { .. } => {
                let pending =
                    PendingInteractions::new(projection.pending.values().cloned().collect());
                if let Some(pending) = pending {
                    SessionState::RequiresAction { pending }
                } else if turn == SessionTurn::Idle && !self.ports.unattributed_running {
                    SessionState::Idle
                } else {
                    SessionState::Running
                }
            }
        };
        SessionProjection {
            state,
            capabilities: projection.capabilities.clone(),
            settings: projection.settings.clone(),
            skills: projection.skills.clone(),
            offered_commands: projection.offered_commands.clone(),
        }
    }
}

impl OwnerTransition {
    pub(super) fn shows_unattributed_running_event(&self) -> bool {
        self.next.published_turn() == SessionTurn::Idle
            && self.next.ports.projection.pending.is_empty()
    }

    pub(super) fn activity_fact(&self, generation: SessionGeneration) -> SessionPublication {
        SessionPublication::ActivityObserved {
            generation,
            running: self.next.ports.unattributed_running,
        }
    }

    // Silence cannot prove Idle. Close, RunLost and ConnectionLost clear running activity.
    // Commit Idle even if the queued prompt cannot start.
    pub(super) fn observe_activity(
        &mut self,
        run: SessionGeneration,
        activity: ObservedRunActivity,
    ) -> OwnerResult {
        if !self.is_live(run) {
            return Err(OwnerRejection::IgnoredLate);
        }
        let running = activity == ObservedRunActivity::Running;
        let changed = self.next.ports.unattributed_running != running;
        self.next.ports.unattributed_running = running;
        if changed && self.shows_unattributed_running_event() {
            self.publish_fact(self.activity_fact(run));
        }
        if !running {
            let (before_drive, effects_len) = (self.next.clone(), self.effects.len());
            if self.drive_prompt_line().is_err() {
                self.next = before_drive;
                self.effects.truncate(effects_len);
            }
        }
        Ok(())
    }

    pub(super) fn publish_accepted_catalogue(
        &mut self,
        run: SessionGeneration,
        catalogue: Arc<ProviderSettingsCatalog>,
    ) {
        let settings = catalogue.to_session_settings();
        self.next.ports.settings_catalogue = Some(Arc::clone(&catalogue));
        self.next.ports.projection.settings = Some(settings.clone());
        self.offer_commit(vec![PublicationFact::Settings {
            run,
            settings,
            observed: self.next.ports.observed.clone(),
            accepted: Some(AcceptedRunSettings {
                catalogue,
                router_auto_requested: self.next.ports.router_auto_requested,
            }),
        }]);
    }

    pub(super) fn observe_live_catalogue(
        &mut self,
        run: SessionGeneration,
        update: ProviderSettingsUpdate,
    ) -> OwnerResult {
        if !self.is_live(run) {
            return Err(OwnerRejection::IgnoredLate);
        }
        let current = self
            .next
            .ports
            .settings_catalogue
            .clone()
            .ok_or(OwnerRejection::IgnoredLate)?;
        let mut catalogue = current.as_ref().clone();
        let ordered = matches!(update, ProviderSettingsUpdate::Ordered { .. });
        catalogue.apply_update(update);
        if !ordered && !self.accepts_stream_setting(ProviderSettingKind::Mode) {
            catalogue.apply_late_setting_readback(ProviderSettingKind::Mode, &current);
        }
        // A report can refresh the value inside a hold. It cannot answer
        // the open command or release its outcome-unknown fence.
        for &kind in catalogue.reported_at.keys() {
            if catalogue.reported_at.get(&kind) == current.reported_at.get(&kind)
                || self.accepts_stream_setting(kind)
            {
                continue;
            }
            if let Some(value) = catalogue.setting_value(kind) {
                self.cell_move(crate::session_cell_machine::SessionCellEvent::Setting {
                    kind,
                    event: crate::session_setting_machine::SessionSettingEvent::Observed {
                        value: value.clone(),
                    },
                })?;
                let held = self.setting_fenced(kind)
                    || self.next.cell.settings.get(&kind).is_some_and(
                        crate::session_setting_machine::SessionSetting::outcome_unknown,
                    );
                let evidence = self.next.ports.observed.entry(kind).or_insert(
                    crate::session_owner::SettingEvidence {
                        value: crate::session_owner::ObservedSetting::Unknown,
                        cause: None,
                    },
                );
                evidence.value = if held {
                    crate::session_owner::ObservedSetting::LastConfirmed(value)
                } else {
                    crate::session_owner::ObservedSetting::Confirmed(value)
                };
            }
        }
        let settings = catalogue.to_session_settings();
        self.observe_catalogue_values(&settings)?;
        self.observe_fast_value(&catalogue)?;
        self.publish_accepted_catalogue(run, Arc::new(catalogue));
        Ok(())
    }

    pub(super) fn accepts_stream_setting(&self, kind: ProviderSettingKind) -> bool {
        !self.setting_fenced(kind)
            && self.next.cell.settings.get(&kind).is_none_or(|setting| {
                matches!(
                    setting,
                    crate::session_setting_machine::SessionSetting::Current { .. }
                )
            })
    }

    pub(super) fn resolve_previous_turn_interactions(&mut self, run: SessionGeneration) {
        let facts = std::mem::take(&mut self.next.ports.projection.pending)
            .into_keys()
            .map(|request_id| PublicationFact::Stream {
                run,
                event: SessionEvent::InteractionResolved { request_id },
            })
            .collect::<Vec<_>>();
        if !facts.is_empty() {
            self.offer_commit(facts);
        }
    }
    pub(super) fn observe_replay(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        history: Vec<crate::session_owner::SessionObservation>,
    ) -> OwnerResult {
        if self.next.lifecycle()
            != (SessionLifecycle::Loading {
                generation: run.generation,
                attempt: run.attempt,
                via: RestoreVia::Load,
            })
        {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.next.ports.replay.extend(history);
        Ok(())
    }

    /// Whether a live stream observation still belongs to the current run and turn.
    fn admits_stream(&self, run: SessionGeneration, expected_turn: Option<TurnId>) -> bool {
        matches!(
            self.next.lifecycle(),
            SessionLifecycle::Live { generation }
                | SessionLifecycle::Closing { generation, .. } if generation == run
        ) && !expected_turn.is_some_and(|expected| match self.next.published_turn() {
            SessionTurn::Running { turn } | SessionTurn::Cancelling { turn } => turn != expected,
            SessionTurn::Idle => true,
        })
    }

    pub(super) fn observe_stream_item(
        &mut self,
        run: SessionGeneration,
        expected_turn: Option<TurnId>,
        fact: TypedItemFact,
    ) -> OwnerResult {
        if !self.admits_stream(run, expected_turn) {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.offer_commit(vec![PublicationFact::StreamItem { run, fact }]);
        Ok(())
    }

    pub(super) fn observe_stream(
        &mut self,
        run: SessionGeneration,
        expected_turn: Option<TurnId>,
        event: SessionEvent,
    ) -> OwnerResult {
        if !self.admits_stream(run, expected_turn) {
            return Err(OwnerRejection::IgnoredLate);
        }
        let mut facts = Vec::new();
        self.append_stream_event(run, event, &mut facts)?;
        self.offer_commit(facts);
        Ok(())
    }

    /// What one harness update showed on the live stream, in order, admitted against the
    /// run and turn once and published as one batch. Each event keeps its own rule, and one
    /// the owner does not take leaves out only itself; typed item changes go as they came.
    pub(super) fn observe_stream_flush(
        &mut self,
        run: SessionGeneration,
        expected_turn: Option<TurnId>,
        observations: Vec<crate::session_owner::SessionObservation>,
    ) -> OwnerResult {
        use crate::session_owner::SessionObservation;

        if !self.admits_stream(run, expected_turn) {
            return Err(OwnerRejection::IgnoredLate);
        }
        let mut facts = Vec::with_capacity(observations.len());
        for observation in observations {
            match observation {
                SessionObservation::Event(event) => {
                    // A refused observation is omitted without dropping the rest of the flush.
                    let _result = self.append_stream_event(run, event, &mut facts);
                }
                SessionObservation::Item(fact) => {
                    facts.push(PublicationFact::StreamItem { run, fact });
                }
            }
        }
        if facts.is_empty() {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.offer_commit(facts);
        Ok(())
    }

    fn append_stream_event(
        &mut self,
        run: SessionGeneration,
        event: SessionEvent,
        facts: &mut Vec<PublicationFact>,
    ) -> OwnerResult {
        self.project_stream_event(&event)?;
        let sync_activity = matches!(event, SessionEvent::InteractionResolved { .. })
            && self.shows_unattributed_running_event();
        facts.push(PublicationFact::Stream { run, event });
        if sync_activity {
            facts.push(PublicationFact::Live(self.activity_fact(run)));
        }
        Ok(())
    }

    /// A live event's own rule for the owner's projection: what it records, or why the
    /// owner does not take it. A rule that refuses leaves the owner as it was.
    fn project_stream_event(&mut self, event: &SessionEvent) -> OwnerResult {
        let projection = &mut self.next.ports.projection;
        match event {
            SessionEvent::ItemStarted { .. }
            | SessionEvent::ItemUpdated { .. }
            | SessionEvent::ItemCompleted { .. } => {}
            SessionEvent::InteractionRequested { interaction } => {
                if projection.pending.contains_key(interaction.request_id()) {
                    return Err(OwnerRejection::IgnoredLate);
                }
                projection
                    .pending
                    .insert(interaction.request_id().to_owned(), interaction.clone());
            }
            SessionEvent::InteractionResolved { request_id } => {
                if projection.pending.remove(request_id).is_none() {
                    return Err(OwnerRejection::IgnoredLate);
                }
            }
            SessionEvent::CapabilitiesChanged { capabilities } => {
                projection.capabilities = Some(capabilities.clone());
            }
            SessionEvent::SettingsChanged { settings } => {
                // Its setting moves can fail part way; keep the owner as it was if they do.
                let (before, effects) = (self.next.clone(), self.effects.len());
                if let Err(rejection) = self.observe_catalogue_values(settings) {
                    self.next = before;
                    self.effects.truncate(effects);
                    return Err(rejection);
                }
                self.next.ports.projection.settings = Some(settings.clone());
            }
            SessionEvent::TurnStarted { .. }
            | SessionEvent::InputAccepted { .. }
            | SessionEvent::TurnEnded { .. }
            | SessionEvent::StateChanged { .. }
            | SessionEvent::ResyncRequired { .. } => return Err(OwnerRejection::IgnoredLate),
        }
        Ok(())
    }

    pub(super) fn observe_catalogue_values(&mut self, settings: &SessionSettings) -> OwnerResult {
        self.observe_session_values(settings, |_| true)
    }

    pub(super) fn observe_session_values(
        &mut self,
        settings: &SessionSettings,
        reported: impl Fn(ProviderSettingKind) -> bool,
    ) -> OwnerResult {
        use crate::{
            ProviderSettingKind,
            session_cell_machine::SessionCellEvent,
            session_owner::{ObservedSetting, SettingEvidence},
            session_setting_machine::{SessionSettingEvent, SettingValueId},
        };
        for (kind, value) in [
            (ProviderSettingKind::Mode, settings.mode.as_ref()),
            (ProviderSettingKind::Model, settings.model.as_ref()),
            (ProviderSettingKind::Effort, settings.effort.as_ref()),
        ] {
            if !reported(kind) || !self.accepts_stream_setting(kind) {
                continue;
            }
            if let Some(value) = value {
                let value = SettingValueId(value.clone());
                self.cell_move(SessionCellEvent::Setting {
                    kind,
                    event: SessionSettingEvent::Observed {
                        value: value.clone(),
                    },
                })?;
                self.next.ports.observed.insert(
                    kind,
                    SettingEvidence {
                        value: ObservedSetting::Confirmed(value),
                        cause: None,
                    },
                );
            } else {
                self.next.ports.observed.remove(&kind);
            }
        }
        Ok(())
    }

    pub(super) fn observe_submitted_input(
        &mut self,
        input: &crate::session_owner::OwnerInput,
        item: session_event_model::SessionItem,
    ) -> OwnerResult {
        let run = input.generation;
        if self.next.cell.run_generation() != Some(run)
            || !self.next.ports.admitted_inputs.contains(&input.input)
            || !matches!(self.next.published_turn(),
                SessionTurn::Running { turn } | SessionTurn::Cancelling { turn } if turn == input.turn)
        {
            return Err(OwnerRejection::IgnoredLate);
        }
        let item_id = item.item_id.clone();
        self.offer_commit(vec![
            PublicationFact::Stream {
                run,
                event: SessionEvent::ItemStarted { item },
            },
            PublicationFact::Stream {
                run,
                event: SessionEvent::ItemCompleted { item_id },
            },
        ]);
        Ok(())
    }

    pub(super) fn observe_skill_view(
        &mut self,
        run: SessionGeneration,
        offers: session_event_model::ProviderOffers,
    ) -> OwnerResult {
        self.require_live(run)?;
        let view = offers.skills;
        self.next.ports.projection.offered_commands = offers.offered_commands;
        self.next.ports.projection.skills = view.clone();
        self.offer_commit(vec![PublicationFact::Skills { run, view }]);
        Ok(())
    }

    pub(super) fn apply_committed_projection(
        &mut self,
        fact: &SessionPublication,
        facts: &mut Vec<PublicationFact>,
    ) {
        let projection = &mut self.next.ports.projection;
        match fact {
            SessionPublication::Closed(run) | SessionPublication::Unloaded(run) => {
                for (request_id, _) in std::mem::take(&mut projection.pending) {
                    facts.push(PublicationFact::Stream {
                        run: *run,
                        event: SessionEvent::InteractionResolved { request_id },
                    });
                }
                projection.capabilities = None;
                projection.settings = None;
                projection.skills = SkillView::Unknown;
                projection.offered_commands.clear();
            }
            SessionPublication::TurnEnded { generation, .. } => {
                for (request_id, _) in std::mem::take(&mut projection.pending) {
                    facts.push(PublicationFact::Stream {
                        run: *generation,
                        event: SessionEvent::InteractionResolved { request_id },
                    });
                }
            }
            _ => {}
        }
    }

    pub(super) fn project_restore_setup(
        &mut self,
        capabilities: &CapabilityReport,
        settings: &SessionSettings,
    ) {
        let projection = &mut self.next.ports.projection;
        projection.capabilities = Some(capabilities.clone());
        projection.settings = Some(settings.clone());
    }
}
