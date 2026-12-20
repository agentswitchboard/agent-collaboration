use super::{
    AccountSlotEffect as Effect, AccountSlotEvent as Event, AccountSlotMachine as Machine,
    AccountSlotRefusal as Refusal, AccountSlotState as Slot, DoorEpoch,
};
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;
use state_machine_core::{StateMachine, TransitionError, check_state_machine_transitions};

const SEED: u64 = 0x0a67_5107;
const REACH: &[&str] = &[
    "boot_live",
    "boot_retired",
    "boot_retired_revived",
    "dispatch_reuse",
    "dispatch_stale_rev_refused",
    "dispatch_upgrade_replaces",
    "dispatch_while_replacing_refused",
    "dispatch_refused_after_endpoint_retired",
    "replace_succeeded",
    "replace_succeeded_after_early_exit_retires",
    "replace_failed_retires",
    "retired_same_rev_refused",
    "retired_newer_rev_revives",
    "process_exited_retires",
    "stale_process_exit_ignored",
    "attachment_updated_on_live",
    "attachment_updated_during_replacing_applied_on_live",
    "passive_admitted_live",
    "passive_refused_replacing",
    "passive_refused_retired",
    "all_accounts_retired_triggers_endpoint_retired",
];

#[derive(Clone, Copy)]
struct PendingChild {
    epoch: DoorEpoch,
    exited: bool,
    hooks_changed: bool,
}

/// The reference keeps separate launched and pending children, then projects
/// them into the production state shape for comparison after every operation.
#[derive(Clone, Copy)]
struct ReferenceSlot {
    revision: i64,
    live: Option<(DoorEpoch, u64)>,
    pending: Option<PendingChild>,
    last_exit: Option<DoorEpoch>,
    retired_at_boot: bool,
}

impl ReferenceSlot {
    fn boot(revision: i64, epoch: Option<DoorEpoch>, attachments: u64) -> Self {
        Self {
            revision,
            live: epoch.map(|epoch| (epoch, attachments)),
            pending: None,
            last_exit: None,
            retired_at_boot: epoch.is_none(),
        }
    }

    fn state(self) -> Slot {
        if let Some(child) = self.pending {
            assert!(self.live.is_none());
            Slot::Replacing {
                target_revision: self.revision,
                next_door_epoch: child.epoch,
                next_door_exited: child.exited,
            }
        } else if let Some((door_epoch, attached_generation)) = self.live {
            Slot::Live {
                revision: self.revision,
                door_epoch,
                attached_generation,
            }
        } else {
            Slot::Retired {
                revision: self.revision,
                last_door_epoch: self.last_exit,
            }
        }
    }

    fn is_retired(self) -> bool {
        self.live.is_none() && self.pending.is_none()
    }

    fn assert_passive(self, state: &Slot) -> &'static str {
        let expected = self
            .live
            .map(|(epoch, _)| (self.revision, epoch))
            .ok_or(Refusal::PassiveDoorNotLive);
        assert_eq!(Machine::passive_live_door(state), expected);
        if self.live.is_some() {
            "passive_admitted_live"
        } else if self.pending.is_some() {
            "passive_refused_replacing"
        } else {
            "passive_refused_retired"
        }
    }

    fn apply(
        &mut self,
        event: Event,
        labels: &mut Vec<&'static str>,
    ) -> Result<Vec<Effect>, TransitionError<Refusal>> {
        match event {
            Event::DispatchRequested {
                revision,
                next_door_epoch,
                endpoint_retired,
            } => self.dispatch(revision, next_door_epoch, endpoint_retired, labels),
            Event::ReplacementSucceeded {
                door_epoch,
                attachment_generation,
            } => {
                let child = self.take_pending(door_epoch)?;
                if child.exited {
                    labels.push("replace_succeeded_after_early_exit_retires");
                    self.last_exit = Some(door_epoch);
                    return Ok(vec![
                        Effect::RetireDoor { door_epoch },
                        Effect::CheckEndpointRetired,
                    ]);
                }
                self.live = Some((door_epoch, attachment_generation));
                labels.push("replace_succeeded");
                if child.hooks_changed {
                    labels.push("attachment_updated_during_replacing_applied_on_live");
                }
                if self.retired_at_boot {
                    self.retired_at_boot = false;
                    labels.push("boot_retired_revived");
                }
                Ok(vec![Effect::AttachCurrentEndpointHooks {
                    door_epoch,
                    attachment_generation,
                }])
            }
            Event::ReplacementFailed { door_epoch } => {
                self.take_pending(door_epoch)?;
                labels.push("replace_failed_retires");
                self.last_exit = None;
                Ok(vec![Effect::CheckEndpointRetired])
            }
            Event::ProcessExited { door_epoch } => {
                if let Some((current, _)) = self.live
                    && current == door_epoch
                {
                    self.live = None;
                    self.last_exit = Some(door_epoch);
                    labels.push("process_exited_retires");
                    return Ok(vec![
                        Effect::RetireDoor { door_epoch },
                        Effect::CheckEndpointRetired,
                    ]);
                }
                if let Some(child) = &mut self.pending
                    && child.epoch == door_epoch
                    && !child.exited
                {
                    child.exited = true;
                    return Ok(Vec::new());
                }
                labels.push("stale_process_exit_ignored");
                Err(TransitionError::Stale)
            }
            Event::EndpointAttachmentUpdated {
                attachment_generation,
            } => {
                if let Some((door_epoch, installed)) = &mut self.live {
                    if attachment_generation <= *installed {
                        return Err(TransitionError::Stale);
                    }
                    *installed = attachment_generation;
                    labels.push("attachment_updated_on_live");
                    Ok(vec![Effect::AttachCurrentEndpointHooks {
                        door_epoch: *door_epoch,
                        attachment_generation,
                    }])
                } else {
                    if let Some(child) = &mut self.pending {
                        child.hooks_changed = true;
                    }
                    Ok(Vec::new())
                }
            }
        }
    }

    fn dispatch(
        &mut self,
        revision: i64,
        epoch: DoorEpoch,
        endpoint_retired: bool,
        labels: &mut Vec<&'static str>,
    ) -> Result<Vec<Effect>, TransitionError<Refusal>> {
        if endpoint_retired {
            labels.push("dispatch_refused_after_endpoint_retired");
            return Err(TransitionError::Domain(Refusal::EndpointRetired));
        }
        if self.pending.is_some() {
            labels.push("dispatch_while_replacing_refused");
            return Err(TransitionError::Domain(Refusal::ReplacementInProgress));
        }
        if let Some((door_epoch, _)) = self.live {
            if revision == self.revision {
                labels.push("dispatch_reuse");
                return Ok(vec![Effect::UseExistingDoor { door_epoch }]);
            }
            if revision < self.revision {
                labels.push("dispatch_stale_rev_refused");
                return Err(TransitionError::Domain(Refusal::StaleRevision));
            }
        } else if revision <= self.revision {
            if revision == self.revision {
                labels.push("retired_same_rev_refused");
            }
            return Err(TransitionError::Domain(Refusal::RuntimeRetired));
        }

        let mut effects = Vec::new();
        if let Some((door_epoch, _)) = self.live.take() {
            labels.push("dispatch_upgrade_replaces");
            effects.push(Effect::RetireDoor { door_epoch });
        } else {
            labels.push("retired_newer_rev_revives");
        }
        self.revision = revision;
        self.pending = Some(PendingChild {
            epoch,
            exited: false,
            hooks_changed: false,
        });
        effects.push(Effect::StartReplacement {
            target_revision: revision,
            next_door_epoch: epoch,
        });
        Ok(effects)
    }

    fn take_pending(&mut self, epoch: DoorEpoch) -> Result<PendingChild, TransitionError<Refusal>> {
        match self.pending {
            Some(child) if child.epoch == epoch => {
                self.pending = None;
                Ok(child)
            }
            _ => Err(TransitionError::Stale),
        }
    }

    fn active_epoch(self) -> Option<DoorEpoch> {
        self.pending
            .map(|child| child.epoch)
            .or_else(|| self.live.map(|(epoch, _)| epoch))
    }
}

fn assert_step(
    state: &mut Slot,
    model: &mut ReferenceSlot,
    event: Event,
    labels: &mut Vec<&'static str>,
) -> Vec<Effect> {
    let before = *state;
    let actual = Machine::transition(state, event);
    let expected = model
        .apply(event, labels)
        .map(|effects| (model.state(), effects));
    assert_eq!(actual, expected, "state {before:?}, event {event:?}");
    match actual {
        Ok((next, effects)) => {
            *state = next;
            effects
        }
        Err(_) => {
            assert_eq!(model.state(), before);
            Vec::new()
        }
    }
}

#[test]
fn effect_and_refusal_matrix_matches_declared_transitions() {
    let live = ReferenceSlot::boot(8, Some(DoorEpoch(8)), 2);
    let retired = ReferenceSlot::boot(8, None, 2);
    let pending = |exited| ReferenceSlot {
        pending: Some(PendingChild {
            epoch: DoorEpoch(8),
            exited,
            hooks_changed: false,
        }),
        ..retired
    };
    let models = [live, retired, pending(false), pending(true)];

    let mut events = Vec::new();
    for revision in [i64::MIN, 7, 8, 9, i64::MAX] {
        for endpoint_retired in [false, true] {
            events.push(Event::DispatchRequested {
                revision,
                next_door_epoch: DoorEpoch(9),
                endpoint_retired,
            });
        }
    }
    for door_epoch in [
        DoorEpoch(0),
        DoorEpoch(7),
        DoorEpoch(8),
        DoorEpoch(9),
        DoorEpoch(u64::MAX),
    ] {
        events.extend([
            Event::ReplacementSucceeded {
                door_epoch,
                attachment_generation: 3,
            },
            Event::ReplacementFailed { door_epoch },
            Event::ProcessExited { door_epoch },
        ]);
    }
    for attachment_generation in [0, 1, 2, 3, u64::MAX] {
        events.push(Event::EndpointAttachmentUpdated {
            attachment_generation,
        });
    }
    let rows = models
        .into_iter()
        .flat_map(|model| events.iter().copied().map(move |event| (model, event)));
    check_state_machine_transitions::<Machine>(
        rows.clone().map(|(model, event)| (model.state(), event)),
    )
    .unwrap();
    for (mut model, event) in rows {
        let mut state = model.state();
        model.assert_passive(&state);
        assert_step(&mut state, &mut model, event, &mut Vec::new());
        model.assert_passive(&state);
    }
}

#[test]
fn early_current_process_exit_cannot_publish_a_live_replacement() {
    let next_epoch = DoorEpoch(2);
    let starting = Slot::Replacing {
        target_revision: 2,
        next_door_epoch: next_epoch,
        next_door_exited: false,
    };
    let (after_exit, effects) = Machine::transition(
        &starting,
        Event::ProcessExited {
            door_epoch: next_epoch,
        },
    )
    .unwrap();
    assert!(effects.is_empty());
    assert_eq!(
        Machine::transition(
            &after_exit,
            Event::ReplacementSucceeded {
                door_epoch: next_epoch,
                attachment_generation: 5,
            }
        ),
        Ok((
            Slot::Retired {
                revision: 2,
                last_door_epoch: Some(next_epoch)
            },
            vec![
                Effect::RetireDoor {
                    door_epoch: next_epoch
                },
                Effect::CheckEndpointRetired
            ],
        ))
    );
}

#[test]
fn generated_multi_account_slot_histories_match_the_reference() {
    let mut reach = ReachTracker::new(REACH);
    eprintln!("account slot history seed={SEED:#x}");
    hegel::Hegel::new(|case| {
        let count = case.draw(gs::integers::<u8>().min_value(2).max_value(4));
        let step_count = case.draw(gs::integers::<u8>().min_value(40).max_value(80));
        let mut models = Vec::new();
        let mut states = Vec::new();
        let mut attachment_generation = 0;
        for id in 0..count {
            let revision = i64::from(case.draw(gs::integers::<u8>()));
            let boot_live = id == 0 || (id > 1 && case.draw(gs::booleans()));
            let epoch = DoorEpoch(u64::from(id) + 1);
            let model =
                ReferenceSlot::boot(revision, boot_live.then_some(epoch), attachment_generation);
            let (state, label) = if boot_live {
                (
                    Machine::live_at_boot(revision, epoch, attachment_generation),
                    "boot_live",
                )
            } else {
                (Machine::retired_at_boot(revision), "boot_retired")
            };
            assert_eq!(state, model.state());
            reach.mark(label);
            reach.mark(model.assert_passive(&state));
            models.push(model);
            states.push(state);
        }
        let mut endpoint_retired = false;
        let mut expected_endpoint_retired = false;
        for step in 0..step_count {
            let index = usize::from(case.draw(gs::integers::<u8>().max_value(count - 1)));
            let model = models[index];
            let epoch = model.active_epoch().unwrap_or(DoorEpoch(0));
            let epoch = if case.draw(gs::integers::<u8>().max_value(3)) == 0 {
                DoorEpoch(0)
            } else {
                epoch
            };
            let branch = case.draw(gs::integers::<u8>().max_value(10));
            let mut labels = Vec::new();
            if branch >= 9 {
                attachment_generation += 1;
                for (state, model) in states.iter_mut().zip(&mut models) {
                    assert_step(
                        state,
                        model,
                        Event::EndpointAttachmentUpdated {
                            attachment_generation,
                        },
                        &mut labels,
                    );
                }
            } else {
                let event = match branch {
                    0..=4 => Event::DispatchRequested {
                        revision: model.revision
                            + match branch {
                                0 => -1,
                                1 | 2 => 0,
                                _ => 1,
                            },
                        next_door_epoch: DoorEpoch(u64::from(count) + u64::from(step) + 1),
                        endpoint_retired,
                    },
                    5 | 6 => Event::ReplacementSucceeded {
                        door_epoch: epoch,
                        attachment_generation,
                    },
                    7 if case.draw(gs::booleans()) => {
                        Event::ReplacementFailed { door_epoch: epoch }
                    }
                    _ => Event::ProcessExited { door_epoch: epoch },
                };
                let effects =
                    assert_step(&mut states[index], &mut models[index], event, &mut labels);
                if effects.contains(&Effect::CheckEndpointRetired)
                    && states
                        .iter()
                        .all(|state| matches!(state, Slot::Retired { .. }))
                    && !endpoint_retired
                {
                    endpoint_retired = true;
                    labels.push("all_accounts_retired_triggers_endpoint_retired");
                }
                expected_endpoint_retired |= models.iter().all(|model| model.is_retired());
                assert_eq!(endpoint_retired, expected_endpoint_retired);
            }
            for (state, model) in states.iter().zip(&models) {
                assert_eq!(*state, model.state());
                labels.push(model.assert_passive(state));
            }
            for label in labels {
                reach.mark(label);
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(256).seed(Some(SEED)))
    .run();
    eprintln!("account slot history reach={reach:?}");
    reach.assert_all_reached();
}
