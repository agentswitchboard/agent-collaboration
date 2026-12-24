//! V2 cases 2 and 6. Each case uses one session from its first load through
//! every fault, recovery and later request. The oracle never reads the owner.
use super::histories::{
    assert_blocked, cancel_taken_prompt, peer_catalogue, restore_with_followers,
};
use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingOutcome {
    Apply,
    DefiniteFailure,
    UnknownReply,
    PanicUnsent,
    PanicTaken,
    DoubleRebase,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Restore {
        followers: usize,
        fault: Option<Cut>,
    },
    Prompt(Option<Cut>),
    Set(Kind, SettingOutcome),
    Accept,
    Close,
    CancelTaken {
        by_turn: bool,
    },
    ExecutorFailure,
    StaleLateEvent,
}

const KINDS: [Kind; 4] = [Kind::Model, Kind::Fast, Kind::Mode, Kind::Effort];

fn request(kind: Kind) -> (ProviderSettingName, &'static str) {
    match kind {
        Kind::Model => (ProviderSettingName::Model, "new"),
        Kind::Fast => (ProviderSettingName::Fast, "off"),
        Kind::Mode => (ProviderSettingName::Mode, "ask"),
        Kind::Effort => (ProviderSettingName::Effort, "high"),
    }
}

#[derive(Clone, Debug, Default)]
struct SpecModel {
    live: bool,
    replacements: usize,
    undelivered: usize,
    holds: BTreeMap<Kind, (Cause, &'static str)>,
    // Last value known to the setting itself. A restore reports a catalogue
    // separately and must not overwrite a carried observation (F1).
    observed: BTreeMap<Kind, &'static str>,
    reported: BTreeMap<Kind, &'static str>,
    saved_model: Option<&'static str>,
    saved_effort: Option<&'static str>,
    seeded: BTreeSet<Kind>,
    keep_fast_off: bool,
    seed_count: usize,
}

impl SpecModel {
    fn gated(&self) -> bool {
        self.holds
            .values()
            .any(|(cause, _)| *cause == Cause::OutcomeUnknown)
    }

    fn replace(&mut self, count: usize) {
        self.live = false;
        self.replacements += count;
        self.undelivered += 1;
        self.seeded = self.holds.keys().copied().collect();
        self.seed_count = self.seeded.len() + usize::from(self.keep_fast_off);
        self.observed
            .retain(|kind, _| self.holds.contains_key(kind));
        self.reported.clear();
    }

    fn advance(&mut self, step: Step) {
        match step {
            Step::Restore { fault: None, .. } => {
                self.live = true;
                self.reported = BTreeMap::from([
                    (Kind::Model, self.saved_model.unwrap_or("old")),
                    (Kind::Mode, "ask"),
                    (Kind::Effort, self.saved_effort.unwrap_or("low")),
                    (Kind::Fast, if self.keep_fast_off { "off" } else { "on" }),
                ]);
            }
            Step::Prompt(None) => {}
            Step::StaleLateEvent => self.undelivered -= 1,
            Step::Restore { fault: Some(_), .. }
            | Step::Close
            | Step::ExecutorFailure
            | Step::CancelTaken { .. }
            | Step::Prompt(Some(_)) => self.replace(1),
            Step::Accept => {
                if !self.gated() {
                    if self.holds.contains_key(&Kind::Fast) {
                        self.keep_fast_off = false;
                    }
                    self.holds.clear();
                }
            }
            Step::Set(kind, outcome) => self.change(kind, outcome),
        }
    }

    fn change(&mut self, kind: Kind, outcome: SettingOutcome) {
        use SettingOutcome::*;
        match outcome {
            Apply => {
                self.holds.remove(&kind);
                let (_, value) = request(kind);
                self.reported.insert(kind, value);
                match kind {
                    Kind::Model => {
                        self.saved_model = Some(value);
                        self.saved_effort = None;
                    }
                    Kind::Effort => self.saved_effort = Some(value),
                    Kind::Fast => {
                        self.keep_fast_off = true;
                        self.observed.insert(kind, value);
                    }
                    Kind::Mode => {}
                }
                // A confirmed catalogue reports all three select values.
                for key in [Kind::Mode, Kind::Model, Kind::Effort] {
                    if !self.holds.contains_key(&key) {
                        self.observed.insert(key, self.reported[&key]);
                    }
                }
            }
            DefiniteFailure => {
                // Fast reports the value the peer kept. A refusal cannot
                // resolve a previous change whose answer was lost.
                if kind == Kind::Fast {
                    let cause = self
                        .holds
                        .get(&kind)
                        .map_or(Cause::DefiniteFailure, |h| h.0);
                    self.holds.insert(kind, (cause, "on"));
                    self.observed.insert(kind, "on");
                    self.reported.insert(kind, "on");
                }
            }
            UnknownReply => {
                let value = self.observed.get(&kind).copied().unwrap_or("");
                self.holds.insert(kind, (Cause::OutcomeUnknown, value));
            }
            PanicUnsent => self.replace(1),
            PanicTaken | DoubleRebase => {
                let value = self.holds.get(&kind).map_or(self.reported[&kind], |h| h.1);
                self.observed.insert(kind, value);
                self.holds.insert(kind, (Cause::OutcomeUnknown, value));
                self.replace(if outcome == DoubleRebase { 2 } else { 1 });
            }
        }
    }
}

fn draw_step(case: &hegel::TestCase, model: &SpecModel, first: bool) -> Step {
    if !model.live {
        let fault = match case.draw(gs::integers::<u8>().max_value(9)) {
            0 if !first => Some(Cut::ReadSetup),
            1 if !first => Some(Cut::Dependent),
            _ => None,
        };
        let min = usize::from(fault == Some(Cut::Dependent));
        return Step::Restore {
            followers: case.draw(gs::integers::<usize>().min_value(min).max_value(4)),
            fault,
        };
    }
    // Bias toward carrying a refusal through replacement and then clearing
    // it, while keeping the whole live command set available at every draw.
    if case.draw(gs::booleans()) {
        if model
            .seeded
            .iter()
            .any(|kind| !model.holds.contains_key(kind))
        {
            return Step::Close;
        }
        if let Some((&kind, &(cause, _))) = model.holds.iter().next() {
            if !model.seeded.contains(&kind) {
                return Step::Close;
            }
            if !model.gated() {
                return Step::Accept;
            }
            if cause == Cause::OutcomeUnknown {
                return Step::Set(kind, SettingOutcome::Apply);
            }
        }
    }
    match case.draw(gs::integers::<u8>().max_value(15)) {
        0 | 1 => Step::Set(Kind::Fast, SettingOutcome::DefiniteFailure),
        2..=6 => {
            let kind = KINDS[case.draw(gs::integers::<usize>().max_value(KINDS.len() - 1))];
            let outcome = match case.draw(gs::integers::<u8>().max_value(7)) {
                0 | 1 => SettingOutcome::Apply,
                2 => SettingOutcome::DefiniteFailure,
                3 | 4 => SettingOutcome::UnknownReply,
                5 => SettingOutcome::PanicUnsent,
                6 => SettingOutcome::PanicTaken,
                _ => SettingOutcome::DoubleRebase,
            };
            Step::Set(kind, outcome)
        }
        7 | 8 => Step::Accept,
        9 => Step::Close,
        10 => Step::ExecutorFailure,
        11 if model.undelivered > 0 => Step::StaleLateEvent,
        12 if !model.gated() => Step::CancelTaken {
            by_turn: case.draw(gs::booleans()),
        },
        13 if !model.gated() => Step::Prompt(Some(Cut::BeforeMark)),
        14 if !model.gated() => Step::Prompt(Some(Cut::AfterTake)),
        _ => Step::Prompt(None),
    }
}

fn draw_history(case: &hegel::TestCase) -> Vec<Step> {
    let length = case.draw(gs::integers::<usize>().min_value(3).max_value(10));
    let mut model = SpecModel::default();
    (0..length)
        .map(|index| {
            let step = draw_step(case, &model, index == 0);
            model.advance(step);
            step
        })
        .collect()
}

// Compile a fresh ACP dialogue for the generated history. The peer remembers
// applied values, answers actual wire requests, and withholds taken replies.
fn provider_dialogue(mut script: AcpFixtureScript, steps: &[Step]) -> AcpFixtureScript {
    use SettingOutcome::*;
    let mut values = BTreeMap::new();
    let mut model = SpecModel::default();
    for &step in steps {
        script = match step {
            Step::Restore {
                fault: Some(Cut::ReadSetup),
                ..
            } => script,
            Step::Restore { .. } => {
                values = BTreeMap::from([
                    (Kind::Mode, "ask"),
                    (Kind::Model, "old"),
                    (Kind::Effort, "low"),
                    (
                        Kind::Fast,
                        if model.keep_fast_off { "false" } else { "true" },
                    ),
                ]);
                let mut restored = script
                    .expect_request("load", "session/load", json!({"sessionId":"recovery"}))
                    .respond("load", peer_catalogue(&values));
                for (kind, saved) in [
                    (Kind::Model, model.saved_model),
                    (Kind::Effort, model.saved_effort),
                ] {
                    if let Some(value) = saved {
                        values.insert(kind, value);
                        restored = restored
                            .expect_request(
                                "reapply",
                                "session/set_config_option",
                                json!({"sessionId":"recovery","configId":kind.as_str(),"value":value}),
                            )
                            .respond("reapply", peer_catalogue(&values));
                    }
                }
                restored
            }
            Step::Set(_, PanicUnsent) => script,
            Step::Set(kind, outcome) => {
                let wanted = if kind == Kind::Fast {
                    "false"
                } else {
                    request(kind).1
                };
                let change = script.expect_request(
                    "set",
                    "session/set_config_option",
                    json!({"configId":kind.as_str(),"value":wanted,"sessionId":"recovery"}),
                );
                match outcome {
                    Apply => {
                        values.insert(kind, wanted);
                        change.respond("set", peer_catalogue(&values))
                    }
                    DefiniteFailure if kind == Kind::Fast => {
                        let mut rejected = values.clone();
                        rejected.insert(kind, "true");
                        change.respond("set", peer_catalogue(&rejected))
                    }
                    DefiniteFailure => change.respond_error("set", -32000),
                    UnknownReply => change.respond("set", json!({})),
                    PanicTaken | DoubleRebase => change,
                    PanicUnsent => panic!("an unsent change cannot reach the peer"),
                }
            }
            Step::Prompt(None) if !model.gated() => prompt_script(script),
            Step::Prompt(Some(Cut::AfterTake)) | Step::CancelTaken { .. } => {
                script.expect_request("held", "session/prompt", json!({"sessionId":"recovery"}))
            }
            Step::Prompt(_)
            | Step::Accept
            | Step::Close
            | Step::StaleLateEvent
            | Step::ExecutorFailure => script,
        };
        model.advance(step);
    }
    script
}

async fn set(rig: &Rig, kind: Kind, outcome: SettingOutcome) {
    use SettingOutcome::*;
    let (cuts, expected): (&[Cut], _) = match outcome {
        Apply => (&[], Ok(())),
        DefiniteFailure => (&[], Err(Failure::ProviderRejected)),
        UnknownReply => (&[], Err(Failure::OutcomeUnknown)),
        PanicUnsent => (&[Cut::BeforeTake], Err(Failure::Unavailable)),
        PanicTaken => (&[Cut::AfterTake], Err(Failure::OutcomeUnknown)),
        DoubleRebase => (&[Cut::AfterTake, Cut::Rebase], Err(Failure::OutcomeUnknown)),
    };
    rig.door.preparation_fixture.arm_panics(cuts);
    let (name, value) = request(kind);
    assert_eq!(rig.set(name, value).await, expected, "{kind:?} {outcome:?}");
}

async fn check_owner(
    model: &SpecModel,
    owner: &SessionOwnerAddress,
    applied: &mut BTreeSet<Uuid>,
    replacing: bool,
    steps: &[Step],
) {
    let snapshot = owner.snapshots().borrow().clone();
    assert_eq!(snapshot.owner, owner.registered_for_test().address);
    assert_eq!(
        snapshot.lifecycle,
        if model.live {
            SessionLifecycle::Live {
                generation: SessionGeneration::from_number(1),
            }
        } else {
            SessionLifecycle::NotLoaded {
                last: SessionGeneration::UNTRACKED,
            }
        }
    );
    assert_eq!(snapshot.keep_fast_off, model.keep_fast_off);
    assert_eq!(snapshot.settings_block_input, model.gated());
    if model.live && model.gated() {
        assert_blocked(owner).await;
    }
    let expected = model
        .holds
        .iter()
        .map(|(&kind, &(cause, value))| {
            (
                kind,
                UnresolvedSettingSnapshot {
                    cause,
                    observed: SettingValueId(value.into()),
                },
            )
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(snapshot.unresolved_settings, expected, "after {steps:?}");
    assert_eq!(snapshot.applied_setting_seeds.len(), model.seed_count);
    assert_seed_receipts(owner, &snapshot);
    if replacing {
        assert!(applied.is_disjoint(&snapshot.applied_setting_seeds));
        *applied = snapshot.applied_setting_seeds;
    } else {
        assert_eq!(&snapshot.applied_setting_seeds, applied);
    }
}

async fn exercise(steps: &[Step], reach: &Mutex<ReachTracker>) {
    let rig = Rig::new(|script| provider_dialogue(script, steps)).await;
    let mut model = SpecModel::default();
    let mut late_reports = Vec::new();
    let mut completed = None;
    let mut applied = BTreeSet::new();
    let mut cleared = BTreeSet::new();
    let mut identities = BTreeSet::from([rig.owner().registered_for_test().address.incarnation]);
    for (index, &step) in steps.iter().enumerate() {
        let old = rig.owner();
        let mut next = model.clone();
        next.advance(step);
        let replacing = next.replacements != model.replacements;
        let mut labels = Vec::new();
        if replacing {
            late_reports.push(
                old.registered_for_test()
                    .handle
                    .completion_port()
                    .reserve(old.registered_for_test().address)
                    .unwrap(),
            );
        }
        match step {
            Step::Restore { followers, fault } => {
                restore_with_followers(&rig, &old, followers, fault).await;
                if fault.is_none() {
                    use provider_session_machines::session_owner::ObservedSetting;
                    let snapshot = old.snapshots().borrow().clone();
                    let restored = snapshot.last_restore.expect("successful restore evidence");
                    for (kind, saved, label) in [
                        (Kind::Model, model.saved_model, "saved_model_reapplied"),
                        (Kind::Effort, model.saved_effort, "saved_effort_reapplied"),
                    ] {
                        if let Some(value) = saved {
                            let evidence = &restored.observed[&kind];
                            assert_eq!(
                                evidence.value,
                                ObservedSetting::Confirmed(SettingValueId(value.into())),
                                "after {:?}",
                                &steps[..=index]
                            );
                            assert_eq!(evidence.cause, None);
                            labels.push(label);
                        }
                    }
                }
                if followers > 0 && fault.is_some() {
                    labels.push("restore_and_dependent_retired_unknown");
                }
            }
            Step::Prompt(_) if model.gated() => assert_blocked(&old).await,
            Step::Prompt(fault) => {
                if let Some(cut) = fault {
                    old.preparation_fixture.arm_panics(&[cut]);
                }
                let reply = rig.prompt(&old).await;
                match (fault, reply) {
                    (None, Reply::PromptCompleted { input, .. }) => {
                        completed = Some(input.operation)
                    }
                    (
                        Some(Cut::BeforeMark),
                        Reply::InputUnsent {
                            reason: RevokeReason::ConnectionLost,
                            ..
                        },
                    ) => labels.push("panic_before_send_unsent"),
                    (
                        Some(Cut::AfterTake),
                        Reply::InputFinished {
                            remote: RemoteEffect::Unknown,
                            ..
                        },
                    ) => labels.push("panic_after_take_unknown"),
                    pair => panic!("wrong prompt settlement: {pair:?} in {steps:?}"),
                }
            }
            Step::Set(kind, outcome) => {
                set(&rig, kind, outcome).await;
                match outcome {
                    SettingOutcome::PanicUnsent => labels.push("setting_unsent_unavailable"),
                    SettingOutcome::PanicTaken | SettingOutcome::DoubleRebase => {
                        labels.push("setting_taken_outcome_unknown_holds_prompts");
                        if outcome == SettingOutcome::DoubleRebase {
                            labels.push("double_failure_replacement");
                        }
                    }
                    _ => {}
                }
            }
            Step::Accept => {
                let answer = old
                    .admit(Command::AcceptSettings {
                        generation: generation(&old),
                    })
                    .await;
                if model.gated() {
                    assert_unknown_refusal(answer.unwrap_err());
                } else {
                    answer.unwrap();
                    if model.holds.keys().any(|k| model.seeded.contains(k)) {
                        labels.push("preexisting_definite_failure_preserved_and_accepted");
                    }
                }
            }
            Step::Close => {
                close_during_panic(&old).await;
                labels.push("close_outcome_unknown");
            }
            Step::ExecutorFailure => {
                histories::exhaust_close_executor(&old).await;
                labels.push("executor_failure_replaced");
            }
            Step::CancelTaken { by_turn } => {
                cancel_taken_prompt(&rig, &old, by_turn).await;
                labels.push("cancel_taken_owner_stopped");
            }
            Step::StaleLateEvent => {
                let before = old.snapshots().borrow().clone();
                late_reports.pop().unwrap().send(OwnerEvent::ConnectionLost);
                histories::assert_stale_generation(&old).await;
                assert_eq!(*old.snapshots().borrow(), before);
                labels.push("stale_late_event_ignored");
            }
        }

        for key in &model.seeded {
            if model.holds.contains_key(key) && !next.holds.contains_key(key) {
                cleared.insert(*key);
            }
        }
        cleared.retain(|key| !next.holds.contains_key(key));
        if replacing {
            old.preparation_fixture
                .expect_replacements(next.replacements)
                .await;
            if !cleared.is_empty() && !matches!(step, Step::ExecutorFailure) {
                labels.push("hold_cleared_not_resurrected_after_second_panic");
                cleared.clear();
            }
            if model.gated() {
                labels.push("preexisting_outcome_unknown_preserved");
            }
            if !matches!(step, Step::ExecutorFailure)
                && let Some(id) = completed.take()
            {
                histories::assert_completed_row(&rig, id).await;
                labels.push("panic_after_reply_unaffected");
            }
        }
        let owner = rig.owner();
        if replacing {
            assert!(identities.insert(owner.registered_for_test().address.incarnation));
            // A second replacement may still have its seeds queued. Fence them
            // with an invalid generation before checking the published state.
            histories::assert_stale_generation(&owner).await;
        } else {
            assert_eq!(
                owner.registered_for_test().address,
                old.registered_for_test().address
            );
        }
        owner.preparation_fixture.assert_panics_consumed();
        owner
            .preparation_fixture
            .expect_replacements(next.replacements)
            .await;
        check_owner(&next, &owner, &mut applied, replacing, &steps[..=index]).await;
        if next.holds.len() > 1
            && next.gated()
            && next
                .holds
                .values()
                .any(|(cause, _)| *cause == Cause::DefiniteFailure)
        {
            labels.push("simultaneous_multi_kind_holds");
        }
        for label in labels {
            reach.lock().unwrap().mark(label);
        }
        model = next;
    }
    rig.finish().await;
}

#[test]
fn generated_controller_recovery_histories() {
    let reach = Mutex::new(ReachTracker::new(&[
        "panic_before_send_unsent",
        "panic_after_take_unknown",
        "panic_after_reply_unaffected",
        "double_failure_replacement",
        "setting_unsent_unavailable",
        "setting_taken_outcome_unknown_holds_prompts",
        "preexisting_outcome_unknown_preserved",
        "preexisting_definite_failure_preserved_and_accepted",
        "hold_cleared_not_resurrected_after_second_panic",
        "close_outcome_unknown",
        "restore_and_dependent_retired_unknown",
        "saved_model_reapplied",
        "saved_effort_reapplied",
        "cancel_taken_owner_stopped",
        "stale_late_event_ignored",
        "simultaneous_multi_kind_holds",
        "executor_failure_replaced",
    ]));
    // Overlap independent ACP startups. A whole history runs inside one
    // Hegel example, so a failure still shrinks to the offending sequence.
    let kinds = Mutex::new(BTreeSet::new());
    let histories = std::thread::scope(|scope| {
        let workers = [0, 1, 2].map(|shard| {
            let reach = &reach;
            let kinds = &kinds;
            scope.spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let mut count = 0;
                hegel::Hegel::new(|case| {
                    let steps = draw_history(&case);
                    runtime.block_on(exercise(&steps, reach));
                    kinds
                        .lock()
                        .unwrap()
                        .extend(steps.iter().filter_map(|step| match step {
                            Step::Set(kind, _) => Some(*kind),
                            _ => None,
                        }));
                    count += 1;
                })
                .settings(
                    hegel::Settings::new()
                        .test_cases(100)
                        .database_key(format!("controller-recovery-{shard}")),
                )
                .run();
                assert!(count >= 100);
                count
            })
        });
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .sum::<usize>()
    });
    let reach = reach.into_inner().unwrap();
    eprintln!("{histories} completed histories, {reach:?}");
    assert!(histories >= 300);
    assert_eq!(kinds.into_inner().unwrap(), BTreeSet::from(KINDS));
    reach.assert_all_reached();
}
