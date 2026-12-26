//! Any order of code, cancel, replacement, deadline, answer of the program and link loss ends in
//! one terminal state, leaves no child, and never discards the home of a saved account.
use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use switchboard_account_machines::CeremonyState as State;

/// The sign-in the Mac holds now: its serial number and state.
pub(super) struct Active {
    serial: u32,
    state: State,
}

impl Active {
    /// It can still be ended by the person or replaced.
    fn is_open(&self) -> bool {
        matches!(
            self.state,
            State::Idle | State::AwaitingUserAction { .. } | State::Verifying { .. }
        )
    }
}

fn serial(ceremony: &str) -> u32 {
    let (_, serial) = ceremony.rsplit_once('-').expect("serial");
    u32::from_str_radix(serial, 16).expect("fixture serial")
}

impl Fixture {
    pub(super) fn active(&self) -> Option<Active> {
        let ceremonies = &self.account.0.ceremonies.0;
        let book = ceremonies.lock().unwrap_or_else(|held| held.into_inner());
        let held = book.active.get(&AccountHarnessKind::Claude)?;
        Some(Active {
            serial: serial(&String::from(held.id)),
            state: held.state,
        })
    }

    pub(super) async fn send_code(
        &self,
        challenge: &ReportMachineOnboardingChallenge,
    ) -> SubmitMachineOnboardingEnvelopeReply {
        let envelope = test_support::answer(&self.public, &challenge.challenge, "one-use")
            .expect("seal")
            .expect("envelope");
        let Ok(reply) = self
            .account
            .submit(self.target(), SubmitMachineOnboardingEnvelope { envelope })
            .await
        else {
            panic!("the submission was not answered")
        };
        reply
    }

    fn outcome(&self, serial: u32) -> Option<&OnboardingSettlementWire> {
        self.outcomes.get(&self.begin(serial).ceremony_id)
    }

    fn saved(&self, serial: u32) -> bool {
        matches!(
            self.outcome(serial),
            Some(OnboardingSettlementWire::Completed { .. })
        )
    }
}

const REACHED: [&str; 9] = [
    "saved",
    "failed",
    "cancelled",
    "replaced",
    "expired before a code",
    "link lost while open",
    "cancelled after the save",
    "replaced after the save",
    "a saved account was checked",
];

#[derive(Clone, Copy)]
enum Step {
    SendCode,
    Cancel,
    Replace,
    LetTimeRunOut,
    /// The program answers the code it has, or the next one at once.
    Release,
    ReleaseAndWait,
    Fail,
    LoseTheLink,
}

/// Each step as often as it is named here.
const FREE_STEPS: [Step; 9] = [
    Step::SendCode,
    Step::SendCode,
    Step::Cancel,
    Step::Replace,
    Step::LetTimeRunOut,
    Step::Release,
    Step::ReleaseAndWait,
    Step::Fail,
    Step::LoseTheLink,
];

#[test]
fn generated_ceremonies_leave_no_child_or_discarded_saved_profile() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let mut reached = ReachTracker::new(&REACHED);
    hegel::Hegel::new(|case| {
        let mut steps = Vec::new();
        // What comes after a save is seldom met by free steps, so a third of the histories
        // begin with a sign-in that is saved and then cancelled or replaced.
        match case.draw(gs::integers::<u8>().max_value(5)) {
            0 => steps.extend([Step::SendCode, Step::ReleaseAndWait, Step::Cancel]),
            1 => steps.extend([Step::SendCode, Step::ReleaseAndWait, Step::Replace]),
            _ => {}
        }
        for _ in 0..case.draw(gs::integers::<u8>().min_value(2).max_value(10)) {
            steps.push(
                FREE_STEPS[case.draw(gs::integers::<usize>().max_value(FREE_STEPS.len() - 1))],
            );
        }
        runtime.block_on(run(&steps, &mut reached));
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("{reached:?}");
    reached.assert_all_reached();
}

async fn run(steps: &[Step], reached: &mut ReachTracker) {
    let mut f = Fixture::new().await;
    let mut challenge = f.start(1).await;
    // The serial numbers of the last sign-in begun and of the one `challenge` belongs to.
    let (mut begun, mut told) = (1, 1);
    let mut ended_by_person = Vec::new();
    for step in steps {
        let open = f.active().filter(Active::is_open);
        match step {
            Step::SendCode => {
                let _ = f.send_code(&challenge).await;
            }
            Step::Cancel => {
                let after_save = f.saved(told);
                let reply = f
                    .account
                    .cancel(
                        f.target(),
                        CancelMachineOnboarding {
                            ceremony_id: challenge.ceremony_id.clone(),
                        },
                    )
                    .await;
                if after_save {
                    assert!(f.saved(told));
                    reached.mark("cancelled after the save");
                } else if open.is_some_and(|active| active.serial == told)
                    && matches!(reply, Ok(CancelMachineOnboardingReply::Accepted {}))
                {
                    ended_by_person.push((told, "cancelled"));
                }
            }
            Step::Replace => {
                begun += 1;
                let request = f.begin(begun);
                let ceremony = request.ceremony_id.clone();
                let after_save = f.saved(told);
                if matches!(
                    f.account.begin(f.target(), request).await,
                    Ok(BeginMachineOnboardingReply::Accepted {})
                ) {
                    if after_save {
                        reached.mark("replaced after the save");
                    }
                    if let Some(old) = open {
                        ended_by_person.push((old.serial, "replaced"));
                    }
                    // An accepted sign-in tells its challenge or its end.
                    while !f.settlements.contains(&ceremony) {
                        f.call_waiting().await;
                        if let Some(next) = f.pump() {
                            (challenge, told) = (next, begun);
                            break;
                        }
                    }
                }
            }
            Step::LetTimeRunOut => {
                f.clock.advance(Duration::from_secs(11)).expect("deadline");
                if open.is_some_and(|active| {
                    active.serial == told
                        && matches!(active.state, State::AwaitingUserAction { .. })
                }) {
                    assert!(matches!(
                        f.send_code(&challenge).await,
                        SubmitMachineOnboardingEnvelopeReply::Refused { .. }
                    ));
                    ended_by_person.push((told, "expired before a code"));
                }
            }
            Step::Release | Step::ReleaseAndWait => f.controls.release.notify_one(),
            Step::Fail => {
                f.controls.failed.store(true, Ordering::SeqCst);
                f.controls.release.notify_one();
            }
            Step::LoseTheLink => {
                f.account.registration(None);
                tokio::task::yield_now().await;
                f.account.registration(Some(f.registration.clone()));
                if let Some(before) = open {
                    let after = f.active().expect("a lost link ends no sign-in");
                    assert_eq!(after.serial, before.serial);
                    assert!(!matches!(
                        after.state,
                        State::Cancelled | State::Expired | State::Failed
                    ));
                    reached.mark("link lost while open");
                }
            }
        }
        // Without this wait the other steps also meet a save on its way.
        if matches!(step, Step::ReleaseAndWait) {
            let verifying = f
                .active()
                .filter(|active| matches!(active.state, State::Verifying { .. }));
            if let Some(active) = verifying {
                let ceremony = f.begin(active.serial).ceremony_id;
                while !f.settlements.contains(&ceremony) {
                    f.call_waiting().await;
                    f.pump();
                }
            }
        }
        // Only mixes the order of the steps; nothing is waited for here.
        for _ in 0..8 {
            f.pump();
            tokio::task::yield_now().await;
        }
    }
    let outcomes = f.outcomes.clone();
    let id = |serial| format!("019f0000-0000-7000-8000-{serial:012x}");
    let saved = f.stop().await;
    for (serial, end) in ended_by_person {
        assert!(
            saved
                .iter()
                .all(|account| account.label.as_str() != format!("fixture-{serial}")),
            "{end} sign-in {serial} was saved"
        );
        assert!(
            !outcomes
                .keys()
                .any(|settled| settled.as_str() == id(serial))
        );
        reached.mark(end);
    }
    for outcome in outcomes.values() {
        match outcome {
            OnboardingSettlementWire::Completed { profile_id } => {
                assert!(
                    saved
                        .iter()
                        .any(|account| String::from(account.profile_id) == profile_id.as_str())
                );
                reached.mark("saved");
            }
            OnboardingSettlementWire::Failed { .. } => reached.mark("failed"),
            OnboardingSettlementWire::Cancelled {}
            | OnboardingSettlementWire::Expired {}
            | OnboardingSettlementWire::UnknownOutcome {} => {
                panic!("the Mac settles only what its program answered: {outcome:?}")
            }
        }
    }
    if !saved.is_empty() {
        reached.mark("a saved account was checked");
    }
}
