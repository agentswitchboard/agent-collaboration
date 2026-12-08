//! `codex-router session admit` reports the admitted session's message address
//! (messages/R31): the enrolled machine id Central registered the session under, paired with
//! the session id, for a new registration, a re-admission and a stored credential.

use codex_router_host::AdmittedSessionSummary;
use switchboard_session_registration::InteractiveAdmissionInput;

use super::fixture::TwoMacRemoteCreateStack;
use super::fixture_admissions::admit_approved;

const CHAT: &str = "claude-dm-address-chat";

#[tokio::test]
async fn admission_reports_the_enrolled_machine_and_dm_address_and_re_admission_keeps_them() {
    // Arrange
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let input = || InteractiveAdmissionInput {
        session_id: CHAT.to_owned(),
        workspace_id: stack.workspace_a.as_str().to_owned(),
        harness: Some("claude".to_owned()),
        approval_id: None,
    };
    let expected_address = workspace_ids::SessionRef {
        machine_id: mac_a.machine_id.clone(),
        session_id: CHAT.parse().unwrap(),
    };

    // Act
    let admit = async || {
        AdmittedSessionSummary::from(
            admit_approved(&stack.central, &mac_a.interactive, input())
                .await
                .unwrap(),
        )
    };
    let registered = admit().await;
    let again = admit().await;
    let stored = mac_a
        .interactive_sessions
        .get()
        .unwrap()
        .stored_interactive_sessions()
        .await
        .unwrap();

    // Assert
    assert!(!registered.already_admitted);
    assert_eq!(
        registered.machine_id.as_deref(),
        Some(mac_a.machine_id.as_str())
    );
    assert_ne!(
        registered.machine_id.as_deref(),
        Some(String::from(mac_a.endpoint.service_id.clone()).as_str()),
        "the serviceId is never the message address's machine id"
    );
    assert_eq!(registered.dm_address.as_ref(), Some(&expected_address));
    assert!(again.already_admitted);
    assert_eq!(again.machine_id, registered.machine_id);
    assert_eq!(again.dm_address, registered.dm_address);
    let stored_chat = stored
        .active
        .iter()
        .find(|admitted| String::from(admitted.session.session_id.clone()) == CHAT)
        .unwrap();
    assert_eq!(stored_chat.machine_id, mac_a.machine_id);
    stack.close().await;
}
