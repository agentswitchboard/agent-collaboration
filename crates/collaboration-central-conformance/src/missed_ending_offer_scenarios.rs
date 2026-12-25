//! Follow one committed decision on one socket through offer completion,
//! credential renewal, direct mail and the resulting recovery work.
pub use super::mac_call_ledger_scenarios::last_page_notice;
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

pub async fn renew_holder(fixture: &impl LedgerFixture, socket: &mut WebSocket) -> Result<()> {
    renew(socket, fixture.refresh().await?).await
}

pub async fn registered_socket(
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

pub struct WaitingHolder {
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
        let request = self.request.request_id();
        if offered.request_id() != request
            || offered.contents_digest() != &self.request.contents_digest()?
        {
            return Err(
                format!("another request was offered in place of {request}: {offered:?}").into(),
            );
        }
        let ending = offered.into_ending();
        if ending != seeded_decided(FIXTURE_DECIDER.parse()?)? {
            return Err(format!("another ending was offered for {request}: {ending:?}").into());
        }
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
        if self.received.is_some() {
            return Err(format!("duplicate ending for {}", self.request.request_id()).into());
        }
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
    pub async fn open(fixture: &impl LedgerFixture) -> Result<Self> {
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

    pub fn socket(&mut self) -> &mut WebSocket {
        &mut self.socket
    }

    pub async fn hold_first_write(&self, fixture: &impl LedgerFixture) -> Result<()> {
        let point = MacDeliveryEvent::BeforeEndingSocketWrite;
        fixture.hold_mac_event(point).await?;
        fixture
            .decide_provider_approval(self.ending.request.request_id())
            .await?;
        fixture.wait_mac_event_hold(point).await
    }

    pub async fn require_first_delivery(self, fixture: &impl LedgerFixture) -> Result<()> {
        self.require_delivery(fixture, DeliveryGoal::FirstAttempt, async || Ok(()))
            .await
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
        if ending.received.is_none() && matches!(goal, DeliveryGoal::SameSocket(_)) {
            // The first completion is emitted after the one-second retry is scheduled.
            heartbeat(&mut socket).await?;
            fixture.advance(1).await?;
            ending
                .until_complete(
                    &mut socket,
                    fixture.wait_mac_event_count(
                        MacDeliveryEvent::AfterEndingOffer,
                        first_completion + 1,
                    ),
                )
                .await?;
            assert!(
                ending.received.is_some(),
                "second attempt did not deliver before renewal"
            );
        }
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
    let goal = match point {
        MacDeliveryEvent::BeforeEndingSocketWrite => DeliveryGoal::FirstAttempt,
        _ => DeliveryGoal::SameSocket(cause),
    };
    holder.require_delivery(fixture, goal, check_fault).await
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

/// Ten committed endings enter one registration round. The first Mac reply
/// stays silent until after all nine other first attempts have been saved.
pub async fn a_silent_ending_leaves_room_for_nine_others(
    fixture: &impl LedgerFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let mut socket = fixture.connect_without_capabilities().await?;
    register(&mut socket, &target).await?;
    let (session, _) = create_bound(&mut socket, &target.organization_id, 101, None).await?;
    let mut requests = Vec::new();
    let completed = MacDeliveryEvent::AfterEndingOffer;
    let baseline = fixture.mac_event_count(completed).await?;
    for index in 0..10_u16 {
        let request = provider_raise(&target, &session, 500 + index, ProviderAsk::Approval)?;
        require_receipt(raise(&mut socket, &target.organization_id, request.clone()).await?)?;
        fixture.decide_distinct(request.request_id(), index).await?;
        requests.push(request);
    }
    wait_without_frame(
        &mut socket,
        fixture.wait_mac_event_count(completed, baseline + 10),
    )
    .await?;
    announce_mac_calls(&mut socket, vec![MacCallKind::DeliverEnding]).await?;

    let (silent, first) = next_ending(&mut socket, &target).await?;
    let index = requests
        .iter()
        .position(|r| r.request_id() == first.request_id())
        .ok_or("unknown first ending")?;
    let held = requests.remove(index);
    assert_eq!(first.contents_digest(), &held.contents_digest()?);
    let mut answered = Vec::new();
    while !requests.is_empty() {
        let (id, offered) = next_ending(&mut socket, &target).await?;
        assert_ne!(id, silent);
        let index = requests
            .iter()
            .position(|r| r.request_id() == offered.request_id())
            .ok_or("duplicate or unknown first attempt")?;
        let request = requests.remove(index);
        assert_eq!(offered.contents_digest(), &request.contents_digest()?);
        answer_ending(
            &mut socket,
            target.clone(),
            id,
            DeliverEndingReply::Received {},
        )
        .await?;
        answered.push(request);
    }
    wait_without_frame(
        &mut socket,
        fixture.wait_mac_event_count(completed, baseline + 19),
    )
    .await?;
    for request in &answered {
        observe_received(fixture, request).await?;
    }
    fixture.advance(6).await?;
    wait_without_frame(
        &mut socket,
        fixture.wait_mac_event_count(completed, baseline + 20),
    )
    .await?;
    fixture.advance(1).await?;
    let (second, retry) = next_ending(&mut socket, &target).await?;
    assert_ne!(silent, second);
    assert_eq!(retry, first);
    answer_ending(
        &mut socket,
        target.clone(),
        silent,
        DeliverEndingReply::NotHeld {},
    )
    .await?;
    heartbeat(&mut socket).await?;
    crate::approval_link_scenarios::require_owed(fixture, &held).await?;
    answer_ending(&mut socket, target, second, DeliverEndingReply::Received {}).await?;
    wait_without_frame(
        &mut socket,
        fixture.wait_mac_event_count(completed, baseline + 21),
    )
    .await?;
    observe_received(fixture, &held).await?;
    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

#[path = "approval_recovery_events.rs"]
mod recovery_events;
pub use recovery_events::{
    approvals_during_blocked_drain, hibernate_between_ending_offers, missed_through_five_events,
    renewal_during_only_offer, reply_save_fault, reply_save_rollback,
};

/// Register an idle run, then measure only the later renewal, excluding
/// setup and token issuance. There must be no ending to offer.
pub async fn idle_renewal<Baseline>(
    fixture: &impl LedgerFixture,
    arm: impl AsyncFn() -> Result<Baseline>,
    check: impl AsyncFn(Baseline) -> Result<()>,
) -> Result<()> {
    let target = fixture.target()?;
    let mut socket = registered_socket(fixture, &target).await?;
    let initial = fixture.now_seconds();
    for interval in [540, 540, 540, 540, 540, 540, 360] {
        fixture.advance(interval).await?;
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
    }
    assert_eq!(fixture.now_seconds() - initial, 3600);
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
