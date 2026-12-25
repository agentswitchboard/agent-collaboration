//! An independent reading of the lifecycle table under D57, checked against
//! the machine on generated histories with complete receipts.
use chrono::SecondsFormat;
use fleet_identity_protocol::SessionTime;
use hegel::generators as gs;

use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Registration {
    id: &'static str,
    program: Program,
    secret: u8,
    confirmed: bool,
    registered_at: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Program {
    Codex,
    Claude,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Ledger {
    Missing,
    Active(Registration),
    Detached(Registration, i64),
    Ended(Registration, EndedSessionCause, i64),
}

/// `Initial` registers the Codex launch with candidate id `SESSION`;
/// `Recovery` sends a launch of `program` with candidate id `OTHER_SESSION`.
#[derive(Clone, Copy, Debug)]
enum Action {
    Initial { secret: u8 },
    Recovery { secret: u8, program: Program },
    Confirm,
    End,
    Revoke,
}

fn timestamp(millis: i64) -> SessionTime {
    when(millis)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
        .try_into()
        .unwrap()
}

fn registered_as(id: &str, secret: u8) -> SessionReceipt {
    SessionReceipt::Register(RegisterFleetSessionReply::Registered {
        central_session_id: id.parse().unwrap(),
        address: expected_address(),
        secret: SessionSecret::from_bytes(&[secret; 32]),
    })
}

fn ended_settlement(cause: &EndedSessionCause, at: i64) -> SessionSettlement {
    SessionSettlement::Ended {
        cause: cause.clone(),
        time: timestamp(at),
    }
}

impl Ledger {
    /// A session's detachment is never earlier than its registration.
    fn effective(&self, ended: Option<i64>) -> Self {
        match (self, ended) {
            (Self::Active(saved), Some(at)) => Self::Detached(*saved, at.max(saved.registered_at)),
            _ => self.clone(),
        }
    }

    /// `None` where the machine must refuse the event outright.
    fn apply(&mut self, action: Action, now: i64, ended: Option<i64>) -> Option<SessionReceipt> {
        let effective = self.effective(ended);
        Some(match action {
            Action::Initial { secret } | Action::Recovery { secret, .. } => {
                let (id, program, recovering) = match action {
                    Action::Recovery { program, .. } => (OTHER_SESSION, program, true),
                    _ => (SESSION, Program::Codex, false),
                };
                match effective {
                    Self::Missing => {
                        *self = Self::Active(Registration {
                            id,
                            program,
                            secret,
                            confirmed: false,
                            registered_at: now,
                        });
                        registered_as(id, secret)
                    }
                    Self::Active(saved)
                        if recovering && saved.program == program && !saved.confirmed =>
                    {
                        *self = Self::Active(Registration { secret, ..saved });
                        registered_as(saved.id, secret)
                    }
                    Self::Active(_) | Self::Detached(..) => already_registered(),
                    Self::Ended(..) => {
                        SessionReceipt::Register(RegisterFleetSessionReply::AddressEnded {})
                    }
                }
            }
            Action::Confirm => match effective {
                Self::Active(saved) => {
                    *self = Self::Active(Registration {
                        confirmed: true,
                        ..saved
                    });
                    SessionReceipt::SecretConfirmed
                }
                Self::Missing | Self::Detached(..) | Self::Ended(..) => return None,
            },
            Action::End => SessionReceipt::End(match effective {
                Self::Missing | Self::Detached(..) => EndFleetSessionReply::NoSuchSession {},
                Self::Active(saved) => {
                    let cause = EndedSessionCause::GivenUp {};
                    let at = now.max(saved.registered_at);
                    let settlement = ended_settlement(&cause, at);
                    *self = Self::Ended(saved, cause, at);
                    EndFleetSessionReply::Settled {
                        central_session_id: saved.id.parse().unwrap(),
                        address: expected_address(),
                        settlement,
                    }
                }
                Self::Ended(saved, cause, at) => {
                    let settlement = ended_settlement(&cause, at);
                    *self = Self::Ended(saved, cause, at);
                    EndFleetSessionReply::AlreadySettled {
                        central_session_id: saved.id.parse().unwrap(),
                        address: expected_address(),
                        settlement,
                    }
                }
            }),
            Action::Revoke => SessionReceipt::Revoke(match effective {
                Self::Missing => RevokeSessionReply::NoSuchSession {},
                Self::Active(saved) | Self::Detached(saved, _) => {
                    let cause = EndedSessionCause::Revoked {};
                    let at = now.max(saved.registered_at);
                    let settlement = ended_settlement(&cause, at);
                    *self = Self::Ended(saved, cause, at);
                    RevokeSessionReply::Settled {
                        session_id: saved.id.parse().unwrap(),
                        machine_id: "019ac1b0-0000-7000-8000-000000000003".parse().unwrap(),
                        settlement,
                    }
                }
                Self::Ended(saved, cause, at) => {
                    let settlement = ended_settlement(&cause, at);
                    *self = Self::Ended(saved, cause, at);
                    RevokeSessionReply::AlreadySettled { settlement }
                }
            }),
        })
    }

    fn observe(state: &SessionState) -> Self {
        use fleet_identity_protocol::AgentProgram;
        let registration = |session: &crate::RegisteredSession| {
            let secret = (0..=u8::MAX)
                .find(|candidate| {
                    session
                        .secret_hash
                        .matches(&SessionSecret::from_bytes(&[*candidate; 32]))
                })
                .unwrap();
            let id = [SESSION, OTHER_SESSION]
                .into_iter()
                .find(|id| session.launch.session_id.as_str() == *id)
                .unwrap();
            Registration {
                id,
                program: match &session.launch.agent_program {
                    AgentProgram::BuiltIn(HarnessKind::Codex) => Program::Codex,
                    AgentProgram::BuiltIn(HarnessKind::Claude) => Program::Claude,
                    AgentProgram::BuiltIn(HarnessKind::Cursor | HarnessKind::Antigravity)
                    | AgentProgram::Custom { .. } => {
                        panic!("histories launch only Codex and Claude")
                    }
                },
                secret,
                confirmed: session.binding == SecretBindingState::Confirmed,
                registered_at: session.registered_at.timestamp_millis(),
            }
        };
        match state {
            SessionState::Missing => Self::Missing,
            SessionState::Active(session) | SessionState::Detached { session, .. } => {
                Self::Active(registration(session))
            }
            SessionState::Ended { session, cause, at } => {
                Self::Ended(registration(session), cause.clone(), at.timestamp_millis())
            }
        }
    }
}

impl Action {
    fn event(self) -> SessionEvent {
        match self {
            Self::Initial { secret } => initial(secret),
            Self::Recovery { secret, program } => {
                let mut sent = launch(OTHER_SESSION);
                sent.agent_program = match program {
                    Program::Codex => HarnessKind::Codex,
                    Program::Claude => HarnessKind::Claude,
                }
                .into();
                SessionEvent::Register {
                    launch: sent,
                    mode: RegisterMode::CrashRecovery {},
                    candidate_secret: SessionSecret::from_bytes(&[secret; 32]),
                }
            }
            Self::Confirm => SessionEvent::ConfirmSecret,
            Self::End => end(),
            Self::Revoke => SessionEvent::Revoke,
        }
    }
}

#[hegel::test(test_cases = 320)]
fn histories_match_the_independent_session_ledger(case: hegel::TestCase) {
    let mut ledger = Ledger::Missing;
    let mut state = SessionState::Missing;
    let mut enrollment_end = None;
    let mut now = 0_i64;
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(25)) {
        // Central's clock may also move back a little between events.
        now = (now + i64::from(case.draw(gs::integers::<i8>().min_value(-2).max_value(3)))).max(0);
        if enrollment_end.is_none() && case.draw(gs::integers::<u8>().max_value(8)) == 0 {
            enrollment_end = Some(now);
        }
        let secret = case.draw(gs::integers::<u8>().max_value(6));
        let action = match case.draw(gs::integers::<u8>().max_value(6)) {
            0 | 1 => Action::Initial { secret },
            2 => Action::Recovery {
                secret,
                program: Program::Codex,
            },
            3 => Action::Recovery {
                secret,
                program: Program::Claude,
            },
            4 => Action::Confirm,
            5 => Action::End,
            _ => Action::Revoke,
        };
        let expected = ledger.apply(action, now, enrollment_end);
        let result = SessionLifecycle::transition(
            &state,
            SessionApply {
                event: action.event(),
                enrollment_ended_at: enrollment_end.map(when),
            },
            &mut Context {
                now: when(now),
                ids: &mut NoIds,
            },
        );
        match (expected, result) {
            (None, Err(_)) => {}
            (Some(expected), Ok((next, receipts))) => {
                assert_eq!(receipts, vec![expected], "{action:?} at {now}");
                assert_eq!(
                    Ledger::observe(&next),
                    ledger,
                    "stored facts after {action:?} at {now}"
                );
                state = next;
            }
            (expected, result) => panic!("{action:?}: expected {expected:?}, got {result:?}"),
        }
    }
}
