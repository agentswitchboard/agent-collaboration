#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "A fixture fails at the first incorrect store, link, or application boundary."
)]
//! The real Central and Mac stack, with a scripted executor at the harness boundary.

use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_client::CollaborationClient;
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_protocol::{ApiSocketPath, McpEndpoint};
use collaboration_service::{
    ApplicationFixture,
    collaboration_application::{
        message_operations::V0MessageAdmission, schedule_operations::ScheduleOperations,
    },
};
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use serde_json::{Value, json};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::schedule_tools::{
    AutomationId, ScheduleAnswer, ScheduleChangeArguments, ScheduleCreateArguments, ScheduleEnd,
    ScheduleListArguments, ScheduleRunId, ScheduleRunOutcome, ScheduleRunShowArguments,
    ScheduleRunStateKind, ScheduleRunSummaryView, ScheduleRunsListArguments, ScheduleShowArguments,
    ScheduleSummaryView, ScheduleToolResult, SessionId, SessionRef, StartScheduleRun,
    ThreadOwnership, Timestamp, TimingRule,
};
use switchboard_machine_enrollment::SecretValue;
use switchboard_message_system::{
    CloseReport,
    schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter},
    schedule_tool_port::ScheduleCoordinator,
    test_support::{EnrolledFixtureMac, RunningFixtureMac},
};
use tokio::sync::{mpsc, oneshot};

use crate::joined_automation_sessions::{CallerSession, FixtureSessions, IssuedProof};

const NOW: &str = "2030-03-17T17:48:55Z";
const MAC: &str = "joined-schedule-mac";
const AUTHOR: &str = "schedule-author";
const OTHER_TARGET: &str = "shared-schedule-session";
const SESSIONS: FixtureSessions = FixtureSessions {
    callers: &[AUTHOR, OTHER_TARGET],
    recipients: &[AUTHOR, OTHER_TARGET],
};
/// A 600-second fixture token renews 60 seconds before its expiry.
const RENEW_AFTER: Duration = Duration::from_secs(540);

pub(super) struct RunOffer {
    pub(super) start: StartScheduleRun,
    reports: mpsc::Sender<ReportStep>,
}

struct ReportStep {
    outcome: ScheduleRunOutcome,
    reported: oneshot::Sender<()>,
}

impl RunOffer {
    pub(super) async fn report(&self, outcome: ScheduleRunOutcome) {
        let (reported, replied) = oneshot::channel();
        self.reports
            .send(ReportStep { outcome, reported })
            .await
            .unwrap();
        replied.await.unwrap();
    }

    pub(super) async fn wait_for_observation_end(&self) {
        self.reports.closed().await;
    }
}

struct ScriptedExecutor(mpsc::UnboundedSender<RunOffer>);

impl ScheduleRunExecutionPort for ScriptedExecutor {
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run> {
        Box::pin(async move {
            let (reports, mut commands) = mpsc::channel::<ReportStep>(1);
            self.0.send(RunOffer { start, reports }).unwrap();
            while let Some(step) = commands.recv().await {
                let terminal = match &step.outcome {
                    ScheduleRunOutcome::TurnAccepted { .. } => false,
                    ScheduleRunOutcome::TurnFinished {}
                    | ScheduleRunOutcome::TurnFailed { .. }
                    | ScheduleRunOutcome::StartFailed { .. } => true,
                };
                reporter.report(step.outcome).await;
                step.reported.send(()).unwrap();
                if terminal {
                    return;
                }
            }
        })
    }
}

pub(super) struct JoinedScheduleStack {
    pub(super) clock: Arc<ManualClock>,
    pub(super) client: CollaborationClient,
    pub(super) author: SessionRef,
    pub(super) shared_target: SessionRef,
    central: MachineLinkFixture,
    enrollment: String,
    renew_at: Timestamp,
    mac: RunningFixtureMac,
    starts: mpsc::UnboundedReceiver<RunOffer>,
    api: ServedCollaborationApi,
    _directory: tempfile::TempDir,
}

impl JoinedScheduleStack {
    pub(super) async fn start() -> Self {
        let clock = Arc::new(ManualClock::new(NOW.parse().unwrap()));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let (grant, enrollment) = oneshot::channel();
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            MAC,
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine| {
                let central = &central;
                async move {
                    let (enrollment, bearer) = central
                        .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-000000005301")
                        .await
                        .unwrap();
                    central
                        .allow_session_workspace(machine.as_str())
                        .await
                        .unwrap();
                    grant.send(enrollment.clone()).unwrap();
                    (
                        enrollment.parse().unwrap(),
                        SecretValue::new(bearer).unwrap(),
                    )
                }
            },
        )
        .await;
        let enrollment = enrollment.await.unwrap();
        let url = central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1);
        let (offered, starts) = mpsc::unbounded_channel();
        let mac = enrolled
            .start_with_events(
                DialAddress::test_loopback(&url).unwrap(),
                clock.clone(),
                Arc::new(SESSIONS),
                |events| events.with_schedule_run_executor(Arc::new(ScriptedExecutor(offered))),
            )
            .await;
        let caller = CallerSession::register(&central, &mac, &enrolled.address, AUTHOR).await;
        let shared_target =
            CallerSession::register(&central, &mac, &enrolled.address, OTHER_TARGET)
                .await
                .address;
        let author = caller.address.clone();
        let proof = Arc::new(IssuedProof {
            caller: caller.address,
            proof: caller.proof,
        });
        let admission = Arc::new(V0MessageAdmission::new(
            author.machine_id.clone(),
            Arc::new(SESSIONS),
        ));
        let schedules = ScheduleOperations::new(
            admission,
            Arc::new(ScheduleCoordinator::new(
                mac.system.central_calls(),
                proof,
                clock.clone(),
            )),
            clock.clone(),
        );
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let application = ApplicationFixture::new(
            "019f0000-0000-7000-8000-000000005302",
            "019f0000-0000-7000-8000-000000005303",
        )
        .unwrap()
        .build()
        .with_schedules(schedules);
        let api = ServedCollaborationApi::start(directory.path(), application).unwrap();
        let client = CollaborationClient::connect_fixture(
            api.directory(),
            "joined-schedule-stack",
            clock.clone(),
        )
        .await
        .unwrap();
        Self {
            renew_at: clock.utc_now() + RENEW_AFTER,
            clock,
            client,
            author,
            shared_target,
            central,
            enrollment,
            mac,
            starts,
            api,
            _directory: directory,
        }
    }

    pub(super) fn caller(&self) -> Option<SessionId> {
        Some(self.author.session_id.clone())
    }

    pub(super) fn create_arguments(
        &self,
        target: &SessionRef,
        ownership: ThreadOwnership,
        timing: TimingRule,
        ends_at: ScheduleEnd,
        timeout: u32,
        instruction: &str,
    ) -> ScheduleCreateArguments {
        ScheduleCreateArguments {
            caller_session_id: self.caller(),
            operation_id: None,
            target: target.clone(),
            thread_ownership: ownership,
            timing,
            ends_at,
            instruction: instruction.to_owned().try_into().unwrap(),
            run_timeout_seconds: Some(timeout.try_into().unwrap()),
        }
    }

    pub(super) async fn create(&self, arguments: ScheduleCreateArguments) -> ScheduleSummaryView {
        let result = self.client.schedule_create(arguments).await.unwrap();
        let ScheduleToolResult::Returned(ScheduleAnswer::Created { schedule, .. }) = result else {
            panic!("expected a created schedule: {result:?}");
        };
        *schedule
    }

    pub(super) async fn show(&self, id: &AutomationId) -> (ScheduleSummaryView, String) {
        let answer = self
            .client
            .schedule_show(ScheduleShowArguments {
                caller_session_id: self.caller(),
                schedule_id: id.clone(),
            })
            .await
            .unwrap();
        let ScheduleToolResult::Returned(ScheduleAnswer::Shown {
            schedule,
            instruction,
        }) = answer
        else {
            panic!("expected a schedule: {answer:?}");
        };
        (*schedule, instruction.as_str().to_owned())
    }

    pub(super) async fn list(&self, target: Option<SessionRef>) -> Vec<ScheduleSummaryView> {
        let answer = self
            .client
            .schedule_list(ScheduleListArguments {
                caller_session_id: self.caller(),
                state: None,
                target,
                creator: None,
                limit: Default::default(),
                after_schedule_id: None,
            })
            .await
            .unwrap();
        let ScheduleToolResult::Returned(ScheduleAnswer::Listed {
            schedules,
            next_after_schedule_id: None,
            ..
        }) = answer
        else {
            panic!("expected one full schedule page: {answer:?}");
        };
        schedules
    }

    pub(super) async fn runs(&self, schedule: &AutomationId) -> Vec<ScheduleRunSummaryView> {
        let answer = self
            .client
            .schedule_runs_list(ScheduleRunsListArguments {
                caller_session_id: self.caller(),
                schedule_id: Some(schedule.clone()),
                state: None,
                limit: Default::default(),
                after_run_id: None,
            })
            .await
            .unwrap();
        let ScheduleToolResult::Returned(ScheduleAnswer::RunsListed {
            runs,
            next_after_run_id: None,
            ..
        }) = answer
        else {
            panic!("expected one full run-log page: {answer:?}");
        };
        runs
    }

    pub(super) async fn run(&self, run_id: &ScheduleRunId) -> (ScheduleRunSummaryView, String) {
        let answer = self
            .client
            .schedule_run_show(ScheduleRunShowArguments {
                caller_session_id: self.caller(),
                run_id: run_id.clone(),
            })
            .await
            .unwrap();
        let ScheduleToolResult::Returned(ScheduleAnswer::RunShown {
            run,
            frozen_instruction,
        }) = answer
        else {
            panic!("expected one run: {answer:?}");
        };
        (*run, frozen_instruction.as_str().to_owned())
    }

    pub(super) async fn report_until_applying(
        &self,
        offer: &RunOffer,
        outcome: ScheduleRunOutcome,
    ) {
        let central = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .unwrap();
        let mut applying = central
            .runtime()
            .statement_host()
            .hold_before_approval_commit();
        offer.report(outcome).await;
        applying.until_held().await;
        // The report already owns the batch-order lock that the next typed read will take.
        applying.release();
    }

    pub(super) fn change(&self, id: &AutomationId) -> ScheduleChangeArguments {
        ScheduleChangeArguments {
            caller_session_id: self.caller(),
            operation_id: None,
            schedule_id: id.clone(),
        }
    }

    /// Exercise the actual routes over the same served socket used by the typed client.
    pub(super) async fn assert_create_only_on_coordination(
        &self,
        arguments: &ScheduleCreateArguments,
    ) {
        let socket = self
            .api
            .directory()
            .join(ApiSocketPath::ServiceSocket.file_name());
        let client = reqwest::Client::builder()
            .unix_socket(socket)
            .no_proxy()
            .build()
            .unwrap();
        for endpoint in [McpEndpoint::Session, McpEndpoint::Workspace] {
            let request = client
                .post(format!("http://localhost{}", endpoint.path()))
                .header("accept", "application/json, text/event-stream")
                .header("content-type", "application/json")
                .header("mcp-protocol-version", "2025-11-25")
                .body(
                    json!({"jsonrpc":"2.0","id":7,"method":"tools/call",
                    "params":{"name":"schedule_create","arguments":arguments}})
                    .to_string(),
                );
            let response =
                router_clock::timeout(self.clock.as_ref(), Duration::from_secs(10), async {
                    request.send().await?.text().await
                })
                .await
                .unwrap()
                .unwrap();
            let encoded = response
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .unwrap_or(response.as_str());
            let reply: Value = serde_json::from_str(encoded).unwrap();
            assert_eq!(reply.get("id").and_then(Value::as_i64), Some(7));
            assert_eq!(
                reply.pointer("/error/code").and_then(Value::as_i64),
                Some(-32602),
                "{endpoint:?}: {reply}"
            );
            assert_eq!(
                reply.pointer("/error/message").and_then(Value::as_str),
                Some("tool not found"),
                "{endpoint:?}: {reply}"
            );
        }
    }

    pub(super) async fn start_run(&mut self, at: Timestamp, schedule: &AutomationId) -> RunOffer {
        self.start_run_sampled(at, at, schedule).await
    }

    pub(super) async fn start_run_sampled(
        &mut self,
        mark: Timestamp,
        sampled_at: Timestamp,
        schedule: &AutomationId,
    ) -> RunOffer {
        self.renew_before(sampled_at).await;
        let mut alarm = std::pin::pin!(drive_alarm(&self.central, &self.clock, mark, sampled_at));
        let offered = tokio::select! {
            offered = self.starts.recv() => {
                alarm.await;
                offered.unwrap()
            },
            () = &mut alarm => {
                assert!(self.runs(schedule).await.iter().any(|run| run.state() == ScheduleRunStateKind::Starting),
                    "the alarm completed without dispatching a start");
                self.starts.recv().await.unwrap()
            }
        };
        assert_eq!(&offered.start.schedule_id, schedule);
        assert_eq!(offered.start.machine_id, self.author.machine_id);
        assert!(bool::from(offered.start.open_if_unloaded));
        offered
    }

    pub(super) async fn start_concurrent_runs(
        &mut self,
        at: Timestamp,
        count: usize,
    ) -> Vec<RunOffer> {
        self.renew_before(at).await;
        let mut alarm = std::pin::pin!(drive_alarm(&self.central, &self.clock, at, at));
        let mut alarm_done = false;
        let mut offers = Vec::with_capacity(count);
        while offers.len() < count {
            if alarm_done {
                offers.push(self.starts.recv().await.unwrap());
            } else {
                tokio::select! {
                    offered = self.starts.recv() => offers.push(offered.unwrap()),
                    () = &mut alarm => alarm_done = true,
                }
            }
        }
        if !alarm_done {
            alarm.await;
        }
        offers
    }

    pub(super) async fn drive_without_start(&mut self, at: Timestamp) {
        self.renew_before(at).await;
        tokio::select! {
            () = drive_alarm(&self.central, &self.clock, at, at) => {},
            offer = self.starts.recv() => panic!("unexpected run start: {:?}", offer.map(|offer| offer.start.run_id)),
        }
        self.assert_no_offer();
    }

    pub(super) async fn quiet_to(&mut self, at: Timestamp) {
        self.assert_alarm_after(at).await;
        self.renew_before(at).await;
        self.clock.advance_to(sync_time(at)).unwrap();
        self.list(None).await;
        self.assert_alarm_after(at).await;
        self.assert_no_offer();
    }

    async fn assert_alarm_after(&self, through: Timestamp) {
        let central = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .unwrap();
        let armed = central
            .runtime()
            .statement_host()
            .published_alarm()
            .unwrap();
        assert!(
            armed.is_none_or(|at| at > through),
            "unexpected alarm before {through}: {armed:?}"
        );
    }

    pub(super) async fn assert_alarm(&self, expected: Option<Timestamp>) {
        let central = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .unwrap();
        assert_eq!(
            central
                .runtime()
                .statement_host()
                .published_alarm()
                .unwrap(),
            expected
        );
    }

    fn assert_no_offer(&mut self) {
        assert!(matches!(
            self.starts.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    }

    async fn renew_before(&mut self, target: Timestamp) {
        if target < self.renew_at {
            return;
        }
        let renew_at = self.renew_at;
        let seed_at = renew_at - Duration::from_secs(1);
        let central = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .unwrap();
        let armed = central
            .runtime()
            .statement_host()
            .published_alarm()
            .unwrap();
        assert!(
            armed.is_none_or(|alarm| alarm > renew_at),
            "renew between alarm marks"
        );
        self.clock.advance_to(sync_time(seed_at)).unwrap();
        let bearer = self
            .central
            .grant_machine_token(self.author.machine_id.as_str(), &self.enrollment)
            .await
            .unwrap();
        self.mac.refresh.renew(SecretValue::new(bearer).unwrap());
        let mut renewal = self.central.hold_next_machine_renewal().await.unwrap();
        self.clock.advance_to(sync_time(renew_at)).unwrap();
        renewal.until_held().await;
        renewal.release();
        // A later authenticated request and its reply cross behind renewal on the same socket.
        self.list(None).await;
        self.renew_at = seed_at + RENEW_AFTER;
        assert!(
            target < self.renew_at,
            "fixture advances by at most one renewal interval"
        );
    }

    /// The Mac's own SQLite file.
    pub(super) fn machine_database(&self) -> std::path::PathBuf {
        self.central
            .root_path()
            .join(MAC)
            .join(switchboard_message_system::MACHINE_LOCAL_DATABASE)
    }

    /// Stops the Mac and says how many of its runs Central still had as "running" by then. The
    /// clock stands still until Central has them all, so no deadline of the stop can pass and
    /// nothing that waits for the clock can help.
    pub(super) async fn stop_mac(self) -> (CentralAlone, u64) {
        self.api.stop().await.unwrap();
        let central = CentralAlone(self.central);
        let stop_checkpoint = self.clock.wait_checkpoint();
        // Matches `STOP_BUDGET` in `schedule_run_driver.rs` (4 s), inside `STOP_BUDGETS.driver` (5 s).
        let schedule_stop_budget = Duration::from_secs(4);
        let schedule_stop_deadline = self.clock.monotonic_now().after(schedule_stop_budget);
        let closing = tokio::spawn(self.mac.system.close());
        let mut running = central.runs_running().await;
        for _ in 0..200_000 {
            if running == 0 || closing.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
            running = central.runs_running().await;
        }
        // Only the schedule driver's stop waits on the clock (for its 4 s `STOP_BUDGET`). While
        // that wait is still active, `UnitPiece::Driver` cannot have joined yet, so no later stop
        // stage (custody, settings, lease adapter, enrollment store) has started its budget. Jump
        // once by exactly `STOP_BUDGET` if that wait is active, then leave the clock still while
        // `closing` finishes every remaining stage.
        let schedule_driver_waiting = self
            .clock
            .wait_registrations_since(stop_checkpoint)
            .into_iter()
            .any(|wait| !wait.dropped && wait.deadline == schedule_stop_deadline);
        if schedule_driver_waiting {
            self.clock.advance(schedule_stop_budget).unwrap();
        }
        eprintln!(
            "waiting for the Mac to finish stopping (runs_running={running}, \
             schedule_driver_waiting={schedule_driver_waiting}); clock will not advance further"
        );
        assert_eq!(closing.await.unwrap(), CloseReport::Closed);
        assert!(
            self.clock
                .wait_registrations_since(stop_checkpoint)
                .into_iter()
                .any(|wait| wait.deadline == schedule_stop_deadline),
            "expected a wait at {schedule_stop_deadline:?} matching STOP_BUDGET \
             ({schedule_stop_budget:?}) in schedule_run_driver.rs"
        );
        (central, running)
    }

    pub(super) async fn close(self) {
        self.api.stop().await.unwrap();
        assert_eq!(self.mac.system.close().await, CloseReport::Closed);
        self.central.close().await.unwrap();
    }
}

/// Central after its Mac has stopped.
pub(super) struct CentralAlone(MachineLinkFixture);

impl CentralAlone {
    async fn runs_running(&self) -> u64 {
        let central = self.0.host.central(&self.0.organization_id).await.unwrap();
        let rows = central
            .runtime()
            .statement_host()
            .read(central_storage::Statement {
                sql: "SELECT run_id FROM automation_schedule_runs WHERE state = ?",
                args: vec![central_storage::SqlValue::Text("running".to_owned())],
            })
            .await
            .unwrap()
            .rows;
        rows.len().try_into().unwrap()
    }

    pub(super) async fn close(self) {
        self.0.close().await.unwrap();
    }
}

fn sync_time(at: Timestamp) -> SyncTime {
    SyncTime::from_unix_millis(at.timestamp_millis())
}

async fn drive_alarm(
    central: &MachineLinkFixture,
    clock: &ManualClock,
    at: Timestamp,
    sampled_at: Timestamp,
) {
    let owner = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let runtime = owner.runtime();
    assert_eq!(
        runtime.statement_host().published_alarm().unwrap(),
        Some(at)
    );
    let completed = runtime.alarm_completion_count();
    let failed = runtime.alarm_failures().len();
    let mut alarm = central.hold_next_alarm().await.unwrap();
    clock.advance_to(sync_time(sampled_at)).unwrap();
    alarm.until_held().await;
    // Central samples the selected time once the alarm can enter the engine.
    alarm.release();
    tokio::select! {
        () = runtime.until_alarm_completed(completed + 1) => {},
        () = runtime.until_alarm_failed(failed + 1) => panic!("Central alarm failed: {:?}", runtime.alarm_failures()),
    }
}

#[path = "maintenance_cases.rs"]
mod maintenance_cases;
