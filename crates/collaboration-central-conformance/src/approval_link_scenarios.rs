//! Socket oracle shared by the two production-composition integration suites.
use crate::ConformanceResult as Result;
pub use crate::approval_seed::{
    bound_provider, provider_ask, seeded_allow, seeded_decided, seeded_option,
};
use approval_request_protocol::{
    DeliverEndingReply, DeliverEndingRequest, Raise, RaiseReceipt, RaiseReply, RegisterRunReply,
    RegisterRunRequest, RouterRunId, StopReceiptEnding, StopReply, StopRequest,
};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LinkCallRefusal, LinkFrame, MacCall, MacLinkRpc,
    TokenRenewalResult, TypedCallResult,
    approval_rpc::{
        ApprovalHolderTarget, ApprovalServiceTarget, DeliverEndingRpc, RaiseApprovalRpc,
        RegisterRunRpc, StopApprovalRpc,
    },
};
use central_storage::{ReadOutcome, SqlValue, Statement};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use reqwest_websocket::{CloseCode, WebSocket};
use std::future::Future;

pub const ROUTER_RUN: &str = "019f0000-0000-7000-8000-000000005410";
pub const FIXTURE_DECIDER: &str = "019f0000-0000-7000-8000-000000005413";
pub const FIXTURE_DECISION_OPERATION: &str = "019f0000-0000-7000-8000-000000005414";
const CORRELATION: &str = "019f0000-0000-7000-8000-000000005412";

#[derive(Clone, Copy)]
pub enum EnrollmentLoginEnd {
    Revoke,
    Supersede,
    Idle,
}

pub trait ApprovalLinkFixture {
    fn target(&self) -> Result<ApprovalHolderTarget>;
    fn now_seconds(&self) -> i64;
    fn reopen_after_clock_rollback(&self) -> impl Future<Output = Result<()>> {
        async { Ok(()) }
    }
    fn set_wall_seconds(&self, seconds: i64) -> impl Future<Output = Result<()>>;
    fn set_wall_millis(&self, millis: i64) -> impl Future<Output = Result<()>>;
    fn connect_without_capabilities(&self) -> impl Future<Output = Result<WebSocket>> {
        self.connect_with_reader(None)
    }
    fn connect_with_reader(
        &self,
        reader: Option<central_link_protocol::MacVocabulary>,
    ) -> impl Future<Output = Result<WebSocket>>;
    fn connect(&self) -> impl Future<Output = Result<WebSocket>> {
        async {
            let mut socket = self.connect_without_capabilities().await?;
            announce_mac_calls(
                &mut socket,
                vec![
                    central_link_protocol::MacCallKind::DeliverEnding,
                    central_link_protocol::MacCallKind::ApprovalNotice,
                ],
            )
            .await?;
            Ok(socket)
        }
    }
    fn read(&self, statement: Statement) -> impl Future<Output = Result<ReadOutcome>>;
    fn advance(&self, seconds: u64) -> impl Future<Output = Result<()>>;
    fn refresh(&self) -> impl Future<Output = Result<String>>;
    fn observe_due_alarm(&self) -> impl Future<Output = Result<()>>;
    /// Hold each pass at the same injected time, after commits but before
    /// the owner's next discovery or final publication.
    fn observe_approval_passes(
        &self,
        seconds: u64,
        inspect: impl AsyncFnMut(usize) -> Result<()>,
    ) -> impl Future<Output = Result<()>>;
    fn fail_next_applying_write(&self) -> impl Future<Output = Result<()>>;
    fn arm_notice_recovery(&self) -> impl Future<Output = Result<()>>;
    fn await_notice_recovery(&self) -> impl Future<Output = Result<()>>;
    fn fixture_write(&self, statement: Statement) -> impl Future<Output = Result<()>>;
    fn decide_provider_approval(
        &self,
        request_id: &workspace_ids::ApprovalRequestId,
    ) -> impl Future<Output = Result<()>>;
    fn hold_delivery_before_write(&self) -> impl Future<Output = Result<()>>;
    fn wait_delivery_before_write(&self) -> impl Future<Output = Result<()>>;
    fn release_delivery_before_write(&self) -> impl Future<Output = Result<()>>;
    fn end_enrollment(&self) -> impl Future<Output = Result<()>>;
    fn end_enrollment_through_login(
        &self,
        event: EnrollmentLoginEnd,
    ) -> impl Future<Output = Result<()>>;
    fn hold_delivery_answer(&self) -> impl Future<Output = Result<()>>;
    fn observe_delivery_answer(&self) -> impl Future<Output = Result<()>>;
}

pub async fn registered_stop_and_replay(fixture: &impl ApprovalLinkFixture) -> Result<()> {
    let target = fixture.target()?;
    let mut socket = fixture.connect().await?;
    let run = &target.router_run;
    assert_eq!(
        register_run(&mut socket, &target.organization_id, run).await?,
        RegisterRunReply::Registered {}
    );
    let provider = bound_provider(&mut socket, &target.organization_id).await?;
    let request = provider_ask(run, &provider, 0)?;
    let received =
        require_receipt(raise(&mut socket, &target.organization_id, request.clone()).await?)?;
    let repeated =
        require_receipt(raise(&mut socket, &target.organization_id, request.clone()).await?)?;
    assert_eq!(received, repeated);
    assert_eq!(
        read_request(fixture, &request).await?,
        [text("waiting"), SqlValue::Null]
    );

    let stopped = stop(
        &mut socket,
        &target.organization_id,
        stop_request(&request)?,
    )
    .await?;
    assert!(matches!(
        stopped,
        TypedCallResult::Answered {
            reply: StopReply::Stands {
                ending: StopReceiptEnding::Cancelled { .. }
            }
        }
    ));
    assert_eq!(
        read_request(fixture, &request).await?,
        [text("ended"), text("closed_without_receipt")]
    );
    // The next frame must answer Ping. A Stop must never offer its own ending.
    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

#[derive(Clone, Copy)]
pub enum DeadlineDelivery {
    Connected,
    RecoverAfterReconnect,
    StopOwedAtCapacity,
}

pub async fn approval_deadline_delivery(
    fixture: &impl ApprovalLinkFixture,
    scenario: DeadlineDelivery,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let capacity = matches!(scenario, DeadlineDelivery::StopOwedAtCapacity);
    if capacity {
        let remaining = u64::try_from((-fixture.now_seconds()).rem_euclid(300))?;
        if remaining != 0 {
            fixture.advance(remaining).await?;
        }
    }
    let mut socket = fixture.connect().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let provider = bound_provider(&mut socket, organization).await?;
    let first = provider_ask(&target.router_run, &provider, 0)?;
    let receipt = require_receipt(raise(&mut socket, organization, first.clone()).await?)?;
    if capacity {
        fixture.fail_next_applying_write().await?;
        assert_eq!(
            stop(&mut socket, organization, stop_request(&first)?).await?,
            TypedCallResult::Refused {
                reason: LinkCallRefusal::CentralFault
            }
        );
        assert_eq!(
            read_request(fixture, &first).await?,
            [text("waiting"), SqlValue::Null]
        );
    }
    let deadline = receipt.window.deadline().timestamp();
    let mark = deadline + (-deadline).rem_euclid(300);
    if matches!(scenario, DeadlineDelivery::RecoverAfterReconnect) {
        socket.close(CloseCode::Normal, None).await?;
        fixture
            .advance(u64::try_from(mark - fixture.now_seconds())?)
            .await?;
        fixture.observe_due_alarm().await?;
        assert_eq!(
            read_request(fixture, &first).await?,
            [text("ended"), text("owed")]
        );
        socket = fixture.connect().await?;
        assert_eq!(
            register_run(&mut socket, organization, &target.router_run).await?,
            RegisterRunReply::Registered {}
        );
    } else {
        // Renew across the hour using real signed grants. Raise the later requests
        // one second later so only the first is due at this boundary.
        fixture.advance(1).await?;
        if capacity {
            for ordinal in 1..=256 {
                require_receipt(
                    raise(
                        &mut socket,
                        organization,
                        provider_ask(&target.router_run, &provider, ordinal)?,
                    )
                    .await?,
                )?;
            }
        }
        for seconds in [499, 500, 500, 500, 500, 500, 500] {
            fixture.advance(seconds).await?;
            renew(&mut socket, fixture.refresh().await?).await?;
        }
        assert_eq!(
            read_request(fixture, &first).await?,
            [text("waiting"), SqlValue::Null]
        );
        if mark > deadline {
            fixture
                .advance(u64::try_from(deadline - fixture.now_seconds())?)
                .await?;
            assert_eq!(
                read_request(fixture, &first).await?,
                [text("waiting"), SqlValue::Null]
            );
            heartbeat(&mut socket).await?;
        }
        fixture
            .advance(u64::try_from(mark - fixture.now_seconds())?)
            .await?;
        fixture.observe_due_alarm().await?;
    }
    let (correlation, offered) = next_ending(&mut socket, &target).await?;
    assert_eq!(offered.request_id(), first.request_id());
    assert_eq!(offered.contents_digest(), &first.contents_digest()?);
    assert!(matches!(
        offered.clone().into_ending(),
        approval_request_protocol::Ending::TimedOut {}
    ));
    assert_eq!(
        read_request(fixture, &first).await?,
        [text("ended"), text("owed")]
    );

    if capacity {
        let before = snapshot(fixture).await?;
        fixture.hold_delivery_answer().await?;
        answer_ending(
            &mut socket,
            target.clone(),
            correlation,
            DeliverEndingReply::StopOwed {},
        )
        .await?;
        fixture.observe_delivery_answer().await?;
        assert_eq!(snapshot(fixture).await?, before);
        require_receipt(
            raise(
                &mut socket,
                organization,
                provider_ask(&target.router_run, &provider, 257)?,
            )
            .await?,
        )?;
        assert_eq!(
            stop(&mut socket, organization, stop_request(&first)?).await?,
            TypedCallResult::Answered {
                reply: StopReply::Stands {
                    ending: StopReceiptEnding::TimedOut {}
                }
            }
        );
        assert_eq!(
            read_request(fixture, &first).await?,
            [text("ended"), text("closed_without_receipt")]
        );
        require_receipt(
            raise(
                &mut socket,
                organization,
                provider_ask(&target.router_run, &provider, 258)?,
            )
            .await?,
        )?;
    } else {
        answer_ending(
            &mut socket,
            target.clone(),
            correlation,
            DeliverEndingReply::Received {},
        )
        .await?;
        observe_received(fixture, &first).await?;
    }
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

pub async fn received_frees_capacity_and_replacement_retires_run(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let remaining = u64::try_from((-fixture.now_seconds()).rem_euclid(300))?;
    if remaining != 0 {
        fixture.advance(remaining).await?;
    }
    let mut socket = fixture.connect().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let provider = bound_provider(&mut socket, organization).await?;
    let first = provider_ask(&target.router_run, &provider, 0)?;
    let receipt = require_receipt(raise(&mut socket, organization, first.clone()).await?)?;
    fixture.advance(1).await?;
    for ordinal in 1..256 {
        require_receipt(
            raise(
                &mut socket,
                organization,
                provider_ask(&target.router_run, &provider, ordinal)?,
            )
            .await?,
        )?;
    }
    for seconds in [499, 500, 500, 500, 500, 500, 500] {
        fixture.advance(seconds).await?;
        renew(&mut socket, fixture.refresh().await?).await?;
    }
    fixture
        .advance(u64::try_from(
            receipt.window.deadline().timestamp() - fixture.now_seconds(),
        )?)
        .await?;
    fixture.observe_due_alarm().await?;
    let (correlation, offer) = next_ending(&mut socket, &target).await?;
    assert_eq!(offer.request_id(), first.request_id());
    assert_eq!(offer.contents_digest(), &first.contents_digest()?);
    assert_eq!(
        offer.into_ending(),
        approval_request_protocol::Ending::TimedOut {}
    );
    require_owed(fixture, &first).await?;
    assert_eq!(
        run_outstanding(fixture, &target.router_run).await?,
        [255, 1]
    );
    require_receipt(
        raise(
            &mut socket,
            organization,
            provider_ask(&target.router_run, &provider, 256)?,
        )
        .await?,
    )?;
    assert_eq!(
        run_outstanding(fixture, &target.router_run).await?,
        [256, 1]
    );

    fixture.hold_delivery_answer().await?;
    answer_ending(
        &mut socket,
        target.clone(),
        correlation,
        DeliverEndingReply::Received {},
    )
    .await?;
    fixture.observe_delivery_answer().await?;
    // Workerd evicts the object and reopens its store. Tokio has no link-fixture reopen.
    fixture.reopen_after_clock_rollback().await?;
    assert_eq!(
        read_request(fixture, &first).await?,
        [text("ended"), text("received_by_holder")]
    );
    assert_eq!(
        run_outstanding(fixture, &target.router_run).await?,
        [256, 0]
    );
    require_receipt(
        raise(
            &mut socket,
            organization,
            provider_ask(&target.router_run, &provider, 257)?,
        )
        .await?,
    )?;
    assert_eq!(
        run_outstanding(fixture, &target.router_run).await?,
        [257, 0]
    );
    socket.close(CloseCode::Normal, None).await?;

    let mut socket = fixture.connect_without_capabilities().await?;
    let replacement: RouterRunId = "019f0000-0000-7000-8000-000000005416".parse()?;
    let prior_requests = retirement_requests(fixture, &target.router_run).await?;
    let prior_destinations = retirement_destinations(fixture, &target.router_run).await?;
    assert_eq!(prior_requests.len(), 258);
    assert_eq!(prior_destinations.len(), 258);
    let before_retirement = retirement_snapshot(fixture).await?;
    fixture.fail_next_applying_write().await?;
    assert_eq!(
        central_call::<RegisterRunRpc>(
            &mut socket,
            organization,
            RegisterRunRequest {
                router_run: replacement.clone(),
            }
        )
        .await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::CentralFault
        },
    );
    assert_eq!(retirement_snapshot(fixture).await?, before_retirement);
    assert_eq!(
        register_run(&mut socket, organization, &replacement).await?,
        RegisterRunReply::Registered {}
    );
    fixture.reopen_after_clock_rollback().await?;
    assert_eq!(run_outstanding(fixture, &target.router_run).await?, [0, 0]);
    let retired_requests = retirement_requests(fixture, &target.router_run).await?;
    assert_eq!(
        retired_requests.len(),
        258,
        "retirement retains every old request"
    );
    let retired_at = require_replaced_run(fixture, &target.router_run, &replacement).await?;
    require_retired_requests(&prior_requests, &retired_requests, &first, &retired_at)?;
    assert_eq!(
        retirement_destinations(fixture, &target.router_run).await?,
        prior_destinations
    );
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

#[path = "approval_link_scenario_steps.rs"]
mod scenario_steps;
use scenario_steps::{
    require_replaced_run, require_retired_requests, retirement_destinations, retirement_requests,
    retirement_snapshot, run_outstanding,
};
#[path = "approval_link_transport.rs"]
mod transport;
pub use transport::*;
