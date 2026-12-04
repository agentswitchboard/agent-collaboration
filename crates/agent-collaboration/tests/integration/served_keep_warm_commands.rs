#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The real `agent-collaboration keep-warm` CLI reaches `/mcp/coordination` without needing a session caller.

use std::{future::ready, os::unix::fs::PermissionsExt, sync::Arc};

use collaboration_client::switchboard_coordination_ports::keep_warm_tools::{
    CentralSessionId, EffectiveKeepWarmView, HarnessKind, KeepWarmAnswer, KeepWarmCoordinationPort,
    KeepWarmOperationFuture, KeepWarmOverrideView, KeepWarmPolicyWire, KeepWarmRequest,
    KeepWarmScopeTarget, KeepWarmScopeWire, KeepWarmSourceWire, KeepWarmToolResult, OrganizationId,
    Timestamp, WorkspaceId,
};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture, collaboration_application::keep_warm_operations::KeepWarmOperations,
};

const ORG_ID: &str = "019a0000-0000-7000-8000-00000000060f";
const WORKSPACE_ID: &str = "019a0000-0000-7000-8000-000000000610";
const SESSION_ID: &str = "019a0000-0000-7000-8000-000000000611";
const OVERRIDE_ID: &str = "019a0000-0000-7000-8000-000000000612";

struct KeepWarmFixture;

impl KeepWarmCoordinationPort for KeepWarmFixture {
    fn run<'call>(
        &'call self,
        request: KeepWarmRequest,
    ) -> KeepWarmOperationFuture<'call, KeepWarmAnswer> {
        let now: Timestamp = "2026-12-03T12:00:00Z".parse().unwrap();
        let org = OrganizationId::try_from(ORG_ID.to_owned()).unwrap();
        let answer = match request {
            KeepWarmRequest::Set {
                scope,
                harness,
                policy,
            } => {
                let wire_scope = match scope {
                    KeepWarmScopeTarget::Org(id) => KeepWarmScopeWire::Org {
                        id: id.unwrap_or(org),
                    },
                    KeepWarmScopeTarget::Workspace(id) => KeepWarmScopeWire::Workspace { id },
                    KeepWarmScopeTarget::Machine(id) => KeepWarmScopeWire::Machine {
                        id: id.unwrap_or_else(|| {
                            "019a0000-0000-7000-8000-000000000613".parse().unwrap()
                        }),
                    },
                    KeepWarmScopeTarget::Session(id) => KeepWarmScopeWire::Session { id },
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
            KeepWarmRequest::ResolveEffective { harness, .. } => Ok(KeepWarmAnswer::Effective {
                effective: EffectiveKeepWarmView {
                    policy: match harness {
                        HarnessKind::Claude => KeepWarmPolicyWire::Enabled {
                            every_minutes: 25,
                            for_hours: 4,
                        },
                        HarnessKind::Codex | HarnessKind::Cursor => KeepWarmPolicyWire::Disabled {},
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

async fn run_keep_warm_cli(
    directory: &std::path::Path,
    arguments: &[&str],
) -> (Option<i32>, Vec<u8>) {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(arguments)
        .arg("--service-directory")
        .arg(directory)
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .output()
        .await
        .unwrap();
    (output.status.code(), output.stdout)
}

#[tokio::test]
async fn keep_warm_cli_subcommands_round_trip_through_coordination_endpoint() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let application = ApplicationFixture::new(
        "019a0000-0000-7000-8000-000000000601",
        "019a0000-0000-7000-8000-000000000602",
    )
    .unwrap()
    .build()
    .with_keep_warm(KeepWarmOperations::new(Arc::new(KeepWarmFixture)));
    let api = ServedCollaborationApi::start(directory.path(), application).unwrap();

    // 1. set
    let (exit, output) = run_keep_warm_cli(
        directory.path(),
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
    let set_result: KeepWarmToolResult<KeepWarmAnswer> = serde_json::from_slice(&output).unwrap();
    assert!(matches!(
        set_result,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Set {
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
    let (exit, output) = run_keep_warm_cli(
        directory.path(),
        &["keep-warm", "list", "--limit", "10", "--json"],
    )
    .await;
    assert_eq!(
        exit,
        Some(0),
        "list output: {}",
        String::from_utf8_lossy(&output)
    );
    let list_result: KeepWarmToolResult<KeepWarmAnswer> = serde_json::from_slice(&output).unwrap();
    assert!(matches!(
        list_result,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Listed { ref overrides, next: None })
            if overrides.len() == 1
    ));

    // 3. effective
    let _workspace_valid: WorkspaceId = WORKSPACE_ID.parse().unwrap();
    let _session_valid: CentralSessionId = SESSION_ID.parse().unwrap();
    let (exit, output) = run_keep_warm_cli(
        directory.path(),
        &[
            "keep-warm",
            "effective",
            "--workspace-id",
            WORKSPACE_ID,
            "--session-id",
            SESSION_ID,
            "--harness",
            "claude",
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
    let eff_result: KeepWarmToolResult<KeepWarmAnswer> = serde_json::from_slice(&output).unwrap();
    assert!(matches!(
        eff_result,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Effective {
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
    let (exit, output) = run_keep_warm_cli(
        directory.path(),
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
    let clear_result: KeepWarmToolResult<KeepWarmAnswer> = serde_json::from_slice(&output).unwrap();
    assert!(matches!(
        clear_result,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Cleared { cleared: true })
    ));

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
