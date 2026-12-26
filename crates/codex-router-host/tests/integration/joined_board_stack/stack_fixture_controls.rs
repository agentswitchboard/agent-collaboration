//! Central lifecycle controls and raw HTTP workspace call helper for `JoinedBoardStack`.

use std::sync::Arc;

use collaboration_client::central_tool_port::{WorkspaceAnswer, WorkspaceOperation};
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use sqlx::Connection as _;
use switchboard_credentials_store::CredentialsStore;
use switchboard_message_custody::outbox_dispatch::FlushReport;
use switchboard_message_system::{
    CloseReport, MessageSystemStatus,
    test_support::{DriverWait, RunningFixtureMac},
};
use workspace_ids::RequestId;

use super::{FLUSH_MARKS_BEFORE_GIVING_UP, JoinedBoardStack, apply_through_port};

/// Waits, with the manual clock standing still, until `mac`'s link is at rest: either registered
/// and idle (connected with no handshake, renewal, heartbeat, lease acquisition, or call in
/// flight), or parked on a retry timer strictly ahead of `clock.monotonic_now()`.
///
/// Never moves the clock and never bounds on a count of rounds. Prints each state it has to wait
/// in, so a test that nextest ends says where the link stood. Panics if the link's task is gone.
pub(crate) async fn wait_mac_link_at_rest(clock: &ManualClock, mac: &RunningFixtureMac) {
    let mut waits = mac.driver_waits.clone();
    let mut status = mac.system.status();
    let calls = mac.system.central_calls();
    let mut registration = calls.subscribe_registered_link();
    let mut leases = mac.lease_acquisitions.clone();
    let mut printed = None;
    loop {
        let now = clock.monotonic_now();
        let driver = *waits.borrow_and_update();
        let obs = *status.borrow_and_update();
        let lease_counts = *leases.borrow_and_update();
        let registered_idle = driver == DriverWait::Idle
            && obs.status == MessageSystemStatus::Connected
            && calls.registered_link().is_ok()
            && lease_counts.begun == lease_counts.finished;
        let waiting_ahead = matches!(
            driver,
            DriverWait::SocketlessRetry { until } | DriverWait::RegistrationRetry { until }
                if until > now
        );
        if registered_idle || waiting_ahead {
            return;
        }
        let seen = (driver, obs, lease_counts);
        if printed != Some(seen) {
            eprintln!("waiting for the Mac's link to rest at {now:?}: {seen:?}");
            printed = Some(seen);
        }
        let changed = tokio::select! {
            changed = waits.changed() => changed,
            changed = status.changed() => changed,
            changed = registration.changed() => changed,
            changed = leases.changed() => changed,
        };
        assert!(
            changed.is_ok(),
            "the Mac's link task ended before the link came to rest: {seen:?}"
        );
    }
}

/// Use the store's own migrations and checked first-insert statement. Enrollment
/// still reads the identity from disk before Central grants it a bearer.
pub(super) async fn seed_machine_identity(
    root: &std::path::Path,
    clock: &router_clock::ManualClock,
    machine: &workspace_ids::MachineId,
) {
    let store = CredentialsStore::open_in_directory_with_clock(root, clock)
        .await
        .unwrap();
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(store.database_path());
    store.close().await.unwrap();
    let mut connection = sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap();
    let now = clock.utc_now().timestamp_millis();
    sqlx::query!(
        "INSERT INTO machine_identity (machine_id, created_at, updated_at) VALUES (?, ?, ?)",
        machine.as_str(),
        now,
        now,
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();
}

impl JoinedBoardStack {
    /// One raw MCP `tools/call` over HTTP to `/mcp/workspace` on a loopback listener serving
    /// the same application; answers the JSON-RPC response.
    pub(in super::super) async fn raw_workspace_call(
        &self,
        tool: &str,
        arguments: serde_json::Value,
    ) -> serde_json::Value {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let config = collaboration_mcp::CollaborationApiConfig {
            application: self.application.clone(),
            service_directory: self.directory.path().to_owned(),
            native_definitions: None,
            router_executable_check: Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                collaboration_protocol::RouterExecutableRelation::Match,
            )),
            mcp_token_authenticator: None,
            session_read: None,
            concurrent_requests: collaboration_mcp::DEFAULT_CONCURRENT_REQUESTS,
            shutdown: shutdown.clone(),
        };
        let api = collaboration_mcp::collaboration_api_router(
            &config,
            collaboration_mcp::CollaborationApiListener::LoopbackTcp {
                allow_switchboard_ticket: true,
                address,
                proxy_authority: None,
            },
        );
        let serving = tokio::spawn(collaboration_mcp::serve_collaboration_api(
            listener,
            api,
            shutdown.clone(),
        ));
        let response = reqwest::Client::new()
            .post(format!(
                "http://{address}{}",
                collaboration_protocol::WORKSPACE_MCP_PATH
            ))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-11-25")
            .json(
                &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":tool,"arguments":arguments}}),
            )
            .send()
            .await
            .unwrap();
        let answer = response.json().await.unwrap();
        shutdown.cancel();
        serving.await.unwrap().unwrap();
        answer
    }

    /// Flushes at `mark`, then at each later minute mark, until custody's flush answers a
    /// write. A flush made while the link is still redialling answers nothing and keeps the
    /// write for the next mark.
    pub(in super::super) async fn flush_until_answered(&mut self, mark: SyncTime) -> FlushReport {
        let mut mark = mark;
        for _ in 0..FLUSH_MARKS_BEFORE_GIVING_UP {
            let report = self.flush_at(mark).await;
            if !report.answered.is_empty() {
                return report;
            }
            mark = mark.after(std::time::Duration::from_secs(60));
        }
        panic!("no flush answered a write within {FLUSH_MARKS_BEFORE_GIVING_UP} marks");
    }

    /// Applies `operation` in the board's workspace as its author, through the Central port,
    /// for setup no tool performs.
    pub(in super::super) async fn apply_in_workspace(
        &self,
        request_id: RequestId,
        operation: WorkspaceOperation,
    ) -> WorkspaceAnswer {
        apply_through_port(
            &self.mac.front,
            &self.author,
            request_id,
            Some(self.workspace.clone()),
            operation,
        )
        .await
    }

    pub(in super::super) fn central_has_mac_link(&self) -> bool {
        self.central.as_ref().is_some_and(|central| {
            central.host.fixture_machine_connected(
                &central.organization_id,
                &self.author.address().machine_id,
            )
        })
    }

    pub(in super::super) async fn hold_next_receipt(&self) -> fleet_runtime::HeldPause {
        let central = self.central.as_ref().unwrap();
        central
            .host
            .central(&central.organization_id)
            .await
            .unwrap()
            .runtime()
            .pause_points()
            .hold_central(fleet_runtime::PausePoint::BeforeReceiptTransaction)
    }

    pub(in super::super) async fn hold_next_welcome(&self) -> fleet_runtime::HeldPause {
        let central = self.central.as_ref().unwrap();
        central
            .host
            .central(&central.organization_id)
            .await
            .unwrap()
            .runtime()
            .pause_points()
            .hold_central(fleet_runtime::PausePoint::BeforeMachineLinkWelcome)
    }

    pub(in super::super) async fn wait_link_at_rest(&self) {
        wait_mac_link_at_rest(&self.clock, &self.mac).await;
    }

    /// Before moving the clock to a receipt's wake, verifies that if this Mac is registered and
    /// owes a receipt, custody has armed that exact moment on the manual clock. Loops up to
    /// `max_rounds` (passing in the first rounds when the anchor is right) and fails with a clear
    /// anchor/wake diagnostic if it never matches.
    pub(in super::super) async fn wait_until_receipt_wake_armed(
        &self,
        wake: SyncTime,
        max_rounds: usize,
        yields_per_round: usize,
    ) {
        self.wait_link_at_rest().await;
        if self.mac.system.central_calls().registered_link().is_err() {
            return;
        }
        let pending = self.mac_inbox().await.pending_receipts().await.unwrap();
        if pending.healthy.is_empty() {
            return;
        }
        let expected = self.clock.wall_deadline(wake);
        if expected <= self.clock.monotonic_now() {
            return;
        }
        for _ in 0..max_rounds {
            if self.clock.has_not_due_check_now(expected) {
                return;
            }
            if self.mac.system.central_calls().registered_link().is_err() {
                self.wait_link_at_rest().await;
                if self.mac.system.central_calls().registered_link().is_err() {
                    return;
                }
            }
            for _ in 0..yields_per_round {
                tokio::task::yield_now().await;
            }
        }
        let now_mono = self.clock.monotonic_now();
        let active: Vec<_> = self
            .clock
            .active_waits()
            .into_iter()
            .map(|wait| wait.deadline)
            .collect();
        panic!(
            "Mac owes {} pending receipt(s) on a registered link at {} ({now_mono:?}) but did not \
             arm expected wake {wake:?} (deadline {expected:?}, stack anchor {:?}); \
             active wait deadlines={active:?}",
            pending.healthy.len(),
            self.clock.utc_now(),
            self.anchor,
        );
    }

    /// Fail the next prepared delivery at the socket write and hold the live offer's exit.
    pub(in super::super) async fn cut_mail_offer_at(
        &self,
        due: SyncTime,
    ) -> fleet_runtime::HeldPause {
        let central = self.central.as_ref().unwrap();
        let runtime = central
            .host
            .central(&central.organization_id)
            .await
            .unwrap();
        let mut hold = runtime
            .runtime()
            .pause_points()
            .hold_central(fleet_runtime::PausePoint::AfterMachineMailOffer);
        self.wait_link_at_rest().await;
        runtime.fail_next_mail_offer(false);
        self.clock.advance_to(due).unwrap();
        hold.until_held().await;
        assert!(
            !runtime.take_mail_offer_write_failure(),
            "Central finished the live offer without attempting the prepared write"
        );
        hold
    }

    /// Interrupts Central's machine link, as an outage would: the Mac's socket closes and its
    /// dials are refused, while Central keeps its stores.
    pub(in super::super) async fn interrupt_central(&mut self) {
        let Some(central) = self.central.as_mut() else {
            panic!("Central was stopped");
        };
        central.interrupt_link().await.unwrap();
    }

    /// Serves Central's machine link again at its address, over the same stores; the Mac
    /// redials on its own once its clock reaches the retry.
    pub(in super::super) async fn resume_central(&mut self) {
        let Some(central) = self.central.as_mut() else {
            panic!("Central was stopped");
        };
        central.resume_link().await.unwrap();
    }

    /// Restarts Central from its stores on disk: the host and every store close, and a new host
    /// opens over the same SQLite files at the same address. The Mac redials on its own once its
    /// clock reaches the retry.
    pub(in super::super) async fn restart_central(&mut self) {
        let Some(central) = self.central.as_mut() else {
            panic!("Central was stopped");
        };
        central.restart_host().await.unwrap();
    }

    /// Closes Central, so the Mac's link can no longer reach it.
    pub(in super::super) async fn stop_central(&mut self) {
        if let Some(central) = self.central.take() {
            central.close().await.unwrap();
        }
    }

    pub(in super::super) async fn close(mut self) {
        let central = self.central.take();
        self.api.stop().await.unwrap();
        assert_eq!(self.mac.system.close().await, CloseReport::Closed);
        if let Some(central) = central {
            central.close().await.unwrap();
        }
    }
}
