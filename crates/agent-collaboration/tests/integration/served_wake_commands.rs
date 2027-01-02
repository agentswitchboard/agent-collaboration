#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The real CLI carries the harness caller to the served wake tools over Unix MCP.

use super::served_link_commands::{MACHINE, OneKnownSession, READER, run_cli};
use collaboration_client::switchboard_coordination_ports::wake_tools::{
    AdmittedLocalSession, FirstFireAnswer, FirstFireWait, WakeAnswer, WakeCoordinationPort,
    WakeOperation, WakeOperationFuture, WakeToolRefusal, WakeToolResult,
};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture,
    collaboration_application::{
        message_operations::V0MessageAdmission, wake_operations::WakeOperations,
    },
};
use std::{future::ready, os::unix::fs::PermissionsExt, sync::Arc};

const WAKE: &str = "019a0000-0000-7000-8000-000000000501";
const OPERATION: &str = "019a0000-0000-7000-8000-000000000502";

struct WakeFixture;

impl WakeCoordinationPort for WakeFixture {
    fn run<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        operation: WakeOperation,
    ) -> WakeOperationFuture<'call, WakeAnswer> {
        assert_eq!(caller.address().session_id.as_str(), READER);
        assert_eq!(caller.address().machine_id.as_str(), MACHINE);
        if let WakeOperation::RetryDelivery {
            operation_id,
            delivery_id,
        } = operation
        {
            return Box::pin(ready(Ok(WakeAnswer::DeliveryRetryScheduled {
                operation_id,
                delivery_id,
            })));
        }
        if let WakeOperation::DiscardDelivery {
            operation_id,
            delivery_id,
        } = operation
        {
            return Box::pin(ready(Ok(WakeAnswer::RetiredDeliveryDiscarded {
                operation_id,
                delivery_id,
            })));
        }
        let WakeOperation::Pause {
            operation_id,
            wake_id,
            ..
        } = operation
        else {
            return Box::pin(ready(Err(WakeToolRefusal::UnexpectedReply)));
        };
        assert_eq!(operation_id.as_str(), OPERATION);
        assert_eq!(wake_id.as_str(), WAKE);
        Box::pin(ready(Ok(WakeAnswer::Paused {
            operation_id,
            wake_id,
        })))
    }

    fn wait_first_fire<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        wait: FirstFireWait,
    ) -> WakeOperationFuture<'call, FirstFireAnswer> {
        assert_eq!(caller.address().session_id.as_str(), READER);
        assert_eq!(wait.wake_id.as_str(), WAKE);
        assert_eq!(wait.timeout.get(), 1500);
        assert_eq!(
            wait.after_cursor.as_ref().map(|cursor| cursor.as_str()),
            Some("seen-1")
        );
        Box::pin(ready(Ok(FirstFireAnswer::Paused {})))
    }
}

#[tokio::test]
async fn pause_wait_and_retired_delivery_commands_reach_coordination_with_the_harness_caller() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let application = ApplicationFixture::new(
        "019a0000-0000-7000-8000-000000000503",
        "019a0000-0000-7000-8000-000000000504",
    )
    .unwrap()
    .build()
    .with_wakes(WakeOperations::new(
        Arc::new(V0MessageAdmission::new(
            MACHINE.parse().unwrap(),
            Arc::new(OneKnownSession),
        )),
        Arc::new(WakeFixture),
        Arc::new(router_clock::ManualClock::new(
            "2026-11-23T02:00:00Z".parse().unwrap(),
        )),
    ));
    let api = ServedCollaborationApi::start(directory.path(), application).unwrap();
    let pause = [
        "wake",
        "pause",
        "--wake-id",
        WAKE,
        "--operation-id",
        OPERATION,
        "--json",
    ];
    let wait = [
        "wake",
        "wait-first-fire",
        "--wake-id",
        WAKE,
        "--timeout-seconds",
        "1500",
        "--cursor",
        "seen-1",
        "--json",
    ];

    let (exit, output) = run_cli(directory.path(), READER, &pause).await;
    assert_eq!(exit, Some(0), "{output:?}");
    assert!(
        matches!(serde_json::from_slice::<WakeToolResult<WakeAnswer>>(&output).unwrap(),
            WakeToolResult::Returned(WakeAnswer::Paused { operation_id, wake_id })
            if operation_id.as_str() == OPERATION && wake_id.as_str() == WAKE
        )
    );
    let (exit, output) = run_cli(directory.path(), READER, &wait).await;
    assert_eq!(exit, Some(0), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<WakeToolResult<FirstFireAnswer>>(&output).unwrap(),
        WakeToolResult::Returned(FirstFireAnswer::Paused {})
    );
    let (exit, output) = run_cli(directory.path(), "unknown", &pause).await;
    assert_eq!(exit, Some(3), "{output:?}");
    let output: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(
        output,
        serde_json::json!({"kind":"refused","value":{"kind":"caller","reason":"unknownSession"}})
    );
    for (verb, expected) in [
        ("retry-delivery", "deliveryRetryScheduled"),
        ("discard-delivery", "retiredDeliveryDiscarded"),
    ] {
        let delivery_id = "019a0000-0000-7000-8000-000000000505";
        let command = [
            "wake",
            verb,
            "--delivery-id",
            delivery_id,
            "--operation-id",
            OPERATION,
            "--json",
        ];
        let (exit, output) = run_cli(directory.path(), READER, &command).await;
        assert_eq!(exit, Some(0), "{verb}");
        let result: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(
            result,
            serde_json::json!({"kind":"returned","value":{"kind":expected,"operationId":OPERATION,"deliveryId":delivery_id}})
        );
    }
    api.stop().await.unwrap();
}
