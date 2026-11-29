//! The client-type approval policy, consulted on every frame a person socket sends.
use super::{PersonClientType, PersonFrame, PersonSocketAttachment, dispatch};
use serde_json::{Value, json};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000f001";

fn attachment(client: PersonClientType) -> PersonSocketAttachment {
    serde_json::from_value(json!({
        "connectionId": "019f0000-0000-7000-8000-00000000f002",
        "clientType": client,
        "personId": "019f0000-0000-7000-8000-00000000f003",
        "sessionId": "019f0000-0000-7000-8000-00000000f004",
        "organizationId": ORGANIZATION,
        "permissions": ["organization:view", "approval:decide"],
        "authorizationSnapshotAtMs": 1_000,
        "authorizationSnapshotValidUntilMs": 2_000,
        "personRevision": 1,
        "organizationRevision": 1,
        "sessionExpiresAtMs": 3_000,
        "secondFactor": null,
    }))
    .unwrap()
}

fn call(serial: u8, call: &str, body: Value) -> String {
    json!({"kind":"callCentral","correlationId":format!("019f0000-0000-7000-8000-0000000000{serial:02x}"),
        "request":{"call":call,"envelope":{"target":ORGANIZATION,"body":body}}})
    .to_string()
}

fn approval_calls() -> [String; 2] {
    [
        call(1, "listPersonApprovals", json!({"filter":"waiting"})),
        call(
            2,
            "readPersonApproval",
            json!({"requestId":"019f0000-0000-7000-8000-00000000f005"}),
        ),
    ]
}

fn admin_call() -> String {
    call(
        3,
        "lookupOrganizationWorkspace",
        json!({"workspaceId":"019f0000-0000-7000-8000-00000000f006"}),
    )
}

/// Approvals/D1, D5: both client routes carry approval frames, on every
/// frame, and both carry the organization calls.
#[test]
fn both_client_routes_carry_approval_and_admin_frames_on_every_frame() {
    assert!(PersonClientType::Web.allows_approval());
    assert!(PersonClientType::Cli.allows_approval());
    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let connection = attachment(client);
        for text in approval_calls()
            .into_iter()
            .chain([admin_call()])
            .chain(approval_calls())
        {
            let frame = dispatch(&connection, &text);
            if text.contains("lookupOrganizationWorkspace") {
                assert!(
                    matches!(frame, PersonFrame::LookupWorkspace { .. }),
                    "{client:?}"
                );
            } else {
                assert!(
                    matches!(frame, PersonFrame::Approval { .. }),
                    "{client:?} {text}"
                );
            }
        }
    }
}
