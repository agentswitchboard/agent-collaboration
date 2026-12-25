use central_engine_model::EngineTime;
use fleet_identity_protocol::{
    EndedSessionCause, EnrollmentId, HarnessKind, SessionKind, SessionSecret,
};
use workspace_ids::{CentralSessionId, MachineId, SessionRef};

use super::*;
use crate::{
    RecordedSessionCreator, RegisteredSession, RegisteredSessionState, SecretBindingState,
    SessionLaunch, SessionSecretHash, SessionState,
};

fn when(millis: i64) -> EngineTime {
    EngineTime::from_timestamp_millis(millis).unwrap()
}

fn sample_session() -> RegisteredSession {
    let secret = SessionSecret::from_bytes(&[7_u8; 32]);
    let launch = SessionLaunch {
        session_id: "019ac1b0-0000-7000-8000-000000000002".parse().unwrap(),
        machine_id: "019ac1b0-0000-7000-8000-000000000003".parse().unwrap(),
        enrollment_id: EnrollmentId::try_from("019ac1b0-0000-7000-8000-000000000004".to_owned())
            .unwrap(),
        agent_session_id: "agent-session".parse().unwrap(),
        workspace_id: "019ac1b0-0000-7000-8000-000000000005".parse().unwrap(),
        creator: RecordedSessionCreator::Operator,
        agent_program: HarnessKind::Codex.into(),
        kind: SessionKind::Ordinary {},
    };
    let attachment = crate::SessionAttachment::initial_from_launch(&launch);
    RegisteredSession {
        launch,
        attachment,
        secret_hash: SessionSecretHash::from_secret(&secret).unwrap(),
        binding: SecretBindingState::Unconfirmed,
        registered_at: when(5),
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
fn a_registered_session_projects_its_address_workspace_and_state_and_a_missing_one_none() {
    let session = sample_session();
    assert_eq!(
        RegisteredSessionRecord::from_effective_state(SessionState::Missing),
        None
    );

    let active =
        RegisteredSessionRecord::from_effective_state(SessionState::Active(session.clone()))
            .expect("an active session projects to a public record");
    assert_eq!(active.state, RegisteredSessionState::Active {});
    assert_eq!(
        active.address,
        SessionRef {
            machine_id: "019ac1b0-0000-7000-8000-000000000003"
                .parse::<MachineId>()
                .unwrap(),
            session_id: "agent-session".parse().unwrap(),
        }
    );
    assert_eq!(active.workspace_id, session.launch.workspace_id);
    assert_eq!(active.registered_at, when(5));

    let ended = RegisteredSessionRecord::from_effective_state(SessionState::Ended {
        session,
        cause: EndedSessionCause::Revoked {},
        at: when(12),
    })
    .expect("an ended session stays readable as a public record");
    assert_eq!(
        ended.state,
        RegisteredSessionState::Ended {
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
