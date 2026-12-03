//! The sole writer of a session's state: register, confirm the secret, end
//! and revoke (D57, D95, D103 Option B).
use central_engine_model::{
    Context, EngineTime, Machine, MachineKind, Transition, TransitionError, TransitionResult,
    supported_time,
};
use chrono::SecondsFormat;
use fleet_identity_protocol::{
    EndFleetSessionReply, EndedSessionCause, RegisterFleetSessionReply, RegisterMode,
    RouterEndCause, SessionSecret, SessionSettlement, SessionTime,
};

use crate::{
    RegisteredSession, RevokeSessionReply, SecretBindingState, SessionApply, SessionEvent,
    SessionLaunch, SessionMachineRefusal, SessionReceipt, SessionSecretHash, SessionState,
};

pub struct SessionLifecycle;

type SessionChange = TransitionResult<SessionLifecycle>;
type Failure = TransitionError<SessionMachineRefusal>;

impl Machine for SessionLifecycle {
    const KIND: MachineKind = MachineKind("actor_session");
    type State = SessionState;
    type Event = SessionApply;
    type Effect = SessionReceipt;
    type Error = SessionMachineRefusal;

    fn transition(
        state: &SessionState,
        apply: SessionApply,
        context: &mut Context<'_>,
    ) -> SessionChange {
        let now = context.now;
        if !supported_time(now)
            || apply
                .enrollment_ended_at
                .is_some_and(|ended| !supported_time(ended))
        {
            return Err(TransitionError::Domain(
                SessionMachineRefusal::TimeOutOfRange,
            ));
        }
        let effective = state.read_at(apply.enrollment_ended_at);
        match apply.event {
            SessionEvent::Register {
                launch,
                mode,
                candidate_secret,
            } => register(state, &effective, launch, &mode, candidate_secret, now),
            SessionEvent::ConfirmSecret => confirm(state, &effective),
            SessionEvent::End { cause } => end(state, effective, cause, now),
            SessionEvent::Revoke => revoke(state, effective, now),
        }
    }

    fn transitions() -> &'static [Transition] {
        crate::session_edges::TRANSITIONS
    }

    fn next_due(_: &Self::State) -> Option<EngineTime> {
        None
    }
}

fn register(
    state: &SessionState,
    effective: &SessionState,
    launch: SessionLaunch,
    mode: &RegisterMode,
    secret: SessionSecret,
    now: EngineTime,
) -> SessionChange {
    let secret_hash = SessionSecretHash::from_secret(&secret).map_err(TransitionError::Domain)?;
    match effective {
        SessionState::Missing => {
            let central_session_id = launch.session_id.clone();
            let address = launch.address();
            Ok((
                SessionState::Active(RegisteredSession {
                    launch,
                    secret_hash,
                    binding: SecretBindingState::Unconfirmed,
                    registered_at: now,
                }),
                vec![SessionReceipt::Register(
                    RegisterFleetSessionReply::Registered {
                        central_session_id,
                        address,
                        secret,
                    },
                )],
            ))
        }
        // D95: only a crash-recovery register of the very same launch may
        // replace a secret, and only one no call has used yet.
        SessionState::Active(session)
            if matches!(mode, RegisterMode::CrashRecovery {})
                && session.binding == SecretBindingState::Unconfirmed
                && session.launch.same_launch_as(&launch) =>
        {
            let mut rotated = session.clone();
            rotated.secret_hash = secret_hash;
            Ok((
                SessionState::Active(rotated),
                vec![SessionReceipt::Register(
                    RegisterFleetSessionReply::Registered {
                        central_session_id: session.launch.session_id.clone(),
                        address: session.launch.address(),
                        secret,
                    },
                )],
            ))
        }
        SessionState::Active(_) => unchanged(
            state,
            SessionReceipt::Register(RegisterFleetSessionReply::AlreadyRegistered {}),
        ),
        // An ended address is never registered again (R2, R46).
        SessionState::Ended { .. } => unchanged(
            state,
            SessionReceipt::Register(RegisterFleetSessionReply::AddressEnded {}),
        ),
    }
}

fn confirm(state: &SessionState, effective: &SessionState) -> SessionChange {
    let SessionState::Active(session) = effective else {
        return Err(TransitionError::Domain(
            SessionMachineRefusal::ContradictoryState,
        ));
    };
    let mut confirmed = session.clone();
    confirmed.binding = SecretBindingState::Confirmed;
    let next = SessionState::Active(confirmed);
    if &next == state {
        return unchanged(state, SessionReceipt::SecretConfirmed);
    }
    Ok((next, vec![SessionReceipt::SecretConfirmed]))
}

fn end(
    state: &SessionState,
    effective: SessionState,
    cause: RouterEndCause,
    now: EngineTime,
) -> SessionChange {
    match effective {
        // D103 Option B: an address central never registered is a clean no-op.
        SessionState::Missing => unchanged(
            state,
            SessionReceipt::End(EndFleetSessionReply::NoSuchSession {}),
        ),
        SessionState::Ended {
            ref session,
            ref cause,
            at,
        } => {
            let reply = EndFleetSessionReply::AlreadySettled {
                central_session_id: session.launch.session_id.clone(),
                address: session.launch.address(),
                settlement: settlement(cause.clone(), at)?,
            };
            // A machine-revoked ending read at this moment is stored as it was read.
            Ok((effective, vec![SessionReceipt::End(reply)]))
        }
        SessionState::Active(session) => {
            let cause = EndedSessionCause::from(cause);
            let at = settled_at(&session, now);
            let reply = EndFleetSessionReply::Settled {
                central_session_id: session.launch.session_id.clone(),
                address: session.launch.address(),
                settlement: settlement(cause.clone(), at)?,
            };
            Ok((
                SessionState::Ended { session, cause, at },
                vec![SessionReceipt::End(reply)],
            ))
        }
    }
}

fn revoke(state: &SessionState, effective: SessionState, now: EngineTime) -> SessionChange {
    match effective {
        SessionState::Missing => unchanged(
            state,
            SessionReceipt::Revoke(RevokeSessionReply::NoSuchSession {}),
        ),
        SessionState::Ended { ref cause, at, .. } => {
            let reply = RevokeSessionReply::AlreadySettled {
                settlement: settlement(cause.clone(), at)?,
            };
            Ok((effective, vec![SessionReceipt::Revoke(reply)]))
        }
        SessionState::Active(session) => {
            let at = settled_at(&session, now);
            let reply = RevokeSessionReply::Settled {
                session_id: session.launch.session_id.clone(),
                machine_id: session.launch.machine_id.clone(),
                settlement: settlement(EndedSessionCause::Revoked {}, at)?,
            };
            Ok((
                SessionState::Ended {
                    session,
                    cause: EndedSessionCause::Revoked {},
                    at,
                },
                vec![SessionReceipt::Revoke(reply)],
            ))
        }
    }
}

/// A session never ends before it was registered, even when central's clock
/// has moved back since (the stored row requires it).
fn settled_at(session: &RegisteredSession, now: EngineTime) -> EngineTime {
    now.max(session.registered_at)
}

pub(crate) fn settlement(
    cause: EndedSessionCause,
    at: EngineTime,
) -> Result<SessionSettlement, Failure> {
    Ok(SessionSettlement::Ended {
        cause,
        time: wire_time(at)?,
    })
}

pub(crate) fn wire_time(time: EngineTime) -> Result<SessionTime, Failure> {
    SessionTime::try_from(time.to_rfc3339_opts(SecondsFormat::Millis, true))
        .map_err(|_| TransitionError::Domain(SessionMachineRefusal::TimeOutOfRange))
}

fn unchanged(state: &SessionState, receipt: SessionReceipt) -> SessionChange {
    Ok((state.clone(), vec![receipt]))
}

#[cfg(test)]
#[path = "session_machine_test.rs"]
mod tests;
