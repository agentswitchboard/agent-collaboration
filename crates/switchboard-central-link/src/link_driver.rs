//! Socket custody and elapsed scheduling for the Mac Central link.

use std::{
    future::{Future, pending},
    sync::Arc,
    time::Duration,
};

use central_link_client::{
    AttemptOutcome, ClientAction, ConnectionAttempt, LinkClient, LinkLocalFault,
    link_frame_write_deadline,
};
use central_link_protocol::{
    DataFrame, FrameDirection, LinkFrame, MachineLinkCloseCode, encode_text,
};
use futures_util::{FutureExt, Sink, SinkExt, Stream};
use router_clock::{ClockInstant, RuntimeClock};
use state_machine_core::StateMachine;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::{Error as WebSocketError, Message};
use workspace_ids::MachineId;

use crate::{
    AddressError, DialAddress,
    admitted_lane_socket::{AdmittedSocketLane, FrameOffer},
    central_call_lane::CallEnding,
    lane_writer::{FrameWrite, SendFence, write_fenced_frame},
    lease_source::{LeaseFailure, LeaseFuture, LeaseSource},
    link_lane::LinkLaneOwner,
    link_policy::{DialFailure, LinkEffect, LinkInput, LinkPolicy, LinkState, LinkStatus},
    run_registration::RunRegistration,
    socket_input::{SocketInput, SocketPriority, next_socket_input},
    socket_upgrade::{MAX_CREDENTIAL_BYTES, MAX_OUTBOUND_TEXT_BYTES},
    wire_write_fence::{LinkConnector, WireWriteFence, default_http_connector},
};

#[path = "link_driver_calls.rs"]
mod calls;
#[path = "link_driver_mac_calls.rs"]
mod mac_calls;
#[path = "link_driver_receive.rs"]
mod receive;
#[path = "link_driver_registration.rs"]
mod registration;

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
                    self.status.send_replace(LinkStatus::NotEnrolled);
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
                self.status.send_replace(LinkStatus::Fault {
                    kind: central_link_client::LinkFault::LeaseSource,
                });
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
        self.status.send_if_modified(|current| {
            if *current == next {
                return false;
            }
            *current = next;
            true
        });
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
                self.status.send_replace(match reason {
                    AddressError::DiscoveryPending => LinkStatus::DiscoveryPending,
                    AddressError::DiscoveryUnavailable => LinkStatus::DiscoveryUnavailable,
                    AddressError::InvalidLocation => LinkStatus::Fault {
                        kind: central_link_client::LinkFault::MalformedAddress,
                    },
                });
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
                control.during(self.clock.sleep_until(due)).await?;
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
                control.during(self.clock.sleep_until(deadline)).await?;
            }
            if let Some(deadline) = self.lease_retry_at {
                control.during(self.clock.sleep_until(deadline)).await?;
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
                    self.lease_retry_at = Some(
                        self.clock
                            .monotonic_now()
                            .after(retry_after.max(MIN_LEASE_RETRY)),
                    );
                    continue;
                }
                Err(LeaseFailure::EnrollmentEnded) => {
                    let _ = self.apply(LinkInput::LeaseEnded {
                        binding: binding.clone(),
                    });
                    continue;
                }
                Err(LeaseFailure::Fault) => {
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
        let mut admitted_lane = AdmittedSocketLane::new(lane_owner, timing.writes);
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
        let ending = match result {
            Ok(()) => self.state.ending().map(CallEnding::EnrollmentEnded),
            Err(Interrupted::SettingsChanged) => Some(CallEnding::SettingsChanged),
            Err(Interrupted::Stopped) => Some(CallEnding::Shutdown),
        };
        admitted_lane.finish_call_attempt(ending);
        result
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Reuse this socket's custody lane and exact driver attempt."
    )]
    async fn serve_socket(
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
        admitted_lane: &mut AdmittedSocketLane<'_>,
    ) -> Result<(), Interrupted> {
        let mut acquiring: Option<LeaseFuture<'_, Binding>> = None;
        let mut renewal_sent_at = None;
        let mut priority = SocketPriority::ReadFrame;
        let mut read_paused_at = None;
        let mut delivery_stall_at = None;
        let clock = self.clock.clone();
        loop {
            let now = self.clock.monotonic_now();
            admitted_lane.expire(now);
            self.registration.expire(now);
            let effects = self.apply(LinkInput::Tick { now }).unwrap_or_default();
            self.publish_status();
            for effect in effects {
                match effect {
                    LinkEffect::NeedLease { newer_than, .. } => {
                        acquiring = Some(self.lease_source.acquire(binding, newer_than));
                    }
                    LinkEffect::BackOff { .. } => {
                        let _ = self.client.closed(attempt);
                        return Ok(());
                    }
                    LinkEffect::RenewOnSocket { .. } | LinkEffect::EndEnrollment { .. } => {}
                }
            }
            if self.state.ending().is_some() {
                return Ok(());
            }
            if self.state.dial_requirement().is_some() {
                let _ = self.client.closed(attempt);
                return Ok(());
            }
            if admitted_lane.mac_calls.try_poll_dropped() {
                log::debug!("closing Central link after a Mac call handler dropped its answer");
                self.close(attempt, None);
                return Ok(());
            }
            let can_read = admitted_lane.can_read_without_delay();
            if can_read || !admitted_lane.is_admitted() {
                delivery_stall_at = None;
            } else if let Some(authority_until) = self.state.renewal_deadline() {
                let deadline = delivery_stall_at
                    .get_or_insert_with(|| delivery_stall_deadline(now, authority_until));
                if now >= *deadline {
                    admitted_lane.mark_local_fault(LinkLocalFault::DeliveryConsumerStalled);
                    self.close(attempt, None);
                    return Ok(());
                }
            }
            if !self.registration.has_welcome()
                && let Some(admission) = admitted_lane.admitted_connection()
            {
                if !self.registration.welcomed(admission.clone()) {
                    self.close(attempt, None);
                    return Ok(());
                }
                self.publish_status();
            }
            if self.registration.write_due(now) {
                if !self
                    .write_registration(
                        socket,
                        attempt,
                        binding,
                        control,
                        admitted_lane,
                        timing.writes,
                        delivery_stall_at,
                    )
                    .await?
                {
                    return Ok(());
                }
                self.publish_status();
                continue;
            }
            let client_action = if can_read {
                if let Some(paused_at) = read_paused_at.take() {
                    self.client
                        .defer_heartbeat(attempt, now.saturating_duration_since(paused_at));
                }
                self.client.poll_time()
            } else {
                read_paused_at.get_or_insert(now);
                None
            };
            match client_action {
                Some(ClientAction::SendPing) => {
                    if !admitted_lane
                        .keeping_reply_deadline(
                            clock.as_ref(),
                            self.write_heartbeat(socket, attempt, control),
                        )
                        .await?
                    {
                        return Ok(());
                    }
                    continue;
                }
                Some(ClientAction::Reconnect { .. }) => {
                    self.close(attempt, None);
                    return Ok(());
                }
                Some(ClientAction::CallsExpired { .. }) => continue,
                Some(ClientAction::Connect { .. }) => {
                    self.close(attempt, None);
                    return Ok(());
                }
                None => {}
            }
            let deadline = can_read
                .then(|| self.client.next_deadline())
                .flatten()
                .into_iter()
                .chain(self.state.next_deadline())
                .chain(admitted_lane.reply_deadline())
                .chain(self.registration.next_deadline())
                .chain(delivery_stall_at)
                .min();
            let can_write_work = acquiring.is_none()
                && admitted_lane.is_registered(attempt)
                && self.work_write_can_start(self.clock.monotonic_now());
            let can_offer = admitted_lane.can_offer();
            let read_admission = admitted_lane.read_admission();
            let calls = can_write_work.then_some((&admitted_lane.calls, attempt));
            let mac_calls = &mut admitted_lane.mac_calls;
            let input = control
                .during(async {
                    tokio::select! {
                        biased;
                        () = sleep_if_due(self.clock.as_ref(), deadline) => SocketInput::Timer,
                        input = next_socket_input(
                            socket,
                            &mut acquiring,
                            &mut lane_owner.commands,
                            can_offer,
                            read_admission,
                            priority,
                            calls,
                            mac_calls,
                            can_write_work,
                        ) => input,
                    }
                })
                .await?;
            // Rotate first poll across the effect lanes. A Close already
            // read below ends the attempt before another lane can run.
            priority = match &input {
                SocketInput::Timer | SocketInput::EventSpace | SocketInput::MacCallDropped => {
                    priority
                }
                SocketInput::Frame(..) => SocketPriority::AcquireLease,
                SocketInput::Lease(_) => SocketPriority::AcceptCommand,
                SocketInput::Command(_) => SocketPriority::AcceptCall,
                SocketInput::Call => SocketPriority::WriteMacCallReply,
                SocketInput::MacCallReply => SocketPriority::ReadFrame,
            };
            match input {
                SocketInput::Timer => {}
                SocketInput::EventSpace => {
                    let authority_live = self
                        .state
                        .renewal_deadline()
                        .is_some_and(|deadline| self.clock.monotonic_now() < deadline);
                    if authority_live && !admitted_lane.publish_admission() {
                        self.close(attempt, None);
                        return Ok(());
                    }
                }
                SocketInput::Frame(Some(Ok(Message::Close(frame))), _) => {
                    let code = frame
                        .and_then(|frame| MachineLinkCloseCode::from_code(u16::from(frame.code)));
                    log::trace!("Central link received a close classified as {code:?}");
                    admitted_lane.observed_carrier_close(code);
                    self.close(attempt, code);
                    return Ok(());
                }
                SocketInput::Frame(Some(Ok(Message::Text(text))), permit) => {
                    let received = self.receive_text(
                        attempt,
                        text.as_str(),
                        timing.started,
                        renewal_sent_at,
                        admitted_lane,
                        permit,
                    );
                    if !self
                        .complete_receive(received, socket, control, admitted_lane, timing.writes)
                        .await?
                    {
                        self.close(attempt, None);
                        return Ok(());
                    }
                }
                SocketInput::Frame(Some(Ok(Message::Ping(_) | Message::Pong(_))), _) => {}
                SocketInput::Frame(Some(Ok(_)) | Some(Err(_)) | None, _) => {
                    self.close(attempt, None);
                    return Ok(());
                }
                SocketInput::Command(request) => {
                    match admitted_lane.offer(request, self.clock.monotonic_now()) {
                        FrameOffer::Declined => {}
                        FrameOffer::Reconnect => {
                            self.close(attempt, None);
                            return Ok(());
                        }
                        FrameOffer::Queued { wire, send_before } => {
                            let Some(authority_until) = self.state.renewal_deadline() else {
                                self.close(attempt, None);
                                return Ok(());
                            };
                            let write_began_at = self.clock.monotonic_now();
                            let fence = SendFence {
                                send_before,
                                authority_until,
                                write_until: link_frame_write_deadline(write_began_at),
                            };
                            let stalled = admitted_lane
                                .wait_for_delivery_stall(clock.as_ref(), delivery_stall_at);
                            let writing = control.during(write_fenced_frame(
                                socket,
                                wire,
                                fence,
                                clock.as_ref(),
                                timing.writes,
                            ));
                            let outcome = tokio::select! {
                                biased;
                                () = stalled => None,
                                outcome = writing => Some(outcome),
                            };
                            let Some(outcome) = outcome else {
                                if timing.writes.crossed() {
                                    admitted_lane.start_write();
                                }
                                admitted_lane
                                    .mark_local_fault(LinkLocalFault::DeliveryConsumerStalled);
                                self.close(attempt, None);
                                return Ok(());
                            };
                            match outcome {
                                Err(reason) => {
                                    if timing.writes.crossed() {
                                        admitted_lane.start_write();
                                    }
                                    return Err(reason);
                                }
                                Ok(FrameWrite::Flushed) => {
                                    admitted_lane.start_write();
                                    admitted_lane
                                        .finish_write(write_began_at, self.clock.monotonic_now())
                                }
                                Ok(FrameWrite::Untouched(cause)) => {
                                    admitted_lane.reject_write(cause)
                                }
                                Ok(FrameWrite::DiscardUntouched(cause)) => {
                                    admitted_lane.reject_write(cause);
                                    self.close(attempt, None);
                                    return Ok(());
                                }
                                Ok(FrameWrite::PossiblyWritten) => {
                                    admitted_lane.start_write();
                                    self.close(attempt, None);
                                    return Ok(());
                                }
                            }
                        }
                    }
                }
                SocketInput::Call => {
                    if !self
                        .write_work_call(
                            socket,
                            attempt,
                            control,
                            admitted_lane,
                            timing.writes,
                            delivery_stall_at,
                        )
                        .await?
                    {
                        self.close(attempt, None);
                        return Ok(());
                    }
                }
                SocketInput::MacCallReply => {
                    if !self
                        .write_mac_call_reply(
                            socket,
                            control,
                            admitted_lane,
                            timing.writes,
                            delivery_stall_at,
                        )
                        .await?
                    {
                        self.close(attempt, None);
                        return Ok(());
                    }
                }
                SocketInput::MacCallDropped => {
                    log::debug!("closing Central link after a Mac call handler dropped its answer");
                    self.close(attempt, None);
                    return Ok(());
                }
                SocketInput::Lease(result) => {
                    acquiring = None;
                    match result {
                        Ok(lease) => {
                            let now = self.clock.monotonic_now();
                            let correlation_id = self
                                .client
                                .renewal_correlation(attempt)
                                .map_err(|_| Interrupted::Stopped)?;
                            let sent = self
                                .apply(LinkInput::RenewalLease {
                                    attempt: attempt.clone(),
                                    lease: lease.window,
                                    correlation_id: correlation_id.clone(),
                                    now,
                                })
                                .is_some();
                            if sent {
                                renewal_sent_at = Some(now);
                                let frame = LinkFrame::Data(DataFrame::RenewMachineToken {
                                    correlation_id,
                                    token: lease.token,
                                });
                                let stalled = admitted_lane
                                    .wait_for_delivery_stall(clock.as_ref(), delivery_stall_at);
                                let renewal = admitted_lane.keeping_reply_deadline(
                                    clock.as_ref(),
                                    self.write(socket, frame, control),
                                );
                                let result = tokio::select! {
                                    biased;
                                    () = stalled => None,
                                    result = renewal => Some(result?),
                                };
                                if result.is_none() {
                                    admitted_lane
                                        .mark_local_fault(LinkLocalFault::DeliveryConsumerStalled);
                                }
                                if !matches!(result, Some(Ok(()))) {
                                    self.close(attempt, None);
                                    return Ok(());
                                }
                            } else {
                                let _ = self.apply(LinkInput::RenewalUnavailable {
                                    attempt: attempt.clone(),
                                });
                            }
                        }
                        Err(LeaseFailure::EnrollmentEnded) => {
                            let _ = self.apply(LinkInput::LeaseEnded {
                                binding: binding.clone(),
                            });
                            return Ok(());
                        }
                        Err(LeaseFailure::Fault | LeaseFailure::Unavailable { .. }) => {
                            let _ = self.apply(LinkInput::RenewalUnavailable {
                                attempt: attempt.clone(),
                            });
                        }
                    }
                }
            }
        }
    }

    async fn write_heartbeat(
        &mut self,
        socket: &mut (impl Sink<Message> + Unpin),
        attempt: &ConnectionAttempt,
        control: &mut Control<'_, Binding>,
    ) -> Result<bool, Interrupted> {
        if self.write(socket, LinkFrame::Ping, control).await?.is_ok()
            && self
                .client
                .ping_written(attempt, self.clock.monotonic_now())
                .is_ok()
        {
            return Ok(true);
        }
        self.close(attempt, None);
        Ok(false)
    }

    async fn write(
        &mut self,
        socket: &mut (impl Sink<Message> + Unpin),
        frame: LinkFrame,
        control: &mut Control<'_, Binding>,
    ) -> Result<Result<(), SocketWriteFailure>, Interrupted> {
        let wire = match bounded_wire_text(&frame) {
            Ok(wire) => wire,
            Err(reason) => return Ok(Err(reason)),
        };
        let deadline = self.write_deadline();
        control
            .during(async {
                tokio::select! {
                    biased;
                    () = self.clock.sleep_until(deadline) => Err(SocketWriteFailure::DeadlineReached),
                    result = socket.send(Message::Text(wire.into())) => result.map_err(|_| SocketWriteFailure::Transport),
                }
            })
            .await
    }

    fn write_deadline(&self) -> ClockInstant {
        let limit = link_frame_write_deadline(self.clock.monotonic_now());
        self.state
            .renewal_deadline()
            .map_or(limit, |deadline| deadline.min(limit))
    }
}

pub(super) fn finish_socket(socket: &mut (impl Sink<Message> + Unpin), writes: &WireWriteFence) {
    // A discarded frame may still live in Tungstenite or TLS. Dropping the
    // transport is the only teardown that cannot flush that output.
    if !writes.must_discard() {
        let _ = socket.send(Message::Close(None)).now_or_never();
    }
}

fn delivery_stall_deadline(now: ClockInstant, authority_until: ClockInstant) -> ClockInstant {
    // A local durable intake has up to five seconds to catch up, and the
    // connection retains three quarters of its remaining authority for renewal.
    let remaining = authority_until.saturating_duration_since(now);
    now.after(Duration::from_secs(5).min(remaining / 4))
}

fn bounded_wire_text(frame: &LinkFrame) -> Result<String, SocketWriteFailure> {
    if let LinkFrame::Data(DataFrame::RenewMachineToken { token, .. }) = frame
        && token.expose().len() > MAX_CREDENTIAL_BYTES
    {
        return Err(SocketWriteFailure::SizeLimit);
    }
    let wire = encode_text(frame, FrameDirection::ToCentral)
        .map_err(|_| SocketWriteFailure::InvalidFrame)?;
    if wire.len() > MAX_OUTBOUND_TEXT_BYTES {
        return Err(SocketWriteFailure::SizeLimit);
    }
    Ok(wire)
}

async fn sleep_if_due(clock: &dyn RuntimeClock, deadline: Option<ClockInstant>) {
    match deadline {
        Some(deadline) => clock.sleep_until(deadline).await,
        None => pending().await,
    }
}

#[cfg(test)]
#[path = "link_driver_test.rs"]
mod tests;
