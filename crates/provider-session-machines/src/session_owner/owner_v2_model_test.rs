use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use session_event_model::StopReason;

use super::tests::{authorization, restore_live};
use super::v2_test_support::*;
use EffectOutcome::Applied;
use OwnerEvent::{Command, Dispatch, Store};
use PromptAdmission::{Direct, Queue};
use RemoteEffect::{None as NoRemoteEffect, Unknown as UnknownRemoteEffect};
use SessionOwnerReply::{InputFinished, InputUnsent, PromptCompleted};

// The caller's contract ledger records exact requested store operations, then
// delivers terminal acknowledgements in lane order and checks caller replies.
#[derive(Debug, PartialEq, Eq)]
enum SavedRecord {
    DirectMark(OwnerInput),
    QueuedMark(OwnerInput),
    SteerMark(OwnerInput),
    Terminal(SessionOwnerReply),
}

#[derive(Default)]
struct CallerHistory {
    actual: Vec<SavedRecord>,
    expected: Vec<SavedRecord>,
    awaiting_store: Vec<TerminalWriteId>,
    replies: Vec<SessionOwnerReply>,
}

impl CallerHistory {
    fn deliver(&mut self, owner: &mut SessionOwnerState, event: OwnerEvent) -> Vec<OwnerEffect> {
        let effects = deliver(owner, event);
        for effect in &effects {
            let record = match effect {
                OwnerEffect::Store(SessionStoreRequest::MarkDispatch(mark)) => {
                    SavedRecord::DirectMark(mark.input.clone())
                }
                OwnerEffect::Store(SessionStoreRequest::MarkQueuedDispatch(input)) => {
                    SavedRecord::QueuedMark(input.clone())
                }
                OwnerEffect::Store(SessionStoreRequest::MarkSteerDispatch(input)) => {
                    SavedRecord::SteerMark(input.clone())
                }
                OwnerEffect::Store(SessionStoreRequest::RecordTerminal { write, reply }) => {
                    self.awaiting_store.push(*write);
                    SavedRecord::Terminal(reply.as_ref().clone())
                }
                OwnerEffect::Reply(_) | OwnerEffect::ReplyUnsaved(_) | OwnerEffect::Store(_) => {
                    panic!("unexpected caller/store effect: {effect:?}")
                }
                _ => continue,
            };
            self.actual.push(record);
        }
        assert_eq!(self.actual, self.expected);
        effects
    }

    fn flush_replies(&mut self, owner: &mut SessionOwnerState) {
        for write in self.awaiting_store.drain(..) {
            let ack = Store(SessionStoreResult::Terminal {
                write,
                outcome: Applied,
            });
            let effects = deliver(owner, ack.clone());
            let [OwnerEffect::Reply(reply)] = effects.as_slice() else {
                panic!("one reply per saved terminal record: {effects:?}");
            };
            self.replies.push(reply.clone());
            assert_late(owner, ack);
        }
        let expected: Vec<_> = self
            .expected
            .iter()
            .filter_map(|record| match record {
                SavedRecord::Terminal(reply) => Some(reply.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(self.replies, expected);
    }

    fn terminal(&mut self, reply: SessionOwnerReply) {
        self.expected.push(SavedRecord::Terminal(reply));
    }

    fn prompt(
        &mut self,
        owner: &mut SessionOwnerState,
        input: &OwnerInput,
        admission: PromptAdmission,
    ) -> Vec<OwnerEffect> {
        self.deliver(owner, Command(prompt_command(input, admission)))
    }

    fn offer_prompt(
        &mut self,
        owner: &mut SessionOwnerState,
        input: &OwnerInput,
    ) -> DispatchAuthorization {
        exact_offer(
            &self.deliver(owner, dispatch_mark(input)),
            &AuthorizedWork::Prompt(input.clone()),
        )
    }

    fn queue(&mut self, owner: &mut SessionOwnerState, input: &OwnerInput) {
        let effects = self.prompt(owner, input, Queue);
        assert!(effects.contains(&OwnerEffect::InputQueued(input.clone())));
    }

    fn take(&mut self, owner: &mut SessionOwnerState, authorization: &DispatchAuthorization) {
        self.deliver(
            owner,
            Dispatch(DispatchResult::Taken(authorization.clone())),
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PromptResult {
    Completed,
    Refused,
    Unknown,
    Received,
}

fn finish_primary(
    result: PromptResult,
    primary: DispatchAuthorization,
    credited: Option<DispatchAuthorization>,
    completion: PromptCompletion,
) -> DispatchResult {
    let outcome = match result {
        PromptResult::Completed => WireOutcome::Confirmed(completion),
        PromptResult::Refused => WireOutcome::Refused,
        PromptResult::Unknown => WireOutcome::Unknown,
        PromptResult::Received => return DispatchResult::Received(primary),
    };
    if let Some(steer) = credited {
        DispatchResult::InputsFinished {
            primary,
            outcome,
            credited: vec![(
                steer,
                if result == PromptResult::Refused {
                    WireOutcome::Refused
                } else {
                    WireOutcome::Confirmed(())
                },
            )],
        }
    } else {
        DispatchResult::PromptFinished {
            authorization: primary,
            outcome,
        }
    }
}

#[test]
fn v2_case1_two_callers_single_outcome_and_saved_record_order() {
    let mut reach = ReachTracker::new(&[
        "caller_a_direct_completed",
        "caller_b_queued_then_completed",
        "direct_prompt_probe_refused_while_busy",
        "prompt_unknown_no_resend",
        "prompt_received_only_unknown",
        "steer_confirmed_on_active_turn",
        "cancel_queued_unsent",
        "cancel_running_turn",
        "inputs_finished_coalesced",
        "refused_primary_rejects_confirmed_steer",
        "connection_lost_settles_unknown",
    ]);
    hegel::Hegel::new(|case| caller_history(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("V2 caller and store reach: {reach:?}");
    reach.assert_all_reached();
}

fn caller_history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let mut owner = new_owner();
    let run = restore_live(&mut owner, 10);
    let mut ledger = CallerHistory::default();
    let count = case.draw(gs::integers::<u8>().max_value(7));
    let first_serial = u64::from(case.draw(gs::integers::<u32>())) + 20;
    for round in 0..=count {
        let serial = first_serial + 10 * u64::from(round);
        let caller_a = owner_input(run.generation, serial);
        let caller_b = owner_input(run.generation, serial + 1);
        let caller_a_first = case.draw(gs::booleans());
        let (foreground, waiting) = if caller_a_first {
            (caller_a, caller_b)
        } else {
            (caller_b, caller_a)
        };
        let named_steer = OwnerInput {
            turn: foreground.turn,
            ..owner_input(run.generation, serial + 2)
        };
        let steer_command = SessionOwnerCommand::Steer {
            input: named_steer.clone(),
            supported: true,
            origin: SteerOrigin::Named,
        };
        assert_refusal(
            &owner,
            steer_command.clone(),
            SessionOwnerRefusal::NoActiveTurn,
        );
        let queue_first = case.draw(gs::booleans());
        let admission = if queue_first { Queue } else { Direct };
        ledger.expected.push(if queue_first {
            SavedRecord::QueuedMark(foreground.clone())
        } else {
            SavedRecord::DirectMark(foreground.clone())
        });
        ledger.prompt(&mut owner, &foreground, admission);
        let queue_window = case.draw(gs::integers::<u8>().max_value(3));
        if queue_window == 0 {
            ledger.queue(&mut owner, &waiting);
        }
        let primary = ledger.offer_prompt(&mut owner, &foreground);
        if queue_window == 1 {
            ledger.queue(&mut owner, &waiting);
        }
        let result = match case.draw(gs::integers::<u8>().max_value(3)) {
            0 => PromptResult::Completed,
            1 => PromptResult::Refused,
            2 => PromptResult::Unknown,
            _ => PromptResult::Received,
        };
        if result != PromptResult::Received {
            ledger.take(&mut owner, &primary);
            assert_refusal(
                &owner,
                prompt_command(&owner_input(run.generation, serial + 3), Direct),
                SessionOwnerRefusal::EffectInProgress(EffectInProgress::TurnInProgress),
            );
            if caller_a_first {
                reach.mark("direct_prompt_probe_refused_while_busy");
            }
        }
        if queue_window == 2 {
            ledger.queue(&mut owner, &waiting);
        }
        let steer_style = case.draw(gs::integers::<u8>().max_value(2));
        let mut credited = None;
        if result != PromptResult::Received && steer_style != 0 {
            ledger
                .expected
                .push(SavedRecord::SteerMark(named_steer.clone()));
            ledger.deliver(&mut owner, Command(steer_command));
            let steer_marked = ledger.deliver(
                &mut owner,
                Store(SessionStoreResult::SteerDispatch {
                    input: named_steer.clone(),
                    outcome: Applied,
                }),
            );
            let steer = exact_offer(
                &steer_marked,
                &AuthorizedWork::Steer {
                    input: named_steer.clone(),
                    origin: SteerOrigin::Named,
                },
            );
            ledger.take(&mut owner, &steer);
            if steer_style == 1 {
                ledger.terminal(InputFinished {
                    input: named_steer.clone(),
                    remote: RemoteEffect::Applied,
                });
                let effects = ledger.deliver(
                    &mut owner,
                    Dispatch(DispatchResult::SteerFinished {
                        authorization: steer,
                        outcome: WireOutcome::Confirmed(()),
                    }),
                );
                assert!(effects.contains(&OwnerEffect::SteerSubmitted(named_steer.clone())));
                reach.mark("steer_confirmed_on_active_turn");
            } else {
                credited = Some(steer);
            }
        }
        if queue_window == 3 {
            ledger.queue(&mut owner, &waiting);
        }
        let cancel_queued = case.draw(gs::booleans());
        if cancel_queued {
            ledger.terminal(InputUnsent {
                input: waiting.clone(),
                reason: RevokeReason::QueueCancelled,
            });
            ledger.deliver(
                &mut owner,
                Command(SessionOwnerCommand::CancelQueued {
                    generation: run.generation,
                    input: waiting.input.clone(),
                }),
            );
        }
        let cancel_running =
            result == PromptResult::Completed && credited.is_none() && case.draw(gs::booleans());
        if cancel_running {
            cancel_active_turn(&mut ledger, &mut owner, &foreground);
            reach.mark("cancel_running_turn");
        }
        let completion = prompt_end(if cancel_running {
            StopReason::Cancelled
        } else {
            StopReason::EndTurn
        });
        if let Some(steer) = &credited {
            let reply = if result == PromptResult::Refused {
                assert_late(
                    &owner,
                    Dispatch(DispatchResult::InputsFinished {
                        primary: primary.clone(),
                        outcome: WireOutcome::Refused,
                        credited: vec![(steer.clone(), WireOutcome::Confirmed(()))],
                    }),
                );
                reach.mark("refused_primary_rejects_confirmed_steer");
                InputUnsent {
                    input: named_steer,
                    reason: RevokeReason::ProviderSteerRefused,
                }
            } else {
                InputFinished {
                    input: named_steer,
                    remote: RemoteEffect::Applied,
                }
            };
            ledger.terminal(reply);
        }
        let can_dispatch_next = matches!(result, PromptResult::Completed | PromptResult::Refused);
        ledger.terminal(match result {
            PromptResult::Completed => PromptCompleted {
                input: foreground.clone(),
                completion: completion.clone(),
            },
            _ => InputFinished {
                input: foreground.clone(),
                remote: if result == PromptResult::Refused {
                    NoRemoteEffect
                } else {
                    UnknownRemoteEffect
                },
            },
        });
        if !cancel_queued {
            if can_dispatch_next {
                ledger
                    .expected
                    .push(SavedRecord::QueuedMark(waiting.clone()));
            } else {
                ledger.terminal(InputUnsent {
                    input: waiting.clone(),
                    reason: RevokeReason::EarlierOutcomeUnknown {
                        operation: foreground.operation,
                    },
                });
            }
        }
        let coalesced = credited.is_some();
        let event = Dispatch(finish_primary(result, primary, credited, completion));
        let effects = ledger.deliver(&mut owner, event.clone());
        assert_late(&owner, event);
        assert!(effects.iter().all(|effect| !matches!(
            effect,
            OwnerEffect::Authorize { .. } | OwnerEffect::DrainCancel(_)
        )));
        if coalesced {
            reach.mark("inputs_finished_coalesced");
        }
        if result == PromptResult::Completed && !queue_first && caller_a_first {
            reach.mark("caller_a_direct_completed");
        }
        if result == PromptResult::Unknown && !cancel_queued {
            reach.mark("prompt_unknown_no_resend");
        }
        if result == PromptResult::Received {
            reach.mark("prompt_received_only_unknown");
        }
        if cancel_queued {
            reach.mark("cancel_queued_unsent");
        }
        if !cancel_queued && can_dispatch_next {
            let successor = ledger.offer_prompt(&mut owner, &waiting);
            ledger.take(&mut owner, &successor);
            let completion = prompt_end(StopReason::EndTurn);
            let reply = Dispatch(DispatchResult::PromptFinished {
                authorization: successor,
                outcome: WireOutcome::Confirmed(completion.clone()),
            });
            if round == count && case.draw(gs::booleans()) {
                ledger.terminal(InputFinished {
                    input: waiting,
                    remote: UnknownRemoteEffect,
                });
                ledger.deliver(&mut owner, OwnerEvent::ConnectionLost);
                assert_late(&owner, reply);
                reach.mark("connection_lost_settles_unknown");
            } else {
                ledger.terminal(PromptCompleted {
                    input: waiting,
                    completion,
                });
                ledger.deliver(&mut owner, reply);
                if caller_a_first {
                    reach.mark("caller_b_queued_then_completed");
                }
            }
        }
        if case.draw(gs::booleans()) {
            ledger.flush_replies(&mut owner);
        }
    }
    ledger.flush_replies(&mut owner);
}

fn cancel_active_turn(
    ledger: &mut CallerHistory,
    owner: &mut SessionOwnerState,
    input: &OwnerInput,
) {
    let request = ledger.deliver(
        owner,
        Command(SessionOwnerCommand::CancelTurn {
            generation: input.generation,
            turn: input.turn,
        }),
    );
    let authorization = authorization(&request);
    assert!(request.contains(&OwnerEffect::DrainCancel(authorization.clone())));
    assert_eq!(authorization.run, input.generation);
    assert_eq!(
        authorization.target,
        AuthorizationTarget::ExistingTurn { turn: input.turn }
    );
    let drained = ledger.deliver(
        owner,
        Dispatch(DispatchResult::CancelDrainFinished(authorization.clone())),
    );
    assert!(drained.contains(&OwnerEffect::TakeCancel {
        authorization: authorization.clone(),
        expired: false
    }));
    let drain = CancelDrainReport::Drained;
    let taken = ledger.deliver(
        owner,
        Dispatch(DispatchResult::CancelTaken {
            authorization: authorization.clone(),
            drain: drain.clone(),
        }),
    );
    assert!(taken.contains(&OwnerEffect::CancelSent {
        authorization,
        operation: input.operation,
        drain
    }));
    assert_eq!(
        owner.snapshot().turn,
        SessionTurn::Cancelling { turn: input.turn }
    );
}

#[test]
fn v2_case6_restore_withheld_mode_usable_and_uncertain_live_setting_holds_prompts() {
    let mut reach = ReachTracker::new(&[
        "restore_mode_withheld_prompt_dispatches",
        "restore_mode_confirmed_prompt_dispatches",
        "live_setting_unknown_holds_prompt",
        "live_setting_refused_clears_hold",
        "live_setting_applied_allows_prompt",
        "live_setting_deadline_unknown_holds_prompt",
        "unconfirmed_restore_keeps_mode_unknown",
    ]);
    hegel::Hegel::new(|case| setting_history(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("V2 settings reach: {reach:?}");
    reach.assert_all_reached();
}

fn setting_history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let serial = u64::from(case.draw(gs::integers::<u32>())) + 20;
    let confirmed = case.draw(gs::booleans());
    let mode = SettingValueId("auto".into());
    let application = SettingApplication(fixture_id(serial + 1));
    let mut owner = new_owner();
    let (run, effects) = restore_on_wire(
        &mut owner,
        serial,
        RestoredMode::Reapply {
            application,
            value: mode.clone(),
        },
    );
    let setting = OwnerSetting {
        change: RunAttempt {
            generation: run.generation,
            attempt: application,
        },
        kind: ProviderSettingKind::Mode,
    };
    assert!(effects.iter().any(|effect| matches!(effect, OwnerEffect::Wire(SessionWireRequest::RestoreSelection { run: exact, setting: offered, value, .. }) if *exact == run && *offered == setting && value == &mode)));
    let (resolution, mode_evidence, restore_label) = if confirmed {
        (
            OwnerEvent::Wire(SessionWireResult::RestoreSelection {
                run,
                setting,
                outcome: RestoreModeOutcome::Confirmed(mode.clone()),
                catalogue: None,
            }),
            SettingEvidence {
                value: ObservedSetting::Confirmed(mode),
                cause: None,
            },
            "restore_mode_confirmed_prompt_dispatches",
        )
    } else {
        (
            OwnerEvent::Deadline(OwnerDeadline::RestoreMode(run)),
            SettingEvidence {
                value: ObservedSetting::Unknown,
                cause: Some(ObservationCause::NoAnswer),
            },
            "restore_mode_withheld_prompt_dispatches",
        )
    };
    deliver(&mut owner, resolution);
    prepare_live(&mut owner, run);
    assert_eq!(
        owner.snapshot().settings.get(&ProviderSettingKind::Mode),
        Some(&mode_evidence)
    );
    if !confirmed {
        reach.mark("unconfirmed_restore_keeps_mode_unknown");
    }
    usable_prompt(&mut owner, &owner_input(run.generation, serial + 2), Direct);
    reach.mark(restore_label);

    let requested = SettingValueId(format!("model-{serial}"));
    let (setting, auth) = send_setting(
        &mut owner,
        owner_input(run.generation, serial + 3),
        &requested,
    );
    let lost_reply = Dispatch(DispatchResult::SettingFinished {
        authorization: auth,
        observation: SettingObservation::Unknown,
    });
    let deadline = case.draw(gs::booleans());
    let unknown = if deadline {
        OwnerEvent::Deadline(OwnerDeadline::SettingWire(setting))
    } else {
        lost_reply.clone()
    };
    check_setting_reply(
        &deliver(&mut owner, unknown),
        setting,
        UnknownRemoteEffect,
        SettingSave::NothingToSave,
    );
    let probe = owner_input(run.generation, serial + 4);
    let auto = PromptAdmission::Auto {
        steering_supported: case.draw(gs::booleans()),
    };
    for admission in [Direct, Queue, auto] {
        assert_refusal(
            &owner,
            prompt_command(&probe, admission),
            SessionOwnerRefusal::SettingsUnresolved,
        );
    }
    assert!(owner.snapshot().settings_block_input);
    reach.mark(if deadline {
        "live_setting_deadline_unknown_holds_prompt"
    } else {
        "live_setting_unknown_holds_prompt"
    });
    assert_refusal(
        &owner,
        SessionOwnerCommand::AcceptSettings {
            generation: run.generation,
        },
        SessionOwnerRefusal::Cell(state_machine_core::TransitionError::Domain(
            SessionCellRefusal::Setting(
                crate::session_setting_machine::SessionSettingRefusal::OutcomeUnknown,
            ),
        )),
    );
    if deadline {
        // The late reply has no effect. A new application must resolve the settings fence.
        assert!(deliver(&mut owner, lost_reply).is_empty());
        assert!(owner.snapshot().settings_block_input);
    }

    let (recovery, auth) = send_setting(
        &mut owner,
        owner_input(run.generation, serial + 5),
        &requested,
    );
    let applied = case.draw(gs::booleans());
    let readback = SettingValueId(format!("current-{serial}"));
    let observation = if applied {
        SettingObservation::Applied(requested.clone())
    } else {
        SettingObservation::Refused {
            current: Some(readback.clone()),
            catalogue: None,
        }
    };
    let effects = deliver(
        &mut owner,
        Dispatch(DispatchResult::SettingFinished {
            authorization: auth,
            observation,
        }),
    );
    let (value, cause, recovery_label) = if applied {
        assert!(effects.contains(&OwnerEffect::Store(
            SessionStoreRequest::RecordConfirmedSetting {
                setting: recovery,
                value: requested.clone()
            }
        )));
        let persisted = deliver(
            &mut owner,
            Store(SessionStoreResult::ConfirmedSetting {
                setting: recovery,
                save: SettingSave::Saved,
            }),
        );
        check_setting_reply(
            &persisted,
            recovery,
            RemoteEffect::Applied,
            SettingSave::Saved,
        );
        (requested, None, "live_setting_applied_allows_prompt")
    } else {
        check_setting_reply(
            &effects,
            recovery,
            NoRemoteEffect,
            SettingSave::NothingToSave,
        );
        (
            readback,
            Some(ObservationCause::Refused),
            "live_setting_refused_clears_hold",
        )
    };
    assert!(!owner.snapshot().settings_block_input);
    assert_eq!(
        owner.snapshot().settings.get(&ProviderSettingKind::Model),
        Some(&SettingEvidence {
            value: ObservedSetting::Confirmed(value),
            cause
        })
    );
    let admission = if case.draw(gs::booleans()) {
        Direct
    } else {
        Queue
    };
    usable_prompt(&mut owner, &probe, admission);
    reach.mark(recovery_label);
}
