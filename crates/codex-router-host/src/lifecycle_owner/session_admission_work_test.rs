use std::sync::{Arc, OnceLock};

use collaboration_service::SessionMcpTokenRegistry;

use super::admit_interactive_session;
use crate::{
    AppServerCondition, ExecutableRelation, HostPhase, HostSnapshot, HostSnapshotDimensions,
    OperatorFrame, OperatorRequest, RecoveryBudget, RemoteControlCondition, RouterCondition,
    TerminalClassification,
};

fn snapshot() -> HostSnapshot {
    HostSnapshot::new(HostSnapshotDimensions {
        phase: HostPhase::Steady,
        router: RouterCondition::ExternalReachable,
        app_server: AppServerCondition::Absent,
        remote_control: RemoteControlCondition::Unavailable,
        remote_control_identity: None,
        executable_relation: ExecutableRelation::Unknown,
        router_executable_relation: crate::RouterExecutableRelation::Unknown {
            reason: "fixture".to_owned(),
        },
        recovery_budget: RecoveryBudget::Available,
        last_lifecycle_outcome: None,
    })
}

#[tokio::test]
#[cfg(all(
    debug_assertions,
    any(feature = "runtime-test-support", feature = "test-support")
))]
async fn an_unenrolled_mac_says_so_through_the_operator_socket() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let root = tempfile::tempdir().unwrap();
    let paths = crate::HostCoordinationPaths::for_router_root(root.path());
    let host = crate::HostInstance::acquire(paths.clone()).unwrap();
    let request = OperatorRequest::BindRexSurface {
        session_id: "chat-1".to_owned(),
        harness: "codex".to_owned(),
        rex_server: "unix:///private/fixture.sock".to_owned(),
        rex_block: "block:019f0000-0000-7000-8000-000000000001".to_owned(),
    };
    let client = async {
        let mut stream = tokio::net::UnixStream::connect(paths.operator_socket())
            .await
            .unwrap();
        stream
            .write_all(&crate::encode_operator_request(&request).unwrap())
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).await.unwrap();
        crate::decode_operator_frame(&bytes).unwrap()
    };
    let (frame, ()) = tokio::join!(
        client,
        crate::lifecycle_owner::operator_exchange_test_support::serve_one_operator_exchange(
            &host,
            root.path(),
            None
        )
    );
    let OperatorFrame::Terminal(reply) = frame else {
        panic!("missing binding reply")
    };
    assert_eq!(reply.request(), &request);
    assert_eq!(reply.classification(), TerminalClassification::Unavailable);
    assert_eq!(reply.message(), "this Mac is not enrolled");
}

#[tokio::test]
async fn rex_bind_names_the_reason_and_the_listing_shows_the_chat() {
    use switchboard_rex_delivery::{
        domain::RexFallbackConfig,
        registrar::{RexBindingRegistrar, RexServices},
        test_support::FakeRex,
        worker::RexFallbackNudgeWorker,
    };
    let fake = Arc::new(FakeRex::default());
    let services = RexServices {
        registry: switchboard_rex_delivery::binding_registry::RexBindingRegistry::new(fake.clone()),
        delivery: fake.clone(),
        process: fake.clone(),
        admission: fake.clone(),
        open_chat: fake.clone(),
        clock: crate::push_delivery_test_support::manual_clock(),
    };
    let (fallback, _worker) = RexFallbackNudgeWorker::new(
        services.clone(),
        RexFallbackConfig {
            enabled: true,
            ..Default::default()
        },
    );
    let binding = crate::rex_composition::RexHostBinding {
        machine: "019f0000-0000-7000-8000-000000000011".parse().unwrap(),
        registrar: RexBindingRegistrar {
            services,
            enabled: true,
        },
        fallback: Some(fallback),
    };
    let target = workspace_ids::SessionRef {
        machine_id: binding.machine.clone(),
        session_id: "chat-1".parse().unwrap(),
    };
    let valid_peer = Some((501, 41));
    use TerminalClassification::{Succeeded, Unavailable};
    let stranger = "the request does not come from this Mac's owner";
    for (enrolled, harness, peer, expected, message) in [
        (
            false,
            "codex",
            valid_peer,
            Unavailable,
            "this Mac is not enrolled",
        ),
        (
            true,
            "unknown",
            valid_peer,
            Unavailable,
            "the Router does not know the program \"unknown\"",
        ),
        (
            true,
            "codex",
            None,
            Unavailable,
            "the Router could not tell which program asked",
        ),
        (true, "codex", Some((502, 41)), Unavailable, stranger),
        (true, "codex", Some((501, 0)), Unavailable, stranger),
        (
            true,
            "claude",
            valid_peer,
            Unavailable,
            "the pane runs another program than the chat's",
        ),
        (true, "codex", valid_peer, Succeeded, "Rex surface bound"),
    ] {
        fake.state().calls.clear();
        let request = OperatorRequest::BindRexSurface {
            session_id: target.session_id.to_string(),
            harness: harness.to_owned(),
            rex_server: "unix:///private/fixture.sock".to_owned(),
            rex_block: "block:019f0000-0000-7000-8000-000000000001".to_owned(),
        };
        let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
        super::bind_rex_surface(
            enrolled.then(|| binding.clone()),
            peer,
            request.clone(),
            snapshot(),
            sender,
        )
        .await;
        let Some(OperatorFrame::Terminal(reply)) = receiver.recv().await else {
            panic!("missing binding response")
        };
        assert_eq!(reply.request(), &request);
        assert_eq!(
            (reply.classification(), reply.message()),
            (expected, message)
        );
        assert!(receiver.recv().await.is_none());
        assert_eq!(
            binding.registrar.services.registry.get(&target).is_some(),
            expected == Succeeded
        );
        // Only a request that could be true reaches Rex.
        assert_eq!(
            fake.state().calls.is_empty(),
            expected != Succeeded && harness != "claude"
        );
        let listed = super::list_rex_panes(Some(&binding), OperatorRequest::RexPanes, snapshot());
        let panes = listed.rex_panes().unwrap();
        assert!(panes.enabled && panes.omitted == 0);
        assert_eq!(
            panes.chats.first().map(|chat| chat.pane.clone()),
            match (harness, expected) {
                ("claude", _) => Some(crate::RexPaneReport::NotBound {
                    reason: message.into()
                }),
                (_, Succeeded) => Some(crate::RexPaneReport::Bound),
                _ => None,
            }
        );
    }
    let absent = super::list_rex_panes(None, OperatorRequest::RexPanes, snapshot());
    assert!(!absent.rex_panes().unwrap().enabled && absent.rex_panes().unwrap().chats.is_empty());
}

#[tokio::test]
async fn a_refused_admission_answers_one_failed_terminal_with_the_reason_and_no_session() {
    let root = tempfile::tempdir().unwrap();
    let admission = Arc::new(
        switchboard_session_registration::InteractiveSessionAdmissionService::new(
            Arc::new(OnceLock::new()),
            Arc::new(crate::HostInteractiveSessionBearers::new(
                Arc::new(SessionMcpTokenRegistry::new()),
                root.path().to_owned(),
            )),
            "019c0000-0000-7000-8000-000000000001"
                .to_owned()
                .try_into()
                .unwrap(),
            tokio_util::sync::CancellationToken::new(),
        ),
    );
    let request = OperatorRequest::AdmitSession {
        selection:serde_json::from_str(r#"{"choice":{"workspaceId":"019f0000-0000-7000-8000-000000000701","workspaceSource":"explicit"},"machineId":"019f0000-0000-7000-8000-000000000555","enrollmentId":"019f0000-0000-7000-8000-000000000556","organizationId":"019f0000-0000-7000-8000-000000000557"}"#).unwrap(),
        session_id: "chat-1".to_owned(),
        workspace_id: "019f0000-0000-7000-8000-000000000701".to_owned(),
        harness: Some("claude".to_owned()),
        approval_id: None,
    };
    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);

    admit_interactive_session(
        admission,
        switchboard_session_registration::InteractiveAdmissionInput {
            session_id: "chat-1".to_owned(),
            workspace_id: "019f0000-0000-7000-8000-000000000701".to_owned(),
            harness: Some("claude".to_owned()),
            approval_id: None,
        },
        request.clone(),
        snapshot(),
        sender,
    )
    .await;

    let Some(OperatorFrame::Terminal(terminal)) = receiver.recv().await else {
        panic!("expected exactly one terminal frame");
    };
    assert_eq!(terminal.request(), &request);
    assert_eq!(terminal.classification(), TerminalClassification::Failed);
    assert!(
        terminal
            .message()
            .contains("codex-router host status` and `codex-router enrollment status"),
        "{}",
        terminal.message()
    );
    assert!(terminal.admitted_session().is_none());
    assert!(
        receiver.recv().await.is_none(),
        "no frame may follow the terminal"
    );
}

#[tokio::test]
async fn harness_accounts_status_is_a_bounded_read_only_operator_exchange() {
    use crate::{
        decode_operator_frame, decode_operator_request, encode_operator_frame,
        encode_operator_request,
    };
    use switchboard_account_contracts::{AccountHarnessKind, AccountProfileId};
    let request = OperatorRequest::HarnessAccountsStatus {
        harness: Some(AccountHarnessKind::Claude),
        profile_id: Some(AccountProfileId::new_v7(4, [4; 10])),
    };
    assert!(!request.is_mutating());
    let bytes = encode_operator_request(&request).unwrap();
    assert_eq!(decode_operator_request(&bytes).unwrap(), request);
    let mut invalid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    invalid["request"]["harness_accounts_status"]["secret"] = true.into();
    let mut encoded = serde_json::to_vec(&invalid).unwrap();
    encoded.push(b'\n');
    assert!(decode_operator_request(&encoded).is_err());
    let disabled = super::harness_accounts_status(None, request, snapshot()).await;
    assert_eq!(
        disabled.harness_accounts_status(),
        Some(&crate::HarnessAccountsStatusReport::default())
    );
    let frame = OperatorFrame::terminal(disabled);
    assert_eq!(
        decode_operator_frame(&encode_operator_frame(&frame).unwrap()).unwrap(),
        frame
    );
    let old = OperatorFrame::terminal(crate::HostTerminalResponse::new(
        OperatorRequest::Status,
        TerminalClassification::Ready,
        snapshot(),
        "ready".into(),
    ));
    let bytes = encode_operator_frame(&old).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("harness_accounts_status"));
    assert_eq!(decode_operator_frame(&bytes).unwrap(), old);
}

#[tokio::test]
async fn harness_accounts_status_reads_live_policy_windows_load_and_fault_without_starting_a_probe()
{
    use router_clock::RuntimeClock as _;
    use switchboard_account_contracts::{
        AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
        CreditUsagePolicy, CreditsSummary, ExhaustionScope, HarnessAuthMethod, ProfileAdminStatus,
        ProfileIneligibilityReason, ProfileQuotaHealth, QuotaUpdateKind, QuotaWindow,
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let now = clock.utc_now().timestamp_millis();
    let identity = collaboration_runtime::new_service_uuid().unwrap();
    let machine: workspace_ids::MachineId = String::from(identity.clone()).parse().unwrap();
    let pins = crate::ProviderSessionAccountPinStore::new(
        Arc::new(tokio::sync::Mutex::new(
            switchboard_session_store::ProviderOperationStore::open(&root.join("sessions.sqlite"))
                .await
                .unwrap(),
        )),
        identity,
        machine.clone(),
    );
    codex_router_test_support::global_claude_fixture::declare_signed_in_claude_fixture(
        &root,
        &mut vec![],
    )
    .unwrap();
    let program = root.join("global-claude-fixture/claude");
    let accounts = crate::harness_accounts_composition::compose_host_accounts(
        &root,
        &crate::HarnessDefaultHomes::beside_codex_home(&root.join("codex")).unwrap(),
        clock,
        pins,
        Arc::default(),
        crate::HarnessCliPaths {
            claude: Some(program.clone()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let owner: workspace_ids::PersonId = String::from(AccountProfileId::new_v7(1, [2; 10]))
        .parse()
        .unwrap();
    let harness = AccountHarnessKind::Claude;
    let profile_id = AccountProfileId::new_v7(1, [1; 10]);
    let ctrl = accounts.controller();
    let mut row = AccountProfile {
        profile_id,
        harness,
        owner_person_id: owner.clone(),
        label: "private@example.invalid".to_owned().try_into().unwrap(),
        admin_status: ProfileAdminStatus::Enabled,
        auth_method: HarnessAuthMethod::OAuth,
        local_principal_digest: None,
        principal_slot_id: Some(switchboard_account_contracts::PrincipalSlotId::new_v7(
            1, [2; 10],
        )),
        credit_usage_policy: CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: Some(1500.try_into().unwrap()),
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    ctrl.store().save_profile(&row).await.unwrap();
    row.profile_id = AccountProfileId::new_v7(1, [5; 10]);
    row.principal_slot_id = Some(switchboard_account_contracts::PrincipalSlotId::new_v7(
        1, [6; 10],
    ));
    row.label = "sibling".to_owned().try_into().unwrap();
    row.weekly_quota_floor_bps = None;
    ctrl.store().save_profile(&row).await.unwrap();
    let scope = ExhaustionScope {
        machine_id: machine,
        harness,
        owner_person_id: owner.clone(),
    };
    let pool = switchboard_account_controller::PoolRequest {
        scope: &scope,
        requester: &owner,
        limit_id: None,
        active_sessions: &[],
    };
    ctrl.observe_quota(
        &pool,
        profile_id,
        ProfileQuotaHealth {
            observed_at_ms: now,
            ordinary_usage_allowed: Some(true),
            spend_control_reached: Some(false),
            credits_availability: Some(CreditsSummary::Unlimited),
            windows: vec![
                QuotaWindow::from_minutes(300, 100, Some(now + 30000)).unwrap(),
                QuotaWindow::from_minutes(10080, 20, Some(now + 60000)).unwrap(),
            ],
            ..Default::default()
        },
        QuotaUpdateKind::AuthoritativeFull,
        false,
    )
    .await
    .unwrap();
    std::fs::remove_file(program).unwrap();
    let source = crate::harness_accounts_composition::AccountStatusSource {
        runtime: accounts,
        owner: Some(owner),
    };
    let request = OperatorRequest::HarnessAccountsStatus {
        harness: Some(harness),
        profile_id: Some(profile_id),
    };
    let reply = super::harness_accounts_status(Some(source), request, snapshot()).await;
    let report = reply.harness_accounts_status().unwrap();
    assert!(report.enabled);
    let [live] = report.profiles.as_slice() else {
        panic!("profile filter ignored")
    };
    assert_eq!(live.label, "private");
    assert_eq!(live.last_read_at_ms, Some(now));
    assert_eq!(live.active_sessions, 0);
    assert_eq!(live.weekly_quota_floor_bps.unwrap().as_bps(), 1500);
    assert_eq!(
        live.last_error,
        Some(ProfileIneligibilityReason::CreditsBlockedByPolicy)
    );
    assert!(live.credits_blocked_by_policy);
    assert!(
        live.windows
            .iter()
            .any(|w| w.remaining_bps == 8000 && w.time_until_reset_ms == Some(60000))
    );
    let mut capped = crate::HarnessAccountsStatusReport {
        enabled: true,
        ..Default::default()
    };
    let mut budget = crate::MAX_OPERATOR_FRAME_BYTES * 3 / 4;
    for _ in 0..200 {
        capped.push_bounded(live.clone(), &mut budget);
    }
    assert!(capped.omitted > 0);
    assert_eq!(capped.omitted + capped.profiles.len(), 200);
    let frame = OperatorFrame::terminal(reply.with_harness_accounts_status(capped));
    assert!(crate::encode_operator_frame(&frame).unwrap().len() < crate::MAX_OPERATOR_FRAME_BYTES);
}
