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
use router_clock::RuntimeClock as _;
use switchboard_message_system::MessageSystemStatus;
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
/// `INITIAL_RETRY`; a registration resets it): the only time a redial has to pass.
const FIRST_REDIAL_BACKOFF: std::time::Duration = std::time::Duration::from_secs(1);

/// Waits until every wait the last move of time made due has been taken by its owner, so a
/// Router whose timer fired has woken and acted on it before its link is judged quiet.
pub(super) async fn fired_waits_taken(stack: &TwoMacRemoteCreateStack) {
    let now = stack.clock.monotonic_now();
    let fired: Vec<usize> = stack
        .clock
        .wait_registrations_since(0)
        .into_iter()
        .filter(|wait| !wait.dropped && wait.first_polled_at.is_some() && wait.deadline <= now)
        .map(|wait| wait.id)
        .collect();
    for wait in fired {
        stack.clock.wait_until_dropped(wait).await;
    }
}

/// Runtime turns given to the tasks that publish Mac A's status and relay its frames before
/// the redial judges whether time may move.
const IDLE_TURNS_BEFORE_TIME_MOVES: u32 = 256;

/// What Mac A shows while its registration waits for a retry and nothing of its link is in
/// flight: the case moves time only while all of it stays the same.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RegistrationRetryGate {
    status: MessageSystemStatus,
    registrations: usize,
    connections: usize,
    leases_begun: usize,
}

/// Mac A's gate when it reports that its registration waits for a retry (refused, or failed
/// on the socket), no lease acquisition is in flight, and every call and heartbeat on its
/// open socket has its answer; what a closed socket left unanswered is not in flight.
fn registration_retry_gate(
    stack: &TwoMacRemoteCreateStack,
    status: MessageSystemStatus,
) -> Option<RegistrationRetryGate> {
    let acquired = *stack.mac_a.mac.lease_acquisitions.borrow();
    let log = stack.mac_a.wire.log();
    (matches!(
        status,
        MessageSystemStatus::RegistrationFailed | MessageSystemStatus::Fault
    ) && acquired.begun == acquired.finished
        && log.live_calls_answered()
        && log.live_heartbeats_answered())
    .then_some(RegistrationRetryGate {
        status,
        registrations: log.registrations(),
        connections: log.connections(),
        leases_begun: acquired.begun,
    })
}

/// Retires Mac A's physical link, as after a network loss, and lets it dial and register
/// again. Time first moves by the redial backoff, once Mac A's link is parked on that wait,
/// no lease acquisition is in flight and the tap has relayed the old socket's end to Central.
/// The lease, dial, welcome and registration that follow are I/O only, so time never moves
/// under them: no handshake, welcome or call deadline is outrun. Time moves again only while
/// Mac A itself reports that its registration waits for a retry with nothing of its link in
/// flight, each time to the next wait due, never past it.
///
/// A registration Mac A sent on its open socket and Central has not yet answered is
/// Central's work in flight: Central's link either answers each call it dispatches (a
/// refusal included) or ends the socket, and a closed socket leaves nothing in flight. So
/// time does not move to the registration's reply deadline, which would outrun a slow
/// commit; should Central neither answer nor close, the printed statuses end at
/// `Registering`.
///
/// A wait ending at the backoff's instant is not proof by itself: while time stands still,
/// any other one-second wait registered meanwhile ends there too (custody's local recovery
/// retry, a run registration's or a lease's first retry), and under slow I/O one can be
/// registered before the link driver has acted on the retirement. Moving time on that wait
/// would leave the driver's backoff, registered later, one second further on, with nothing
/// left to move time. The driver publishes that its socket is gone (Mac A stops reporting
/// `Connected`) in the same poll that registers its backoff, and every task shares this one
/// runtime thread, so once that is seen the backoff is there. Every status Mac A reports
/// meanwhile is printed, so a redial that stalls says where.
pub(super) async fn redial_mac_a(stack: &TwoMacRemoteCreateStack) {
    let calls = stack.mac_a.mac.system.central_calls();
    let previous = calls.registered_link().unwrap();
    let checkpoint = stack.clock.wait_checkpoint();
    let backoff_until = stack.clock.monotonic_now().after(FIRST_REDIAL_BACKOFF);
    let relays_closed = stack.mac_a.wire.log().closed_connections();
    let mut leases = stack.mac_a.mac.lease_acquisitions.clone();
    let mut status = stack.mac_a.mac.system.status();
    assert_eq!(
        status.borrow_and_update().status,
        MessageSystemStatus::Connected
    );
    calls.request_retirement(&previous);
    let next_link = calls.next_registered_link(Some(&previous));
    tokio::pin!(next_link);
    let mut socket_dropped = false;
    let early = loop {
        socket_dropped |= status.borrow_and_update().status != MessageSystemStatus::Connected;
        let acquired = *leases.borrow_and_update();
        if socket_dropped
            && acquired.begun == acquired.finished
            && stack.mac_a.wire.log().closed_connections() > relays_closed
            && stack
                .clock
                .wait_registrations_since(checkpoint)
                .iter()
                .any(|wait| !wait.dropped && wait.deadline == backoff_until)
        {
            break None;
        }
        tokio::select! {
            biased;
            resolved = &mut next_link => break Some(resolved),
            () = tokio::task::yield_now() => {}
        }
    };
    let mut retries = 0;
    let reconnected = match early {
        Some(resolved) => resolved,
        None => {
            stack.clock.advance(FIRST_REDIAL_BACKOFF).unwrap();
            loop {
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
                    () = tokio::task::yield_now() => {}
                }
                let Some(gate) = registration_retry_gate(stack, status.borrow().status) else {
                    continue;
                };
                // A wait the last move made due can wake the driver into a new registration
                // while this waits; its status and its frame reach the case through other
                // tasks, so the gate is taken again from what they have published since.
                fired_waits_taken(stack).await;
                for _ in 0..IDLE_TURNS_BEFORE_TIME_MOVES {
                    tokio::task::yield_now().await;
                }
                if registration_retry_gate(stack, status.borrow().status) != Some(gate) {
                    continue;
                }
                let now = stack.clock.monotonic_now();
                let next = stack
                    .clock
                    .wait_registrations_since(checkpoint)
                    .into_iter()
                    .filter(|wait| !wait.dropped && wait.deadline > now)
                    .map(|wait| wait.deadline.saturating_duration_since(now))
                    .min();
                if let Some(next) = next {
                    println!("redial_mac_a: moving time {next:?} to Mac A's next wait");
                    stack.clock.advance(next).unwrap();
                    retries += 1;
                }
            }
        }
    };
    assert!(
        matches!(reconnected, Some(Ok(ref link)) if link != &previous),
        "{reconnected:?}"
    );
    assert!(
        retries > 0 || stack.clock.monotonic_now() <= backoff_until,
        "the redial moved time past its backoff"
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
pub(super) struct LogCapture(Arc<Mutex<Vec<u8>>>);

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
}

impl Write for LogCapture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
