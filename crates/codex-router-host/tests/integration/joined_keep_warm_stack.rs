#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Signed native journeys through real CollaborationClient, served /mcp/coordination,
//! caller admission, KeepWarmCoordinator, machine WebSocket link, and real Tokio Central SQLite.

#[path = "joined_keep_warm_stack/armed_session_timer.rs"]
mod armed_session_timer;

use std::{
    os::unix::fs::PermissionsExt as _,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use armed_session_timer::{
    ArmedSessionTimer, WarmRuntimeSlot, armed_timer_at, deadline_after, forward_change, next_poll,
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
use router_clock::{ManualClock, RuntimeClock as _};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::keep_warm_tools::{
    EffectiveKeepWarmView, HarnessKind, KeepWarmClearArguments, KeepWarmClearOutput,
    KeepWarmEffectiveArguments, KeepWarmEffectiveOutput, KeepWarmListArguments, KeepWarmListOutput,
    KeepWarmPolicyInput, KeepWarmPolicyWire, KeepWarmRefusalCode, KeepWarmScopeInput,
    KeepWarmScopeWire, KeepWarmSetArguments, KeepWarmSetOutput, KeepWarmSourceWire,
    KeepWarmToggleArguments, KeepWarmToggleOutput, KeepWarmToolRefusal, KeepWarmToolResult,
    MessageCallerRefusal, OrganizationId, WorkspaceId,
};
use switchboard_message_system::{
    CloseReport,
    keep_warm_tool_port::{KeepWarmChangeNotice, KeepWarmCoordinator, KeepWarmRuntimePolicyClient},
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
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
    let notices: Arc<Mutex<Vec<KeepWarmChangeNotice>>> = Arc::default();
    let hook_notices = Arc::clone(&notices);
    let warm_slot: WarmRuntimeSlot = Arc::default();
    let hook_warm = Arc::clone(&warm_slot);
    let proof_provider = Arc::new(IssuedProof {
        caller: caller_session.address,
        proof: caller_session.proof,
    });
    let coordinator =
        KeepWarmCoordinator::new(mac.system.central_calls(), proof_provider, clock.clone())
            .with_change_hook(Arc::new(move |notice| {
                hook_counter.fetch_add(1, Ordering::SeqCst);
                hook_notices.lock().unwrap().push(notice.clone());
                forward_change(&hook_warm, notice);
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
            model: None,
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
            model: None,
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
                session_toggle_enabled: true,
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
            model: None,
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
            model: None,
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
            model: None,
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Machine { id: None },
            harness: registered_harness.clone(),
            policy: KeepWarmPolicyInput::Enabled {
                every_minutes: 4,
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
            model: None,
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
            model: None,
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
            model: None,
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
                session_toggle_enabled: true,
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

    // 4. Clear session override -> reverts to machine (4m/3h); repeat clear does not fire hook.
    let cleared = client
        .keep_warm_clear(KeepWarmClearArguments {
            model: None,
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
            model: None,
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Session {
                id: central_id.clone(),
            },
            harness: registered_harness.clone(),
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
            model: None,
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
                    every_minutes: 4,
                    for_hours: 3,
                },
                source: KeepWarmSourceWire::Override {
                    scope: KeepWarmScopeWire::Machine { .. },
                    ..
                },
                session_toggle_enabled: true,
            },
        })
    ));

    // 4b. A real warm timer is armed for the caller's session on the machine's 4m/3h
    //     cadence, fed the coordinator's change notices as the Host's adapter is. It
    //     runs on the journey's one clock; the 4 minute warm deadline sits inside the
    //     5 minute poll window, so one 4 minute step crosses it.
    let mut armed = ArmedSessionTimer::start(
        KeepWarmRuntimePolicyClient::new(mac.system.central_calls(), clock.clone()),
        Arc::clone(&clock),
        central_id.clone(),
        &registered_harness,
        caller_id.as_str(),
    )
    .unwrap();
    assert!(warm_slot.set(Arc::clone(&armed.runtime)).is_ok());
    let checkpoint = clock.wait_checkpoint();
    armed.end_real_turn().unwrap();
    let machine_cadence = KeepWarmPolicyWire::Enabled {
        every_minutes: 4,
        for_hours: 3,
    };
    assert_eq!(armed.next_answer().await, Ok(machine_cadence));
    // Settled: the session's Central scope is known and its warm prompt is armed.
    let warm_every = Duration::from_secs(4 * 60);
    let warm_deadline = deadline_after(&clock, warm_every);
    let armed_on = armed_timer_at(&clock, checkpoint, warm_deadline).await;
    let notices_before_toggle = notices.lock().unwrap().len();
    let checkpoint = clock.wait_checkpoint();

    //     The caller turns its own keep-warm off without the owner: Central pauses the
    //     inherited machine cadence and reports it; the hook invalidates its own cells.
    let toggled_off = client
        .keep_warm_toggle(KeepWarmToggleArguments {
            caller_session_id: caller_id.clone(),
            enabled: false,
            model: None,
        })
        .await
        .unwrap();
    let KeepWarmToolResult::Returned(KeepWarmToggleOutput {
        session_id,
        enabled: false,
        effective: paused,
    }) = toggled_off
    else {
        panic!("expected the caller's own toggle, got {toggled_off:?}");
    };
    assert_eq!(session_id, central_id);
    assert_eq!(paused.policy, KeepWarmPolicyWire::Disabled {});
    assert_eq!(
        paused.source,
        KeepWarmSourceWire::SessionToggleOff {
            inherited_every_minutes: 4,
            inherited_for_hours: 3,
        }
    );
    let hits_after_off = hook_hits.load(Ordering::SeqCst);
    assert!(
        hits_after_off > 6,
        "a toggle invalidates the caller's cells"
    );
    // The toggle does not name a harness, so it notifies the caller's own session
    // under each one; only the runtime for the session's harness acts on it.
    let caller_notices: Vec<KeepWarmChangeNotice> = [
        HarnessKind::Claude,
        HarnessKind::Codex,
        HarnessKind::Cursor,
        HarnessKind::Antigravity,
    ]
    .into_iter()
    .map(|harness| KeepWarmChangeNotice {
        scope: KeepWarmScopeWire::Session {
            id: central_id.clone(),
        },
        harness,
    })
    .collect();
    assert!(
        caller_notices
            .iter()
            .any(|notice| notice.harness == registered_harness)
    );
    assert_eq!(
        notices.lock().unwrap()[notices_before_toggle..],
        caller_notices[..],
        "the toggle notifies exactly the caller's own session"
    );
    // The notice drops the armed warm timer, and re-resolves at once: paused, with a
    // policy poll in its place.
    clock.wait_until_dropped(armed_on).await;
    assert_eq!(
        armed.next_answer().await,
        Ok(KeepWarmPolicyWire::Disabled {})
    );
    let poll_deadline = next_poll(&clock);
    armed_timer_at(&clock, checkpoint, poll_deadline).await;
    // 4 minutes pass, crossing the dropped warm deadline but not the poll: the
    // runtime sees the new time, asks Central nothing, and sends no warm prompt.
    clock.advance(warm_every).unwrap();
    clock.not_due_check_now(poll_deadline).await;
    assert!(clock.monotonic_now() >= warm_deadline);
    assert!(
        armed.asked_nothing_more(),
        "no warm timer fired to re-verify"
    );
    assert!(
        armed.prompts.try_recv().is_err(),
        "a session toggled off is never warmed"
    );

    let toggled_on = client
        .keep_warm_toggle(KeepWarmToggleArguments {
            caller_session_id: caller_id.clone(),
            enabled: true,
            model: None,
        })
        .await
        .unwrap();
    let KeepWarmToolResult::Returned(KeepWarmToggleOutput {
        effective: restored,
        ..
    }) = toggled_on
    else {
        panic!("expected the caller's own toggle, got {toggled_on:?}");
    };
    assert_eq!(restored.policy, machine_cadence);
    assert!(restored.session_toggle_enabled);
    assert_eq!(
        notices.lock().unwrap()[notices_before_toggle..],
        [caller_notices.clone(), caller_notices].concat()[..],
        "turning on notifies the caller's own session again"
    );
    // Turning back on re-resolves the restored 4m/3h cadence and re-arms the warm
    // prompt, already due: it re-verifies with Central and is sent once.
    assert_eq!(armed.next_answer().await, Ok(machine_cadence));
    assert_eq!(armed.next_answer().await, Ok(machine_cadence));
    let Some(warm_input) = armed.prompts.recv().await else {
        panic!("toggle-on sends the due warm prompt");
    };
    // The warm turn runs and ends; the runtime settles by re-resolving and arming the
    // next warm prompt a full cadence out. Only then is the send count final.
    let after_warm_turn = clock.wait_checkpoint();
    armed.end_warm_turn(warm_input);
    assert_eq!(armed.next_answer().await, Ok(machine_cadence));
    armed_timer_at(&clock, after_warm_turn, deadline_after(&clock, warm_every)).await;
    assert!(
        armed.prompts.try_recv().is_err(),
        "toggle-on sends exactly one warm prompt before re-arming"
    );
    armed.runtime.shutdown().await;

    // 4c. A machine model override applies to a lookup naming that model only.
    let model_set = client
        .keep_warm_set(KeepWarmSetArguments {
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Machine { id: None },
            harness: registered_harness.clone(),
            model: Some(" GPT-5 ".to_owned()),
            policy: KeepWarmPolicyInput::Disabled {},
        })
        .await
        .unwrap();
    let KeepWarmToolResult::Returned(KeepWarmSetOutput { override_row }) = model_set else {
        panic!("expected the model override, got {model_set:?}");
    };
    assert_eq!(
        override_row.model.as_ref().map(|model| model.as_str()),
        Some("gpt-5")
    );
    for (model, expected) in [
        (Some("gpt-5".to_owned()), KeepWarmPolicyWire::Disabled {}),
        (
            None,
            KeepWarmPolicyWire::Enabled {
                every_minutes: 4,
                for_hours: 3,
            },
        ),
    ] {
        let resolved = client
            .keep_warm_effective(KeepWarmEffectiveArguments {
                caller_session_id: caller_id.clone(),
                session_id: central_id.clone(),
                model: model.clone(),
            })
            .await
            .unwrap();
        let KeepWarmToolResult::Returned(KeepWarmEffectiveOutput { effective }) = resolved else {
            panic!("expected an effective answer, got {resolved:?}");
        };
        assert_eq!(effective.policy, expected, "model {model:?}");
    }
    let hits_before_refusals = hook_hits.load(Ordering::SeqCst);

    // 5. Foreign org scope refused with WrongOrganization; unknown workspace refused with ScopeNotFound.
    let foreign_org: OrganizationId = FOREIGN_ORG.to_owned().try_into().unwrap();
    let refused_org = client
        .keep_warm_set(KeepWarmSetArguments {
            model: None,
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
            model: None,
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
    assert_eq!(
        hook_hits.load(Ordering::SeqCst),
        hits_before_refusals,
        "refused writes never fire the hook"
    );

    api.stop().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
