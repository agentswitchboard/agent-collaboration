//! DEL-24 / V23. The model only knows the seven commands and the business
//! facts in PLAN-SLICE-3 §2.2. Conversion to production types happens below.
use super::{NoIds, SESSION, launch, when};
use crate::{
    RegisteredSession, RevokeSessionReply, SecretBindingState, SessionApply, SessionAttachment,
    SessionEvent, SessionLifecycle, SessionMachineRefusal, SessionReceipt, SessionSecretHash,
    SessionState,
};
use central_engine_model::{Context, Machine, StateTag, TransitionError};
use fleet_identity_protocol::{
    AttachmentGeneration, CloseFleetSessionReply as CloseReply, EndFleetSessionReply as EndReply,
    EndedSessionCause, ReattachSessionRefusal, ReattachSessionReply, RegisterFleetSessionReply,
    RegisterMode, ReopenFleetSessionReply as ReopenReply, RouterEndCause, SessionSecret,
    SessionSettlement, SessionTime,
};
use hegel::{TestCase, generators as gs};
use reach_test_support::ReachTracker;
use std::{cell::RefCell, rc::Rc};
use workspace_ids::SessionRef;

mod oracle {
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Ending {
        Archived,
        GivenUp,
        Revoked,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Phase {
        Missing,
        Open,
        Closed(i64),
        Detached { at: i64, closed: Option<i64> },
        Ended { at: i64, cause: Ending },
    }

    #[derive(Clone, Copy, Debug)]
    pub enum Command {
        Register,
        ConfirmSecret,
        Close,
        Reopen,
        Reattach,
        End,
        Revoke,
    }

    pub const COMMANDS: [Command; 7] = [
        Command::Register,
        Command::ConfirmSecret,
        Command::Close,
        Command::Reopen,
        Command::Reattach,
        Command::End,
        Command::Revoke,
    ];

    #[derive(Clone, Copy, Debug)]
    pub struct Input {
        pub now: i64,
        pub secret: u8,
        pub recovery: bool,
        pub stale: bool,
        pub given_up: bool,
    }

    #[derive(Clone, Copy, Debug)]
    pub enum Answer {
        Invalid,
        Registered,
        AlreadyRegistered,
        AddressEnded,
        Confirmed,
        Closed,
        AlreadyClosed,
        CloseEnded,
        CloseMissing,
        Reopened,
        AlreadyOpen,
        ReopenEnded,
        ReopenMissing,
        Reattached,
        StaleAttachment,
        ReattachEnded,
        Settled,
        AlreadySettled,
        EndMissing,
        Revoked,
        AlreadyRevoked,
        RevokeMissing,
    }

    /// Generation one is the original address. Each authorized move selects
    /// a new address, clears confirmation and replaces only the current secret.
    #[derive(Clone, Copy, Debug)]
    pub struct Ledger {
        pub phase: Phase,
        pub registered: i64,
        pub generation: u64,
        pub secret: u8,
        pub confirmed: bool,
    }

    impl Ledger {
        pub fn enrollment_ended(&mut self, at: i64) {
            let closed = match self.phase {
                Phase::Missing | Phase::Ended { .. } => return,
                Phase::Open => None,
                Phase::Closed(since) => Some(since),
                Phase::Detached { closed, .. } => closed,
            };
            self.phase = Phase::Detached {
                at: at.max(self.registered),
                closed,
            };
        }

        pub fn apply(
            &mut self,
            action: Command,
            input: Input,
            enrollment_end: Option<i64>,
        ) -> Answer {
            // An enrollment fence is a fact learned at read time. A refused
            // command cannot materialize that fact as a session write.
            let mut effective = *self;
            if let Some(at) = enrollment_end {
                effective.enrollment_ended(at);
            }
            let answer = effective.decide(action, input);
            if matches!(
                answer,
                Answer::Registered
                    | Answer::Confirmed
                    | Answer::Closed
                    | Answer::Reopened
                    | Answer::Reattached
                    | Answer::Settled
                    | Answer::Revoked
            ) {
                *self = effective;
            }
            answer
        }

        fn decide(&mut self, action: Command, input: Input) -> Answer {
            use Command as C;
            use Phase as P;
            let at = input.now.max(self.registered);
            match (self.phase, action) {
                (P::Missing, C::Register) => {
                    self.phase = P::Open;
                    self.registered = input.now;
                    self.generation = 1;
                    self.secret = input.secret;
                    self.confirmed = false;
                    Answer::Registered
                }
                (P::Ended { .. }, C::Register) => Answer::AddressEnded,
                (P::Open, C::Register)
                    if input.recovery && self.generation == 1 && !self.confirmed =>
                {
                    self.secret = input.secret;
                    Answer::Registered
                }
                (P::Open | P::Closed(_) | P::Detached { .. }, C::Register) => {
                    Answer::AlreadyRegistered
                }
                (P::Open, C::ConfirmSecret) => {
                    self.confirmed = true;
                    Answer::Confirmed
                }
                (
                    P::Missing | P::Closed(_) | P::Ended { .. } | P::Detached { .. },
                    C::ConfirmSecret,
                ) => Answer::Invalid,
                (P::Open, C::Close) => {
                    self.phase = P::Closed(at);
                    Answer::Closed
                }
                (P::Closed(_), C::Close) => Answer::AlreadyClosed,
                (P::Ended { .. }, C::Close) => Answer::CloseEnded,
                (P::Missing | P::Detached { .. }, C::Close) => Answer::CloseMissing,
                (P::Closed(_), C::Reopen) => {
                    self.phase = P::Open;
                    Answer::Reopened
                }
                (P::Open, C::Reopen) => Answer::AlreadyOpen,
                (P::Ended { .. }, C::Reopen) => Answer::ReopenEnded,
                (P::Missing | P::Detached { .. }, C::Reopen) => Answer::ReopenMissing,
                (P::Missing, C::Reattach) => Answer::Invalid,
                (P::Ended { .. }, C::Reattach) => Answer::ReattachEnded,
                (P::Open | P::Closed(_) | P::Detached { .. }, C::Reattach) => {
                    if input.stale {
                        return Answer::StaleAttachment;
                    }
                    if let P::Detached { closed, .. } = self.phase {
                        self.phase = closed.map_or(P::Open, P::Closed);
                    }
                    self.generation += 1;
                    self.confirmed = false;
                    self.secret = input.secret;
                    Answer::Reattached
                }
                (P::Missing | P::Detached { .. }, C::End) => Answer::EndMissing,
                (P::Ended { .. }, C::End) => Answer::AlreadySettled,
                (P::Open | P::Closed(_), C::End) => {
                    let cause = if input.given_up {
                        Ending::GivenUp
                    } else {
                        Ending::Archived
                    };
                    self.phase = P::Ended { at, cause };
                    Answer::Settled
                }
                (P::Missing, C::Revoke) => Answer::RevokeMissing,
                (P::Ended { .. }, C::Revoke) => Answer::AlreadyRevoked,
                (P::Open | P::Closed(_) | P::Detached { .. }, C::Revoke) => {
                    self.phase = P::Ended {
                        at,
                        cause: Ending::Revoked,
                    };
                    Answer::Revoked
                }
            }
        }
    }
}

use oracle::{Answer, COMMANDS, Command, Ending, Input, Ledger, Phase};

fn starts() -> [Phase; 6] {
    [
        Phase::Missing,
        Phase::Open,
        Phase::Closed(20),
        Phase::Detached {
            at: 30,
            closed: None,
        },
        Phase::Detached {
            at: 30,
            closed: Some(20),
        },
        Phase::Ended {
            at: 40,
            cause: Ending::Archived,
        },
    ]
}

fn session_secret(byte: u8) -> SessionSecret {
    SessionSecret::from_bytes(&[byte; 32])
}

fn attachment_for(generation: u64) -> SessionAttachment {
    let initial = launch(SESSION);
    let (machine_id, enrollment_id, agent_session_id) = if generation == 1 {
        (
            initial.machine_id,
            initial.enrollment_id,
            initial.agent_session_id,
        )
    } else {
        (
            format!("019ac1b0-0000-7000-8001-{generation:012x}")
                .parse()
                .unwrap(),
            format!("019ac1b0-0000-7000-8002-{generation:012x}")
                .try_into()
                .unwrap(),
            format!("moved-{generation}").parse().unwrap(),
        )
    };
    SessionAttachment {
        machine_id,
        enrollment_id,
        agent_session_id,
        generation: AttachmentGeneration::try_from(generation).unwrap(),
    }
}

fn cause_for(ending: Ending) -> EndedSessionCause {
    match ending {
        Ending::Archived => EndedSessionCause::EndedForGood {},
        Ending::GivenUp => EndedSessionCause::GivenUp {},
        Ending::Revoked => EndedSessionCause::Revoked {},
    }
}

fn expected_state(model: Ledger) -> SessionState {
    let session = RegisteredSession {
        launch: launch(SESSION),
        attachment: attachment_for(model.generation),
        secret_hash: SessionSecretHash::from_secret(&session_secret(model.secret)).unwrap(),
        binding: if model.confirmed {
            SecretBindingState::Confirmed
        } else {
            SecretBindingState::Unconfirmed
        },
        registered_at: when(model.registered),
    };
    match model.phase {
        Phase::Missing => SessionState::Missing,
        Phase::Open => SessionState::Active(session),
        Phase::Closed(at) => SessionState::Closed {
            session,
            closed_at: when(at),
        },
        Phase::Detached { at, closed } => SessionState::Detached {
            session,
            detached_at: when(at),
            closed_at: closed.map(when),
        },
        Phase::Ended { at, cause } => SessionState::Ended {
            session,
            cause: cause_for(cause),
            at: when(at),
        },
    }
}

fn event_for(action: Command, input: Input, generation: u64) -> SessionEvent {
    match action {
        Command::Register => SessionEvent::Register {
            launch: launch(SESSION),
            mode: if input.recovery {
                RegisterMode::CrashRecovery {}
            } else {
                RegisterMode::Initial {}
            },
            candidate_secret: session_secret(input.secret),
        },
        Command::ConfirmSecret => SessionEvent::ConfirmSecret,
        Command::Close => SessionEvent::Close,
        Command::Reopen => SessionEvent::Reopen,
        Command::Reattach => {
            let next = attachment_for(generation + 1);
            let expected = if input.stale {
                if generation == 1 { 2 } else { generation - 1 }
            } else {
                generation
            };
            SessionEvent::Reattach {
                target_machine_id: next.machine_id,
                target_enrollment_id: next.enrollment_id,
                target_agent_session_id: next.agent_session_id,
                expected_generation: AttachmentGeneration::try_from(expected).unwrap(),
                candidate_secret: session_secret(input.secret),
            }
        }
        Command::End => SessionEvent::End {
            cause: if input.given_up {
                RouterEndCause::GivenUp {}
            } else {
                RouterEndCause::EndedForGood {}
            },
        },
        Command::Revoke => SessionEvent::Revoke,
    }
}

fn utc_stamp(millis: i64) -> SessionTime {
    when(millis)
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
        .try_into()
        .unwrap()
}

fn expected_receipt(answer: Answer, model: Ledger) -> SessionReceipt {
    let central_session_id = SESSION.parse().unwrap();
    let current = attachment_for(model.generation);
    let address = SessionRef {
        machine_id: current.machine_id,
        session_id: current.agent_session_id,
    };
    let closed_time = || {
        let Phase::Closed(at) = model.phase else {
            panic!("expected closed ledger")
        };
        utc_stamp(at)
    };
    let settlement = || {
        let Phase::Ended { at, cause } = model.phase else {
            panic!("expected terminal ledger")
        };
        SessionSettlement::Ended {
            cause: cause_for(cause),
            time: utc_stamp(at),
        }
    };
    match answer {
        Answer::Invalid => panic!("invalid command has no receipt"),
        Answer::Registered => SessionReceipt::Register(RegisterFleetSessionReply::Registered {
            central_session_id,
            address,
            secret: session_secret(model.secret),
        }),
        Answer::AlreadyRegistered => {
            SessionReceipt::Register(RegisterFleetSessionReply::AlreadyRegistered {})
        }
        Answer::AddressEnded => {
            SessionReceipt::Register(RegisterFleetSessionReply::AddressEnded {})
        }
        Answer::Confirmed => SessionReceipt::SecretConfirmed,
        Answer::Closed => SessionReceipt::Close(CloseReply::Closed {
            central_session_id,
            address,
            closed_at: closed_time(),
        }),
        Answer::AlreadyClosed => SessionReceipt::Close(CloseReply::AlreadyClosed {
            central_session_id,
            address,
            closed_at: closed_time(),
        }),
        Answer::CloseEnded => SessionReceipt::Close(CloseReply::AlreadyEnded {
            central_session_id,
            address,
            settlement: settlement(),
        }),
        Answer::CloseMissing => SessionReceipt::Close(CloseReply::NoSuchSession {}),
        Answer::Reopened => SessionReceipt::Reopen(ReopenReply::Reopened {
            central_session_id,
            address,
        }),
        Answer::AlreadyOpen => SessionReceipt::Reopen(ReopenReply::AlreadyOpen {
            central_session_id,
            address,
        }),
        Answer::ReopenEnded => SessionReceipt::Reopen(ReopenReply::SessionEnded {
            central_session_id,
            address,
            settlement: settlement(),
        }),
        Answer::ReopenMissing => SessionReceipt::Reopen(ReopenReply::NoSuchSession {}),
        Answer::Reattached => SessionReceipt::Reattach(ReattachSessionReply::Reattached {
            central_session_id,
            address,
            enrollment_id: current.enrollment_id,
            attachment_generation: current.generation,
            secret: session_secret(model.secret),
        }),
        Answer::StaleAttachment => SessionReceipt::Reattach(ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::StaleAttachmentGeneration {},
        }),
        Answer::ReattachEnded => SessionReceipt::Reattach(ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::SessionEnded {},
        }),
        Answer::Settled => SessionReceipt::End(EndReply::Settled {
            central_session_id,
            address,
            settlement: settlement(),
        }),
        Answer::AlreadySettled => SessionReceipt::End(EndReply::AlreadySettled {
            central_session_id,
            address,
            settlement: settlement(),
        }),
        Answer::EndMissing => SessionReceipt::End(EndReply::NoSuchSession {}),
        Answer::Revoked => SessionReceipt::Revoke(RevokeSessionReply::Settled {
            session_id: central_session_id,
            machine_id: address.machine_id,
            settlement: settlement(),
        }),
        Answer::AlreadyRevoked => SessionReceipt::Revoke(RevokeSessionReply::AlreadySettled {
            settlement: settlement(),
        }),
        Answer::RevokeMissing => SessionReceipt::Revoke(RevokeSessionReply::NoSuchSession {}),
    }
}

struct History {
    model: Ledger,
    actual: SessionState,
}

impl History {
    fn start(phase: Phase, secret: u8, confirmed: bool) -> Self {
        let model = Ledger {
            phase,
            registered: 10,
            generation: 1,
            secret,
            confirmed,
        };
        Self {
            model,
            actual: expected_state(model),
        }
    }

    fn assert_state(&self) {
        assert_eq!(self.actual, expected_state(self.model), "{:?}", self.model);
        assert_eq!(
            self.actual.is_terminal(),
            matches!(self.model.phase, Phase::Ended { .. })
        );
        assert_eq!(SessionLifecycle::next_due(&self.actual), None);
    }

    fn detach(&mut self, at: i64) {
        self.model.enrollment_ended(at);
        self.actual = self.actual.read_at(Some(when(at)));
        self.assert_state();
    }

    fn apply(&mut self, action: Command, input: Input) {
        self.apply_with_fence(action, input, None);
    }

    fn apply_with_fence(&mut self, action: Command, input: Input, enrollment_end: Option<i64>) {
        let prior = self.model;
        let event = event_for(action, input, prior.generation);
        let answer = self.model.apply(action, input, enrollment_end);
        let result = SessionLifecycle::transition(
            &self.actual,
            SessionApply {
                event,
                enrollment_ended_at: enrollment_end.map(when),
            },
            &mut Context {
                now: when(input.now),
                ids: &mut NoIds,
            },
        );
        if matches!(answer, Answer::Invalid) {
            assert_eq!(
                result,
                Err(TransitionError::Domain(
                    SessionMachineRefusal::ContradictoryState
                )),
                "{prior:?} {action:?} {input:?}"
            );
        } else {
            let (next, receipts) = result.unwrap();
            assert_eq!(
                receipts,
                [expected_receipt(answer, self.model)],
                "{prior:?} {action:?} {input:?}"
            );
            self.actual = next;
        }
        self.assert_state();
    }
}

fn example(now: i64, secret: u8) -> Input {
    Input {
        now,
        secret,
        recovery: false,
        stale: false,
        given_up: false,
    }
}

#[test]
fn every_single_command_and_ordered_pair_matches_the_saved_lifecycle_table() {
    let (mut singles, mut pairs) = (0, 0);
    for phase in starts() {
        for first in COMMANDS {
            History::start(phase, 1, false).apply(first, example(50, 2));
            singles += 1;
            for second in COMMANDS {
                let mut history = History::start(phase, 1, false);
                history.apply(first, example(50, 2));
                history.apply(second, example(60, 3));
                pairs += 1;
            }
        }
    }
    assert_eq!((singles, pairs), (42, 294));
    eprintln!("saved lifecycle complete walks: {singles} one-step, {pairs} two-step");
}

fn close_move_reopen_archive(mut history: History, inputs: [Input; 6], detach_at: i64) {
    use Command as C;
    history.apply(C::Close, inputs[0]);
    history.detach(detach_at);
    history.apply(
        C::Reattach,
        Input {
            stale: false,
            ..inputs[1]
        },
    );
    history.apply(C::Reopen, inputs[2]);
    history.apply(C::Close, inputs[3]);
    history.apply(
        C::End,
        Input {
            given_up: false,
            ..inputs[4]
        },
    );
    history.apply(C::Reopen, inputs[5]);
}

#[test]
fn moving_a_closed_session_keeps_the_close_until_explicit_reopen_and_archive_is_terminal() {
    close_move_reopen_archive(
        History::start(Phase::Open, 1, true),
        [
            example(9, 2),
            example(12, 3),
            example(13, 4),
            example(15, 5),
            example(16, 6),
            example(18, 7),
        ],
        11,
    );
}

macro_rules! command_labels {
    ($phase:literal) => {
        [
            concat!($phase, " / register"),
            concat!($phase, " / confirm"),
            concat!($phase, " / close"),
            concat!($phase, " / reopen"),
            concat!($phase, " / reattach"),
            concat!($phase, " / end"),
            concat!($phase, " / revoke"),
        ]
    };
}

const LABELS: [[&str; 7]; 6] = [
    command_labels!("missing"),
    command_labels!("open"),
    command_labels!("closed"),
    command_labels!("detached open"),
    command_labels!("detached closed"),
    command_labels!("ended"),
];

fn generated_label(phase: Phase, action: Command) -> &'static str {
    let row = match phase {
        Phase::Missing => 0,
        Phase::Open => 1,
        Phase::Closed(_) => 2,
        Phase::Detached { closed: None, .. } => 3,
        Phase::Detached {
            closed: Some(_), ..
        } => 4,
        Phase::Ended { .. } => 5,
    };
    LABELS[row][action as usize]
}

const JOURNEY: &str = "close, detach, reattach closed, reopen, close, archive, refused reopen";
const FENCED_CLOSE: &str = "enrollment loss prevents closing an open session";
const FENCED_REOPEN: &str = "enrollment loss prevents reopening a closed session";
const FENCED_MOVE: &str = "enrollment loss and reattachment retain closure";
const STALE_MOVE: &str = "stale move cannot reopen a detached closed session";

fn draw_time(tc: &TestCase) -> i64 {
    let limit = central_engine_model::MAX_ALARM_UNIX_MILLIS;
    tc.draw(gs::integers::<i64>().min_value(-limit).max_value(limit))
}

fn draw_input(tc: &TestCase) -> Input {
    Input {
        now: draw_time(tc),
        secret: tc.draw(gs::integers::<u8>()),
        recovery: tc.draw(gs::booleans()),
        stale: tc.draw(gs::booleans()),
        given_up: tc.draw(gs::booleans()),
    }
}

struct GeneratedHistory {
    history: History,
    reach: Rc<RefCell<ReachTracker>>,
}

#[hegel::state_machine]
impl GeneratedHistory {
    #[rule(weight = 7)]
    fn command(&mut self, tc: TestCase) {
        let action = tc.draw(gs::sampled_from(COMMANDS.to_vec()));
        let before = self.history.model.phase;
        self.history.apply(action, draw_input(&tc));
        self.reach
            .borrow_mut()
            .mark(generated_label(before, action));
    }

    #[rule]
    fn enrollment_loss(&mut self, tc: TestCase) {
        self.history.detach(draw_time(&tc));
    }

    #[invariant(always_run)]
    fn saved_facts_match(&self, _: TestCase) {
        self.history.assert_state();
    }
}

#[test]
fn generated_saved_lifecycles_match_independent_ledger() {
    const CASES: u64 = 500;
    let mut labels = LABELS.concat();
    labels.extend([
        JOURNEY,
        FENCED_CLOSE,
        FENCED_REOPEN,
        FENCED_MOVE,
        STALE_MOVE,
    ]);
    let reach = Rc::new(RefCell::new(ReachTracker::new(&labels)));
    let mut histories = 0_u64;
    hegel::Hegel::new(|case: TestCase| {
        let confirmed = case.draw(gs::booleans());
        let secret = case.draw(gs::integers::<u8>());
        let command = case.draw(gs::sampled_from(COMMANDS.to_vec()));
        let input = draw_input(&case);
        let fence = draw_time(&case);
        // Apply the same drawn request to all six starts. A terminal-heavy
        // random history alone would rarely see both detached states.
        for phase in starts() {
            History::start(phase, secret, confirmed).apply(command, input);
            reach.borrow_mut().mark(generated_label(phase, command));
            if matches!(command, Command::Reattach)
                && input.stale
                && matches!(
                    phase,
                    Phase::Detached {
                        closed: Some(_),
                        ..
                    }
                )
            {
                reach.borrow_mut().mark(STALE_MOVE);
            }
            History::start(phase, secret, confirmed).apply_with_fence(command, input, Some(fence));
            match (phase, command) {
                (Phase::Open, Command::Close) => reach.borrow_mut().mark(FENCED_CLOSE),
                (Phase::Closed(_), Command::Reopen) => reach.borrow_mut().mark(FENCED_REOPEN),
                (Phase::Closed(_), Command::Reattach) if !input.stale => {
                    reach.borrow_mut().mark(FENCED_MOVE)
                }
                _ => {}
            }
        }

        // Exercise the whole recovery path with fresh clocks and replacement
        // secrets. The separate pinned reproduction never visits this tracker.
        close_move_reopen_archive(
            History::start(Phase::Open, secret, confirmed),
            std::array::from_fn(|_| draw_input(&case)),
            draw_time(&case),
        );
        reach.borrow_mut().mark(JOURNEY);

        let phase = case.draw(gs::sampled_from(starts().to_vec()));
        let generated = GeneratedHistory {
            history: History::start(phase, secret, confirmed),
            reach: Rc::clone(&reach),
        };
        hegel::stateful::machine(generated).steps(32).run(case);
        histories += 1;
    })
    .settings(
        hegel::Settings::new()
            .test_cases(CASES)
            .seed(Some(0xd217_0024)),
    )
    .run();
    eprintln!(
        "saved lifecycle: configured={CASES} completed={histories} seed=0xd2170024 max_steps=32 generated={:?}",
        reach.borrow()
    );
    assert!(histories >= CASES);
    reach.borrow().assert_all_reached();
}
