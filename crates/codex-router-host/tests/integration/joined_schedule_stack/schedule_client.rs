use super::*;
impl JoinedScheduleStack {
    pub(in super::super) fn caller(&self) -> Option<SessionId> {
        Some(self.author.session_id.clone())
    }

    pub(in super::super) fn create_arguments(
        &self,
        target: &SessionRef,
        ownership: ThreadOwnership,
        timing: TimingRule,
        ends_at: ScheduleEnd,
        timeout: u32,
        instruction: &str,
    ) -> ScheduleCreateArguments {
        ScheduleCreateArguments {
            instruction_template_id: None,
            instruction_revision: None,
            catch_up_on_reconnect: false,
            run_session_mode: None,
            fresh_launch: None,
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

    pub(in super::super) async fn create(
        &self,
        arguments: ScheduleCreateArguments,
    ) -> ScheduleSummaryView {
        let result = self.client.schedule_create(arguments).await.unwrap();
        let ScheduleToolResult::Returned(ScheduleAnswer::Created { schedule, .. }) = result else {
            panic!("expected a created schedule: {result:?}");
        };
        *schedule
    }

    pub(in super::super) async fn show(&self, id: &AutomationId) -> (ScheduleSummaryView, String) {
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

    pub(in super::super) async fn list(
        &self,
        target: Option<SessionRef>,
    ) -> Vec<ScheduleSummaryView> {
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

    pub(in super::super) async fn runs(
        &self,
        schedule: &AutomationId,
    ) -> Vec<ScheduleRunSummaryView> {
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

    pub(in super::super) async fn run(
        &self,
        run_id: &ScheduleRunId,
    ) -> (ScheduleRunSummaryView, String) {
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

    pub(in super::super) async fn report_until_applying(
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

    pub(in super::super) fn change(&self, id: &AutomationId) -> ScheduleChangeArguments {
        ScheduleChangeArguments {
            caller_session_id: self.caller(),
            operation_id: None,
            schedule_id: id.clone(),
        }
    }
}
