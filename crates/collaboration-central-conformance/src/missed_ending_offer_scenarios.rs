//! Follow one committed decision on one socket through offer completion,
//! credential renewal, direct mail and the resulting recovery work.
use super::{
    LedgerFixture, MacDeliveryEvent,
    mac_call_ledger_scenarios::{register, wait_without_frame},
};
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{
        FIXTURE_DECIDER, MailSender, announce_mac_calls, answer_ending, ending_frame,
        exchange_registered_mail, heartbeat, next_ending, observe_received, raise, read_request,
        receive_frame, register_mail_sender, renew, renew_with_reader, require_receipt,
        seeded_decided,
    },
    approval_provider_scenarios::{ProviderAsk, create_bound, provider_raise},
};
use approval_request_protocol::{DeliverEndingReply, DeliverEndingRequest, Raise};
use central_link_protocol::{
    CorrelationId, DataFrame, LinkFrame, MacCallKind, approval_rpc::ApprovalHolderTarget,
};
use central_storage::{SqlValue, Statement};
use reqwest_websocket::{CloseCode, WebSocket};

async fn registered_socket(
    fixture: &impl LedgerFixture,
    target: &ApprovalHolderTarget,
) -> Result<WebSocket> {
    let mut socket = fixture.connect_without_capabilities().await?;
    announce_mac_calls(&mut socket, vec![MacCallKind::DeliverEnding]).await?;
    let recovery = MacDeliveryEvent::EndingRecoveryFinished;
    let prior = fixture.mac_event_count(recovery).await?;
    register(&mut socket, target).await?;
    // Finish registration recovery while there is no debt to recover.
    fixture.wait_mac_event_count(recovery, prior + 1).await?;
    Ok(socket)
}

struct WaitingHolder {
    socket: WebSocket,
    sender: MailSender,
    first_completion: u64,
    ending: EndingReader,
}

enum DeliveryGoal {
    FirstAttempt,
    SameSocket(&'static str),
}

struct EndingReader {
    target: ApprovalHolderTarget,
    request: Raise,
    unanswered: Option<CorrelationId>,
    received: Option<CorrelationId>,
}

impl EndingReader {
    fn check(&self, offered: DeliverEndingRequest) -> Result<()> {
        assert_eq!(offered.request_id(), self.request.request_id());
        assert_eq!(offered.contents_digest(), &self.request.contents_digest()?);
        assert_eq!(
            offered.into_ending(),
            seeded_decided(FIXTURE_DECIDER.parse()?)?
        );
        Ok(())
    }

    async fn accept(&mut self, socket: &mut WebSocket, frame: LinkFrame) -> Result<()> {
        let (correlation, offered) = ending_frame(frame, &self.target)?;
        self.check(offered)?;
        assert_ne!(
            self.unanswered.as_ref(),
            Some(&correlation),
            "reused the first call"
        );
        assert!(
            self.received.is_none(),
            "duplicate ending for {}",
            self.request.request_id()
        );
        answer_ending(
            socket,
            self.target.clone(),
            correlation.clone(),
            DeliverEndingReply::Received {},
        )
        .await?;
        self.received = Some(correlation);
        Ok(())
    }

    async fn next_progress(&mut self, socket: &mut WebSocket) -> Result<LinkFrame> {
        loop {
            let frame = receive_frame(socket).await?;
            if !matches!(frame, LinkFrame::Data(DataFrame::CallMac { .. })) {
                return Ok(frame);
            }
            self.accept(socket, frame).await?;
        }
    }

    // A successful offer cannot finish until we answer it. Read and answer
    // while waiting for the barrier, including if the very first write succeeds.
    async fn until_complete(
        &mut self,
        socket: &mut WebSocket,
        completion: impl Future<Output = Result<()>>,
    ) -> Result<()> {
        tokio::pin!(completion);
        loop {
            tokio::select! {
                biased;
                done = &mut completion => return done,
                frame = receive_frame(socket) => self.accept(socket, frame?).await?,
            }
        }
    }
}

impl WaitingHolder {
    async fn open(fixture: &impl LedgerFixture) -> Result<Self> {
        let target = fixture.target()?;
        let mut socket = registered_socket(fixture, &target).await?;
        let (session, _) = create_bound(&mut socket, &target.organization_id, 91, None).await?;
        let request = provider_raise(&target, &session, 92, ProviderAsk::Approval)?;
        require_receipt(raise(&mut socket, &target.organization_id, request.clone()).await?)?;
        // Prepare the sender before the decision. Every subsequent socket
        // read can then handle an interleaved ending.
        let sender = register_mail_sender(fixture, &mut socket, &target.machine_id, 61).await?;
        let first_completion = fixture
            .mac_event_count(MacDeliveryEvent::AfterEndingOffer)
            .await?
            + 1;
        Ok(Self {
            socket,
            sender,
            first_completion,
            ending: EndingReader {
                target,
                request,
                unanswered: None,
                received: None,
            },
        })
    }

    async fn require_delivery(
        self,
        fixture: &impl LedgerFixture,
        goal: DeliveryGoal,
        check_fault: impl AsyncFnOnce() -> Result<()>,
    ) -> Result<()> {
        let Self {
            mut socket,
            mut ending,
            sender,
            first_completion,
        } = self;
        ending
            .until_complete(
                &mut socket,
                fixture.wait_mac_event_count(MacDeliveryEvent::AfterEndingOffer, first_completion),
            )
            .await?;
        check_fault().await?;
        let cause = match goal {
            DeliveryGoal::FirstAttempt => {
                assert!(
                    ending.received.is_some(),
                    "uninterrupted first offer did not arrive"
                );
                observe_received(fixture, &ending.request).await?;
                "immediate receipt"
            }
            DeliveryGoal::SameSocket(cause) => cause,
        };
        let frames_before_renewal =
            usize::from(ending.unanswered.is_some()) + usize::from(ending.received.is_some());
        let first_state = read_request(fixture, &ending.request).await?;

        let mut read = async |link: &mut WebSocket| ending.next_progress(link).await;
        renew_with_reader(&mut socket, fixture.refresh().await?, &mut read).await?;
        exchange_registered_mail(fixture, &mut socket, sender, read).await?;

        // Mail establishes link progress. Separately join recoveries and
        // offers that started, then consult the owning transaction.
        let recoveries = fixture
            .mac_event_count(MacDeliveryEvent::EndingRecoveryStarted)
            .await?;
        ending
            .until_complete(
                &mut socket,
                fixture.wait_mac_event_count(MacDeliveryEvent::EndingRecoveryFinished, recoveries),
            )
            .await?;
        let offers = fixture
            .mac_event_count(MacDeliveryEvent::BeforeEndingOffer)
            .await?;
        ending
            .until_complete(
                &mut socket,
                fixture.wait_mac_event_count(MacDeliveryEvent::AfterEndingOffer, offers),
            )
            .await?;
        let completed = fixture
            .mac_event_count(MacDeliveryEvent::AfterEndingOffer)
            .await?;
        let final_state = read_request(fixture, &ending.request).await?;
        if ending.received.is_none() {
            let still_owed = final_state
                == [
                    SqlValue::Text("ended".into()),
                    SqlValue::Text("owed".into()),
                ];
            return Err(format!(
                "{cause}: request {}, ending frames before renewal={frames_before_renewal}, \
                 first state={first_state:?}, no accepted ending after renewal, mail, two recorded \
                 receipts and Pong, completed offers={completed}/{offers}, \
                 recoveries={recoveries}, still owed={still_owed}, state={final_state:?}",
                ending.request.request_id()
            )
            .into());
        }
        observe_received(fixture, &ending.request).await?;
        heartbeat(&mut socket).await?;
        socket.close(CloseCode::Normal, None).await?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub enum FirstReply {
    AnswerDeadline,
    HolderNotReady,
    Received,
}

/// The host releases the pause after arranging the overlap. The fault
/// witness runs after the offer completes and before any later renewal.
pub async fn interrupted_offer(
    fixture: &impl LedgerFixture,
    cause: &'static str,
    point: MacDeliveryEvent,
    interrupt: impl AsyncFnOnce() -> Result<()>,
    check_fault: impl AsyncFnOnce() -> Result<()>,
) -> Result<()> {
    let holder = WaitingHolder::open(fixture).await?;
    fixture.hold_mac_event(point).await?;
    fixture
        .decide_provider_approval(holder.ending.request.request_id())
        .await?;
    fixture.wait_mac_event_hold(point).await?;
    interrupt().await?;
    holder
        .require_delivery(fixture, DeliveryGoal::SameSocket(cause), check_fault)
        .await
}

pub async fn missed_write(fixture: &impl LedgerFixture) -> Result<()> {
    let point = MacDeliveryEvent::BeforeEndingSocketWrite;
    interrupted_offer(
        fixture,
        "write deadline",
        point,
        async || {
            fixture.advance(6).await?;
            fixture.release_mac_event(point).await
        },
        async || Ok(()),
    )
    .await
}

pub async fn offered_ending(fixture: &impl LedgerFixture, first: FirstReply) -> Result<()> {
    let mut holder = WaitingHolder::open(fixture).await?;
    fixture
        .decide_provider_approval(holder.ending.request.request_id())
        .await?;
    let goal = match first {
        FirstReply::Received => DeliveryGoal::FirstAttempt,
        FirstReply::AnswerDeadline | FirstReply::HolderNotReady => {
            let (correlation, offered) =
                next_ending(&mut holder.socket, &holder.ending.target).await?;
            holder.ending.check(offered)?;
            holder.ending.unanswered = Some(correlation.clone());
            if matches!(first, FirstReply::AnswerDeadline) {
                fixture.advance(6).await?;
                DeliveryGoal::SameSocket("answer deadline")
            } else {
                answer_ending(
                    &mut holder.socket,
                    holder.ending.target.clone(),
                    correlation,
                    DeliverEndingReply::HolderNotReady {},
                )
                .await?;
                DeliveryGoal::SameSocket("holder not ready")
            }
        }
    };
    holder
        .require_delivery(fixture, goal, async || Ok(()))
        .await
}

/// Register an idle run, then measure only the later renewal, excluding
/// setup and token issuance. There must be no ending to offer.
pub async fn idle_renewal<Baseline>(
    fixture: &impl LedgerFixture,
    arm: impl AsyncFnOnce() -> Result<Baseline>,
    check: impl AsyncFnOnce(Baseline) -> Result<()>,
) -> Result<()> {
    let target = fixture.target()?;
    let mut socket = registered_socket(fixture, &target).await?;
    let initial = fixture.now_seconds();
    fixture.advance(60).await?;
    assert!(fixture.now_seconds() > initial);
    let token = fixture.refresh().await?;
    let floor = Statement {
        sql: "SELECT observed_ms FROM approval_applying_time ORDER BY organization_id",
        args: vec![],
    };
    let before = fixture.read(floor.clone()).await?.rows;
    assert_eq!(
        before.len(),
        1,
        "registration must establish the approval time floor"
    );
    let offers = fixture
        .mac_event_count(MacDeliveryEvent::BeforeEndingOffer)
        .await?;
    let baseline = arm().await?;
    renew(&mut socket, token).await?;
    heartbeat(&mut socket).await?;
    let started = fixture
        .mac_event_count(MacDeliveryEvent::EndingRecoveryStarted)
        .await?;
    wait_without_frame(
        &mut socket,
        fixture.wait_mac_event_count(MacDeliveryEvent::EndingRecoveryFinished, started),
    )
    .await?;
    assert_eq!(
        fixture
            .mac_event_count(MacDeliveryEvent::BeforeEndingOffer)
            .await?,
        offers
    );
    assert_eq!(
        fixture.read(floor).await?.rows,
        before,
        "idle renewal wrote the approval time floor"
    );
    check(baseline).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
