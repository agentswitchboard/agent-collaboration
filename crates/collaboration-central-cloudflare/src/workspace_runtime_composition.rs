//! Construct the organization runtime once and resume its persisted subscriptions.
use super::workspace_session_admission_push::SessionAdmissionPush;
use super::{
    CentralObject, ColdAlarmStart, OrgRuntime, WorkspaceTransport, s4b_schedules,
    workspace_machine_link, workspace_person_socket, workspace_remote_create, workspace_typed_link,
};
use crate::sign_in_trust::{CloudflareSignInTrust, CloudflareSignInTrustLoad};
use crate::workspace_approval_transactions::WorkerApprovalTransactions;
use crate::workspace_session_transactions::{WorkerSessionTransactions, fill_session_secret};
use central_link_call_composition::OrganizationLinkDispatcher;
use central_storage::StoreFailure;
use collaboration_central_core::WorkspaceRuntime;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::FleetRuntime;
use sqlx_durable_object::DoConnection;
use std::sync::Arc;
use worker::send::SendWrapper;

impl CentralObject {
    pub(super) async fn runtime_checked(
        &self,
        organization: OrganizationId,
        startup: ColdAlarmStart,
    ) -> std::result::Result<Arc<OrgRuntime>, StoreFailure> {
        let mut initialized = self.runtime.lock().await;
        if let Some(runtime) = initialized.as_ref() {
            return Ok(runtime.clone());
        }
        self.migrate().await?;
        let host = self.statement_host();
        let clock: Arc<dyn fleet_runtime_ports::Clock> = Arc::new(self.clock.clone());
        let grants = central_link_call_composition::ScheduleGrants::new(
            organization.clone(),
            fill_session_secret,
        );
        let schedule_transactions = Arc::new(s4b_schedules::WorkerScheduleTransactions::new(
            grants.clone(),
            host.clone(),
            self.pending_mac_calls.clone(),
        ));
        let central = WorkspaceRuntime::new(
            FleetRuntime::open(
                organization.clone(),
                host.clone(),
                WorkspaceTransport {
                    env: Arc::new(SendWrapper::new(self.env.clone())),
                    #[cfg(feature = "test-support")]
                    lose_read: self.controls.lose_read.clone(),
                    #[cfg(feature = "test-support")]
                    legacy_workspace_calls: self.controls.legacy_workspace_calls.clone(),
                },
                clock.clone(),
                self.link_ids.clone(),
                self.due_batches.clone(),
                Arc::new(crate::signin_observation::observe_signin),
            ),
            host.clone(),
            host.clone(),
        )
        .with_organization_roster_recorder(Arc::new(
            crate::kek_ledger_object::WorkerFleetRegistry::new(self.env.clone()),
        ))
        .with_s4a_wake_transactions(host.clone())
        .with_s4b_schedule_transactions(schedule_transactions.clone());
        let ending_transport = Arc::new(
            workspace_typed_link::approval_delivery::WorkerApprovalDelivery::new(
                self.state.clone(),
                self.clock.clone(),
                self.pending_mac_calls.clone(),
            ),
        );
        let remote_create_transport =
            Arc::new(workspace_remote_create::WorkerRemoteCreateTransport::new(
                host.clone(),
                self.pending_mac_calls.clone(),
            ));
        let sockets = self.state.clone();
        let pending = self.pending_mac_calls.clone();
        let live_clock = self.clock.clone();
        let changes = Arc::new(collaboration_central_core::LiveChanges::new(Arc::new(
            move |topics| {
                workspace_person_socket::send_live_changes(&sockets, &pending, &live_clock, topics);
            },
        )));
        let central = central.with_live_changes(changes.clone());
        let dispatcher = Arc::new(
            OrganizationLinkDispatcher::new(
                WorkerSessionTransactions {
                    connection: host.connection.clone(),
                    #[cfg(feature = "test-support")]
                    fail_registered_session_reply: self
                        .controls
                        .fail_registered_session_reply
                        .clone(),
                },
                WorkerApprovalTransactions {
                    connection: host.connection.clone(),
                    state: self.state.clone(),
                    clock: self.clock.clone(),
                    decide_alarm: host.decide_alarm.clone(),
                    #[cfg(feature = "test-support")]
                    fail_after_write: self.controls.fail_approval_after_write.clone(),
                    #[cfg(feature = "test-support")]
                    approval_write_probe: self.controls.approval_write_probe.clone(),
                },
                ending_transport.clone(),
                clock.clone(),
                self.link_ids.clone(),
                fill_session_secret,
                Arc::new(crate::signin_observation::observe_signin),
            )
            .with_live_changes(changes)
            .with_schedule_grants(&grants)
            .with_remote_create_transport(remote_create_transport.clone()),
        );
        let central = central.with_person_approval_transactions(dispatcher.clone());
        #[cfg(not(feature = "test-support"))]
        let central = central.with_link_call_dispatcher(dispatcher);
        #[cfg(feature = "test-support")]
        let central = if self
            .env
            .var("TEST_SUPPORT_LINK_CALLS")
            .is_ok_and(|mode| mode.to_string() == "legacy")
        {
            central.with_fixture_link_call_dispatcher(dispatcher)
        } else {
            central.with_link_call_dispatcher(dispatcher)
        };
        let central = central
            .with_ticket_custody(Arc::new(self.ticket_custody(organization.clone())))
            .with_revocation_feed_observer(self.ticket_feeds.observer());
        let central = match CloudflareSignInTrust::from_env(&self.env, organization, clock) {
            CloudflareSignInTrustLoad::NotConfigured => central,
            CloudflareSignInTrustLoad::Ready(check) => central.with_sign_in_verification(check),
            CloudflareSignInTrustLoad::ConfiguredButUnavailable(check) => {
                central.with_sign_in_verification(Arc::new(check))
            }
        };
        let mail_pushes = self.mail_pushes.clone();
        let mail_backlogs = self.mail_backlogs.clone();
        let mail_retirements = self.mail_retirements.clone();
        let state_for_revocation = self.state.clone();
        let calls_for_revocation = self.pending_mac_calls.clone();
        let state_for_person_revision = self.state.clone();
        let calls_for_person_revision = self.pending_mac_calls.clone();
        let deadline_state = self.state.clone();
        let admission_push = Arc::new(SessionAdmissionPush::new(
            self.state.clone(),
            self.clock.clone(),
            self.pending_mac_calls.clone(),
        ));
        let change_observer = admission_push.clone();
        let admission_observer = admission_push.clone();
        let central = Arc::new(
            central
                .with_alarm_owner(&self.alarm_owner)
                .with_pass_yield(super::worker_due_yield::yield_worker_due_batches)
                .with_approval_delivery_completion(Arc::new(move |work| {
                    deadline_state.wait_until(work)
                }))
                .with_machine_change_notice_observer(Arc::new(move |notice| {
                    change_observer.schedule_change(notice)
                }))
                .with_session_admission_approved_observer(Arc::new(move |approval| {
                    admission_observer.schedule(approval);
                }))
                .with_mail_delivery_observer(Arc::new(move |message| {
                    mail_pushes
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(message);
                }))
                .with_mail_backlog_observer(Arc::new(move |backlog| {
                    mail_backlogs
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(backlog);
                }))
                .with_mail_retirement_observer(Arc::new(move |machine| {
                    mail_retirements
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(machine.machine_id);
                }))
                .with_person_revision_observer(Arc::new(move |revision| {
                    workspace_person_socket::close_affected(
                        &state_for_person_revision,
                        &calls_for_person_revision,
                        &revision,
                    );
                }))
                .with_enrollment_invalidation_observer(Arc::new(move |invalidation| {
                    workspace_machine_link::close_enrollment_sockets(
                        &state_for_revocation,
                        &calls_for_revocation,
                        &invalidation,
                        None,
                    );
                })),
        );
        ending_transport.install_runtime(&central);
        schedule_transactions.install_runtime(&central);
        remote_create_transport.install_runtime(&central);
        admission_push.install_runtime(&central);
        self.ticket_feeds.install_runtime(&central);
        self.ticket_feeds.rehydrate_after_cold_start(&central).await;
        match startup {
            ColdAlarmStart::DriveFollows => {}
            ColdAlarmStart::RecoverOverdueWakes => Box::pin(central.recover_cold_alarm()).await?,
        }
        *initialized = Some(central.clone());
        Ok(central)
    }

    fn ticket_custody(
        &self,
        organization: OrganizationId,
    ) -> crate::worker_ticket_custody::WorkerTicketCustody {
        use crate::worker_ticket_custody::{KekSource, WorkerTicketCustody};
        let keks = KekSource {
            env: Arc::new(SendWrapper::new(self.env.clone())),
            #[cfg(feature = "test-support")]
            test_override: SendWrapper::new(self.controls.ticket_custody.kek_doc_override()),
        };
        WorkerTicketCustody::new(
            DoConnection::new(self.state.storage()),
            self.kek_floor_sync.clone(),
            keks,
            organization,
            self.clock.clone(),
            self.link_ids.clone(),
            self.ticket_feeds.observer(),
        )
    }
}
