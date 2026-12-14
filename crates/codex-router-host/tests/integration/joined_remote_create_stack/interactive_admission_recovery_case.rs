//! Retrying a chat before and after Central consumes its approval.
//! An approved admission whose registration Central committed while the Mac
//! never saved the secret (a lost answer, or a failed credential save) is
//! recovered by running the same admission with the same approval id (owner
//! decision D95, `rotate-never-used-secret`, kept under `initiative/D119`
//! P1): the Mac recovers that very Central session with a fresh secret and
//! issues its token, while the spent approval admits no other chat.

use std::time::Duration;

use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use fleet_identity_protocol::{
    HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    RegisterSessionRefusal, SessionCreator, SessionKind,
};
use router_clock::RuntimeClock as _;
use switchboard_message_system::CentralWorkOutcome;
use switchboard_session_registration::{
    InteractiveAdmissionDisposition, InteractiveAdmissionFailure, InteractiveAdmissionInput,
    InteractiveAdmissionRefusal,
};

use super::fixture::TwoMacRemoteCreateStack;
use super::fixture_admissions::{admitted, raise_admission_approval};

const CHAT: &str = "claude-recovered-chat";
const OTHER_CHAT: &str = "claude-other-chat";

#[tokio::test]
async fn a_lost_approved_registration_recovers_with_the_same_approval_and_admits_no_other_chat() {
    // Arrange: the owner approved this chat's admission.
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let input = |chat: &str, approval_id: Option<String>| InteractiveAdmissionInput {
        session_id: chat.to_owned(),
        workspace_id: stack.workspace_a.as_str().to_owned(),
        harness: Some("claude".to_owned()),
        approval_id,
    };
    let approval_id = raise_admission_approval(&mac_a.interactive, input(CHAT, None))
        .await
        .unwrap()
        .unwrap_or_else(|admitted| panic!("a new chat was admitted at once: {admitted:?}"));
    stack
        .central
        .approve_session_as_owner(&approval_id)
        .await
        .unwrap();

    // The interruption: Central registers the chat over this Mac's own link,
    // and the answer carrying its secret never reaches the Mac's store.
    let committed = mac_a
        .mac
        .system
        .central_calls()
        .call::<RegisterFleetSessionRpc>(
            stack.central.organization_id.clone(),
            RegisterFleetSession {
                agent_session_id: CHAT.parse().unwrap(),
                workspace_id: Some(stack.workspace_a.clone()),
                agent_program: HarnessKind::Claude,
                session_kind: SessionKind::Ordinary {},
                creator: SessionCreator::SessionAdmissionApproval {
                    approval_id: approval_id.parse().unwrap(),
                },
                mode: RegisterMode::Initial {},
                title: None,
            },
            stack.clock.monotonic_now().after(Duration::from_secs(30)),
        )
        .await;
    let committed_id = match committed {
        CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
            central_session_id,
            ..
        }) => central_session_id,
        CentralWorkOutcome::Answered(other) => panic!("Central answered {other:?}"),
        _ => panic!("the approved registration did not reach Central"),
    };

    // Act: the same admission, with the same approval id, is run again.
    let recovered = admitted(
        mac_a
            .interactive
            .admit(input(CHAT, Some(approval_id.clone())))
            .await
            .unwrap(),
    )
    .unwrap();
    let other = mac_a
        .interactive
        .admit(input(OTHER_CHAT, Some(approval_id)))
        .await;

    // Assert: the very session Central committed is recovered and usable.
    assert_eq!(recovered.central_session_id, committed_id);
    assert_eq!(
        recovered.disposition,
        InteractiveAdmissionDisposition::Registered
    );
    assert!(recovered.token_file.exists(), "{recovered:?}");
    let held = mac_a
        .interactive_sessions
        .get()
        .unwrap()
        .holds_active_credential(&CHAT.parse().unwrap())
        .await
        .unwrap();
    assert!(
        held,
        "the recovered credential is stored under this enrollment"
    );
    // The spent approval never admits another chat.
    assert!(
        matches!(
            other,
            Err(InteractiveAdmissionRefusal::Admission(
                InteractiveAdmissionFailure::Refused(
                    RegisterSessionRefusal::AdmissionApprovalNotUsable {}
                )
            ))
        ),
        "{other:?}"
    );
    stack.close().await;
}

#[tokio::test]
async fn retry_without_an_id_registers_the_approved_chat_and_writes_one_private_token() {
    use central_storage::{SqlValue, Statement};
    use std::os::unix::fs::PermissionsExt as _;

    let stack = TwoMacRemoteCreateStack::start().await;
    let service = &stack.mac_a.interactive;
    let input = InteractiveAdmissionInput {
        session_id: CHAT.to_owned(),
        workspace_id: stack.workspace_a.as_str().to_owned(),
        harness: Some("claude".to_owned()),
        approval_id: None,
    };
    let approval_id = raise_admission_approval(service, input.clone())
        .await
        .unwrap()
        .unwrap();
    stack
        .central
        .approve_session_as_owner(&approval_id)
        .await
        .unwrap();

    let session = admitted(service.admit(input).await.unwrap()).unwrap();

    assert_eq!(
        session.disposition,
        InteractiveAdmissionDisposition::Registered
    );
    let metadata = session.token_file.metadata().unwrap();
    assert!(metadata.is_file() && metadata.len() > 0);
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    let rows = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT approval_id FROM durable_action_approvals",
            args: vec![],
        })
        .await
        .unwrap()
        .rows;
    assert_eq!(rows, vec![vec![SqlValue::Text(approval_id)]]);
    stack.close().await;
}
