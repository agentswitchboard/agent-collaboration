use std::{collections::BTreeSet, future::Future, path::PathBuf, sync::Arc};

use crate::{
    approval_link::ApprovalLinkBridge,
    approval_notice_driver::{ApprovalNoticeDeliveryPort, NoticeGate, run_approval_notice_calls},
    mac_call_demux::{MacCallDemuxFeeders, run_mac_call_demux},
    remote_create_port::{RemoteCreateExecutionPort, run_remote_create_calls},
    schedule_attempt_book::BoundedAttemptStore,
    schedule_run_driver::run_schedule_calls,
    schedule_run_port::ScheduleRunExecutionPort,
    session_admission_approved_driver::{
        SessionAdmissionApprovedPort, run_session_admission_approved_calls,
    },
};
use central_link_protocol::{HandledMacCalls, MacCallKind, schedule_rpc::ScheduleRunTarget};

use futures_util::{
    FutureExt as _,
    future::{BoxFuture, Shared},
};
use router_clock::RuntimeClock;
use switchboard_central_link::{
    central_call_lane::CentralCallHandle,
    link_driver::LinkDriver,
    link_lane::{ReadyLinkLane as _, RegisteredConnection, link_lane_channel_with_handled_calls},
    link_policy::LinkStatus,
    mac_call_lane::mac_call_channel,
    ticket_authority_lane::TicketAuthoritySink,
};
use switchboard_link_lease::{DiscoverySource, EnrollmentLeaseSource, LinkSettingsSource};
use switchboard_machine_core_store::{
    InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalOutbox, MachineLocalStore, ScheduleAttemptStore,
};
use switchboard_machine_enrollment::{
    EnrollmentContext, EnrollmentId, EnrollmentKey, RefreshOwner, RefreshSource, SignInClient,
};
use switchboard_machine_enrollment_store::MachineEnrollmentStore;
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_task::{CustodyEventSink, CustodyRunGroup, CustodyTaskHandle, custody_task},
    flush_clock::MachineFlushJitter,
    handover_notice::ManagedNoticePort,
    outbox_work::OutboxWork,
    recipient_inbox::RecipientInbox,
    recipient_sessions::RecipientSessionDirectory,
    session_proof::RequestSessionProofProvider,
    wake_handover::WakeDeliveryPort,
};
use tokio::{
    sync::watch,
    task::{AbortHandle, JoinHandle},
};

pub(crate) struct UnitBuildInputs {
    pub(crate) outbox_store: Option<Arc<tokio::sync::Mutex<MachineLocalStore>>>,
    pub(crate) root: PathBuf,
    pub(crate) store: MachineEnrollmentStore,
    pub(crate) context: EnrollmentContext,
    pub(crate) excluded: BTreeSet<EnrollmentId>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    pub(crate) recipients: Arc<dyn RecipientSessionDirectory>,
    pub(crate) custody_events: Arc<dyn CustodyEventSink>,
    pub(crate) session_proofs: Option<Arc<dyn RequestSessionProofProvider>>,
    pub(crate) notice_port: Option<Arc<dyn ManagedNoticePort>>,
    pub(crate) wake_delivery: Option<Arc<dyn WakeDeliveryPort>>,
    pub(crate) schedule_executor: Option<Arc<dyn ScheduleRunExecutionPort>>,
    pub(crate) approval_link: Option<ApprovalLinkBridge>,
    pub(crate) harness_accounts: Option<Arc<dyn crate::harness_accounts::HarnessAccountCallPort>>,
    pub(crate) remote_create_executor: Option<Arc<dyn RemoteCreateExecutionPort>>,
    pub(crate) approval_notice_delivery: Option<Arc<dyn ApprovalNoticeDeliveryPort>>,
    pub(crate) session_admission_approved: Option<Arc<dyn SessionAdmissionApprovedPort>>,
    pub(crate) ticket_authority: Arc<dyn TicketAuthoritySink>,
    pub(crate) link_status: watch::Sender<LinkStatus>,
}

/// Closed build failure classes, safe to publish without enrollment details.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum MessageUnitBuildError {
    #[error("the sign-in client could not be constructed")]
    SignInClient,
    #[error("the enrollment organization does not fit the link protocol")]
    Organization,
    #[error("the custody outbox could not be opened")]
    Outbox,
    #[error("the custody inbox could not be opened")]
    Inbox,
    #[error("the schedule attempt store could not be opened")]
    ScheduleAttempts,
}

pub(crate) struct OwnedLinkTask {
    pub(crate) stop: watch::Sender<bool>,
    pub(crate) abort: AbortHandle,
    pub(crate) joined: Shared<BoxFuture<'static, ()>>,
}

impl OwnedLinkTask {
    fn new(
        stop: watch::Sender<bool>,
        task: JoinHandle<()>,
        on_join: impl FnOnce() + Send + 'static,
    ) -> Self {
        let abort = task.abort_handle();
        let joined = async move {
            let _joined = task.await;
            on_join();
        }
        .boxed()
        .shared();
        Self {
            stop,
            abort,
            joined,
        }
    }
}

/// Handles to one generation's real parts.
pub(crate) struct MessageUnit {
    pub(crate) driver: OwnedLinkTask,
    pub(crate) custody: Arc<CustodyRunGroup>,
    pub(crate) settings: OwnedLinkTask,
    pub(crate) lease: Arc<EnrollmentLeaseSource>,
    pub(crate) front: CustodyTaskHandle,
    pub(crate) central_calls: CentralCallHandle,
    pub(crate) registered: watch::Receiver<Option<RegisteredConnection>>,
}

type EnrollmentLinkDriver = LinkDriver<EnrollmentKey, EnrollmentLeaseSource>;

pub(crate) struct UnitLinkInputs<Discovery, Refresh, RunDriver> {
    pub(crate) discovery: Discovery,
    pub(crate) refresh_owner: RefreshOwner<MachineEnrollmentStore, Refresh>,
    pub(crate) run_driver: RunDriver,
}

impl MessageUnit {
    pub(crate) async fn build(inputs: UnitBuildInputs) -> Result<Self, MessageUnitBuildError> {
        let sign_in = SignInClient::new(
            inputs.context.deployment.origin().clone(),
            inputs.clock.clone(),
        )
        .map_err(|_| MessageUnitBuildError::SignInClient)?;
        let refresh_owner = sign_in.refresh_owner(
            inputs.store.clone(),
            inputs.context.machine_id.clone(),
            inputs.context.organization_id,
        );
        Self::assemble(
            inputs,
            UnitLinkInputs {
                discovery: sign_in,
                refresh_owner,
                run_driver: LinkDriver::run,
            },
        )
        .await
    }

    pub(crate) async fn assemble<Run: Future<Output = ()> + Send + 'static>(
        inputs: UnitBuildInputs,
        link: UnitLinkInputs<
            impl DiscoverySource + 'static,
            impl RefreshSource + 'static,
            impl FnOnce(EnrollmentLinkDriver) -> Run,
        >,
    ) -> Result<Self, MessageUnitBuildError> {
        let UnitBuildInputs {
            outbox_store,
            root,
            store,
            context,
            excluded,
            clock,
            recipients,
            custody_events,
            session_proofs,
            notice_port,
            wake_delivery,
            schedule_executor,
            approval_link,
            harness_accounts,
            remote_create_executor,
            approval_notice_delivery,
            session_admission_approved,
            ticket_authority,
            link_status,
        } = inputs;
        let UnitLinkInputs {
            discovery,
            refresh_owner,
            run_driver,
        } = link;
        let machine_id = context.machine_id.clone();
        let target = ScheduleRunTarget {
            organization_id: context
                .organization_id
                .to_string()
                .try_into()
                .map_err(|_| MessageUnitBuildError::Organization)?,
            machine_id: machine_id.clone(),
        };
        let database = root.join(MACHINE_LOCAL_DATABASE);
        // Prepare every fallible resource before starting any of the tasks.
        let outbox = match outbox_store {
            Some(shared) => MachineLocalOutbox::shared(shared),
            None => MachineLocalOutbox::new(
                MachineLocalStore::open(&database)
                    .await
                    .map_err(|_| MessageUnitBuildError::Outbox)?,
            ),
        };
        let inbox_store = MachineLocalStore::open(&database)
            .await
            .map_err(|_| MessageUnitBuildError::Inbox)?;
        // Two-stage stop. The unit's stop reaches the notice lane and the scheduled runs first:
        // they settle every notice they took, and every outcome the disk refused, while the live
        // link still writes. Only then does the link, with every other lane, stop; the link
        // writes the answers already given before it closes.
        let (driver_stop, notice_shutdown) = watch::channel(false);
        let (schedule_stop, schedule_shutdown) = watch::channel(false);
        let (link_stop, driver_shutdown) = watch::channel(false);
        let schedule_executor = if let Some(executor) = schedule_executor {
            let store = match ScheduleAttemptStore::open(&database).await {
                Ok(store) => store,
                Err(_) => {
                    let _ = inbox_store.close().await;
                    return Err(MessageUnitBuildError::ScheduleAttempts);
                }
            };
            Some((
                executor,
                Arc::new(BoundedAttemptStore::new(
                    store,
                    clock.clone(),
                    schedule_shutdown.clone(),
                )),
            ))
        } else {
            None
        };
        let mut handled_kinds = Vec::new();
        if schedule_executor.is_some() {
            handled_kinds.push(MacCallKind::StartScheduleRun);
        }
        if approval_link.is_some() {
            handled_kinds.push(MacCallKind::DeliverEnding);
        }
        let mut remote_kinds = vec![MacCallKind::CreateSession];
        if let Some(executor) = &remote_create_executor {
            if executor.session_operations().is_some() {
                remote_kinds.extend(crate::remote_session_ops_port::REMOTE_SESSION_CALLS);
            }
            handled_kinds.extend_from_slice(&remote_kinds);
        }
        if approval_notice_delivery.is_some() {
            handled_kinds.push(MacCallKind::ApprovalNotice);
        }
        if session_admission_approved.is_some() {
            handled_kinds.push(MacCallKind::SessionAdmissionApproved);
        }
        if harness_accounts.is_some() {
            handled_kinds.extend(crate::harness_accounts::KINDS);
        }
        let handled = HandledMacCalls::try_from(handled_kinds).unwrap_or_default();
        let (lane, driver_lane) = link_lane_channel_with_handled_calls(handled);
        // Every connection subscribes to the ticket authority feed (`sessions/DEL-23`).
        let driver_lane = driver_lane.with_ticket_authority(ticket_authority);
        let mac_calls = lane.mac_calls();
        let central_calls = lane.central_calls();
        let registered_watch = lane.watch_registered();
        let registered = registered_watch.clone();
        let outbox = OutboxWork::new(Box::new(outbox), clock.clone());
        let outbox = match session_proofs.clone() {
            Some(provider) => outbox.with_session_proof(provider),
            None => outbox,
        };
        let custody = CustodyLink::new(
            Arc::new(lane),
            clock.clone(),
            Arc::new(MachineFlushJitter::new(&machine_id)),
            outbox,
            RecipientInbox::new(
                InboxStore::new(inbox_store),
                machine_id.clone(),
                recipients,
                clock.clone(),
            ),
        );
        let custody =
            custody.with_message_waits(Arc::new(crate::message_wait_link::MessageWaitLink::new(
                central_calls.clone(),
                session_proofs,
                clock.clone(),
            )));
        let custody = match notice_port {
            Some(port) => custody.with_notice_port(port),
            None => custody,
        };
        let custody = match wake_delivery {
            Some(port) => custody.with_wake_delivery_port(port),
            None => custody,
        };
        let excluded = Arc::new(excluded);
        let (settings_source, settings_updates) = LinkSettingsSource::with_discovery(
            store.clone(),
            discovery,
            context,
            clock.clone(),
            store.subscribe_enrollment_changes(),
            Arc::clone(&excluded),
        );
        let lease = Arc::new(EnrollmentLeaseSource::start(
            refresh_owner,
            clock.clone(),
            excluded,
        ));
        let (settings_stop, settings_shutdown) = watch::channel(false);
        let settings = OwnedLinkTask::new(
            settings_stop,
            tokio::spawn(settings_source.run(settings_shutdown)),
            || {},
        );
        let driver_lease = lease.clone();
        let approval_shutdown = driver_shutdown.clone();
        let harness_shutdown = driver_shutdown.clone();
        let remote_create_shutdown = driver_shutdown.clone();
        let admission_approved_shutdown = driver_shutdown.clone();
        let mut unit_stop_requested = notice_shutdown.clone();
        let demux_shutdown = driver_shutdown.clone();
        let demux_stopping = notice_shutdown.clone();
        let approval_central_calls = central_calls.clone();
        let notice_central_calls = central_calls.clone();
        let schedule_central_calls = central_calls.clone();
        let link_driver = run_driver(LinkDriver {
            machine_id,
            clock: clock.clone(),
            lease_source: lease.clone(),
            settings: settings_updates,
            shutdown: driver_shutdown,
            status: link_status,
            lane: driver_lane,
        });
        // A link can end on its own (its driver exits and the unit restarts). Stage two must
        // not wait for a unit stop that is never coming then.
        let (link_ended, mut link_end_seen) = watch::channel(false);
        let link_run = async move {
            link_driver.await;
            link_ended.send_replace(true);
        };
        let (approval_feeder, approval_handle) = if approval_link.is_some() {
            let (feeder, handle) = mac_call_channel(
                HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding]).unwrap_or_default(),
            );
            (Some(feeder), Some(handle))
        } else {
            (None, None)
        };
        let (schedule_feeder, schedule_calls) = if schedule_executor.is_some() {
            let (feeder, handle) = mac_call_channel(
                HandledMacCalls::try_from(vec![MacCallKind::StartScheduleRun]).unwrap_or_default(),
            );
            (Some(feeder), Some(handle))
        } else {
            (None, None)
        };
        let (remote_create_feeder, remote_create_calls) = if remote_create_executor.is_some() {
            let (feeder, handle) =
                mac_call_channel(HandledMacCalls::try_from(remote_kinds).unwrap_or_default());
            (Some(feeder), Some(handle))
        } else {
            (None, None)
        };
        let (notice_feeder, notice_calls) = if approval_notice_delivery.is_some() {
            let (feeder, handle) = mac_call_channel(
                HandledMacCalls::try_from(vec![MacCallKind::ApprovalNotice]).unwrap_or_default(),
            );
            (Some(feeder), Some(handle))
        } else {
            (None, None)
        };
        let (admission_approved_feeder, admission_approved_calls) =
            if session_admission_approved.is_some() {
                let (feeder, handle) = mac_call_channel(
                    HandledMacCalls::try_from(vec![MacCallKind::SessionAdmissionApproved])
                        .unwrap_or_default(),
                );
                (Some(feeder), Some(handle))
            } else {
                (None, None)
            };
        let (harness_feeder, harness_task) = match harness_accounts {
            Some(port) => {
                let (feeder, calls) = mac_call_channel(
                    HandledMacCalls::try_from(crate::harness_accounts::KINDS.to_vec())
                        .unwrap_or_default(),
                );
                let task = crate::harness_accounts::run(
                    calls,
                    central_calls.clone(),
                    registered_watch.clone(),
                    port,
                    harness_shutdown,
                );
                (Some(feeder), Some(task))
            }
            None => (None, None),
        };
        let needs_demux = harness_feeder.is_some()
            || approval_feeder.is_some()
            || notice_feeder.is_some()
            || schedule_feeder.is_some()
            || remote_create_feeder.is_some()
            || admission_approved_feeder.is_some();
        let demux_registered = registered_watch.clone();
        let demux_task = needs_demux.then(|| {
            run_mac_call_demux(
                demux_registered,
                mac_calls,
                MacCallDemuxFeeders {
                    approvals: approval_feeder,
                    approval_notices: notice_feeder,
                    session_admission_approved: admission_approved_feeder,
                    schedules: schedule_feeder,
                    harness_accounts: harness_feeder,
                    remote_create: remote_create_feeder,
                },
                demux_stopping,
                demux_shutdown,
            )
        });
        let notice_task = approval_notice_delivery
            .zip(notice_calls)
            .map(|(port, calls)| {
                run_approval_notice_calls(
                    calls,
                    notice_central_calls,
                    port,
                    NoticeGate::default(),
                    notice_shutdown,
                )
            });
        let admission_approved_task = session_admission_approved
            .zip(admission_approved_calls)
            .map(|(port, calls)| {
                run_session_admission_approved_calls(
                    calls,
                    central_calls.clone(),
                    port,
                    admission_approved_shutdown,
                )
            });
        let approval_task = approval_link
            .zip(approval_handle)
            .map(|(bridge, handle)| async move {
                bridge
                    .run_generation(
                        registered_watch,
                        approval_central_calls,
                        handle,
                        None,
                        approval_shutdown,
                    )
                    .await;
            });
        let remote_create_target = target.clone();
        let schedule_task =
            schedule_executor
                .zip(schedule_calls)
                .map(|((executor, store), calls)| {
                    run_schedule_calls(
                        calls,
                        target,
                        executor,
                        schedule_central_calls,
                        clock,
                        store,
                        schedule_shutdown,
                    )
                });
        let remote_create_task =
            remote_create_executor
                .zip(remote_create_calls)
                .map(|(executor, calls)| {
                    run_remote_create_calls(
                        calls,
                        remote_create_target,
                        executor,
                        remote_create_shutdown,
                    )
                });
        let aux_task = async move {
            let demux = async move {
                if let Some(task) = demux_task {
                    task.await;
                }
            };
            let schedule = async move {
                if let Some(task) = schedule_task {
                    task.await;
                }
            };
            let approvals = async move {
                if let Some(task) = approval_task {
                    task.await;
                }
            };
            let remote_create = async move {
                if let Some(task) = remote_create_task {
                    task.await;
                }
            };
            let admission_approved = async move {
                if let Some(task) = admission_approved_task {
                    task.await;
                }
            };
            let notices = async move {
                if let Some(task) = notice_task {
                    task.await;
                }
            };
            let stop_schedules = async move {
                tokio::select! {
                    _ = unit_stop_requested.wait_for(|stopped| *stopped) => {}
                    _ = link_end_seen.wait_for(|ended| *ended) => {}
                }
                schedule_stop.send_replace(true);
            };
            // Stage one, then stage two: the link stops only after the unit was asked to stop
            // and the notice lane and the scheduled runs have settled everything they took. A
            // link that already ended on its own has nothing left to stop, and its lanes end
            // with their inputs.
            let settled_then_link = async move {
                tokio::join!(notices, stop_schedules, schedule);
                link_stop.send_replace(true);
            };
            tokio::join!(
                demux,
                approvals,
                async move {
                    if let Some(task) = harness_task {
                        task.await;
                    }
                },
                remote_create,
                admission_approved,
                settled_then_link
            );
        };
        let driver = spawn_driver_task(
            driver_stop,
            move || driver_lease.seal_ending_reports(),
            link_run,
            Some(aux_task),
        );
        let (front, custody) = custody_task(
            custody,
            crate::silent_write_logging::SilentWriteLogSink::wrap(custody_events),
        );
        Ok(Self {
            driver,
            custody: Arc::new(custody),
            settings,
            lease,
            front,
            central_calls,
            registered,
        })
    }
}

fn spawn_driver_task(
    stop: watch::Sender<bool>,
    on_join: impl FnOnce() + Send + 'static,
    link_run: impl Future<Output = ()> + Send + 'static,
    execution: Option<impl Future<Output = ()> + Send + 'static>,
) -> OwnedLinkTask {
    OwnedLinkTask::new(
        stop,
        tokio::spawn(async move {
            if let Some(execution) = execution {
                run_link_and_schedule(link_run, execution).await;
            } else {
                link_run.await;
            }
        }),
        on_join,
    )
}

async fn run_link_and_schedule(
    link_run: impl Future<Output = ()>,
    execution: impl Future<Output = ()>,
) {
    // Use the full outer StopBudgets::driver window owned by stop_part so a slow schedule flush
    // is neither prematurely cut short nor misreported as Joined on timeout.
    tokio::join!(link_run, execution);
}

#[cfg(test)]
#[path = "message_unit_test.rs"]
mod tests;
