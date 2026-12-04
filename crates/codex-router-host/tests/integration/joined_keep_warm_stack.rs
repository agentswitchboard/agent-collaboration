#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Fail immediately at the unexpected joined keep-warm boundary."
)]
//! Signed native journey through real CollaborationClient, served /mcp/coordination,
//! KeepWarmCoordinator, machine WebSocket link, and real Tokio Central SQLite store.

use std::{
    os::unix::fs::PermissionsExt as _,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_client::CollaborationClient;
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture, collaboration_application::keep_warm_operations::KeepWarmOperations,
};
use router_clock::ManualClock;
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::keep_warm_tools::{
    EffectiveKeepWarmView, HarnessKind, KeepWarmAnswer, KeepWarmClearArguments,
    KeepWarmEffectiveArguments, KeepWarmListArguments, KeepWarmPolicyWire, KeepWarmRefusalCode,
    KeepWarmScopeKindArg, KeepWarmScopeWire, KeepWarmSetArguments, KeepWarmSourceWire,
    KeepWarmToolRefusal, KeepWarmToolResult, OrganizationId, WorkspaceId,
};
use switchboard_message_system::{
    CloseReport,
    keep_warm_tool_port::KeepWarmCoordinator,
    test_support::{EnrolledFixtureMac, KnownRecipient},
};

use crate::joined_automation_sessions::CallerSession;

const INITIAL: &str = "2030-03-17T18:00:00Z";
const SESSION_NAME: &str = "keep-warm-joined-session";
const FOREIGN_ORG: &str = "019f0000-0000-7000-8000-00000000d99e";

#[tokio::test]
async fn keep_warm_client_mcp_link_and_central_store_end_to_end() {
    let clock = Arc::new(ManualClock::new(INITIAL.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        SESSION_NAME,
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| {
            let central = &central;
            async move {
                let (enrollment, bearer) = central
                    .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-000000005991")
                    .await
                    .unwrap();
                central
                    .allow_session_workspace(machine.as_str())
                    .await
                    .unwrap();
                (
                    enrollment.parse().unwrap(),
                    switchboard_machine_enrollment::SecretValue::new(bearer).unwrap(),
                )
            }
        },
    )
    .await;
    let link_url = central
        .url(central.organization_id.as_str())
        .replacen("http://", "ws://", 1);
    let mac = enrolled
        .start(
            DialAddress::test_loopback(&link_url).unwrap(),
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let registered = CallerSession::register(&central, &mac, &enrolled.address, SESSION_NAME)
        .await
        .target();
    let workspace_id: WorkspaceId = SESSION_WORKSPACE.parse().unwrap();

    let hook_hits = Arc::new(AtomicUsize::new(0));
    let hook_counter = Arc::clone(&hook_hits);
    let coordinator = KeepWarmCoordinator::new(mac.system.central_calls(), clock.clone())
        .with_change_hook(Arc::new(move || {
            hook_counter.fetch_add(1, Ordering::SeqCst);
        }));
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let app = ApplicationFixture::new(
        "019f0000-0000-7000-8000-000000005992",
        "019f0000-0000-7000-8000-000000005993",
    )
    .unwrap()
    .build()
    .with_keep_warm(KeepWarmOperations::new(Arc::new(coordinator)));
    let api = ServedCollaborationApi::start(directory.path(), app).unwrap();
    let client =
        CollaborationClient::connect_fixture(api.directory(), "joined-keep-warm", clock.clone())
            .await
            .unwrap();

    // 1. Compiled defaults resolved with omitted organization_id / machine_id auto-filled.
    let claude_default = client
        .keep_warm_effective(KeepWarmEffectiveArguments {
            organization_id: None,
            workspace_id: workspace_id.clone(),
            machine_id: None,
            session_id: registered.central_id.clone(),
            harness: HarnessKind::Claude,
        })
        .await
        .unwrap();
    assert_eq!(
        claude_default,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Effective {
            effective: EffectiveKeepWarmView {
                policy: KeepWarmPolicyWire::Enabled {
                    every_minutes: 55,
                    for_hours: 8,
                },
                source: KeepWarmSourceWire::CompiledDefault {},
            },
        })
    );
    let cursor_default = client
        .keep_warm_effective(KeepWarmEffectiveArguments {
            organization_id: None,
            workspace_id: workspace_id.clone(),
            machine_id: None,
            session_id: registered.central_id.clone(),
            harness: HarnessKind::Cursor,
        })
        .await
        .unwrap();
    assert_eq!(
        cursor_default,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Effective {
            effective: EffectiveKeepWarmView {
                policy: KeepWarmPolicyWire::Disabled {},
                source: KeepWarmSourceWire::CompiledDefault {},
            },
        })
    );
    assert_eq!(hook_hits.load(Ordering::SeqCst), 0);

    // 2. Stack overrides: org (auto-filled) -> workspace -> machine (auto-filled) -> session + cursor.
    let org_set = client
        .keep_warm_set(KeepWarmSetArguments {
            scope: KeepWarmScopeKindArg::Org,
            scope_id: None,
            harness: HarnessKind::Claude,
            enabled: true,
            every_minutes: Some(40),
            for_hours: Some(6),
        })
        .await
        .unwrap();
    assert!(matches!(
        org_set,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Set { .. })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 1);

    let ws_set = client
        .keep_warm_set(KeepWarmSetArguments {
            scope: KeepWarmScopeKindArg::Workspace,
            scope_id: Some(workspace_id.to_string()),
            harness: HarnessKind::Claude,
            enabled: true,
            every_minutes: Some(30),
            for_hours: Some(4),
        })
        .await
        .unwrap();
    assert!(matches!(
        ws_set,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Set { .. })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 2);

    let machine_set = client
        .keep_warm_set(KeepWarmSetArguments {
            scope: KeepWarmScopeKindArg::Machine,
            scope_id: None,
            harness: HarnessKind::Claude,
            enabled: true,
            every_minutes: Some(20),
            for_hours: Some(3),
        })
        .await
        .unwrap();
    assert!(matches!(
        machine_set,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Set { .. })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 3);

    let session_disable = client
        .keep_warm_set(KeepWarmSetArguments {
            scope: KeepWarmScopeKindArg::Session,
            scope_id: Some(registered.central_id.to_string()),
            harness: HarnessKind::Claude,
            enabled: false,
            every_minutes: None,
            for_hours: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        session_disable,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Set { .. })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 4);

    let cursor_enable = client
        .keep_warm_set(KeepWarmSetArguments {
            scope: KeepWarmScopeKindArg::Session,
            scope_id: Some(registered.central_id.to_string()),
            harness: HarnessKind::Cursor,
            enabled: true,
            every_minutes: Some(15),
            for_hours: Some(2),
        })
        .await
        .unwrap();
    assert!(matches!(
        cursor_enable,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Set { .. })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 5);

    // Effective resolution honors session disable for Claude and session enable for Cursor.
    let claude_disabled = client
        .keep_warm_effective(KeepWarmEffectiveArguments {
            organization_id: None,
            workspace_id: workspace_id.clone(),
            machine_id: None,
            session_id: registered.central_id.clone(),
            harness: HarnessKind::Claude,
        })
        .await
        .unwrap();
    assert!(matches!(
        claude_disabled,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Effective {
            effective: EffectiveKeepWarmView {
                policy: KeepWarmPolicyWire::Disabled {},
                source: KeepWarmSourceWire::Override {
                    scope: KeepWarmScopeWire::Session { .. },
                    ..
                },
            },
        })
    ));
    let cursor_enabled = client
        .keep_warm_effective(KeepWarmEffectiveArguments {
            organization_id: None,
            workspace_id: workspace_id.clone(),
            machine_id: None,
            session_id: registered.central_id.clone(),
            harness: HarnessKind::Cursor,
        })
        .await
        .unwrap();
    assert!(matches!(
        cursor_enabled,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Effective {
            effective: EffectiveKeepWarmView {
                policy: KeepWarmPolicyWire::Enabled {
                    every_minutes: 15,
                    for_hours: 2,
                },
                source: KeepWarmSourceWire::Override {
                    scope: KeepWarmScopeWire::Session { .. },
                    ..
                },
            },
        })
    ));

    // 3. Keyset pagination over all 5 stored overrides (2 + 2 + 1).
    let mut collected = 0usize;
    let mut after_scope = None;
    let mut after_scope_id = None;
    let mut after_harness = None;
    loop {
        let page = client
            .keep_warm_list(KeepWarmListArguments {
                after_scope,
                after_scope_id,
                after_harness,
                limit: Some(2),
            })
            .await
            .unwrap();
        let KeepWarmToolResult::Returned(KeepWarmAnswer::Listed { overrides, next }) = page else {
            panic!("expected Listed page, got {page:?}");
        };
        collected += overrides.len();
        let Some(cursor) = next else {
            break;
        };
        let (kind, id) = match cursor.scope {
            KeepWarmScopeWire::Org { id } => (KeepWarmScopeKindArg::Org, id.as_str().to_owned()),
            KeepWarmScopeWire::Workspace { id } => {
                (KeepWarmScopeKindArg::Workspace, id.to_string())
            }
            KeepWarmScopeWire::Machine { id } => (KeepWarmScopeKindArg::Machine, id.to_string()),
            KeepWarmScopeWire::Session { id } => (KeepWarmScopeKindArg::Session, id.to_string()),
        };
        after_scope = Some(kind);
        after_scope_id = Some(id);
        after_harness = Some(cursor.harness);
    }
    assert_eq!(collected, 5);
    assert_eq!(hook_hits.load(Ordering::SeqCst), 5, "reads never fire hook");

    // 4. Clear session override -> reverts to machine (20m/3h), hook fires once; repeat clear -> no hook.
    let cleared = client
        .keep_warm_clear(KeepWarmClearArguments {
            scope: KeepWarmScopeKindArg::Session,
            scope_id: Some(registered.central_id.to_string()),
            harness: HarnessKind::Claude,
        })
        .await
        .unwrap();
    assert_eq!(
        cleared,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Cleared { cleared: true })
    );
    assert_eq!(hook_hits.load(Ordering::SeqCst), 6);

    let repeat_clear = client
        .keep_warm_clear(KeepWarmClearArguments {
            scope: KeepWarmScopeKindArg::Session,
            scope_id: Some(registered.central_id.to_string()),
            harness: HarnessKind::Claude,
        })
        .await
        .unwrap();
    assert_eq!(
        repeat_clear,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Cleared { cleared: false })
    );
    assert_eq!(
        hook_hits.load(Ordering::SeqCst),
        6,
        "idempotent false clear must not fire change hook"
    );

    let after_clear = client
        .keep_warm_effective(KeepWarmEffectiveArguments {
            organization_id: None,
            workspace_id: workspace_id.clone(),
            machine_id: None,
            session_id: registered.central_id.clone(),
            harness: HarnessKind::Claude,
        })
        .await
        .unwrap();
    assert!(matches!(
        after_clear,
        KeepWarmToolResult::Returned(KeepWarmAnswer::Effective {
            effective: EffectiveKeepWarmView {
                policy: KeepWarmPolicyWire::Enabled {
                    every_minutes: 20,
                    for_hours: 3,
                },
                source: KeepWarmSourceWire::Override {
                    scope: KeepWarmScopeWire::Machine { .. },
                    ..
                },
            },
        })
    ));

    // 5. Explicit foreign org scope is preserved and refused by Central with WrongOrganization.
    let _foreign_org: OrganizationId = FOREIGN_ORG.to_owned().try_into().unwrap();
    let refused = client
        .keep_warm_set(KeepWarmSetArguments {
            scope: KeepWarmScopeKindArg::Org,
            scope_id: Some(FOREIGN_ORG.to_owned()),
            harness: HarnessKind::Claude,
            enabled: false,
            every_minutes: None,
            for_hours: None,
        })
        .await
        .unwrap();
    assert!(
        matches!(
            refused,
            KeepWarmToolResult::Refused(KeepWarmToolRefusal::CentralRefused {
                code: KeepWarmRefusalCode::WrongOrganization,
                ..
            })
        ),
        "foreign org must be refused by Central, got {refused:?}"
    );
    assert_eq!(hook_hits.load(Ordering::SeqCst), 6);

    api.stop().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
