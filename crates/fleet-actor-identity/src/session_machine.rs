//! The sole writer of a session's state: register, confirm the secret,
//! owner-authorized reattach, end, and revoke (D57, D95, D103 B, D111 A).
use central_engine_model::{
    Context, EngineTime, Machine, MachineKind, Transition, TransitionError, TransitionResult,
    supported_time,
};
use chrono::SecondsFormat;
use fleet_identity_protocol::{
    AttachmentGeneration, EndFleetSessionReply, EndedSessionCause, EnrollmentId,
    ReattachSessionRefusal, ReattachSessionReply, RegisterFleetSessionReply, RegisterMode,
    RouterEndCause, SessionSecret, SessionSettlement, SessionTime,
};
use workspace_ids::{MachineId, SessionId};

use crate::{
    RegisteredSession, RevokeSessionReply, SecretBindingState, SessionApply, SessionAttachment,
    SessionEvent, SessionLaunch, SessionMachineRefusal, SessionReceipt, SessionSecretHash,
    SessionState,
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
            SessionEvent::Close => close(state, &effective, now),
            SessionEvent::Reopen => reopen(state, &effective),
            SessionEvent::ConfirmSecret => confirm(state, &effective),
            SessionEvent::Reattach {
                target_machine_id,
                target_enrollment_id,
                target_agent_session_id,
                expected_generation,
                candidate_secret,
            } => reattach(
                state,
                &effective,
                target_machine_id,
                target_enrollment_id,
                target_agent_session_id,
                expected_generation,
                candidate_secret,
            ),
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
            let attachment = SessionAttachment::initial_from_launch(&launch);
            let address = attachment.address();
            Ok((
                SessionState::Active(RegisteredSession {
                    launch,
                    attachment,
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
        // D95 + D111: only a crash-recovery register of the very same initial
        // generation-1 launch on the original enrollment may rotate an
        // unconfirmed secret.
        SessionState::Active(session)
            if matches!(mode, RegisterMode::CrashRecovery {})
                && session.attachment.generation == AttachmentGeneration::INITIAL
                && session.binding == SecretBindingState::Unconfirmed
                && session.attachment.machine_id == launch.machine_id
                && session.attachment.enrollment_id == launch.enrollment_id
                && session.attachment.agent_session_id == launch.agent_session_id
                && session.launch.same_launch_as(&launch) =>
        {
            let mut rotated = session.clone();
            rotated.secret_hash = secret_hash;
            Ok((
                SessionState::Active(rotated),
                vec![SessionReceipt::Register(
                    RegisterFleetSessionReply::Registered {
                        central_session_id: session.launch.session_id.clone(),
                        address: session.attachment.address(),
                        secret,
                    },
                )],
            ))
        }
        SessionState::Active(_) | SessionState::Closed { .. } | SessionState::Detached { .. } => {
            unchanged(
                state,
                SessionReceipt::Register(RegisterFleetSessionReply::AlreadyRegistered {}),
            )
        }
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

fn reattach(
    state: &SessionState,
    effective: &SessionState,
    target_machine_id: MachineId,
    target_enrollment_id: EnrollmentId,
    target_agent_session_id: SessionId,
    expected_generation: AttachmentGeneration,
    secret: SessionSecret,
) -> SessionChange {
    let secret_hash = SessionSecretHash::from_secret(&secret).map_err(TransitionError::Domain)?;
    match effective {
        SessionState::Missing => Err(TransitionError::Domain(
            SessionMachineRefusal::ContradictoryState,
        )),
        SessionState::Ended { .. } => unchanged(
            state,
            SessionReceipt::Reattach(ReattachSessionReply::Refused {
                reason: ReattachSessionRefusal::SessionEnded {},
            }),
        ),
        SessionState::Active(session)
        | SessionState::Closed { session, .. }
        | SessionState::Detached { session, .. } => {
            if session.attachment.generation != expected_generation {
                return unchanged(
                    state,
                    SessionReceipt::Reattach(ReattachSessionReply::Refused {
                        reason: ReattachSessionRefusal::StaleAttachmentGeneration {},
                    }),
                );
            }
            let Some(next_generation) = session.attachment.generation.next() else {
                return Err(TransitionError::Domain(
                    SessionMachineRefusal::ContradictoryState,
                ));
            };
            let mut moved = session.clone();
            moved.attachment = SessionAttachment {
                machine_id: target_machine_id,
                enrollment_id: target_enrollment_id.clone(),
                agent_session_id: target_agent_session_id,
                generation: next_generation,
            };
            moved.secret_hash = secret_hash;
            moved.binding = SecretBindingState::Unconfirmed;
            let reply = ReattachSessionReply::Reattached {
                central_session_id: moved.launch.session_id.clone(),
                address: moved.attachment.address(),
                enrollment_id: target_enrollment_id,
                attachment_generation: next_generation,
                secret,
            };
            Ok((
                match effective.closed_at() {
                    Some(closed_at) => SessionState::Closed {
                        session: moved,
                        closed_at,
                    },
                    None => SessionState::Active(moved),
                },
                vec![SessionReceipt::Reattach(reply)],
            ))
        }
    }
}

fn close(state: &SessionState, effective: &SessionState, now: EngineTime) -> SessionChange {
    use fleet_identity_protocol::CloseFleetSessionReply as Reply;
    let reply = match effective {
        SessionState::Active(session) => {
            let closed_at = now.max(session.registered_at);
            return Ok((
                SessionState::Closed {
                    session: session.clone(),
                    closed_at,
                },
                vec![SessionReceipt::Close(Reply::Closed {
                    central_session_id: session.launch.session_id.clone(),
                    address: session.attachment.address(),
                    closed_at: wire_time(closed_at)?,
                })],
            ));
        }
        SessionState::Closed { session, closed_at } => Reply::AlreadyClosed {
            central_session_id: session.launch.session_id.clone(),
            address: session.attachment.address(),
            closed_at: wire_time(*closed_at)?,
        },
        SessionState::Ended { session, cause, at } => Reply::AlreadyEnded {
            central_session_id: session.launch.session_id.clone(),
            address: session.attachment.address(),
            settlement: settlement(cause.clone(), *at)?,
        },
        SessionState::Missing | SessionState::Detached { .. } => Reply::NoSuchSession {},
    };
    unchanged(state, SessionReceipt::Close(reply))
}

fn reopen(state: &SessionState, effective: &SessionState) -> SessionChange {
    use fleet_identity_protocol::ReopenFleetSessionReply as Reply;
    let reply = match effective {
        SessionState::Closed { session, .. } => {
            return Ok((
                SessionState::Active(session.clone()),
                vec![SessionReceipt::Reopen(Reply::Reopened {
                    central_session_id: session.launch.session_id.clone(),
                    address: session.attachment.address(),
                })],
            ));
        }
        SessionState::Active(session) => Reply::AlreadyOpen {
            central_session_id: session.launch.session_id.clone(),
            address: session.attachment.address(),
        },
        SessionState::Ended { session, cause, at } => Reply::SessionEnded {
            central_session_id: session.launch.session_id.clone(),
            address: session.attachment.address(),
            settlement: settlement(cause.clone(), *at)?,
        },
        SessionState::Missing | SessionState::Detached { .. } => Reply::NoSuchSession {},
    };
    unchanged(state, SessionReceipt::Reopen(reply))
}

fn end(
    state: &SessionState,
    effective: SessionState,
    cause: RouterEndCause,
    now: EngineTime,
) -> SessionChange {
    match effective {
        // D103 Option B: an address central never registered (or a detached
        // session whose old enrollment retired) is a zero-effect no-op.
        SessionState::Missing | SessionState::Detached { .. } => unchanged(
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
                address: session.attachment.address(),
                settlement: settlement(cause.clone(), at)?,
            };
            Ok((effective, vec![SessionReceipt::End(reply)]))
        }
        SessionState::Active(session) | SessionState::Closed { session, .. } => {
            let cause = EndedSessionCause::from(cause);
            let at = settled_at(&session, now);
            let reply = EndFleetSessionReply::Settled {
                central_session_id: session.launch.session_id.clone(),
                address: session.attachment.address(),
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
        SessionState::Active(session)
        | SessionState::Closed { session, .. }
        | SessionState::Detached { session, .. } => {
            let at = settled_at(&session, now);
            let reply = RevokeSessionReply::Settled {
                session_id: session.launch.session_id.clone(),
                machine_id: session.attachment.machine_id.clone(),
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
