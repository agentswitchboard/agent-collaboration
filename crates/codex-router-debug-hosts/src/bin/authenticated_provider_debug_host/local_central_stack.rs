use super::{
    HostResult,
    host_context::{self, Enrollment, PARENT},
    launch_options::{LaunchMode, LaunchOptions},
};
use central_link_protocol::person_link_rpc::{
    JoinRequestDecision, PersonSessionApprovalOp, PersonSessionApprovalReply,
};
use central_storage::BatchOutcome;
use codex_router_host::{CollaborationRuntime, HostMessageSystemFixture};
use collaboration_central_conformance::{
    session_link_scenarios as sessions, signin_fixtures as signed,
};
use collaboration_central_tokio::{
    TokioWorkspaceHost, WorkspaceLink, test_support::SignInTrustSettings,
};
use fleet_contracts::{DeviceLoginDecision, MachineTokenDecision, ProvisionOrganization};
use fleet_identity_protocol::OrganizationId;
use interactive_session_token_file::InteractiveSessionTokenFiles;
use router_clock::RuntimeClock;
use serde_json::json;
use std::{
    path::Path,
    sync::{Arc, OnceLock},
};
use switchboard_central_link::{
    DialAddress,
    link_driver::{DriverSettings, LinkDriver},
};
use switchboard_machine_enrollment::SecretValue;
use switchboard_machine_enrollment_store::test_support::{
    open_fixture_store, write_fixture_enrollment_for_owner,
};
use switchboard_message_system::{
    CentralWorkPort, MessageSystemObservation, MessageSystemStatus,
    test_support::{
        FixtureDiscovery, LinkFixture, RenewableFixtureRefresh, start_with_link_fixture,
    },
};
use switchboard_session_registration::{
    AdmittedSessionSummary, InteractiveAdmissionInput, InteractiveAdmissionOutcome,
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

#[path = "admit_directory_watcher.rs"]
mod admit_directory_watcher;

struct LinkReadiness {
    status: watch::Receiver<MessageSystemObservation>,
    calls: CentralWorkPort,
}

pub(super) struct LocalCentral {
    host: Arc<TokioWorkspaceHost>,
    keys: signed::SignInKeys,
    stop: CancellationToken,
    serving: tokio::task::JoinHandle<std::io::Result<()>>,
    link: WorkspaceLink,
    address: DialAddress,
    organization: OrganizationId,
    clock: Arc<dyn RuntimeClock>,
    readiness: Arc<OnceLock<LinkReadiness>>,
    admit_watcher: OnceLock<tokio::task::JoinHandle<()>>,
}
impl LocalCentral {
    pub async fn start(run: &Path, clock: Arc<dyn RuntimeClock>) -> HostResult<Self> {
        let keys = signed::SignInKeys::start().await?;
        let trust = SignInTrustSettings {
            issuer: signed::ISSUER.into(),
            audience: signed::AUDIENCE.into(),
            admin_audience: signed::ADMIN_AUDIENCE.into(),
            web_link_audience: signed::WEB_LINK_AUDIENCE.into(),
            cli_link_audience: signed::CLI_LINK_AUDIENCE.into(),
            allowed_web_origin: signed::ALLOWED_WEB_ORIGIN.into(),
            machine_audience: signed::MACHINE_AUDIENCE.into(),
            public_origin: signed::PUBLIC_ORIGIN.into(),
            jwks_url: keys.url.clone(),
            service_id: Some(
                "019f0000-0000-7000-8000-00000000ce05"
                    .to_owned()
                    .try_into()?,
            ),
        };
        let host = Arc::new(
            TokioWorkspaceHost::open_with_signin(
                &run.join("central-store/modern"),
                Arc::clone(&clock),
                trust,
            )
            .await?,
        );
        let organization: OrganizationId = signed::ORGANIZATION.to_owned().try_into()?;
        let listener =
            tokio::net::TcpListener::bind(std::net::SocketAddr::from(([127, 0, 0, 1], 0))).await?;
        let address = DialAddress::test_loopback(&format!(
            "ws://{}/v1/organizations/{}/link",
            listener.local_addr()?,
            signed::ORGANIZATION
        ))
        .map_err(|_| "invalid loopback link")?;
        let link = WorkspaceLink::new(host.clone());
        let router = link.router();
        let stop = CancellationToken::new();
        let cancelled = stop.clone().cancelled_owned();
        let serving = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(cancelled)
                .await
        });
        Ok(Self {
            host,
            keys,
            stop,
            serving,
            link,
            address,
            organization,
            clock,
            readiness: Arc::default(),
            admit_watcher: OnceLock::new(),
        })
    }
    pub async fn close(self) -> HostResult<()> {
        self.link.begin_shutdown();
        self.stop.cancel();
        if let Some(watcher) = self.admit_watcher.into_inner() {
            let _ = watcher.await;
        }
        let result = self.serving.await;
        self.link.shutdown().await;
        self.host.close().await;
        self.keys.shutdown().await?;
        result??;
        Ok(())
    }
    pub async fn enroll(
        &self,
        options: &LaunchOptions,
        clock: Arc<dyn RuntimeClock>,
        previous: Option<Enrollment>,
    ) -> HostResult<(Enrollment, HostMessageSystemFixture)> {
        let root = options.router_root();
        let now = clock.utc_now();
        let machine = switchboard_credentials_store::load_or_create_machine_id_with_clock(
            &root,
            clock.as_ref(),
            now.timestamp_millis(),
        )
        .await?;
        let central = self.host.central(&self.organization).await?;
        let enrollment = if let Some(previous) = previous {
            if machine != previous.machine_id {
                return Err("enrollment machine changed".into());
            }
            previous
        } else {
            central
                .provision_organization(&ProvisionOrganization {
                    organization_id: self.organization.clone(),
                    organization_statement: signed::stamp(signed::ORGANIZATION, now.timestamp())?
                        .try_into()?,
                })
                .await?;
            let request = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
                uuid::ContextV7::new(),
                now.timestamp().try_into()?,
                now.timestamp_subsec_nanos(),
            ));
            let login = serde_json::from_value(json!({
                "organizationId": signed::ORGANIZATION, "approver": signed::OWNER,
                "permissionChecked": "machine:enroll", "requestId": request.to_string(),
                "machineId": machine, "label": "Route A", "allowedWorkspaces": [],
                "approverSecondFactorAt": now.timestamp()-60, "codeExpiresAt": now.timestamp()+600
            }))?;
            let DeviceLoginDecision::Approved { enrollment_id, .. } =
                central.decide_device_login(&login).await?
            else {
                return Err("device enrollment refused".into());
            };
            if !matches!(
                central
                    .runtime()
                    .statement_host()
                    .run_batch(sessions::session_workspace_batch(machine.as_str()))
                    .await?,
                BatchOutcome::Applied { .. }
            ) {
                return Err("workspace setup failed".into());
            }
            let store = open_fixture_store(&root, machine.clone(), clock.clone()).await;
            write_fixture_enrollment_for_owner(
                &store,
                machine.clone(),
                signed::ORGANIZATION.parse()?,
                enrollment_id.as_str().parse()?,
                Some(signed::OWNER.parse()?),
            )
            .await;
            store.request_close();
            store.join().await?.outcome?;
            let record = Enrollment {
                organization_id: signed::ORGANIZATION.into(),
                machine_id: machine.clone(),
                enrollment_id: enrollment_id.as_str().into(),
                workspace_id: sessions::SESSION_WORKSPACE.into(),
                parent_session_id: PARENT.into(),
                parent_endpoint_id: format!("{}-local", options.harness()),
            };
            host_context::save_enrollment(options, &record)?;
            record
        };
        let id = &enrollment.enrollment_id;
        let MachineTokenDecision::Grant {
            grant_expires_at, ..
        } = central
            .decide_machine_token(&serde_json::from_value(
                json!({"organizationId":signed::ORGANIZATION,"enrollmentId":id,"clientId":id}),
            )?)
            .await?
        else {
            return Err("machine grant refused".into());
        };
        let bearer = signed::machine_token(
            signed::ORGANIZATION,
            machine.as_str(),
            id,
            clock.utc_now().timestamp(),
            grant_expires_at.0,
        )?;
        let refresh = RenewableFixtureRefresh::new(
            id.parse()?,
            SecretValue::new(bearer).ok_or("empty machine bearer")?,
        );
        let link = self.address.clone();
        let readiness = self.readiness.clone();
        let fixture = HostMessageSystemFixture::new(move |roots, clock, recipients, events| {
            let readiness = readiness.clone();
            let (root, machine, link, refresh) =
                (root.clone(), machine.clone(), link.clone(), refresh.clone());
            Box::pin(async move {
                let store = open_fixture_store(&root, machine.clone(), clock.clone()).await;
                let (discovery, _) = mpsc::unbounded_channel();
                let system = start_with_link_fixture(
                    roots,
                    machine,
                    store,
                    clock,
                    recipients,
                    events,
                    LinkFixture {
                        discovery: FixtureDiscovery(discovery),
                        refresh,
                        run_driver: move |mut driver: LinkDriver<_, _>| {
                            let address = link.clone();
                            async move {
                                let settings = {
                                    let Ok(current) = driver
                                        .settings
                                        .wait_for(|value| value.address.is_ok())
                                        .await
                                    else {
                                        return;
                                    };
                                    DriverSettings {
                                        binding: current.binding.clone(),
                                        address: Ok(address),
                                    }
                                };
                                let (_keep, updates) = watch::channel(settings);
                                driver.settings = updates;
                                Box::pin(driver.run()).await;
                            }
                        },
                    },
                );
                readiness.get_or_init(|| LinkReadiness {
                    status: system.status(),
                    calls: system.central_calls(),
                });
                system
            })
        });
        Ok((enrollment, fixture))
    }
    pub async fn admit_parent(
        &self,
        options: &LaunchOptions,
        runtime: &CollaborationRuntime,
        record: &Enrollment,
    ) -> HostResult<()> {
        // The status publication and the registrar's work gate are independent.
        // Wait for both under start_runtime's admission deadline, including on resume.
        let readiness = self.readiness.get().ok_or("message system did not start")?;
        let mut status = readiness.status.clone();
        drop(
            status
                .wait_for(|state| state.status == MessageSystemStatus::Connected)
                .await?,
        );
        let link = readiness
            .calls
            .next_registered_link(None)
            .await
            .ok_or("Central link closed before registration")?
            .map_err(|refusal| format!("Central registration failed: {:?}", refusal.status))?;
        let enrolled = link.enrollment();
        if enrolled.machine_id != record.machine_id
            || enrolled.organization_id.as_str() != record.organization_id
            || enrolled.enrollment_id.as_str() != record.enrollment_id
        {
            return Err("registered link differs from the run enrollment".into());
        }
        let service = runtime
            .interactive_session_admission()
            .ok_or("admission unavailable")?;
        let tokens = InteractiveSessionTokenFiles::new(options.router_root());
        let input = |approval_id| InteractiveAdmissionInput {
            session_id: PARENT.into(),
            workspace_id: record.workspace_id.clone(),
            harness: Some(options.harness().into()),
            approval_id,
        };
        let approval = match options.mode {
            LaunchMode::Fresh => {
                let central = self.host.central(&self.organization).await?;
                let InteractiveAdmissionOutcome::PendingApproval(pending) =
                    service.admit(input(None)).await?
                else {
                    return Err("expected new owner approval".into());
                };
                let owner = signed::OWNER.parse()?;
                let caller = central.governance_caller(&owner, Vec::new(), true).await?;
                let id = pending.approval_id.as_str();
                let reply = central
                    .execute_person_session_approval(
                        &caller,
                        PersonSessionApprovalOp::DecideSessionApproval {
                            operation_id: id.parse()?,
                            approval_id: id.parse()?,
                            decision: JoinRequestDecision::Approve,
                        },
                    )
                    .await?;
                if !matches!(reply, PersonSessionApprovalReply::Decided { .. }) {
                    return Err("session approval refused".into());
                }
                Some(id.to_owned())
            }
            LaunchMode::Resume => {
                if tokens.read(PARENT)?.is_none() {
                    return Err("missing parent bearer".into());
                }
                None
            }
        };
        let InteractiveAdmissionOutcome::Admitted(admitted) =
            service.admit(input(approval)).await?
        else {
            return Err("parent still pending".into());
        };
        let summary = AdmittedSessionSummary::from(admitted);
        if summary.endpoint_id != record.parent_endpoint_id
            || summary.machine_id.as_deref() != Some(record.machine_id.as_str())
            || summary.workspace_id != record.workspace_id
            || summary.token_file_path != tokens.path_for(PARENT)
            || tokens.read(PARENT)?.is_none()
            || (options.mode == LaunchMode::Resume && !summary.already_admitted)
        {
            return Err("parent admission mismatch".into());
        }
        if readiness.calls.registered_link().as_ref() != Ok(&link) {
            return Err("Central registration changed during parent admission".into());
        }
        if let Some(admit_directory) = options.admit_directory.clone() {
            let watcher =
                admit_directory_watcher::spawn(admit_directory_watcher::AdmitWatcherContext {
                    admit_directory,
                    workspace_id: record.workspace_id.clone(),
                    organization: self.organization.clone(),
                    host: Arc::clone(&self.host),
                    service: Arc::clone(&service),
                    clock: Arc::clone(&self.clock),
                    stop: self.stop.clone(),
                });
            let _ = self.admit_watcher.set(watcher);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "authenticated_restart_test.rs"]
mod authenticated_restart;
