#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::unwrap_used,
    reason = "Fail immediately at the served CLI fixture boundary."
)]
//! The real `agent-collaboration keep-warm` CLI carries the harness caller to `/mcp/coordination`.

use std::{future::ready, os::unix::fs::PermissionsExt, sync::Arc};

use super::served_link_commands::{MACHINE, OneKnownSession, READER, run_cli};
use collaboration_client::switchboard_coordination_ports::keep_warm_tools::{
    AdmittedLocalSession, CentralSessionId, EffectiveKeepWarmView, HarnessKind, KeepWarmAnswer,
    KeepWarmClearOutput, KeepWarmCoordinationPort, KeepWarmEffectiveOutput, KeepWarmListOutput,
    KeepWarmOperationFuture, KeepWarmOverrideView, KeepWarmPolicyWire, KeepWarmRequest,
    KeepWarmScopeInput, KeepWarmScopeWire, KeepWarmSetOutput, KeepWarmSourceWire,
    KeepWarmToolResult, OrganizationId, Timestamp,
};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture,
    collaboration_application::{
        keep_warm_operations::KeepWarmOperations, message_operations::V0MessageAdmission,
    },
};

const ORG_ID: &str = "019a0000-0000-7000-8000-00000000060f";
const SESSION_ID: &str = "019a0000-0000-7000-8000-000000000611";
const OVERRIDE_ID: &str = "019a0000-0000-7000-8000-000000000612";

struct KeepWarmFixture;

impl KeepWarmCoordinationPort for KeepWarmFixture {
    fn run<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request: KeepWarmRequest,
    ) -> KeepWarmOperationFuture<'call, KeepWarmAnswer> {
        assert_eq!(caller.address().session_id.as_str(), READER);
        assert_eq!(caller.address().machine_id.as_str(), MACHINE);
        let now: Timestamp = "2026-12-03T12:00:00Z".parse().unwrap();
        let org = OrganizationId::try_from(ORG_ID.to_owned()).unwrap();
        let answer = match request {
            KeepWarmRequest::Set {
                scope,
                harness,
                policy,
            } => {
                let wire_scope = match scope {
                    KeepWarmScopeInput::Org { id } => KeepWarmScopeWire::Org {
                        id: id.unwrap_or(org),
                    },
                    KeepWarmScopeInput::Workspace { id } => KeepWarmScopeWire::Workspace { id },
                    KeepWarmScopeInput::Machine { id } => KeepWarmScopeWire::Machine {
                        id: id.unwrap_or_else(|| {
                            "019a0000-0000-7000-8000-000000000613".parse().unwrap()
                        }),
                    },
                    KeepWarmScopeInput::Session { id } => KeepWarmScopeWire::Session { id },
                };
                Ok(KeepWarmAnswer::Set {
                    override_row: KeepWarmOverrideView {
                        override_id: OVERRIDE_ID.to_owned(),
                        scope: wire_scope,
                        harness,
                        policy,
                        created_at: now,
                        updated_at: now,
                    },
                })
            }
            KeepWarmRequest::Clear { .. } => Ok(KeepWarmAnswer::Cleared { cleared: true }),
            KeepWarmRequest::List { .. } => Ok(KeepWarmAnswer::Listed {
                overrides: vec![KeepWarmOverrideView {
                    override_id: OVERRIDE_ID.to_owned(),
                    scope: KeepWarmScopeWire::Org { id: org },
                    harness: HarnessKind::Claude,
                    policy: KeepWarmPolicyWire::Enabled {
                        every_minutes: 25,
                        for_hours: 4,
                    },
                    created_at: now,
                    updated_at: now,
                }],
                next: None,
            }),
            KeepWarmRequest::ResolveEffective { session_id } => Ok(KeepWarmAnswer::Effective {
                effective: EffectiveKeepWarmView {
                    subject: collaboration_client::switchboard_coordination_ports::keep_warm_tools::KeepWarmSubjectView {
                        organization_id: org.clone(),
                        workspace_id: "019a0000-0000-7000-8000-000000000605".parse().unwrap(),
                        machine_id: MACHINE.parse().unwrap(),
                        session_id,
                        harness: HarnessKind::Claude,
                    },
                    policy: KeepWarmPolicyWire::Enabled {
                        every_minutes: 25,
                        for_hours: 4,
                    },
                    source: KeepWarmSourceWire::Override {
                        scope: KeepWarmScopeWire::Org { id: org },
                        override_id: OVERRIDE_ID.to_owned(),
                    },
                },
            }),
        };
        Box::pin(ready(answer))
    }
}

#[tokio::test]
async fn keep_warm_cli_subcommands_require_caller_and_round_trip_through_coordination() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let application = ApplicationFixture::new(
        "019a0000-0000-7000-8000-000000000601",
        "019a0000-0000-7000-8000-000000000602",
    )
    .unwrap()
    .build()
    .with_keep_warm(KeepWarmOperations::new(
        Arc::new(V0MessageAdmission::new(
            MACHINE.parse().unwrap(),
            Arc::new(OneKnownSession),
        )),
        Arc::new(KeepWarmFixture),
    ));
    let api = ServedCollaborationApi::start(directory.path(), application).unwrap();

    // 1. set
    let (exit, output) = run_cli(
        directory.path(),
        READER,
        &[
            "keep-warm",
            "set",
            "--scope",
            "org",
            "--harness",
            "claude",
            "--every-minutes",
            "25",
            "--for-hours",
            "4",
            "--json",
        ],
    )
    .await;
    assert_eq!(
        exit,
        Some(0),
        "set output: {}",
        String::from_utf8_lossy(&output)
    );
    let set_result: KeepWarmToolResult<KeepWarmSetOutput> =
        serde_json::from_slice(&output).unwrap();
    assert!(matches!(
        set_result,
        KeepWarmToolResult::Returned(KeepWarmSetOutput {
            override_row: KeepWarmOverrideView {
                harness: HarnessKind::Claude,
                policy: KeepWarmPolicyWire::Enabled {
                    every_minutes: 25,
                    for_hours: 4,
                },
                ..
            }
        })
    ));

    // 2. list
    let (exit, output) = run_cli(
        directory.path(),
        READER,
        &["keep-warm", "list", "--limit", "10", "--json"],
    )
    .await;
    assert_eq!(
        exit,
        Some(0),
        "list output: {}",
        String::from_utf8_lossy(&output)
    );
    let list_result: KeepWarmToolResult<KeepWarmListOutput> =
        serde_json::from_slice(&output).unwrap();
    assert!(matches!(
        list_result,
        KeepWarmToolResult::Returned(KeepWarmListOutput { ref overrides, next: None })
            if overrides.len() == 1
    ));

    // 3. effective
    let _session_valid: CentralSessionId = SESSION_ID.parse().unwrap();
    let (exit, output) = run_cli(
        directory.path(),
        READER,
        &[
            "keep-warm",
            "effective",
            "--session-id",
            SESSION_ID,
            "--json",
        ],
    )
    .await;
    assert_eq!(
        exit,
        Some(0),
        "effective output: {}",
        String::from_utf8_lossy(&output)
    );
    let eff_result: KeepWarmToolResult<KeepWarmEffectiveOutput> =
        serde_json::from_slice(&output).unwrap();
    assert!(matches!(
        eff_result,
        KeepWarmToolResult::Returned(KeepWarmEffectiveOutput {
            effective: EffectiveKeepWarmView {
                policy: KeepWarmPolicyWire::Enabled {
                    every_minutes: 25,
                    for_hours: 4,
                },
                ..
            }
        })
    ));

    // 4. clear
    let (exit, output) = run_cli(
        directory.path(),
        READER,
        &[
            "keep-warm",
            "clear",
            "--scope",
            "org",
            "--harness",
            "claude",
            "--json",
        ],
    )
    .await;
    assert_eq!(
        exit,
        Some(0),
        "clear output: {}",
        String::from_utf8_lossy(&output)
    );
    let clear_result: KeepWarmToolResult<KeepWarmClearOutput> =
        serde_json::from_slice(&output).unwrap();
    assert!(matches!(
        clear_result,
        KeepWarmToolResult::Returned(KeepWarmClearOutput { cleared: true })
    ));

    // 5. Unknown caller is refused at caller admission (exit code 3).
    let (exit, output) = run_cli(
        directory.path(),
        "unknown-caller",
        &["keep-warm", "list", "--json"],
    )
    .await;
    assert_eq!(
        exit,
        Some(3),
        "unknown caller output: {}",
        String::from_utf8_lossy(&output)
    );
    let value: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"kind":"refused","value":{"kind":"caller","reason":"unknownSession"}})
    );

    api.stop().await.unwrap();
}

#[test]
fn malformed_keep_warm_arguments_exit_with_code_two() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args([
            "keep-warm",
            "set",
            "--scope",
            "org",
            "--harness",
            "claude",
            "--disabled",
            "--every-minutes",
            "30",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["kind"], "refused");
    assert_eq!(value["value"]["kind"], "invalidArguments");
}
