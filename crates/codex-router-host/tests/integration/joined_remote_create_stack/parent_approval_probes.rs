//! Probes the parent-approval cases (`approvals/DEL-15`) read effects through: a request's
//! routed destinations and ending time in Central's store, a hold at Central's parent approval
//! transaction that shows whether a call was dispatched at all, and a capture of every log line
//! the test process writes, for credential canaries.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "Joined E2E probes fail immediately on an unexpected store state."
)]

use std::{
    io::Write,
    sync::{Arc, Mutex, PoisonError},
};

use central_storage::SqlValue;
use fleet_runtime::{HeldPause, PausePoint};
use futures_util::FutureExt as _;
use router_clock::{ClockInstant, RuntimeClock as _};
use switchboard_message_system::{MessageSystemStatus, test_support::DriverWait};
use workspace_ids::ApprovalRequestId;

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_support::central_rows;

/// Where a request has been routed, in routing order: `(kind, session or "")`.
pub(super) async fn destinations(
    stack: &TwoMacRemoteCreateStack,
    request: &ApprovalRequestId,
) -> Vec<Vec<SqlValue>> {
    central_rows(
        stack,
        "SELECT destination.destination_kind, COALESCE(destination.session_id, '') \
         FROM approval_request_destinations AS destination \
         JOIN approval_lifecycle_requests AS requests \
           ON requests.approval_row_id = destination.approval_row_id \
         WHERE requests.request_id = ? ORDER BY destination.approval_destination_id",
        &[request.as_str()],
    )
    .await
}

/// The time Central ended `request`, as Central stored it.
pub(super) async fn ended_at(
    stack: &TwoMacRemoteCreateStack,
    request: &ApprovalRequestId,
) -> chrono::DateTime<chrono::FixedOffset> {
    let rows = central_rows(
        stack,
        "SELECT ended_at FROM approval_lifecycle_requests WHERE request_id=?",
        &[request.as_str()],
    )
    .await;
    let [row] = rows.as_slice() else {
        panic!("expected one request row: {rows:?}");
    };
    let SqlValue::Text(ended) = &row[0] else {
        panic!("ended_at is text: {row:?}");
    };
    chrono::DateTime::parse_from_rfc3339(ended).unwrap()
}

/// The client's first redial backoff after a registered link closes (`central-link-client`
/// `INITIAL_RETRY`; an answered heartbeat resets it): the only time a redial has to pass.
const FIRST_REDIAL_BACKOFF: std::time::Duration = std::time::Duration::from_secs(1);

/// How many distinct waits a redial may park on before the case fails with the tap's close
/// report: a redial needs one backoff, and a registration retry or two at most; a link that
/// keeps closing would otherwise park on a doubling backoff until the runner's deadline.
const REDIAL_PARKS_BOUND: usize = 8;

/// Waits until every wait the last move of time made due has been taken by its owner, so a
/// Router whose timer fired has woken and acted on it before its link is judged quiet.
pub(super) async fn fired_waits_taken(stack: &TwoMacRemoteCreateStack) {
    let now = stack.clock.monotonic_now();
    let fired: Vec<usize> = stack
        .clock
        .active_waits()
        .into_iter()
        .filter(|wait| wait.first_polled_at.is_some() && wait.deadline <= now)
        .map(|wait| wait.id)
        .collect();
    for wait in fired {
        stack.clock.wait_until_dropped(wait).await;
    }
}

/// The instant Mac A's link driver is parked on, as the driver itself publishes it, while
/// nothing of its link is in flight: a retry with no socket open (a redial backoff, a lease
/// retry or a fault retry), once the tap has relayed the end of every socket it opened; or
/// its run registration's retry on a welcomed socket whose every call and heartbeat has its
/// answer. Never while a lease acquisition, a dial or a registration is in flight (the driver
/// reports those as busy), and never an instant already reached.
fn mac_a_parked_until(stack: &TwoMacRemoteCreateStack) -> Option<ClockInstant> {
    let acquired = *stack.mac_a.mac.lease_acquisitions.borrow();
    let log = stack.mac_a.wire.log();
    let until = match *stack.mac_a.mac.driver_waits.borrow() {
        DriverWait::SocketlessRetry { until } if log.connections() == log.closed_connections() => {
            until
        }
        DriverWait::RegistrationRetry { until }
            if log.live_calls_answered() && log.live_heartbeats_answered() =>
        {
            until
        }
        DriverWait::Busy
        | DriverWait::Idle
        | DriverWait::SocketlessRetry { .. }
        | DriverWait::RegistrationRetry { .. } => return None,
    };
    (acquired.begun == acquired.finished && until > stack.clock.monotonic_now()).then_some(until)
}

/// Retires Mac A's physical link, as after a network loss, and lets it dial and register
/// again. Time moves only while Mac A's link driver is parked on time (`mac_a_parked_until`),
/// each time to the earliest wait due, never past the instant the driver waits for: first
/// its redial backoff, then any retry its registration or a retryable close sends it to.
/// The lease, dial, welcome and registration in between are I/O only, so time never moves
/// under them: no handshake, welcome or call deadline is outrun.
///
/// The driver publishes each park in the poll that registers its wait and its wake in the
/// poll that takes it, so the park is read from the driver itself, not from a status or a
/// frame other tasks relay later. A registration Mac A sent on its open socket and Central
/// has not yet answered keeps the driver busy: Central's link either answers each call it
/// dispatches (a refusal included) or ends the socket, so time is not moved to the
/// registration's reply deadline, which would outrun a slow commit. Every status and every
/// wait Mac A reports is printed, so a redial that stalls says where.
pub(super) async fn redial_mac_a(stack: &TwoMacRemoteCreateStack) {
    let calls = stack.mac_a.mac.system.central_calls();
    let previous = calls.registered_link().unwrap();
    let checkpoint = stack.clock.wait_checkpoint();
    let backoff_until = stack.clock.monotonic_now().after(FIRST_REDIAL_BACKOFF);
    let mut status = stack.mac_a.mac.system.status();
    let mut driver_waits = stack.mac_a.mac.driver_waits.clone();
    assert_eq!(
        status.borrow_and_update().status,
        MessageSystemStatus::Connected
    );
    calls.request_retirement(&previous);
    let next_link = calls.next_registered_link(Some(&previous));
    tokio::pin!(next_link);
    let mut parked_on: Vec<ClockInstant> = Vec::new();
    let reconnected = loop {
        tokio::select! {
            biased;
            resolved = &mut next_link => break resolved,
            changed = status.changed() => {
                changed.unwrap();
                let seen = *status.borrow_and_update();
                println!(
                    "redial_mac_a: Mac A reports {:?} ({:?}) at {:?}",
                    seen.status,
                    seen.reason,
                    stack.clock.monotonic_now()
                );
                continue;
            }
            changed = driver_waits.changed() => {
                changed.unwrap();
                let wait = *driver_waits.borrow_and_update();
                println!(
                    "redial_mac_a: Mac A's link driver waits {wait:?} at {:?}",
                    stack.clock.monotonic_now()
                );
                continue;
            }
            () = tokio::task::yield_now() => {}
        }
        let Some(until) = mac_a_parked_until(stack) else {
            continue;
        };
        // A wait the last move made due can wake the driver while this waits; the driver
        // reports its wake in the poll that takes that wait, so the park is read again.
        fired_waits_taken(stack).await;
        if mac_a_parked_until(stack) != Some(until) {
            continue;
        }
        let now = stack.clock.monotonic_now();
        let step = stack
            .clock
            .wait_registrations_since(checkpoint)
            .into_iter()
            .filter(|wait| !wait.dropped && wait.deadline > now)
            .map(|wait| wait.deadline.saturating_duration_since(now))
            .fold(until.saturating_duration_since(now), std::cmp::min);
        if !parked_on.contains(&until) {
            parked_on.push(until);
        }
        assert!(
            parked_on.len() <= REDIAL_PARKS_BOUND,
            "Mac A's redial parked {} times without registering a link: {}",
            parked_on.len(),
            stack.mac_a.wire.log().close_report()
        );
        println!("redial_mac_a: moving time {step:?} towards {until:?}");
        stack.clock.advance(step).unwrap();
    };
    assert!(
        matches!(reconnected, Some(Ok(ref link)) if link != &previous),
        "{reconnected:?}"
    );
    assert!(
        parked_on.len() > 1 || stack.clock.monotonic_now() <= backoff_until,
        "the redial moved time past its backoff: parked on {parked_on:?}"
    );
}

/// Central's parent-approval transaction, held: any call that reaches Central stops there.
pub(super) struct CentralDispatchWatch(HeldPause);

impl CentralDispatchWatch {
    pub(super) async fn arm(stack: &TwoMacRemoteCreateStack) -> Self {
        Self(
            stack
                .central
                .host
                .central(&stack.central.organization_id)
                .await
                .unwrap()
                .runtime()
                .pause_points()
                .hold_central(PausePoint::BeforeParentApprovalTransaction),
        )
    }

    /// Runs `calls`; fails the case if any of them reached Central's transaction first.
    pub(super) async fn none_reach_central<Output>(
        mut self,
        calls: impl std::future::Future<Output = Output>,
    ) -> Output {
        let output = tokio::select! {
            biased;
            () = self.0.until_held() => panic!("a refused call reached Central"),
            output = calls => output,
        };
        assert!(
            self.0.until_held().now_or_never().is_none(),
            "a refused call reached Central"
        );
        output
    }
}

/// Every line the test process logs, through `tracing` and `log`, at every level, as the
/// shipping Router's log composition lets it through.
#[derive(Clone, Default)]
pub(super) struct LogCapture(Arc<Mutex<Vec<u8>>>, Arc<tokio::sync::Notify>);

impl LogCapture {
    /// Installs the capture as the process's one subscriber (nextest runs each case in its own
    /// process). Every first-party target is kept at TRACE. Third-party wire libraries are kept
    /// at the level the shipping Router writes them whatever `RUST_LOG` asks: the ACP SDK's frame
    /// diagnostics and the WebSocket stack (`tungstenite`, `tokio_tungstenite`) below WARN, and
    /// the ACP incoming actor below ERROR, are suppressed by the shipped non-overridable filter
    /// (`codex-router-cli` `telemetry_secret_filter::secret_suppression_filter`, whose own tests
    /// prove it holds under `RUST_LOG=trace,tungstenite=trace,tokio_tungstenite=trace`). The
    /// HTTP stack logs at WARN under the shipped default filter. Those libraries dump whole
    /// frames below WARN, credentials included.
    pub(super) fn install() -> Self {
        use tracing_subscriber::{
            Layer as _, layer::SubscriberExt as _, util::SubscriberInitExt as _,
        };
        let capture = Self::default();
        let writer = capture.clone();
        let shipped = tracing_subscriber::filter::filter_fn(|metadata| {
            let target = metadata.target();
            let within = |family: &str| {
                target == family
                    || target
                        .strip_prefix(family)
                        .is_some_and(|rest| rest.starts_with("::"))
            };
            if within("agent_client_protocol::jsonrpc::incoming_actor") {
                return *metadata.level() <= tracing::Level::ERROR;
            }
            let third_party_wire = [
                "agent_client_protocol",
                "tungstenite",
                "tokio_tungstenite",
                "hyper",
                "hyper_util",
                "h2",
                "reqwest",
                "rustls",
            ];
            if third_party_wire.into_iter().any(within) {
                return *metadata.level() <= tracing::Level::WARN;
            }
            true
        });
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(move || writer.clone())
                    .with_filter(shipped),
            )
            .with(tracing_subscriber::filter::LevelFilter::TRACE)
            .try_init()
            .unwrap();
        capture
    }

    pub(super) fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    }

    /// The first line that has every one of `parts`, as soon as it is written.
    pub(super) async fn line_with(&self, parts: &[&str]) -> String {
        loop {
            let written = self.1.notified();
            tokio::pin!(written);
            // Before the text is read: a line that comes in between is not missed.
            written.as_mut().enable();
            let text = self.text();
            if let Some(line) = text
                .lines()
                .find(|line| parts.iter().all(|part| line.contains(part)))
            {
                return line.to_owned();
            }
            written.await;
        }
    }
}

impl Write for LogCapture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        self.1.notify_waiters();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Waits until `clock` has an active, polled wait registered strictly after `checkpoint`
/// with the exact `deadline`. Unlike `ManualClock::not_due_check_now`, this cannot be
/// satisfied by an earlier RPC or unrelated timer that happened to share `(deadline, now)`.
pub(super) async fn wait_for_active_wait_since(
    clock: &router_clock::ManualClock,
    checkpoint: usize,
    deadline: router_clock::ClockInstant,
) -> router_clock::WaitRegistration {
    loop {
        if let Some(wait) = clock
            .wait_registrations_since(checkpoint)
            .into_iter()
            .find(|wait| {
                wait.deadline == deadline && wait.first_polled_at.is_some() && !wait.dropped
            })
        {
            return wait;
        }
        tokio::task::yield_now().await;
    }
}
