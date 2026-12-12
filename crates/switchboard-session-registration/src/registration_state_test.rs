#![forbid(unsafe_code)]

use super::{
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderRegistrationState,
    StartupReadCustody,
};
use collaboration_protocol::SessionRef;
use switchboard_session_store::{ProviderRegistrationCreator, StoredHarness, StoredSessionKind};

#[test]
fn delayed_snapshot_excludes_live_launches_from_crash_recovery() {
    let target = |name: &str| -> SessionRef {
        serde_json::from_value(serde_json::json!({
            "endpoint":{"endpointId":"claude-local", "serviceId":"019abcde-f001-7a23-8b45-6789abcdef20"},
            "sessionId": name,
        })).unwrap()
    };
    let launched = ProviderRegistrationState::Launched {
        attachment: ProviderRegistrationAttachment {
            machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
            organization_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
            enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef23".parse().unwrap(),
            workspace_id: "019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap(),
        },
        launch: ProviderRegistrationLaunch {
            agent_program: StoredHarness::Claude,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        },
    };
    let custody = StartupReadCustody::default();
    let prior = (target("prior-launch"), launched.clone());
    let live = target("live-launch");
    let mut rows = vec![prior.clone(), (live.clone(), launched)];

    custody.note_live_launch(&live);
    assert!(!custody.allows(&live));
    custody.install(&mut rows);

    assert_eq!(rows, [prior]);
}
