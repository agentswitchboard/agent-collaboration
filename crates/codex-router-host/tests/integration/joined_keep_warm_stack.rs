#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Signed native journeys through real CollaborationClient, served /mcp/coordination,
//! caller admission, KeepWarmCoordinator, machine WebSocket link, and real Tokio Central SQLite.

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
    ApplicationFixture,
    collaboration_application::{
        keep_warm_operations::KeepWarmOperations, message_operations::V0MessageAdmission,
    },
};
use router_clock::ManualClock;
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::keep_warm_tools::{
    EffectiveKeepWarmView, HarnessKind, KeepWarmClearArguments, KeepWarmClearOutput,
    KeepWarmEffectiveArguments, KeepWarmEffectiveOutput, KeepWarmListArguments, KeepWarmListOutput,
    KeepWarmPolicyInput, KeepWarmPolicyWire, KeepWarmRefusalCode, KeepWarmScopeInput,
    KeepWarmScopeWire, KeepWarmSetArguments, KeepWarmSetOutput, KeepWarmSourceWire,
    KeepWarmToolRefusal, KeepWarmToolResult, MessageCallerRefusal, OrganizationId, WorkspaceId,
};
use switchboard_message_system::{
    CloseReport,
    keep_warm_tool_port::KeepWarmCoordinator,
    test_support::{EnrolledFixtureMac, KnownRecipient},
};

use crate::joined_automation_sessions::{CallerSession, FixtureSessions, IssuedProof};

const INITIAL: &str = "2030-03-17T18:00:00Z";
const SESSION_NAME: &str = "keep-warm-joined-session";
const FOREIGN_ORG: &str = "019f0000-0000-7000-8000-00000000d99e";
const UNKNOWN_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000d99d";
const SESSIONS: FixtureSessions = FixtureSessions {
    callers: &[SESSION_NAME],
    recipients: &[SESSION_NAME],
};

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
    let caller_session =
        CallerSession::register(&central, &mac, &enrolled.address, SESSION_NAME).await;
    let central_id = caller_session.proof.central_session_id.clone();
    let caller_id = caller_session.address.session_id.clone();
    let workspace_id: WorkspaceId = SESSION_WORKSPACE.parse().unwrap();

    let hook_hits = Arc::new(AtomicUsize::new(0));
    let hook_counter = Arc::clone(&hook_hits);
    let proof_provider = Arc::new(IssuedProof {
        caller: caller_session.address,
        proof: caller_session.proof,
    });
    let coordinator =
        KeepWarmCoordinator::new(mac.system.central_calls(), proof_provider, clock.clone())
            .with_change_hook(Arc::new(move |_notice| {
                hook_counter.fetch_add(1, Ordering::SeqCst);
            }));
    let admission = Arc::new(V0MessageAdmission::new(
        enrolled.address.machine_id.clone(),
        Arc::new(SESSIONS),
    ));
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let app = ApplicationFixture::new(
        "019f0000-0000-7000-8000-000000005992",
        "019f0000-0000-7000-8000-000000005993",
    )
    .unwrap()
    .build()
    .with_keep_warm(KeepWarmOperations::new(admission, Arc::new(coordinator)));
    let api = ServedCollaborationApi::start(directory.path(), app).unwrap();
    let client =
        CollaborationClient::connect_fixture(api.directory(), "joined-keep-warm", clock.clone())
            .await
            .unwrap();

    // 0. Unknown caller session is refused before reaching Central!
    let unknown_caller = client
        .keep_warm_set(KeepWarmSetArguments {
            caller_session_id: "unknown-caller".parse().unwrap(),
            scope: KeepWarmScopeInput::Org { id: None },
            harness: HarnessKind::Claude,
            policy: KeepWarmPolicyInput::Disabled {},
        })
        .await
        .unwrap();
    assert_eq!(
        unknown_caller,
        KeepWarmToolResult::Refused(KeepWarmToolRefusal::Caller {
            reason: MessageCallerRefusal::UnknownSession,
        })
    );
    assert_eq!(hook_hits.load(Ordering::SeqCst), 0);

    // 1. Compiled default resolved authoritatively from Central actor_machine_sessions.
    let initial_effective = client
        .keep_warm_effective(KeepWarmEffectiveArguments {
            caller_session_id: caller_id.clone(),
            session_id: central_id.clone(),
        })
        .await
        .unwrap();
    let KeepWarmToolResult::Returned(KeepWarmEffectiveOutput {
        effective:
            EffectiveKeepWarmView {
                subject: _,
                policy: default_policy,
                source: KeepWarmSourceWire::CompiledDefault {},
            },
    }) = initial_effective
    else {
        panic!("expected CompiledDefault effective policy, got {initial_effective:?}");
    };
    let registered_harness = match default_policy {
        KeepWarmPolicyWire::Enabled { .. } => HarnessKind::Claude,
        KeepWarmPolicyWire::Disabled {} => HarnessKind::Codex,
    };
    assert_eq!(hook_hits.load(Ordering::SeqCst), 0);

    // 2. Stack overrides: org (auto-filled) -> workspace -> machine (auto-filled) -> session + cursor.
    let org_set = client
        .keep_warm_set(KeepWarmSetArguments {
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Org { id: None },
            harness: registered_harness.clone(),
            policy: KeepWarmPolicyInput::Enabled {
                every_minutes: 40,
                for_hours: 6,
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        org_set,
        KeepWarmToolResult::Returned(KeepWarmSetOutput { .. })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 1);

    let ws_set = client
        .keep_warm_set(KeepWarmSetArguments {
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Workspace {
                id: workspace_id.clone(),
            },
            harness: registered_harness.clone(),
            policy: KeepWarmPolicyInput::Enabled {
                every_minutes: 30,
                for_hours: 4,
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        ws_set,
        KeepWarmToolResult::Returned(KeepWarmSetOutput { .. })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 2);

    let machine_set = client
        .keep_warm_set(KeepWarmSetArguments {
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Machine { id: None },
            harness: registered_harness.clone(),
            policy: KeepWarmPolicyInput::Enabled {
                every_minutes: 20,
                for_hours: 3,
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        machine_set,
        KeepWarmToolResult::Returned(KeepWarmSetOutput { .. })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 3);

    let session_disable = client
        .keep_warm_set(KeepWarmSetArguments {
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Session {
                id: central_id.clone(),
            },
            harness: registered_harness.clone(),
            policy: KeepWarmPolicyInput::Disabled {},
        })
        .await
        .unwrap();
    assert!(matches!(
        session_disable,
        KeepWarmToolResult::Returned(KeepWarmSetOutput { .. })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 4);

    let cursor_enable = client
        .keep_warm_set(KeepWarmSetArguments {
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Session {
                id: central_id.clone(),
            },
            harness: HarnessKind::Cursor,
            policy: KeepWarmPolicyInput::Enabled {
                every_minutes: 15,
                for_hours: 2,
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        cursor_enable,
        KeepWarmToolResult::Returned(KeepWarmSetOutput { .. })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 5);

    // Effective resolution honors session disable.
    let effective_disabled = client
        .keep_warm_effective(KeepWarmEffectiveArguments {
            caller_session_id: caller_id.clone(),
            session_id: central_id.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        effective_disabled,
        KeepWarmToolResult::Returned(KeepWarmEffectiveOutput {
            effective: EffectiveKeepWarmView {
                subject: _,
                policy: KeepWarmPolicyWire::Disabled {},
                source: KeepWarmSourceWire::Override {
                    scope: KeepWarmScopeWire::Session { .. },
                    ..
                },
            },
        })
    ));

    // 3. Keyset pagination over all 5 stored overrides (2 + 2 + 1).
    let mut collected = 0usize;
    let mut after = None;
    loop {
        let page = client
            .keep_warm_list(KeepWarmListArguments {
                caller_session_id: caller_id.clone(),
                after,
                limit: Some(2),
            })
            .await
            .unwrap();
        let KeepWarmToolResult::Returned(KeepWarmListOutput { overrides, next }) = page else {
            panic!("expected Listed page, got {page:?}");
        };
        collected += overrides.len();
        let Some(cursor) = next else {
            break;
        };
        after = Some(cursor);
    }
    assert_eq!(collected, 5);
    assert_eq!(hook_hits.load(Ordering::SeqCst), 5, "reads never fire hook");

    // 4. Clear session override -> reverts to machine (20m/3h); repeat clear does not fire hook.
    let cleared = client
        .keep_warm_clear(KeepWarmClearArguments {
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Session {
                id: central_id.clone(),
            },
            harness: registered_harness.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        cleared,
        KeepWarmToolResult::Returned(KeepWarmClearOutput { cleared: true })
    );
    assert_eq!(hook_hits.load(Ordering::SeqCst), 6);

    let repeat_clear = client
        .keep_warm_clear(KeepWarmClearArguments {
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Session {
                id: central_id.clone(),
            },
            harness: registered_harness,
        })
        .await
        .unwrap();
    assert_eq!(
        repeat_clear,
        KeepWarmToolResult::Returned(KeepWarmClearOutput { cleared: false })
    );
    assert_eq!(hook_hits.load(Ordering::SeqCst), 6);

    let after_clear = client
        .keep_warm_effective(KeepWarmEffectiveArguments {
            caller_session_id: caller_id.clone(),
            session_id: central_id.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        after_clear,
        KeepWarmToolResult::Returned(KeepWarmEffectiveOutput {
            effective: EffectiveKeepWarmView {
                subject: _,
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

    // 5. Foreign org scope refused with WrongOrganization; unknown workspace refused with ScopeNotFound.
    let foreign_org: OrganizationId = FOREIGN_ORG.to_owned().try_into().unwrap();
    let refused_org = client
        .keep_warm_set(KeepWarmSetArguments {
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Org {
                id: Some(foreign_org),
            },
            harness: HarnessKind::Claude,
            policy: KeepWarmPolicyInput::Disabled {},
        })
        .await
        .unwrap();
    assert!(matches!(
        refused_org,
        KeepWarmToolResult::Refused(KeepWarmToolRefusal::CentralRefused {
            code: KeepWarmRefusalCode::WrongOrganization,
            ..
        })
    ));

    let refused_ws = client
        .keep_warm_set(KeepWarmSetArguments {
            caller_session_id: caller_id,
            scope: KeepWarmScopeInput::Workspace {
                id: UNKNOWN_WORKSPACE.parse().unwrap(),
            },
            harness: HarnessKind::Claude,
            policy: KeepWarmPolicyInput::Disabled {},
        })
        .await
        .unwrap();
    assert!(matches!(
        refused_ws,
        KeepWarmToolResult::Refused(KeepWarmToolRefusal::CentralRefused {
            code: KeepWarmRefusalCode::ScopeNotFound,
            ..
        })
    ));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 6);

    api.stop().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
