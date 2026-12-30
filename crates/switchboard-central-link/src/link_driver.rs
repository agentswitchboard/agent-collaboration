//! Socket custody and elapsed scheduling for the Mac Central link.

use std::{future::Future, sync::Arc, time::Duration};

use central_link_client::{AttemptOutcome, ClientAction, ConnectionAttempt, LinkClient};
use central_link_protocol::MachineLinkCloseCode;
use futures_util::{Sink, Stream};
use router_clock::{ClockInstant, RuntimeClock};
use state_machine_core::StateMachine;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::{Error as WebSocketError, Message};
use workspace_ids::MachineId;

use crate::{
    AddressError, DialAddress,
    admitted_lane_socket::AdmittedSocketLane,
    central_call_lane::CallEnding,
    lease_source::{LeaseFailure, LeaseSource},
    link_lane::LinkLaneOwner,
    link_policy::{DialFailure, LinkEffect, LinkInput, LinkPolicy, LinkState, LinkStatus},
    run_registration::RunRegistration,
    wire_write_fence::{LinkConnector, WireWriteFence, default_http_connector},
};

#[cfg(any(test, feature = "call-lane-test-support"))]
#[path = "owed_work/simulated_link.rs"]
pub mod simulated_link;

#[path = "link_driver_calls.rs"]
mod calls;
#[path = "link_driver_mac_calls.rs"]
mod mac_calls;
#[path = "link_driver_receive.rs"]
mod receive;
#[path = "link_driver_registration.rs"]
mod registration;
#[path = "link_driver_serve.rs"]
mod serve;
#[path = "link_driver_socket_io.rs"]
mod socket_io;

pub(super) use self::socket_io::finish_socket;
use self::socket_io::{bounded_wire_text, delivery_stall_deadline, sleep_if_due};

const MIN_LEASE_RETRY: Duration = Duration::from_secs(1);

/// The binding and validated address supplied by the enrollment and configuration owners.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DriverSettings<Binding> {
    pub binding: Option<Binding>,
    pub address: Result<DialAddress, AddressError>,
}

/// Owns the current socket during `run`. The caller owns the task and its shutdown sender.
pub struct LinkDriver<Binding, Source> {
    pub machine_id: MachineId,
    pub clock: Arc<dyn RuntimeClock>,
    pub lease_source: Arc<Source>,
    pub settings: watch::Receiver<DriverSettings<Binding>>,
    pub shutdown: watch::Receiver<bool>,
    pub status: watch::Sender<LinkStatus>,
    pub lane: LinkLaneOwner,
}

#[derive(Clone, Copy)]
enum Interrupted {
    SettingsChanged,
    Stopped,
}

struct Control<'a, Binding> {
    settings: &'a mut watch::Receiver<DriverSettings<Binding>>,
    shutdown: &'a mut watch::Receiver<bool>,
    observed: DriverSettings<Binding>,
}

impl<Binding: Clone + Eq> Control<'_, Binding> {
    async fn wait(&mut self) -> Interrupted {
        tokio::select! {
            biased;
            _ = self.shutdown.wait_for(|stop| *stop) => Interrupted::Stopped,
            update = self.settings.wait_for(|settings| *settings != self.observed) => match update {
                Ok(settings) => {
                    self.observed = settings.clone();
                    Interrupted::SettingsChanged
                }
                Err(_) => Interrupted::Stopped,
            },
        }
    }

    async fn during<T>(&mut self, work: impl Future<Output = T>) -> Result<T, Interrupted> {
        tokio::select! {
            biased;
            interruption = self.wait() => Err(interruption),
            result = work => Ok(result),
        }
    }
}

struct BindingDriver<'source, Binding, Source, MakeConnector> {
    lease_source: &'source Source,
    make_connector: &'source MakeConnector,
    clock: Arc<dyn RuntimeClock>,
    status: &'source watch::Sender<LinkStatus>,
    address: Result<DialAddress, AddressError>,
    machine_id: MachineId,
    state: LinkState<Binding>,
    client: LinkClient,
    registration: RunRegistration<Binding>,
    lease_retry_at: Option<ClockInstant>,
}

/// Waits for `until` with no socket open and nothing else to do.
async fn socketless_retry<Binding: Clone + Eq>(
    clock: &Arc<dyn RuntimeClock>,
    control: &mut Control<'_, Binding>,
    until: ClockInstant,
) -> Result<(), Interrupted> {
    #[cfg(feature = "driver-waits")]
    crate::driver_wait::publish_driver_wait(crate::driver_wait::DriverWait::SocketlessRetry {
        until,
    });
    let slept = control.during(clock.sleep_until(until)).await;
    #[cfg(feature = "driver-waits")]
    crate::driver_wait::publish_driver_wait(crate::driver_wait::DriverWait::Busy);
    slept
}

struct SocketAttemptTiming<'attempt> {
    started: ClockInstant,
    writes: &'attempt WireWriteFence,
}

enum OpenExit<Binding> {
    Resume,
    RunParked,
    Final {
        binding: Binding,
        cause: central_link_client::EnrollmentEnd,
    },
}

enum SocketWriteFailure {
    InvalidFrame,
    SizeLimit,
    DeadlineReached,
    Transport,
}

impl<Binding, Source> LinkDriver<Binding, Source>
where
    Binding: Clone + Eq + Send + Sync,
    Source: LeaseSource<Binding>,
{
    /// Run the link until shutdown or until the configuration sender closes.
    pub async fn run(self) {
        self.run_with_connector(default_http_connector).await;
    }

    pub(super) async fn run_with_connector<Connector: LinkConnector>(
        self,
        make_connector: impl Fn() -> Connector + Sync,
    ) {
        let calls = self.lane.calls.clone();
        let clock = self.clock.clone();
        calls.attach_clock(clock.clone());
        // The deadline worker shares the lifetime of the socket driver. It can
        // retire queued or written calls even while another frame owns the writer.
        tokio::select! {
            biased;
            () = calls.watch_deadlines(clock.as_ref()) => {},
            () = self.run_bindings(make_connector) => {},
        }
    }

    async fn run_bindings<Connector: LinkConnector>(
        mut self,
        make_connector: impl Fn() -> Connector + Sync,
    ) {
        let mut terminal_binding = None;
        loop {
            if *self.shutdown.borrow() {
                return;
            }
            let settings = self.settings.borrow_and_update().clone();
            let mut control = Control {
                settings: &mut self.settings,
                shutdown: &mut self.shutdown,
                observed: settings.clone(),
            };
            let Some(binding) = settings.binding else {
                if terminal_binding.is_none() {
                    publish_link_status(&self.status, LinkStatus::NotEnrolled);
                }
                if matches!(control.wait().await, Interrupted::Stopped) {
                    return;
                }
                continue;
            };
            if terminal_binding.as_ref() == Some(&binding) {
                if matches!(control.wait().await, Interrupted::Stopped) {
                    return;
                }
                continue;
            }
            terminal_binding = None;
            self.lane.calls.new_binding();
            let client = LinkClient::new(self.machine_id.clone(), self.clock.clone());
            let Ok(router_run) = client.mint_router_run() else {
                publish_link_status(
                    &self.status,
                    LinkStatus::Fault {
                        kind: central_link_client::LinkFault::LeaseSource,
                    },
                );
                if matches!(control.wait().await, Interrupted::Stopped) {
                    return;
                }
                continue;
            };
            let mut driver = BindingDriver {
                lease_source: self.lease_source.as_ref(),
                make_connector: &make_connector,
                clock: self.clock.clone(),
                status: &self.status,
                address: settings.address,
                machine_id: self.machine_id.clone(),
                state: LinkState::new(self.machine_id.clone()),
                client,
                registration: RunRegistration::new(binding.clone(), router_run),
                lease_retry_at: None,
            };
            match driver
                .run_binding(binding.clone(), &mut control, &mut self.lane)
                .await
            {
                (Interrupted::Stopped, _) => return,
                (Interrupted::SettingsChanged, true) => terminal_binding = Some(binding),
                (Interrupted::SettingsChanged, false) => {}
            }
        }
    }
}

impl<Binding, Source, MakeConnector, Connector> BindingDriver<'_, Binding, Source, MakeConnector>
where
    Binding: Clone + Eq + Send + Sync,
    Source: LeaseSource<Binding>,
    MakeConnector: Fn() -> Connector + Sync,
    Connector: LinkConnector,
{
    fn apply(&mut self, event: LinkInput<Binding>) -> Option<Vec<LinkEffect<Binding>>> {
        let (state, effects) = LinkPolicy::transition(&self.state, event).ok()?;
        self.state = state;
        self.publish_status();
        Some(effects)
    }

    fn publish_status(&self) {
        let next = self
            .registration
            .status(self.state.status(), &self.machine_id);
        publish_link_status(self.status, next);
    }

    fn close(&mut self, attempt: &ConnectionAttempt, code: Option<MachineLinkCloseCode>) {
        let _ = self.client.close_received(attempt, code);
        let _ = self.apply(LinkInput::SocketClosed {
            attempt: attempt.clone(),
            code,
        });
    }

    async fn run_binding(
        &mut self,
        binding: Binding,
        control: &mut Control<'_, Binding>,
        lane_owner: &mut LinkLaneOwner,
    ) -> (Interrupted, bool) {
        let _ = self.apply(LinkInput::BindingAvailable(binding.clone()));
        loop {
            let interruption = if let Err(reason) = self.address {
                publish_link_status(
                    self.status,
                    match reason {
                        AddressError::DiscoveryPending => LinkStatus::DiscoveryPending,
                        AddressError::DiscoveryUnavailable => LinkStatus::DiscoveryUnavailable,
                        AddressError::InvalidLocation => LinkStatus::Fault {
                            kind: central_link_client::LinkFault::MalformedAddress,
                        },
                    },
                );
                control.wait().await
            } else {
                match self.run_attempts(&binding, control, lane_owner).await {
                    Ok(OpenExit::Final { binding, cause }) => {
                        self.lease_source.end(&binding, cause);
                        return (control.wait().await, true);
                    }
                    Ok(OpenExit::RunParked) => return (control.wait().await, true),
                    Ok(OpenExit::Resume) => control.wait().await,
                    Err(reason) => reason,
                }
            };
            if matches!(interruption, Interrupted::Stopped)
                || control.observed.binding.as_ref() != Some(&binding)
            {
                return (interruption, false);
            }
            let next_address = control.observed.address.clone();
            if next_address != self.address && next_address.is_ok() {
                if self.apply(LinkInput::AddressCorrected).is_some() {
                    self.client.retry_after_fault();
                } else {
                    // A returning address that does not re-arm the policy must
                    // not leave the discovery status above in place of its phase.
                    self.publish_status();
                }
            }
            self.address = next_address;
        }
    }

    async fn run_attempts(
        &mut self,
        binding: &Binding,
        control: &mut Control<'_, Binding>,
        lane_owner: &mut LinkLaneOwner,
    ) -> Result<OpenExit<Binding>, Interrupted> {
        loop {
            if let Some(cause) = self.state.ending() {
                lane_owner.calls.enrollment_ended();
                self.registration.enrollment_ended(binding.clone());
                return Ok(OpenExit::Final {
                    binding: binding.clone(),
                    cause,
                });
            }
            if self.registration.parked() {
                return Ok(OpenExit::RunParked);
            }
            if let LinkStatus::Fault { .. } = self.state.status() {
                let Some(due) = self.state.next_deadline() else {
                    return Ok(OpenExit::Resume);
                };
                socketless_retry(&self.clock, control, due).await?;
                let _ = self.apply(LinkInput::Tick {
                    now: self.clock.monotonic_now(),
                });
                self.client.retry_after_fault();
                continue;
            }
            let Some(newer_than) = self.state.dial_requirement() else {
                return Ok(OpenExit::Resume);
            };
            if let Some(deadline) = self.client.next_deadline() {
                socketless_retry(&self.clock, control, deadline).await?;
            }
            if let Some(deadline) = self.lease_retry_at {
                socketless_retry(&self.clock, control, deadline).await?;
                self.lease_retry_at = None;
            }
            let result = control
                .during(self.lease_source.acquire(binding, newer_than))
                .await?;
            let lease = match result {
                Ok(lease)
                    if &lease.window.binding == binding
                        && lease.window.usable_until > self.clock.monotonic_now()
                        && newer_than.is_none_or(|version| lease.window.version > version) =>
                {
                    lease
                }
                Ok(_) => {
                    self.lease_retry_at = Some(self.clock.monotonic_now().after(MIN_LEASE_RETRY));
                    continue;
                }
                Err(LeaseFailure::Unavailable { retry_after }) => {
                    tracing::warn!(
                        reason = "unavailable",
                        ?retry_after,
                        "Central link lease acquisition failed"
                    );
                    self.lease_retry_at = Some(
                        self.clock
                            .monotonic_now()
                            .after(retry_after.max(MIN_LEASE_RETRY)),
                    );
                    continue;
                }
                Err(LeaseFailure::EnrollmentEnded) => {
                    tracing::warn!(
                        reason = "EnrollmentEnded",
                        "Central link lease acquisition failed"
                    );
                    let _ = self.apply(LinkInput::LeaseEnded {
                        binding: binding.clone(),
                    });
                    continue;
                }
                Err(LeaseFailure::Fault) => {
                    tracing::warn!(reason = "Fault", "Central link lease acquisition failed");
                    let _ = self.apply(LinkInput::LeaseFault {
                        binding: binding.clone(),
                    });
                    continue;
                }
            };
            let Some(ClientAction::Connect { attempt }) = self.client.poll_time() else {
                return Ok(OpenExit::Resume);
            };
            let started = self.clock.monotonic_now();
            if self
                .apply(LinkInput::DialStarted {
                    attempt: attempt.clone(),
                    lease: lease.window,
                    now: started,
                })
                .is_none()
                || self.client.dial_started(&attempt).is_err()
                || !self.registration.dial_started(attempt.clone())
            {
                let _ = self.client.finish_attempt(&attempt, AttemptOutcome::Retry);
                return Ok(OpenExit::Resume);
            }
            let Some(deadline) = self.client.next_deadline() else {
                self.registration.connection_lost(&attempt);
                return Ok(OpenExit::Resume);
            };
            let Ok(address) = &self.address else {
                self.registration.connection_lost(&attempt);
                return Ok(OpenExit::Resume);
            };
            let result = control
                .during(async {
                    tokio::select! {
                        biased;
                        () = self.clock.sleep_until(deadline) => Err(DialFailure::Transport),
                        result = Box::pin(address.dial(&lease.token, self.clock.clone(), self.make_connector)) => result,
                    }
                })
                .await;
            let result = match result {
                Ok(result) => result,
                Err(reason) => return self.interrupted_attempt(&attempt, reason),
            };
            match result {
                Ok((socket, writes)) => {
                    if let Err(reason) = self
                        .drive_socket(
                            socket,
                            &attempt,
                            binding,
                            SocketAttemptTiming {
                                started,
                                writes: &writes,
                            },
                            control,
                            lane_owner,
                        )
                        .await
                    {
                        return self.interrupted_attempt(&attempt, reason);
                    }
                }
                Err(reason) => {
                    tracing::warn!(?reason, "Central link dial failed");
                    self.registration.connection_lost(&attempt);
                    let _ = self.apply(LinkInput::DialFailed {
                        attempt: attempt.clone(),
                        reason,
                        now: self.clock.monotonic_now(),
                    });
                    let outcome = match self.state.status() {
                        LinkStatus::Fault { kind } => AttemptOutcome::Fault { kind },
                        _ => AttemptOutcome::Retry,
                    };
                    let _ = self.client.finish_attempt(&attempt, outcome);
                }
            }
        }
    }

    fn interrupted_attempt(
        &mut self,
        attempt: &ConnectionAttempt,
        reason: Interrupted,
    ) -> Result<OpenExit<Binding>, Interrupted> {
        self.registration.connection_lost(attempt);
        if matches!(reason, Interrupted::SettingsChanged) {
            let _ = self.client.closed(attempt);
            let _ = self.apply(LinkInput::AddressChanged {
                attempt: attempt.clone(),
            });
        }
        Err(reason)
    }

    async fn drive_socket<Socket>(
        &mut self,
        mut socket: Socket,
        attempt: &ConnectionAttempt,
        binding: &Binding,
        timing: SocketAttemptTiming<'_>,
        control: &mut Control<'_, Binding>,
        lane_owner: &mut LinkLaneOwner,
    ) -> Result<(), Interrupted>
    where
        Socket: Stream<Item = Result<Message, WebSocketError>>
            + Sink<Message, Error = WebSocketError>
            + Unpin,
    {
        let writes = timing.writes;
        let done = self
            .open_socket(&mut socket, attempt, binding, timing, control, lane_owner)
            .await;
        // Every way a connection ends fences ticket admission first (`sessions/DEL-23`).
        if let Some(sink) = &lane_owner.ticket_authority {
            sink.link_lost();
        }
        self.registration.connection_lost(attempt);
        self.publish_status();
        lane_owner.reject_queued();
        finish_socket(&mut socket, writes);
        done
    }

    async fn open_socket(
        &mut self,
        socket: &mut (
                 impl Stream<Item = Result<Message, WebSocketError>>
                 + Sink<Message, Error = WebSocketError>
                 + Unpin
             ),
        attempt: &ConnectionAttempt,
        binding: &Binding,
        timing: SocketAttemptTiming<'_>,
        control: &mut Control<'_, Binding>,
        lane_owner: &mut LinkLaneOwner,
    ) -> Result<(), Interrupted> {
        let writes = timing.writes;
        let mut admitted_lane = AdmittedSocketLane::new(lane_owner, writes);
        let result = self
            .serve_socket(
                socket,
                attempt,
                binding,
                timing,
                control,
                lane_owner,
                &mut admitted_lane,
            )
            .await;
        if matches!(result, Err(Interrupted::Stopped)) {
            // Answers given before the stop reach the live link before it closes.
            self.flush_answered_mac_calls(socket, control, &mut admitted_lane, writes)
                .await;
        }
        let ending = match result {
            Ok(()) => self.state.ending().map(CallEnding::EnrollmentEnded),
            Err(Interrupted::SettingsChanged) => Some(CallEnding::SettingsChanged),
            Err(Interrupted::Stopped) => Some(CallEnding::Shutdown),
        };
        admitted_lane.finish_call_attempt(ending);
        result
    }
}

fn publish_link_status(status: &watch::Sender<LinkStatus>, next: LinkStatus) {
    status.send_if_modified(|current| {
        if *current == next {
            return false;
        }
        tracing::info!(previous = ?current, status = ?next, "Central link status changed");
        *current = next;
        true
    });
}

#[cfg(test)]
#[path = "link_driver_test.rs"]
mod tests;
