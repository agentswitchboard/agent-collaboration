//! A single real driver and a duplex WebSocket peer. The test owns time and
//! polls the driver explicitly, so every frame between heartbeats is observable.
use super::{
    AddressError, Arc, BindingDriver, ClientAction, ConnectionAttempt, Control, DriverSettings,
    Duration, LeaseFailure, LeaseSource, LinkClient, LinkInput, LinkState, LinkStatus, Message,
    RunRegistration, RuntimeClock, SocketAttemptTiming, WireWriteFence, default_http_connector,
    watch,
};
use crate::{
    central_call_lane::CentralCallHandle,
    lease_source::{ApprovalServiceTarget, EnrollmentEnd, LeaseFuture, WorkLinkEnrollment},
    link_lane::{LinkLaneHandle, link_lane_channel},
    link_policy::{LeaseVersion, LeaseWindow},
    wire_write_fence::FencedTransport,
};
use central_link_protocol::{
    CentralCall, DataFrame, FrameDirection, LinkFrame, decode_text, encode_text,
};
use futures_util::{FutureExt as _, SinkExt as _, StreamExt as _, future::BoxFuture};
use hyper_util::rt::TokioIo;
use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};

struct FixedLease(WorkLinkEnrollment);

impl LeaseSource<u8> for FixedLease {
    fn registration_target(&self, _: &u8) -> Result<ApprovalServiceTarget, LeaseFailure> {
        Ok(ApprovalServiceTarget {
            organization_id: self.0.organization_id.clone(),
        })
    }
    fn work_enrollment(&self, _: &u8) -> Result<Option<WorkLinkEnrollment>, LeaseFailure> {
        Ok(Some(self.0.clone()))
    }
    fn acquire<'a>(&'a self, _: &'a u8, _: Option<LeaseVersion>) -> LeaseFuture<'a, u8> {
        Box::pin(std::future::ready(Err(LeaseFailure::Fault)))
    }
    fn end(&self, _: &u8, _: EnrollmentEnd) {}
}

pub struct SimulatedLink {
    drive: BoxFuture<'static, ()>,
    peer: WebSocketStream<tokio::io::DuplexStream>,
    lane: LinkLaneHandle,
    attempt: ConnectionAttempt,
}

impl SimulatedLink {
    pub async fn start(
        clock: Arc<dyn RuntimeClock>,
        enrollment: WorkLinkEnrollment,
    ) -> Result<Self, &'static str> {
        let (lane, mut owner) = link_lane_channel();
        let machine_id = enrollment.machine_id.clone();
        let source = FixedLease(enrollment);
        let mut client = LinkClient::new(machine_id.clone(), clock.clone());
        let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
            return Err("no dial");
        };
        let router_run = client.mint_router_run().map_err(|_| "router run")?;
        client.dial_started(&attempt).map_err(|_| "dial")?;
        let (wire, peer) = tokio::io::duplex(65536);
        let peer = WebSocketStream::from_raw_socket(peer, Role::Server, None).await;
        let fence = Arc::new(WireWriteFence::new(clock.clone()));
        let socket = WebSocketStream::from_raw_socket(
            TokioIo::new(FencedTransport {
                inner: TokioIo::new(wire),
                fence: fence.clone(),
            }),
            Role::Client,
            None,
        )
        .await;
        let started = clock.monotonic_now();
        let central_time = clock.utc_now();
        let lifetime = Duration::from_secs(172800);
        let welcome = encode_text(
            &LinkFrame::Data(DataFrame::Welcome {
                central_vocabulary: None,
                machine_id: machine_id.clone(),
                central_time,
                effective_expires_at: central_time + lifetime,
            }),
            FrameDirection::ToRouter,
        )
        .map_err(|_| "welcome")?;
        lane.central_calls().attach_clock(clock.clone());
        let connection = attempt.clone();
        let drive = Box::pin(async move {
            let status = watch::channel(LinkStatus::Connecting).0;
            let observed = DriverSettings {
                binding: Some(1),
                address: Err(AddressError::InvalidLocation),
            };
            let (_config, mut settings) = watch::channel(observed.clone());
            let (_stop, mut shutdown) = watch::channel(false);
            let mut control = Control {
                settings: &mut settings,
                shutdown: &mut shutdown,
                observed,
            };
            let mut driver = BindingDriver {
                lease_source: &source,
                make_connector: &default_http_connector,
                state: LinkState::new(machine_id.clone()),
                machine_id,
                clock,
                status: &status,
                address: Err(AddressError::InvalidLocation),
                registration: RunRegistration::new(1, router_run),
                client,
                lease_retry_at: None,
            };
            assert!(driver.apply(LinkInput::BindingAvailable(1)).is_some());
            assert!(driver.registration.dial_started(connection.clone()));
            assert!(
                driver
                    .apply(LinkInput::DialStarted {
                        attempt: connection.clone(),
                        lease: LeaseWindow {
                            binding: 1,
                            version: LeaseVersion(1),
                            usable_until: started.after(lifetime),
                        },
                        now: started,
                    })
                    .is_some()
            );
            let _ = driver
                .drive_socket(
                    socket,
                    &connection,
                    &1,
                    SocketAttemptTiming {
                        started,
                        writes: &fence,
                    },
                    &mut control,
                    &mut owner,
                )
                .await;
        });
        let mut link = Self {
            drive,
            peer,
            lane,
            attempt,
        };
        link.send(welcome).await?;
        let LinkFrame::Data(DataFrame::CallCentral {
            correlation_id,
            request,
        }) = link.read()?
        else {
            return Err("expected registration");
        };
        let CentralCall::RegisterRun(request) = *request else {
            return Err("expected RegisterRun");
        };
        link.send(
            serde_json::json!({
                "kind":"centralCallReply", "correlationId":correlation_id,
                "result":{"kind":"answered","reply":{"call":"registerRun","envelope":{
                    "target":request.target, "body":{"kind":"registered"}
                }}}
            })
            .to_string(),
        )
        .await?;
        assert!(matches!(
            link.read()?,
            LinkFrame::Data(DataFrame::MacCapabilities(_))
        ));
        Ok(link)
    }

    pub fn calls(&self) -> CentralCallHandle {
        self.lane.central_calls()
    }

    pub fn mac_calls(&self) -> crate::mac_call_lane::MacCallHandle {
        self.lane.mac_calls()
    }

    pub async fn next_call(
        &mut self,
    ) -> Result<(central_link_protocol::CorrelationId, CentralCall), &'static str> {
        let message = tokio::select! {
            () = &mut self.drive => return Err("link disconnected"),
            frame = self.peer.next() => frame.ok_or("closed")?.map_err(|_|"socket error")?,
        };
        let Message::Text(text) = message else {
            return Err("expected text");
        };
        let LinkFrame::Data(DataFrame::CallCentral {
            correlation_id,
            request,
        }) = decode_text(&text, FrameDirection::ToCentral).map_err(|_| "invalid frame")?
        else {
            return Err("expected Central work");
        };
        Ok((correlation_id, *request))
    }

    pub async fn answer(
        &mut self,
        id: central_link_protocol::CorrelationId,
        result: central_link_protocol::TypedCallResult<central_link_protocol::CentralCallReply>,
    ) -> Result<(), &'static str> {
        self.send(
            encode_text(
                &LinkFrame::Data(DataFrame::CentralCallReply {
                    correlation_id: id,
                    result: Box::new(result),
                }),
                FrameDirection::ToRouter,
            )
            .map_err(|_| "invalid reply")?,
        )
        .await
    }

    async fn pump(&mut self) {
        std::future::poll_fn(|cx| {
            assert!(
                std::pin::pin!(tokio::task::unconstrained(self.drive.as_mut()))
                    .poll(cx)
                    .is_pending(),
                "link disconnected"
            );
            std::task::Poll::Ready(())
        })
        .await;
    }

    async fn send(&mut self, text: String) -> Result<(), &'static str> {
        self.peer
            .send(Message::Text(text.into()))
            .await
            .map_err(|_| "peer write")?;
        self.pump().await;
        Ok(())
    }

    fn read(&mut self) -> Result<LinkFrame, &'static str> {
        let Message::Text(text) = tokio::task::unconstrained(self.peer.next())
            .now_or_never()
            .ok_or("missing frame")?
            .ok_or("closed")?
            .map_err(|_| "socket error")?
        else {
            return Err("expected text");
        };
        decode_text(&text, FrameDirection::ToCentral).map_err(|_| "invalid frame")
    }

    /// Reject any extra frame, including a work call or a second registration.
    pub async fn heartbeat(&mut self) -> Result<(), &'static str> {
        self.pump().await;
        assert_eq!(self.read()?, LinkFrame::Ping);
        self.send("pong".to_owned()).await?;
        assert_eq!(
            self.calls()
                .registered_work_link()
                .map_err(|_| "lost registration")?
                .connection(),
            &self.attempt
        );
        assert!(
            tokio::task::unconstrained(self.peer.next())
                .now_or_never()
                .is_none()
        );
        Ok(())
    }
}
