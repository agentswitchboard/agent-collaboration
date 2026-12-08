//! Lower-layer DEL-16 evidence over an enrolled Mac MessageSystem and real
//! Tokio Central. The fixture supplies Register authority at the typed call
//! boundary. Public provider launch and approval are separate proof.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Report the exact failed fixture or wire observation."
)]

use std::{path::PathBuf, sync::Arc, time::Duration};

use central_link_protocol::session_lifecycle_rpc::{
    EndFleetSessionRpc, EndedSessionsSinceRpc, RegisterFleetSessionRpc,
};
use central_person_link_client::{
    machines::{MachineAllowanceState, SetMachineWorkspaceAllowanceResult},
    test_support::{fixture_authority::FixturePerson, fixture_signin::ApprovalSignIn},
};
use central_storage::{SqlValue, Statement};
use codex_router_secret_store::{
    data_key_custody::PooledCredentialDataKey,
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
    test_support::MemoryDataKeyCustody,
};
use collaboration_central_conformance::{
    session_link_scenarios::SESSION_WORKSPACE,
    signin_fixtures::{
        ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION,
        person_link::{LinkRoute, client_link_bearer},
    },
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, EndedSessionsSince, HarnessKind,
    PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    RegisterSessionRefusal, RouterEndCause, SessionCreator, SessionKind,
};
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use serde_json::json;
use switchboard_central_link::DialAddress;
use switchboard_message_system::{
    CentralWorkOutcome, CloseReport, RegisteredWorkLink,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient, RunningFixtureMac},
};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderRegistrationState, ProviderSessionBinding,
    ProviderSessionEnding, ProviderSessionRecord,
};
use workspace_ids::{SessionId, WorkspaceId};

struct JoinedRegistration {
    central: MachineLinkFixture,
    mac: RunningFixtureMac,
    workspace: WorkspaceId,
    clock: Arc<ManualClock>,
    session_database: PathBuf,
}

impl JoinedRegistration {
    async fn start() -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let central_ref = &central;
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            "joined-provider-registration",
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine| async move {
                let (enrollment, token) = central_ref
                    .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf01")
                    .await
                    .unwrap();
                (
                    enrollment.parse().unwrap(),
                    switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
                )
            },
        )
        .await;
        central
            .allow_session_workspace(enrolled.address.machine_id.as_str())
            .await
            .unwrap();
        let mac = enrolled
            .start(
                DialAddress::test_loopback(
                    &central
                        .url(central.organization_id.as_str())
                        .replacen("http://", "ws://", 1),
                )
                .unwrap(),
                clock.clone(),
                Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
                None,
            )
            .await;
        assert_eq!(
            mac.system
                .central_calls()
                .registered_link()
                .unwrap()
                .enrollment()
                .machine_id,
            enrolled.address.machine_id
        );
        Self {
            central,
            mac,
            workspace: SESSION_WORKSPACE.parse().unwrap(),
            clock,
            session_database: enrolled.root().join("provider-operations.sqlite"),
        }
    }

    fn registered_link(&self) -> RegisteredWorkLink {
        self.mac.system.central_calls().registered_link().unwrap()
    }

    fn deadline(&self) -> ClockInstant {
        self.clock.monotonic_now().after(Duration::from_secs(5))
    }

    async fn register(&self, request: RegisterFleetSession) -> RegisterFleetSessionReply {
        let link = self.registered_link();
        let answer = self
            .mac
            .system
            .central_calls()
            .call_on::<RegisterFleetSessionRpc>(
                &link,
                link.enrollment().organization_id.clone(),
                request,
                self.deadline(),
            )
            .await;
        let CentralWorkOutcome::Answered(reply) = answer else {
            panic!("Register did not return a typed answer")
        };
        reply
    }

    async fn close(self) {
        assert_eq!(self.mac.system.close().await, CloseReport::Closed);
        self.central.close().await.unwrap();
    }
}

fn ordinary(agent_session_id: &str, workspace_id: Option<WorkspaceId>) -> RegisterFleetSession {
    RegisterFleetSession {
        agent_session_id: agent_session_id.parse().unwrap(),
        workspace_id,
        agent_program: HarnessKind::Claude,
        session_kind: SessionKind::Ordinary {},
        creator: SessionCreator::RouterOperator {},
        mode: RegisterMode::Initial {},
        title: None,
    }
}

#[tokio::test]
async fn mac_work_port_reaches_register_crash_recovery_end_and_ended_since() {
    let stack = JoinedRegistration::start().await;
    let request = ordinary("fixture-recovery", Some(stack.workspace.clone()));
    let link = stack.registered_link();
    let enrollment = link.enrollment();
    let record: ProviderSessionRecord = {
        use collaboration_protocol::{ProviderRequestedPolicy, RouterAccess};
        let actor = serde_json::from_value(json!({"humanId": "fixture-owner"})).unwrap();
        ProviderSessionRecord {
            target: serde_json::from_value(json!({"endpoint": {"serviceId":enrollment.machine_id,"endpointId":"claude-local"}, "sessionId":request.agent_session_id})).unwrap(),
            working_directory: "/fixture/provider-project".to_owned().try_into().unwrap(),
            created_by: actor,
            approver: serde_json::from_value(json!({"humanId": "fixture-owner"})).unwrap(),
            requested_policy: ProviderRequestedPolicy { access: RouterAccess::WriteRestricted },
            updated_at_ms: stack.clock.utc_now().timestamp_millis(),
            resume: Default::default(),
        }
    };
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
        organization_id: enrollment.organization_id.as_str().parse().unwrap(),
        workspace_id: stack.workspace.clone(),
    };
    let launch = ProviderRegistrationLaunch {
        agent_program: switchboard_session_store::StoredHarness::Claude,
        session_kind: switchboard_session_store::StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    };
    let mut store = ProviderOperationStore::open(&stack.session_database)
        .await
        .unwrap();
    store
        .record_provider_launch(&record, &attachment, &launch)
        .await
        .unwrap();
    assert_eq!(store.session_record(&record.target).await.unwrap(), None);
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address: registered_address,
        secret: original_secret,
    } = stack.register(request.clone()).await
    else {
        panic!("the allowed initial registration must succeed");
    };
    assert_eq!(registered_address.machine_id, enrollment.machine_id);
    assert_eq!(registered_address.session_id, request.agent_session_id);
    assert_eq!(
        stack.register(request.clone()).await,
        RegisterFleetSessionReply::AlreadyRegistered {}
    );
    // The first answer was never saved. Drive the restart input from a real
    // reopen of the Mac row, while retaining the real link fixture.
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&stack.session_database)
        .await
        .unwrap();
    let Some(ProviderRegistrationState::Launched {
        attachment: reopened_attachment,
        launch: reopened_launch,
    }) = store
        .provider_registration_state(&record.target)
        .await
        .unwrap()
    else {
        panic!("the unbound launch must reopen")
    };
    assert_eq!(reopened_attachment, attachment);
    assert_eq!(reopened_launch, launch);
    let recovered = stack
        .register(RegisterFleetSession {
            workspace_id: Some(reopened_attachment.workspace_id),
            agent_program: serde_json::from_value(
                serde_json::to_value(reopened_launch.agent_program).unwrap(),
            )
            .unwrap(),
            session_kind: serde_json::from_value(
                serde_json::to_value(reopened_launch.session_kind).unwrap(),
            )
            .unwrap(),
            mode: RegisterMode::CrashRecovery {},
            ..request.clone()
        })
        .await;
    let RegisterFleetSessionReply::Registered {
        central_session_id: recovered_id,
        address: recovered_address,
        secret: recovered_secret,
    } = recovered
    else {
        panic!("the matching Unconfirmed registration must recover");
    };
    assert_eq!(recovered_id, central_session_id);
    assert_eq!(recovered_address, registered_address);
    assert!(
        recovered_secret != original_secret,
        "recovery must rotate the secret"
    );
    let custody = MemoryDataKeyCustody::holding(PooledCredentialDataKey::from_bytes([0x42; 32]));
    let sealer = SessionSecretSealer::load(&custody).await.unwrap();
    let context = SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        request.agent_session_id.as_str(),
        recovered_id.as_str(),
    )
    .unwrap();
    let secret = SessionSecret::copy_from(recovered_secret.expose_secret()).unwrap();
    let _sealed = sealer.seal(&context, &secret).unwrap();
    let provider_binding = ProviderSessionBinding::new(recovered_id);
    store
        .save_provider_registration(
            &record.target,
            &attachment,
            &provider_binding,
            stack.clock.utc_now().timestamp_millis(),
        )
        .await
        .unwrap();
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&stack.session_database)
        .await
        .unwrap();
    assert!(
        store
            .session_record(&record.target)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .provider_registration_state(&record.target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Registered {
            attachment: attachment.clone(),
            binding: provider_binding
        })
    );

    let link = stack.registered_link();
    let call_port = stack.mac.system.central_calls();
    let end = EndFleetSession {
        target: EndSessionTarget::Address {
            agent_session_id: request.agent_session_id.clone(),
        },
        cause: RouterEndCause::GivenUp {},
    };
    let CentralWorkOutcome::Answered(EndFleetSessionReply::Settled {
        central_session_id: ended_id,
        address: ended_address,
        settlement,
    }) = call_port
        .call_on::<EndFleetSessionRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            end.clone(),
            stack.deadline(),
        )
        .await
    else {
        panic!("End must settle the registered address")
    };
    assert_eq!(ended_id, central_session_id);
    assert_eq!(ended_address, registered_address);
    let replay = call_port
        .call_on::<EndFleetSessionRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            end,
            stack.deadline(),
        )
        .await;
    assert!(
        matches!(replay, CentralWorkOutcome::Answered(EndFleetSessionReply::AlreadySettled { central_session_id: id, address, settlement: original }) if id == central_session_id && address == registered_address && original == settlement)
    );
    let CentralWorkOutcome::Answered(page) = call_port
        .call_on::<EndedSessionsSinceRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            EndedSessionsSince {
                since: "2000-01-01T00:00:00.000Z".to_owned().try_into().unwrap(),
                after: None,
                limit: Default::default(),
            },
            stack.deadline(),
        )
        .await
    else {
        panic!("EndedSince must return a page from Central")
    };
    let [item] = page.sessions.as_slice() else {
        panic!("expected one Central settlement")
    };
    assert_eq!(item.central_session_id, central_session_id);
    assert_eq!(item.agent_session_id, request.agent_session_id);
    assert_eq!(item.settlement, settlement);
    let ending = ProviderSessionEnding::Settled {
        central_session_id: item.central_session_id.clone(),
        settlement: serde_json::from_value(serde_json::to_value(&item.settlement).unwrap())
            .unwrap(),
    };
    assert!(
        store
            .settle_provider_registration(
                &record.target,
                &attachment,
                &ending,
                stack.clock.utc_now().timestamp_millis()
            )
            .await
            .unwrap()
    );
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&stack.session_database)
        .await
        .unwrap();
    assert_eq!(
        store
            .provider_registration_state(&record.target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Ended { attachment, ending })
    );
    store.close().await.unwrap();
    assert_eq!(
        stack.register(request).await,
        RegisterFleetSessionReply::AddressEnded {}
    );
    stack.close().await;
}

#[tokio::test]
async fn person_link_withdrawal_refuses_new_registration_and_delegate_on_the_live_mac_link() {
    let stack = JoinedRegistration::start().await;
    let link = stack.registered_link();
    let machine_id = link.enrollment().machine_id.clone();
    let workspace = stack.workspace.clone();
    let fixture_owner = FixturePerson {
        organization: ORGANIZATION,
        person: OWNER,
        subject: OWNER_SUBJECT,
        policy: POLICY,
        session: SESSION,
    };
    let runtime = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    for floor in [
        json!({"kind":"organization", "organizationId":ORGANIZATION, "revision":3,
            "state":"active", "permissionPolicyDigest":POLICY}),
        json!({"kind":"person", "organizationId":ORGANIZATION, "personId":OWNER,
            "subjectId":OWNER_SUBJECT, "revision":4, "state":"active"}),
    ] {
        runtime
            .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
            .await
            .unwrap();
    }
    let signin = ApprovalSignIn::start(
        stack.clock.clone(),
        stack.central.origin(),
        fixture_owner,
        |now, _| {
            let mut person = Person::owner(ORGANIZATION, now).unwrap();
            person.second_factor_at = Some(now - 30);
            person
                .permissions
                .push("workspaceAdmin:withdrawMachine".to_owned());
            client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
        },
    )
    .await;
    assert_eq!(
        stack.register(ordinary("missing-workspace", None)).await,
        RegisterFleetSessionReply::Refused {
            reason: RegisterSessionRefusal::WorkspaceRequired {}
        }
    );
    let RegisterFleetSessionReply::Registered {
        central_session_id: parent,
        address,
        secret,
    } = stack
        .register(ordinary("withdrawal-parent", Some(workspace.clone())))
        .await
    else {
        panic!("the allowed parent workspace must register");
    };
    assert_eq!(address.machine_id, machine_id);
    assert_eq!(address.session_id.as_str(), "withdrawal-parent");
    let delegate = |session_id: &str| RegisterFleetSession {
        agent_session_id: session_id.parse::<SessionId>().unwrap(),
        workspace_id: None,
        agent_program: HarnessKind::Claude,
        session_kind: SessionKind::Delegate {
            parent: parent.clone(),
        },
        creator: SessionCreator::Session {
            session_id: parent.clone(),
            presented: PresentedSessionSecret::Secret {
                secret: secret.clone(),
            },
        },
        mode: RegisterMode::Initial {},
        title: None,
    };
    assert!(matches!(
        stack.register(delegate("before-withdrawal")).await,
        RegisterFleetSessionReply::Registered { .. }
    ));

    let mut person = signin.client();
    assert!(matches!(
        person
            .set_machine_workspace_allowance(
                machine_id,
                workspace.clone(),
                MachineAllowanceState::Withdrawn
            )
            .await
            .unwrap(),
        SetMachineWorkspaceAllowanceResult::Applied { .. }
    ));
    for request in [
        ordinary("after-withdrawal", Some(workspace.clone())),
        delegate("withdrawn-parent-delegate"),
    ] {
        assert_eq!(
            stack.register(request).await,
            RegisterFleetSessionReply::Refused {
                reason: RegisterSessionRefusal::WorkspaceNotAllowed {}
            }
        );
    }
    assert_eq!(
        stack.registered_link(),
        link,
        "withdrawal does not bounce the enrolled socket"
    );
    let rows = runtime.runtime().statement_host().read(Statement {
        sql: "SELECT session_state, workspace_id FROM actor_machine_sessions WHERE central_session_id = ?",
        args: vec![SqlValue::Text(parent.to_string())],
    }).await.unwrap().rows;
    assert_eq!(
        rows,
        vec![vec![
            SqlValue::Text("active".to_owned()),
            SqlValue::Text(workspace.to_string())
        ]]
    );
    drop(person);
    signin.close().await;
    stack.close().await;
}

#[tokio::test]
async fn antigravity_session_registers_with_central_and_stores_secret_only_in_0600_credentials_sqlite()
 {
    use std::os::unix::fs::PermissionsExt as _;
    use switchboard_credentials_store::{
        CREDENTIALS_DATABASE, CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
    };

    let stack = JoinedRegistration::start().await;
    let link = stack.registered_link();
    let enrollment = link.enrollment();
    let request = RegisterFleetSession {
        agent_session_id: "antigravity-session-01".parse().unwrap(),
        workspace_id: Some(stack.workspace.clone()),
        agent_program: HarnessKind::Antigravity,
        session_kind: SessionKind::Ordinary {},
        creator: SessionCreator::RouterOperator {},
        mode: RegisterMode::Initial {},
        title: None,
    };
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        secret,
    } = stack.register(request.clone()).await
    else {
        panic!("Antigravity session registration must succeed on Central");
    };
    assert_eq!(address.machine_id, enrollment.machine_id);
    assert_eq!(address.session_id.as_str(), "antigravity-session-01");

    // Verify Central recorded agent_program = 'antigravity'.
    let runtime = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let central_rows = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT agent_program, session_state FROM actor_machine_sessions WHERE central_session_id = ?",
            args: vec![SqlValue::Text(central_session_id.to_string())],
        })
        .await
        .unwrap()
        .rows;
    assert_eq!(
        central_rows,
        vec![vec![
            SqlValue::Text("antigravity".to_owned()),
            SqlValue::Text("active".to_owned()),
        ]]
    );

    // Seal secret with the existing Keychain AES-256-GCM envelope sealer and persist
    // exclusively in chmod 0600 credentials.sqlite, with zero secret column in provider-operations.sqlite.
    let custody = MemoryDataKeyCustody::holding(PooledCredentialDataKey::from_bytes([0x77; 32]));
    let sealer = SessionSecretSealer::load(&custody).await.unwrap();
    let context = SessionSecretContext::new(
        enrollment.machine_id.as_str(),
        enrollment.enrollment_id.as_str(),
        request.agent_session_id.as_str(),
        central_session_id.as_str(),
    )
    .unwrap();
    let secret_value = SessionSecret::copy_from(secret.expose_secret()).unwrap();
    let sealed = sealer.seal(&context, &secret_value).unwrap();
    let credentials_path = stack
        .session_database
        .parent()
        .unwrap()
        .join(CREDENTIALS_DATABASE);
    let mut credentials = CredentialsStore::open(&credentials_path).await.unwrap();
    let write = SessionCredentialWrite::new(
        central_session_id.clone(),
        enrollment.machine_id.clone(),
        enrollment.organization_id.as_str().to_owned(),
        enrollment.enrollment_id.as_str().to_owned(),
        stack.workspace.clone(),
        StoredCredentialHarness::Antigravity,
        enrollment.machine_id.as_str().to_owned(),
        "antigravity-local".to_owned(),
        request.agent_session_id.clone(),
        sealed,
    )
    .unwrap();
    credentials
        .save_session_credential(&write, stack.clock.utc_now().timestamp_millis())
        .await
        .unwrap();
    let mode = std::fs::symlink_metadata(&credentials_path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let stored = credentials
        .lookup_session_credential_by_central_id(&central_session_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.agent_program, StoredCredentialHarness::Antigravity);
    let opened = sealer.open(&context, stored.sealed_secret()).unwrap();
    assert_eq!(opened.expose_secret(), secret.expose_secret());

    // End cleanly on Central and remove credential from credentials.sqlite.
    let end = stack
        .mac
        .system
        .central_calls()
        .call_on::<EndFleetSessionRpc>(
            &link,
            enrollment.organization_id.clone(),
            EndFleetSession {
                target: EndSessionTarget::Address {
                    agent_session_id: request.agent_session_id.clone(),
                },
                cause: RouterEndCause::GivenUp {},
            },
            stack.deadline(),
        )
        .await;
    assert!(matches!(
        end,
        CentralWorkOutcome::Answered(EndFleetSessionReply::Settled { .. })
    ));
    assert!(
        credentials
            .delete_session_credential(&central_session_id)
            .await
            .unwrap()
    );
    credentials.close().await.unwrap();
    stack.close().await;
}
