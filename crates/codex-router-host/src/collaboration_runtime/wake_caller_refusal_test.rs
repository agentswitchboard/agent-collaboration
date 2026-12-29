use std::sync::Arc;

use central_storage::Statement;
use collaboration_central_tokio::test_support::MachineLinkFixture;
use collaboration_protocol::{ProviderRequestedPolicy, RouterAccess, SessionRef};
use router_clock::RuntimeClock;
use switchboard_coordination_ports::wake_tools::{
    AdmittedLocalSession, WakeCoordinationPort, WakeOperation, WakeSendArguments, WakeToolRefusal,
};
use switchboard_message_system::wake_tool_port::{LocalSessionProofProvider, WakeCoordinator};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderRegistrationState, ProviderSessionEnding, ProviderSessionRecord, StoredHarness,
    StoredSessionKind,
};

use super::CollaborationRuntime;

pub(super) async fn assert_no_wake_proof_or_command(
    runtime: &CollaborationRuntime,
    central: &MachineLinkFixture,
    legacy: &SessionRef,
    input: WakeSendArguments,
    clock: Arc<dyn RuntimeClock>,
) {
    let calls = runtime.message_system.as_ref().unwrap().central_calls();
    let link = calls.registered_link().unwrap();
    let enrollment = link.enrollment();
    let proof = Arc::new(
        runtime
            .external_provider_supervisor
            .as_ref()
            .unwrap()
            .wake_session_proof(),
    );
    let now = clock.utc_now().timestamp_millis();
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
        organization_id: enrollment.organization_id.as_str().parse().unwrap(),
        workspace_id: collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE
            .parse()
            .unwrap(),
    };
    let make_session = |name: &str| ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
        antigravity_account_id: None,
        target: SessionRef {
            endpoint: legacy.endpoint.clone(),
            session_id: name.to_owned().try_into().unwrap(),
        },
        working_directory: "/wake-fixture".to_owned().try_into().unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: legacy.clone().into(),
        approver: legacy.clone().into(),
        updated_at_ms: now,
        resume: Default::default(),
    };
    let provisional = make_session("wake-provisional");
    let ended = make_session("wake-ended");
    {
        let mut store = runtime.provider_store.as_ref().unwrap().lock().await;
        let facts = ProviderRegistrationLaunch {
            central_grant_origin: false,
            agent_program: StoredHarness::Cursor,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        store
            .record_provider_launch(&provisional, &attachment, &facts)
            .await
            .unwrap();
        store
            .record_provider_launch(&ended, &attachment, &facts)
            .await
            .unwrap();
        assert!(
            store
                .settle_provider_registration(
                    &ended.target,
                    &attachment,
                    &ProviderSessionEnding::Unbound,
                    now
                )
                .await
                .unwrap()
        );
        for (target, state) in [
            (legacy, ProviderRegistrationState::Legacy),
            (
                &provisional.target,
                ProviderRegistrationState::Launched {
                    attachment: attachment.clone(),
                    launch: facts,
                },
            ),
            (
                &ended.target,
                ProviderRegistrationState::Ended {
                    attachment,
                    ending: ProviderSessionEnding::Unbound,
                },
            ),
        ] {
            assert_eq!(
                store.provider_registration_state(target).await.unwrap(),
                Some(state)
            );
        }
    }

    let wake = WakeCoordinator::new(calls, proof.clone(), clock);
    assert_eq!(wake.check_available(), Ok(()));
    let organization = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let statements = organization.runtime().statement_host();
    for (target, operation_id) in [
        (legacy, "019f0000-0000-7000-8000-00000000cd30"),
        (&provisional.target, "019f0000-0000-7000-8000-00000000cd31"),
        (&ended.target, "019f0000-0000-7000-8000-00000000cd32"),
    ] {
        let caller =
            AdmittedLocalSession::admitted_by_local_session_directory(workspace_ids::SessionRef {
                machine_id: enrollment.machine_id.clone(),
                session_id: String::from(target.session_id.clone()).parse().unwrap(),
            });
        assert!(proof.proof_for(&caller).await.unwrap().is_none());
        let command = WakeOperation::Send {
            operation_id: collaboration_protocol::OperationId::try_from(operation_id.to_owned())
                .unwrap(),
            target: input.target.clone(),
            timing: input.timing.clone(),
            expiry: input.expiry.clone(),
            text: input.text.clone(),
            delivery_mode: input.delivery_mode,
            generation_guard: input.generation_guard.clone(),
            on_existing: input.on_existing,
        };
        // The typed local refusal can only come from the proof check before the RPC.
        assert_eq!(
            wake.run(&caller, command).await,
            Err(WakeToolRefusal::SessionNotAdmitted)
        );
    }
    for sql in [
        "SELECT operation_id FROM automation_operation_receipts",
        "SELECT wake_id FROM automation_wakes",
    ] {
        assert!(
            statements
                .read(Statement {
                    sql,
                    args: Vec::new()
                })
                .await
                .unwrap()
                .rows
                .is_empty()
        );
    }
}
