//! The Tokio host's `ApprovalLinkFixture`: one production link fixture plus the
//! pause holds the shared approval scenarios arm and release.

use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

use central_link_protocol::{DataFrame, LinkFrame, approval_rpc::ApprovalHolderTarget};
use central_storage::Statement;
use collaboration_central_conformance::ConformanceResult as Result;
use collaboration_central_conformance::approval_link_scenarios::{
    ApprovalLinkFixture, ROUTER_RUN, receive_frame,
};
use fleet_runtime::PausePoint;
use reqwest_websocket::{RequestBuilderExt, WebSocket};
use router_clock::ClockNow;

use super::super::fixture::{Fixture, INSTALLATION};
use super::super::receipt_frames::{EnrollmentAtApply, stored_ending_batch};
use super::{approval_login_settlement, fixture_decision};

pub(super) struct NativeApprovalFixture {
    pub(super) link: Fixture,
    pub(super) before_alarm: Cell<u64>,
    pub(super) delivery_answer: RefCell<Option<fleet_runtime::HeldPause>>,
    pub(super) before_write: RefCell<Option<fleet_runtime::HeldPause>>,
    pub(super) notice_recovery: RefCell<Option<fleet_runtime::HeldPause>>,
}

impl ApprovalLinkFixture for NativeApprovalFixture {
    fn now_seconds(&self) -> i64 {
        self.link.clock.utc_now().timestamp()
    }

    fn target(&self) -> Result<ApprovalHolderTarget> {
        Ok(ApprovalHolderTarget {
            organization_id: self.link.organization_id.clone(),
            machine_id: INSTALLATION.parse()?,
            enrollment_id: self.link.enrollment_id.clone(),
            router_run: ROUTER_RUN.parse()?,
        })
    }

    async fn connect_with_reader(
        &self,
        reader: Option<central_link_protocol::MacVocabulary>,
    ) -> Result<WebSocket> {
        let token = self.refresh().await?;
        let mut request = self
            .link
            .client()?
            .get(self.link.url(self.link.organization_id.as_str()))
            .bearer_auth(token);
        if let Some(vocabulary) = reader {
            request = request.header(
                central_link_protocol::MAC_VOCABULARY_HEADER,
                vocabulary.header_value(),
            );
        }
        let mut socket = request.upgrade().send().await?.into_websocket().await?;
        if !matches!(
            receive_frame(&mut socket).await?,
            LinkFrame::Data(DataFrame::Welcome { .. })
        ) {
            return Err("missing welcomed socket".into());
        }
        Ok(socket)
    }

    async fn set_wall_seconds(&self, seconds: i64) -> Result<()> {
        let time = self.link.clock.utc_now();
        self.link
            .clock
            .set_utc(time + chrono::Duration::seconds(seconds - time.timestamp()));
        Ok(())
    }

    async fn set_wall_millis(&self, millis: i64) -> Result<()> {
        self.link.clock.set_utc(
            chrono::DateTime::from_timestamp_millis(millis).ok_or("fixture milliseconds")?,
        );
        Ok(())
    }

    async fn fixture_write(&self, statement: Statement) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let result = owner
            .runtime()
            .statement_host()
            .run_batch(central_storage::StatementBatch {
                statements: vec![central_storage::GuardedStatement {
                    statement,
                    expect: central_storage::RowExpectation::Exactly(1),
                }],
                alarm: central_storage::AlarmUpdate::Unchanged,
            })
            .await?;
        if !matches!(result, central_storage::BatchOutcome::Applied { .. }) {
            return Err("approval fixture update failed".into());
        }
        Ok(())
    }

    async fn read(&self, statement: Statement) -> Result<central_storage::ReadOutcome> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        Ok(owner.runtime().statement_host().read(statement).await?)
    }

    async fn advance(&self, seconds: u64) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        self.before_alarm
            .set(owner.runtime().alarm_completion_count());
        self.link.clock.advance(Duration::from_secs(seconds))?;
        Ok(())
    }

    async fn refresh(&self) -> Result<String> {
        self.link.mint_machine_token().await
    }

    async fn observe_approval_passes(
        &self,
        seconds: u64,
        mut inspect: impl AsyncFnMut(usize) -> Result<()>,
    ) -> Result<()> {
        let runtime = self.link.host.central(&self.link.organization_id).await?;
        let mut holds = Vec::new();
        for pass in ["1", "2"] {
            holds.push(
                runtime
                    .runtime()
                    .pause_points()
                    .hold_engine(PausePoint::BeforeDueContinuation, pass),
            );
        }
        self.advance(seconds).await?;
        let drive = self.observe_due_alarm();
        tokio::pin!(drive);
        for (index, mut hold) in holds.into_iter().enumerate() {
            tokio::select! {
                result=&mut drive=>{ result?;return Err("approval drive returned before both passes".into()); }
                ()=hold.until_held()=>{}
            }
            let observed = inspect(index + 1).await;
            hold.release();
            observed?;
        }
        drive.await
    }

    async fn observe_due_alarm(&self) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        owner
            .runtime()
            .until_alarm_completed(self.before_alarm.get() + 1)
            .await;
        Ok(())
    }

    async fn arm_notice_recovery(&self) -> Result<()> {
        let runtime = self.link.host.central(&self.link.organization_id).await?;
        let hold = runtime
            .runtime()
            .pause_points()
            .hold_central(PausePoint::AfterApprovalNoticeRecovery);
        self.notice_recovery.replace(Some(hold));
        Ok(())
    }

    async fn await_notice_recovery(&self) -> Result<()> {
        let mut hold = self
            .notice_recovery
            .take()
            .ok_or("notice recovery pause is not armed")?;
        hold.until_held().await;
        hold.release();
        Ok(())
    }

    async fn fail_next_applying_write(&self) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        owner
            .runtime()
            .statement_host()
            .fail_next_approval_after_write();
        Ok(())
    }

    async fn decide_provider_approval(
        &self,
        request_id: &workspace_ids::ApprovalRequestId,
    ) -> Result<()> {
        let decision = fixture_decision(request_id)?;
        Ok(self
            .link
            .host
            .fixture_decide_approval(&self.link.organization_id, decision)
            .await?)
    }

    async fn hold_delivery_before_write(&self) -> Result<()> {
        let runtime = self.link.host.central(&self.link.organization_id).await?;
        let held = runtime
            .runtime()
            .pause_points()
            .hold_central(PausePoint::BeforeApprovalEndingEnqueue);
        self.before_write.replace(Some(held));
        Ok(())
    }

    async fn wait_delivery_before_write(&self) -> Result<()> {
        let mut held = self
            .before_write
            .take()
            .ok_or("approval send was not held")?;
        held.until_held().await;
        self.before_write.replace(Some(held));
        Ok(())
    }

    async fn release_delivery_before_write(&self) -> Result<()> {
        self.before_write
            .take()
            .ok_or("approval send was not held")?
            .release();
        Ok(())
    }

    async fn hold_delivery_answer(&self) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let held = owner
            .runtime()
            .pause_points()
            .hold_central(PausePoint::ApprovalEndingAnswerApplied);
        self.delivery_answer.replace(Some(held));
        Ok(())
    }

    async fn observe_delivery_answer(&self) -> Result<()> {
        let mut held = self
            .delivery_answer
            .take()
            .ok_or("delivery-answer pause was not armed")?;
        held.until_held().await;
        held.release();
        Ok(())
    }

    async fn end_enrollment_through_login(
        &self,
        event: collaboration_central_conformance::approval_link_scenarios::EnrollmentLoginEnd,
    ) -> Result<()> {
        approval_login_settlement::settle_enrollment(self, event).await
    }

    async fn end_enrollment(&self) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let ended = stored_ending_batch(
            INSTALLATION,
            self.link.enrollment_id.as_str(),
            EnrollmentAtApply::OwnerRevoked
                .stored_end_reason()
                .ok_or("revoke end reason")?,
        )?;
        if !matches!(
            owner.runtime().statement_host().run_batch(ended).await?,
            central_storage::BatchOutcome::Applied { .. }
        ) {
            return Err("approval fixture enrollment did not end".into());
        }
        Ok(())
    }
}
