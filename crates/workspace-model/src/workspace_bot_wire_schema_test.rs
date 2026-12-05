//! Strict Serde container-shape parity tests (map-only structs/tagged enums, string-only unit enums)
//! and JSON Schema validation for `workspace_bot_wire`.
use super::{
    ApprovalOriginKind, BotApprovalProvenanceView, BotApprovalState, BotHarnessSubmission,
    BotInternalSessionState, BotInternalSessionView, WorkspaceBotAnswer, WorkspaceBotCommand,
    WorkspaceBotHarnessKind, WorkspaceBotOperation, WorkspaceBotRefusal, WorkspaceBotResult,
    WorkspaceBotState, WorkspaceBotView,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const WS_A: &str = "019f0000-0000-7000-8000-000000000001";
const BOT_ID: &str = "019f0000-0000-7000-8000-000000000101";
const BOT_SESSION_ID: &str = "019f0000-0000-7000-8000-000000000201";
const APPROVAL_ID: &str = "019f0000-0000-7000-8000-000000000301";
const PERSON_ID: &str = "019f0000-0000-7000-8000-000000000501";
const T0: &str = "2026-12-03T10:00:00Z";

fn assert_rejects<T: DeserializeOwned + std::fmt::Debug>(cases: &[Value]) {
    for case in cases {
        assert!(
            serde_json::from_value::<T>(case.clone()).is_err(),
            "{} must reject non-schema container shape: {case}",
            std::any::type_name::<T>()
        );
    }
}

#[test]
fn unit_enums_accept_only_strings_and_reject_objects_arrays_and_scalars() {
    assert_rejects::<WorkspaceBotHarnessKind>(&[
        json!({"pi_durable": null}),
        json!(["pi_durable"]),
        json!("piDurable"),
        json!("external_webhook"),
        json!(0),
        json!(null),
    ]);
    assert_rejects::<BotHarnessSubmission>(&[
        json!({"external_webhook": null}),
        json!(["external_webhook"]),
        json!("webhook"),
        json!(1),
        json!(null),
    ]);
    assert_rejects::<WorkspaceBotState>(&[
        json!({"active": null}),
        json!(["active"]),
        json!("Active"),
        json!(0),
    ]);
    assert_rejects::<BotInternalSessionState>(&[
        json!({"ended": null}),
        json!(["ended"]),
        json!("closed"),
        json!(0),
    ]);
    assert_rejects::<ApprovalOriginKind>(&[
        json!({"workspace_bot": null}),
        json!(["workspace_bot"]),
        json!("workspaceBot"),
        json!("switchboard_bot"),
        json!("switchboardBot"),
        json!(0),
    ]);
    assert_rejects::<BotApprovalState>(&[
        json!({"waiting": null}),
        json!(["waiting"]),
        json!("approved"),
        json!(0),
    ]);
}

#[test]
fn structs_and_tagged_enums_reject_positional_arrays_and_unknown_fields() {
    assert_rejects::<WorkspaceBotCommand>(&[json!([]), json!("registerBot"), json!(42)]);
    assert_rejects::<WorkspaceBotOperation>(&[
        json!(["getBot", BOT_ID]),
        json!({"kind": "getBot", "botId": BOT_ID, "extra": true}),
    ]);
    assert_rejects::<WorkspaceBotAnswer>(&[
        json!(["bot", {}]),
        json!({"kind": "bot", "bot": null, "extra": 1}),
    ]);
    assert_rejects::<WorkspaceBotRefusal>(&[
        json!(["personCallerRequired"]),
        json!({"kind": "personCallerRequired", "extra": 1}),
        json!({"kind": "externalWebhookBotNotAllowed", "extra": 1}),
        json!({"kind": "homeWorkspaceRequired", "extra": 1}),
        json!({"kind": "requestIdReused", "extra": 1}),
    ]);
    assert_rejects::<WorkspaceBotResult>(&[
        json!(["conflict"]),
        json!({"kind": "conflict", "extra": 1}),
        json!({"kind": "centralUnavailable", "extra": 1}),
        json!({"kind": "outcomeUnknown", "extra": 1}),
    ]);
    assert_rejects::<WorkspaceBotView>(&[
        json!([
            BOT_ID,
            WS_A,
            "Bot",
            "pi_durable",
            "active",
            PERSON_ID,
            null,
            null,
            T0,
            T0
        ]),
        json!({
            "botId": BOT_ID,
            "workspaceId": WS_A,
            "displayName": "Bot",
            "harnessKind": "pi_durable",
            "state": "active",
            "registeredByPersonId": PERSON_ID,
            "revokedByPersonId": null,
            "revokedAt": null,
            "createdAt": T0,
            "updatedAt": T0,
            "unknown": true
        }),
    ]);
    assert_rejects::<BotInternalSessionView>(&[json!([
        BOT_SESSION_ID,
        BOT_ID,
        WS_A,
        "active",
        T0,
        null,
        T0,
        T0
    ])]);
    assert_rejects::<BotApprovalProvenanceView>(&[json!([
        APPROVAL_ID,
        BOT_ID,
        null,
        "workspace_bot",
        WS_A,
        null,
        "Summary",
        "waiting",
        T0,
        T0
    ])]);
}

#[test]
fn generated_schemas_describe_provenance_and_state_invariants() {
    let approval_schema =
        serde_json::to_value(schemars::schema_for!(BotApprovalProvenanceView)).unwrap();
    assert_eq!(approval_schema["additionalProperties"], false);
    assert_eq!(
        approval_schema["properties"]["originKind"]["const"],
        "workspace_bot"
    );
    assert_eq!(approval_schema["properties"]["machineId"]["type"], "null");

    let bot_schema = serde_json::to_value(schemars::schema_for!(WorkspaceBotView)).unwrap();
    assert_eq!(bot_schema["oneOf"].as_array().unwrap().len(), 2);

    let session_schema =
        serde_json::to_value(schemars::schema_for!(BotInternalSessionView)).unwrap();
    assert_eq!(session_schema["oneOf"].as_array().unwrap().len(), 2);

    let _ = schemars::schema_for!(WorkspaceBotCommand);
    let _ = schemars::schema_for!(WorkspaceBotOperation);
    let _ = schemars::schema_for!(WorkspaceBotResult);
}
