use central_engine_model::EngineTime;
use fleet_identity_protocol::{
    AbandonedSessionCause, CreateSessionAttempt, CreateSessionDigest, CreateSessionKind,
    EndedSessionCause, EnrollmentId, HarnessKind, SessionSecret,
};
use workspace_ids::{CentralSessionId, MachineId, SessionId, SessionOperationId, SessionRef};

use super::*;
use crate::{
    BoundSession, RecordedSessionCreator, ReservedSession, SessionReservation, SessionSecretHash,
    SessionState,
};

fn when(millis: i64) -> EngineTime {
    EngineTime::from_timestamp_millis(millis).unwrap()
}

fn sample_reserved() -> ReservedSession {
    let secret = SessionSecret::from_bytes(&[7_u8; 32]);
    ReservedSession {
        reservation: SessionReservation {
            session_id: "019ac1b0-0000-7000-8000-000000000002".parse().unwrap(),
            machine_id: "019ac1b0-0000-7000-8000-000000000003".parse().unwrap(),
            enrollment_id: EnrollmentId::try_from(
                "019ac1b0-0000-7000-8000-000000000004".to_owned(),
            )
            .unwrap(),
            operation_id: "019ac1b0-0000-7000-8000-000000000001"
                .parse::<SessionOperationId>()
                .unwrap(),
            contents_digest: CreateSessionDigest::try_from(
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
            )
            .unwrap(),
            creator: RecordedSessionCreator::Operator,
            agent_program: HarnessKind::Codex,
            kind: CreateSessionKind::Ordinary {},
            reserved_until: when(600_000),
        },
        attempt: CreateSessionAttempt::try_from(1).unwrap(),
        secret_hash: SessionSecretHash::from_secret(&secret).unwrap(),
    }
}

#[test]
fn page_size_enforces_bounds_in_constructor_and_serde() {
    use serde::Deserialize;
    use serde::de::value::{Error as DeError, U16Deserializer};

    assert_eq!(SessionListPageSize::default().get(), 25);
    assert_eq!(SessionListPageSize::try_from(1).unwrap().get(), 1);
    assert_eq!(SessionListPageSize::try_from(100).unwrap().get(), 100);
    assert_eq!(
        SessionListPageSize::try_from(0),
        Err(InvalidSessionListPageSize)
    );
    assert_eq!(
        SessionListPageSize::try_from(101),
        Err(InvalidSessionListPageSize)
    );
    assert!(SessionListPageSize::deserialize(U16Deserializer::<DeError>::new(0)).is_err());
    assert!(SessionListPageSize::deserialize(U16Deserializer::<DeError>::new(101)).is_err());
    assert_eq!(
        SessionListPageSize::deserialize(U16Deserializer::<DeError>::new(25)).unwrap(),
        SessionListPageSize::DEFAULT
    );
}

#[test]
fn bound_session_projection_never_exposes_reserved_abandoned_or_missing() {
    let reserved = sample_reserved();
    assert_eq!(
        BoundSessionRecord::from_effective_state(SessionState::Missing),
        None
    );
    assert_eq!(
        BoundSessionRecord::from_effective_state(SessionState::Reserved(reserved.clone())),
        None
    );
    assert_eq!(
        BoundSessionRecord::from_effective_state(SessionState::Abandoned {
            reserved: reserved.clone(),
            cause: AbandonedSessionCause::Revoked {},
            at: when(10),
        }),
        None
    );

    let harness_id: SessionId = "bound-harness".parse().unwrap();
    let bound = BoundSession {
        reserved,
        harness_session_id: harness_id.clone(),
        bound_at: when(5),
    };
    let active = BoundSessionRecord::from_effective_state(SessionState::Active(bound.clone()))
        .expect("active session projects to a public record");
    assert_eq!(active.state, crate::BoundSessionState::Active {});
    assert_eq!(
        active.address,
        SessionRef {
            machine_id: "019ac1b0-0000-7000-8000-000000000003"
                .parse::<MachineId>()
                .unwrap(),
            session_id: harness_id,
        }
    );

    let ended = BoundSessionRecord::from_effective_state(SessionState::Ended {
        bound,
        cause: EndedSessionCause::Revoked {},
        at: when(12),
    })
    .expect("ended session stays readable as a public record");
    assert_eq!(
        ended.state,
        crate::BoundSessionState::Ended {
            cause: EndedSessionCause::Revoked {},
            at: when(12),
        }
    );
    assert_eq!(
        ended.session_id,
        "019ac1b0-0000-7000-8000-000000000002"
            .parse::<CentralSessionId>()
            .unwrap()
    );
}
