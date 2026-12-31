//! Decide whether the request starts, steers, waits or is refused.
use super::{OwnerRejection, OwnerResult, OwnerTransition};
use crate::SessionGeneration;
use crate::queued_entry_machine::QueuedEntryEffect;
use crate::session_cell_machine::{QueuedOperation, SessionCellEffect, SessionCellEvent};
use crate::session_owner::{
    DeliveryPlacementKind, EffectInProgress, InputWait, OwnerEffect, OwnerInput, PendingPrompt,
    PromptAdmission, SessionOwnerRefusal, SteerOrigin, UndoProgress,
};
use crate::session_turn_machine::SessionTurn;
use session_event_model::InputId;

const MAX_WAITING_PROMPTS: usize = 128;

impl OwnerTransition {
    pub(super) fn admit_selected_prompt(
        &mut self,
        input: OwnerInput,
        admission: PromptAdmission,
        selected: Vec<session_event_model::SelectedSkill>,
    ) -> OwnerResult {
        if !selected.is_empty()
            && self.is_live(input.generation)
            && (!selected
                .iter()
                .all(|skill| self.next.ports.projection.skills.contains_selection(skill))
                || matches!(
                    admission,
                    PromptAdmission::Auto { .. }
                        | PromptAdmission::DeliveryAuto {
                            steering_supported: true
                        }
                ) && self.next.turn() != SessionTurn::Idle)
        {
            return Err(SessionOwnerRefusal::SkillSelectionChanged.into());
        }
        self.next
            .ports
            .selected_skills
            .insert(input.input.clone(), selected);
        self.admit_prompt(input, admission)
    }

    pub(super) fn admit_prompt(
        &mut self,
        input: OwnerInput,
        admission: PromptAdmission,
    ) -> OwnerResult {
        if admission == PromptAdmission::DirectWhenIdle {
            return self.admit_idle_prompt(input);
        }
        self.admit_prompt_on_run(input, admission, false)
    }

    pub(super) fn admit_prompt_on_run(
        &mut self,
        input: OwnerInput,
        admission: PromptAdmission,
        replacement: bool,
    ) -> OwnerResult {
        if self.next.cell.run_generation() != Some(input.generation) {
            return Err(SessionOwnerRefusal::GenerationChanged.into());
        }
        if self.next.cell.settings_held() {
            return Err(SessionOwnerRefusal::SettingsUnresolved.into());
        }
        if let SessionTurn::Running { turn } = self.next.turn() {
            match admission {
                PromptAdmission::Auto { steering_supported } => {
                    return self.admit_existing_steer(
                        OwnerInput { turn, ..input },
                        steering_supported,
                        SteerOrigin::Auto,
                    );
                }
                PromptAdmission::DeliveryAuto {
                    steering_supported: true,
                } => {
                    return self.admit_existing_steer(
                        OwnerInput { turn, ..input },
                        true,
                        SteerOrigin::Auto,
                    );
                }
                _ => {}
            }
        }
        // The one exception: `Direct` waits for a setting change, when nothing else comes first.
        // That takes seconds and always ends, by the deadlines of the change. A refusal would be
        // worse for who changes the model and sends: the list of the command service would stop.
        let waits_for_a_setting_only = admission == PromptAdmission::Direct
            && self.next.prompts.is_empty()
            && self.line_blocker() == Some(EffectInProgress::SettingChange);
        if admission == PromptAdmission::Direct
            && !waits_for_a_setting_only
            && self.is_live(input.generation)
            && let Some(blocker) = self.new_prompt_blocker()
        {
            return Err(SessionOwnerRefusal::EffectInProgress(blocker).into());
        }
        // Otherwise it starts at once or it waits, and whoever waits is told so.
        let starts_at_once = self.line_can_start(input.generation) && self.next.prompts.is_empty();
        let queued =
            admission == PromptAdmission::Queue || !(starts_at_once || waits_for_a_setting_only);
        if queued
            && matches!(
                admission,
                PromptAdmission::Queue | PromptAdmission::DeliveryAuto { .. }
            )
            && self
                .next
                .ports
                .projection
                .capabilities
                .as_ref()
                .is_some_and(|report| report.queue.is_none())
        {
            return Err(SessionOwnerRefusal::QueueUnsupported.into());
        }
        if queued
            && self
                .next
                .prompts
                .values()
                .filter(|pending| pending.wait != InputWait::Wire)
                .count()
                >= MAX_WAITING_PROMPTS
        {
            return Err(SessionOwnerRefusal::QueueFull.into());
        }
        if !replacement {
            self.require_new_input(&input.input)?;
        }
        if let Some(restore) = self.next.restore {
            self.depend_on_restore(input.operation, restore.run())?;
        }
        let operation = QueuedOperation(input.input.as_str().to_owned());
        let effects = self.cell_move(SessionCellEvent::Enqueue { operation })?;
        let Some(sequence) = effects.into_iter().find_map(|effect| match effect {
            SessionCellEffect::Queued { sequence, .. } => Some(sequence),
            _ => None,
        }) else {
            return Err(OwnerRejection::IgnoredLate);
        };
        self.next.ports.admitted_inputs.insert(input.input.clone());
        if queued && !self.await_delivery_evidence(&input, DeliveryPlacementKind::Queue) {
            self.effects.push(OwnerEffect::InputQueued(input.clone()));
        }
        self.next.prompts.insert(
            sequence,
            PendingPrompt {
                undo: UndoProgress::Asked,
                input,
                wait: InputWait::Admission,
                queued,
                parked_mark: None,
                recording: None,
                choose_steer_if_a_turn_starts: matches!(
                    admission,
                    PromptAdmission::Auto {
                        steering_supported: true
                    }
                ),
            },
        );
        self.drive_prompt_line()
    }

    pub(super) fn require_new_input(&self, input: &InputId) -> OwnerResult {
        let known = self
            .next
            .prompts
            .values()
            .map(|pending| &pending.input.input)
            .chain(self.next.steer.iter().map(|pending| &pending.input.input))
            .any(|pending| pending == input);
        if known || self.next.ports.admitted_inputs.contains(input) {
            Err(SessionOwnerRefusal::InputAlreadyAdmitted.into())
        } else {
            Ok(())
        }
    }

    pub(super) fn steer_contending_auto_after_take(
        &mut self,
        foreground: &OwnerInput,
    ) -> OwnerResult {
        if self.next.steer.is_some() {
            return Ok(());
        }
        let Some((&sequence, waiting)) = self
            .next
            .prompts
            .iter()
            .find(|(_, pending)| pending.wait == InputWait::Admission)
        else {
            return Ok(());
        };
        if !waiting.choose_steer_if_a_turn_starts
            || waiting.input.generation != foreground.generation
            || self
                .next
                .ports
                .selected_skills
                .get(&waiting.input.input)
                .is_some_and(|items| !items.is_empty())
        {
            return Ok(());
        }
        // Auto was waiting for a placement. Its line entry has never reached
        // a mark, so withdraw it locally and keep the same operation and input.
        let input = OwnerInput {
            turn: foreground.turn,
            ..waiting.input.clone()
        };
        let operation = QueuedOperation(input.input.as_str().to_owned());
        let effects = self.cell_move(SessionCellEvent::CancelEntry { operation })?;
        if !matches!(effects.as_slice(), [SessionCellEffect::Entry { sequence: removed, effect: QueuedEntryEffect::SettleNotSent(_), .. }] if *removed == sequence)
        {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.next.prompts.remove(&sequence);
        self.next.ports.admitted_inputs.remove(&input.input);
        self.admit_existing_steer(input, true, SteerOrigin::Auto)
    }

    pub(super) fn selected_skills_current(&self, input: &InputId) -> bool {
        self.next
            .ports
            .selected_skills
            .get(input)
            .is_none_or(|selected| {
                selected
                    .iter()
                    .all(|skill| self.next.ports.projection.skills.contains_selection(skill))
            })
    }

    pub(super) fn admit_idle_prompt(&mut self, input: OwnerInput) -> OwnerResult {
        self.require_live(input.generation)?;
        if let Some(blocker) = self.new_prompt_blocker() {
            return Err(SessionOwnerRefusal::EffectInProgress(blocker).into());
        }
        self.admit_prompt(input, PromptAdmission::Direct)
    }

    /// Whether the line may start its first prompt now. The line is driven by this, and an
    /// admission asks the same, so that what waits and who is told cannot differ.
    pub(super) fn line_can_start(&self, generation: SessionGeneration) -> bool {
        self.next.ports.connection_alive
            && self.is_live(generation)
            && !self.next.cell.settings_held()
            && self.line_blocker().is_none()
    }

    fn line_blocker(&self) -> Option<EffectInProgress> {
        self.prompt_blocker().or_else(|| {
            self.next
                .setting
                .is_some()
                .then_some(EffectInProgress::SettingChange)
        })
    }

    /// What comes before a prompt that is admitted now: what holds the line, or a prompt in it.
    fn new_prompt_blocker(&self) -> Option<EffectInProgress> {
        self.line_blocker()
            .or_else(|| (!self.next.prompts.is_empty()).then_some(EffectInProgress::QueuedPrompts))
    }

    pub(super) fn prompt_in_progress(&self) -> bool {
        self.prompt_blocker().is_some()
    }

    fn prompt_blocker(&self) -> Option<EffectInProgress> {
        if self.next.turn() != SessionTurn::Idle || self.next.ports.unattributed_running {
            return Some(EffectInProgress::TurnInProgress);
        }
        self.next
            .prompts
            .values()
            .any(|pending| pending.wait != InputWait::Admission)
            .then_some(EffectInProgress::PromptDispatch)
    }
}
