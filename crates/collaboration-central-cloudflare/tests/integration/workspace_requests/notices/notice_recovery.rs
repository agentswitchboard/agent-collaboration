use super::super::engine_v2_support as engine;
use super::*;
use central_storage::{
    AlarmPublicationFailure, AlarmUpdate, BatchOutcome, EngineAlarmPlan, RowExpectation,
    StatementBatch, StoreFailure,
};
use collaboration_central_conformance::notice_recovery::{self as scenario, NoticeHost};
use fleet_runtime::NoticeRead;

impl NoticeHost for Fixture {
    fn workspace(&self) -> &m::WorkspaceId {
        &self.workspace
    }
    fn now(&self) -> m::Timestamp {
        engine::now(self)
    }
    async fn thread_pair(&self) -> (m::ThreadId, m::ThreadId) {
        let area = self.area(9900).await;
        (
            self.thread(9901, area.clone()).await,
            self.thread(9902, area).await,
        )
    }
    async fn bind(&self, name: &str) -> m::ActorIdentityId {
        let mut address = session(&self.caller);
        address.session_id = name.parse().unwrap();
        self.bind_fixture_session(address, &self.workspace).await.1
    }
    async fn post(&self, thread: &m::ThreadId, request: u32) -> u64 {
        let reply = self.call(request, post(thread, vec![])).await;
        let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created { position, .. }) = reply.result
        else {
            panic!("post refused: {reply:?}")
        };
        position.get()
    }
    async fn post_observing_first_page(
        &self,
        thread: &m::ThreadId,
        request: u32,
        check: impl AsyncFnOnce(),
    ) -> u64 {
        let runtime = engine::runtime(self).await;
        let pause = serde_json::json!({"workspace":self.workspace,"point":"afterDrainCommit"});
        assert!(runtime.control::<bool>("hold", &pause).await.unwrap());
        let posting = self.post(thread, request);
        tokio::pin!(posting);
        tokio::select! {
            _ = &mut posting => panic!("post returned without committing the first page"),
            result = runtime.control::<bool>("until-held", &pause) => assert!(result.unwrap()),
        }
        check().await;
        assert!(runtime.control::<bool>("release", &pause).await.unwrap());
        posting.await
    }
    async fn rows(&self, sql: &'static str, args: Vec<SqlValue>) -> Vec<Vec<SqlValue>> {
        engine::rows(&engine::runtime(self).await, sql, args).await
    }
    async fn central(&self, sql: &'static str, args: Vec<SqlValue>) {
        engine::raw(&engine::runtime(self).await, sql, args).await;
    }
    async fn workspace_write(&self, sql: &'static str, args: Vec<SqlValue>, expected: u64) {
        self.workspace_execute(sql, args, RowExpectation::Exactly(expected))
            .await;
    }
    async fn reject_commit(&self) {
        let runtime = engine::runtime(self).await;
        runtime
            .inject_engine_commit_fault(fleet_runtime::EngineCommitFault {
                key: collaboration_central_core::engine_probe::InstanceKey(
                    self.workspace.to_string(),
                ),
                kind: fleet_runtime::EngineCommitFaultKind::GuardFailed,
            })
            .await;
    }
    async fn drain(&self) -> Result<(u64, usize, usize), StoreFailure> {
        let result = engine::runtime(self)
            .await
            .drain_workspace(&self.workspace)
            .await?;
        Ok((
            result.through.get(),
            result.window_items_added,
            result.skipped_recipients,
        ))
    }
    async fn fire(&self, at: m::Timestamp) {
        engine::set_now(self, at);
        engine::runtime(self).await.after_event().await.unwrap();
    }
    async fn rearm(&self, at: m::Timestamp) {
        let runtime = engine::runtime(self).await;
        engine::seed_workspace_drain(&runtime, &self.workspace, at).await;
        let result = runtime
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![],
                alarm: AlarmUpdate::Engine(EngineAlarmPlan::Recompute),
            })
            .await
            .unwrap();
        assert!(matches!(result, BatchOutcome::Applied { .. }), "{result:?}");
    }
    async fn alarm(&self) -> Option<i64> {
        engine::alarm_ms(&engine::runtime(self).await).await
    }
    async fn advance_idle_to(&self, at: m::Timestamp) {
        let runtime = engine::runtime(self).await;
        engine::set_now(self, at);
        assert!(runtime.dispatch_due_alarm().await.unwrap().is_none());
    }
    async fn dispatch(&self, at: m::Timestamp) {
        let runtime = engine::runtime(self).await;
        engine::set_now(self, at);
        assert!(runtime.dispatch_due_alarm().await.unwrap().is_some());
    }
    async fn counters(&self) -> (u64, u64, u64) {
        let runtime = engine::runtime(self).await;
        let (reads, writes): (u64, u64) = runtime.control("notice-row-counts", &()).await.unwrap();
        (
            runtime.legacy_unit_invocations().await.drains,
            reads,
            writes,
        )
    }
}

#[tokio::test]
async fn notice_recovery_across_threads() {
    let f = Fixture::new().await;
    scenario::across_threads(&f).await.unwrap();
    f.host.close().await;
}

#[tokio::test]
async fn recipient_read_failures_leave_no_partial_plan_and_retry() {
    let f = Fixture::new().await;
    let before = scenario::prepare_failed_read(&f).await.unwrap();
    let runtime = engine::runtime(&f).await;
    for point in [
        NoticeRead::Identity,
        NoticeRead::Admission,
        NoticeRead::Cadence,
    ] {
        for failure in [
            StoreFailure::Unavailable,
            StoreFailure::AnswerLost,
            StoreFailure::AlarmUnpublishable {
                reason: AlarmPublicationFailure::ClockUnavailable,
            },
        ] {
            assert!(
                runtime
                    .control::<bool>("notice-read-fault", &(point, &failure))
                    .await
                    .unwrap()
            );
            scenario::check_failed_read(&f, before, failure)
                .await
                .unwrap();
        }
    }
    scenario::retry_read(&f, before).await.unwrap();
    f.host.close().await;
}

#[tokio::test]
async fn failing_workspace_recovers_on_its_own_alarm_in_three_pages() {
    let f = Fixture::new().await;
    scenario::idle_hour(&f, false).await.unwrap();
    f.host.close().await;
}

#[tokio::test]
async fn same_backlog_with_epoch_cutoff() {
    let f = Fixture::new().await;
    let runtime = engine::runtime(&f).await;
    let epoch = m::Timestamp::from_timestamp(0, 0).unwrap();
    assert!(
        runtime
            .control::<bool>("notice-cutoff", &epoch)
            .await
            .unwrap()
    );
    scenario::idle_hour(&f, true).await.unwrap();
    f.host.close().await;
}

#[tokio::test]
async fn an_ordinary_post_restarts_a_waiting_workspace_without_a_timer_entry() {
    let f = Fixture::new_capturing_logs().await;
    scenario::waiting_without_timer(&f).await.unwrap();
    f.host.close().await;

    let logs = f.host.captured_logs();
    let warnings: Vec<_> = logs
        .iter()
        .filter_map(|line| {
            line.split_once("workspace notice skips ")
                .map(|(_, fields)| fields.trim())
        })
        .collect();
    let expected = scenario::WAITING_PAGE_SKIPS.map(|(expired, unresolved)| {
        format!(
            "workspace={} unresolved={unresolved} unreadable=0 expired={expired}",
            f.workspace
        )
    });
    assert_eq!(warnings, expected);
}

#[tokio::test]
async fn retired_workspace_stays_stopped_on_alarm_and_write() {
    let f = Fixture::new().await;
    scenario::retired_workspace(&f).await.unwrap();
    f.host.close().await;
}

#[tokio::test]
async fn old_missing_sources_are_skipped_but_old_cancellations_retract_queued_mail() {
    for action in ["left", "notificationsOff", "resolved"] {
        let f = Fixture::new().await;
        scenario::old_changes_and_cancellation(&f, action)
            .await
            .unwrap();
        f.host.close().await;
    }
}

#[tokio::test]
async fn only_committed_skips_warn_and_only_eligible_recent_recipients_receive_mail() {
    let f = Fixture::new_capturing_logs().await;
    scenario::mixed_recipients(&f).await.unwrap();
    f.host.close().await;
    let warnings: Vec<_> = f
        .host
        .captured_logs()
        .into_iter()
        .filter(|line| line.contains("workspace notice skips"))
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let (_, fields) = warnings[0].split_once("workspace notice skips ").unwrap();
    assert_eq!(
        fields.trim(),
        format!(
            "workspace={} unresolved=3 unreadable=3 expired=1",
            f.workspace
        )
    );
}

#[tokio::test]
async fn full_recent_page_with_eight_live_members_and_one_missing() {
    let f = Fixture::new().await;
    scenario::recent_page(&f).await.unwrap();
    f.host.close().await;
}

#[hegel::test(test_cases = 15)]
fn every_recent_change_reaches_exactly_the_eligible_members_across_pages(case: hegel::TestCase) {
    use hegel::generators as gs;
    use scenario::Membership;
    let size = case.draw(gs::integers::<u32>().min_value(0).max_value(6));
    let members: Vec<_> = (0..size)
        .map(
            |_| match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
                0 => Membership::Eligible,
                1 => Membership::Missing,
                _ => Membership::Unreadable,
            },
        )
        .collect();
    let changes = case.draw(gs::integers::<u32>().min_value(2).max_value(8));
    let ages: Vec<_> = (0..changes)
        .map(|_| case.draw(gs::integers::<i64>().min_value(0).max_value(172_800_000)))
        .collect();
    let cut = case.draw(gs::integers::<u32>().min_value(0).max_value(changes));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let f = Fixture::new().await;
            scenario::generated_pages(&f, &members, &ages, cut)
                .await
                .unwrap();
            f.host.close().await;
        });
}

#[tokio::test]
async fn a_stopped_workspace_does_not_delay_another_workspaces_notice() {
    let f = Fixture::new().await;
    let (thread, _) = f.thread_pair().await;
    let (_, actor) = joined_observer(&f, &thread).await;
    let created = call(
        &f.host,
        &f.caller,
        None,
        9920,
        m::WorkspaceOperation::CreateWorkspace {
            name: name("Stopped workspace"),
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::WorkspaceCreated { workspace }) =
        created.result
    else {
        panic!("second workspace")
    };
    let other = workspace.workspace_id;
    let runtime = engine::runtime(&f).await;
    f.post(&thread, 9921).await;
    let window = f
        .rows(
            "SELECT due_at FROM mail_notification_windows WHERE recipient_actor=?",
            vec![text(&actor)],
        )
        .await;
    let SqlValue::Text(due) = &window[0][0] else {
        panic!("no deadline")
    };
    let due: m::Timestamp = due.parse().unwrap();
    engine::seed_workspace_drain(&runtime, &other, due).await;
    engine::raw(
        &runtime,
        "UPDATE mail_workspace_drains SET drained_through_position='bad' WHERE workspace_id=?",
        vec![text(&other)],
    )
    .await;
    f.fire(due).await;
    assert_eq!(
        engine::record(&runtime, "workspace_drain", other.as_str()).await[0][0],
        text("failing")
    );
    assert_eq!(f.rows("SELECT state,created_at FROM mail_messages WHERE recipient_actor=? AND message_kind='notice'",vec![text(&actor)]).await,[[text("queued"),engine::stamp(due)]]);
    f.host.close().await;
}
