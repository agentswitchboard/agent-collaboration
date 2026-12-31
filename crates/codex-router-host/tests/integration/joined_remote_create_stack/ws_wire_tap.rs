//! A loopback WebSocket tap in front of Central's machine link (`approvals/DEL-15` V14): a Mac
//! dials the tap, the tap dials Central with the same path, bearer and vocabulary number, and
//! every link frame is relayed unchanged in both directions while it is recorded. A case reads, on the wire itself,
//! which call each correlation carried, what answered it, and how many physical connections and
//! run registrations the Mac made. WebSocket control frames are answered at each hop; the link's
//! own heartbeat is a text frame and is relayed like any other.
#![expect(
    clippy::panic,
    reason = "Joined E2E tap fails immediately on a broken loopback precondition."
)]

use std::{net::SocketAddr, sync::Arc};

use central_link_protocol::{
    CentralCall, CorrelationId, DataFrame, FrameDirection, LinkFrame, MAC_VOCABULARY_HEADER,
    MacCall, MacCallKind, MacCallReply, TokenRenewalResult, TypedCallResult, decode_text,
    session_create_rpc::{CreateSessionTarget, ExecuteCreateSession},
};
use futures_util::{SinkExt as _, StreamExt as _};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinHandle,
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        client::IntoClientRequest as _,
        handshake::server::{ErrorResponse, Request, Response},
        http::{HeaderValue, header::AUTHORIZATION},
    },
};
use tokio_util::sync::CancellationToken;
use workspace_ids::ApprovalRequestId;

/// One decoded link frame as it crossed the tap, on the relayed connection it crossed (the
/// first is connection 1).
#[derive(Clone, Debug)]
struct WireFrame {
    connection: usize,
    direction: FrameDirection,
    frame: LinkFrame,
}

// A day of virtual time checks both links thousands of times. Account for
// each frame once, keeping the original frames for assertions and diagnostics.
#[derive(Clone, Debug, Default)]
struct ExchangeCounts {
    requests: usize,
    replies: usize,
}

impl ExchangeCounts {
    fn answered(&self) -> bool {
        self.requests == self.replies
    }
}

#[derive(Clone, Debug, Default)]
struct ConnectionTraffic {
    heartbeat: ExchangeCounts,
    mac: ExchangeCounts,
    central: ExchangeCounts,
}

/// Everything the tap has relayed so far.
#[derive(Clone, Debug, Default)]
pub(in super::super) struct WireLog {
    connections: usize,
    closed: usize,
    vocabulary_headers_seen: usize,
    vocabulary_headers_forwarded: usize,
    vocabulary_headers_dropped: usize,
    close_causes: Vec<String>,
    frames: Vec<WireFrame>,
    live: ConnectionTraffic,
    renewal: ExchangeCounts,
    granted: usize,
}

impl WireLog {
    fn record(&mut self, wire: WireFrame) {
        // Renewal counts span connections. Heartbeats and calls belong only
        // to the latest connection, even when the old relay is still closing.
        match &wire.frame {
            LinkFrame::Data(DataFrame::RenewMachineToken { .. }) => self.renewal.requests += 1,
            LinkFrame::Data(DataFrame::MachineTokenRenewal { result, .. }) => {
                self.renewal.replies += 1;
                if matches!(result, TokenRenewalResult::Renewed { .. }) {
                    self.granted += 1;
                }
            }
            _ if wire.connection != self.connections => {}
            LinkFrame::Ping if wire.direction == FrameDirection::ToCentral => {
                self.live.heartbeat.requests += 1
            }
            LinkFrame::Pong if wire.direction == FrameDirection::ToRouter => {
                self.live.heartbeat.replies += 1
            }
            LinkFrame::Data(DataFrame::CallMac { .. }) => self.live.mac.requests += 1,
            LinkFrame::Data(DataFrame::MacCallReply { .. }) => self.live.mac.replies += 1,
            LinkFrame::Data(DataFrame::CallCentral { .. }) => self.live.central.requests += 1,
            LinkFrame::Data(DataFrame::CentralCallReply { .. }) => self.live.central.replies += 1,
            _ => {}
        }
        self.frames.push(wire);
    }

    /// Count the unspent approvals already returned on the shared Mac link.
    pub(in super::super) fn approved_reads(&self, id: &str) -> usize {
        self.approval_reads(
            id,
            central_link_protocol::person_link_rpc::JoinRequestState::Approved,
        )
    }

    pub(in super::super) fn approval_reads(
        &self,
        id: &str,
        state: central_link_protocol::person_link_rpc::JoinRequestState,
    ) -> usize {
        use central_link_protocol::{
            CentralCallReply, session_action_approval_rpc::SessionActionApprovalReply,
        };
        self.frames
            .iter()
            .filter(|wire| {
                let LinkFrame::Data(DataFrame::CentralCallReply { result, .. }) = &wire.frame
                else {
                    return false;
                };
                let TypedCallResult::Answered {
                    reply: CentralCallReply::SessionActionApproval(answer),
                } = result.as_ref()
                else {
                    return false;
                };
                matches!(&answer.body, SessionActionApprovalReply::Status { approval }
                if approval.approval_id.as_str() == id
                    && approval.state == state
                    && approval.consumed_at.is_none())
            })
            .count()
    }

    /// Physical connections relayed to Central since the tap started.
    pub(in super::super) fn connections(&self) -> usize {
        self.connections
    }

    /// Relayed connections on which the Mac sent `x-switchboard-mac-vocabulary`.
    pub(in super::super) fn vocabulary_headers_seen(&self) -> usize {
        self.vocabulary_headers_seen
    }

    /// Relayed connections on which `x-switchboard-mac-vocabulary` was forwarded to Central.
    pub(in super::super) fn vocabulary_headers_forwarded(&self) -> usize {
        self.vocabulary_headers_forwarded
    }

    /// Relayed connections on which the tap dropped `x-switchboard-mac-vocabulary`.
    pub(in super::super) fn vocabulary_headers_dropped(&self) -> usize {
        self.vocabulary_headers_dropped
    }

    /// Relayed connections that have since closed.
    pub(in super::super) fn closed_connections(&self) -> usize {
        self.closed
    }

    /// Which side ended each closed relay, and how, in closing order, followed by the last
    /// frames relayed: what a case reports when a link closed under it.
    pub(in super::super) fn close_report(&self) -> String {
        let last: Vec<String> = self
            .frames
            .iter()
            .rev()
            .take(12)
            .rev()
            .map(|wire| {
                let mut frame = format!("{:?} {:?}", wire.direction, wire.frame);
                frame.truncate(200);
                frame
            })
            .collect();
        format!("closes: {:?}; last frames: {last:#?}", self.close_causes)
    }

    /// The frames of the latest relayed connection while it is open; none once it has closed.
    /// What a closed socket left unanswered is never answered, so it is not in flight.
    fn live_frames(&self) -> impl Iterator<Item = &WireFrame> {
        let live = (self.connections > self.closed).then_some(self.connections);
        self.frames
            .iter()
            .filter(move |wire| Some(wire.connection) == live)
    }

    /// Whether every call either side made on the open socket has its answer: each `CallMac`
    /// its `MacCallReply` and each `CallCentral` its `CentralCallReply`.
    pub(in super::super) fn live_calls_answered(&self) -> bool {
        self.connections <= self.closed
            || (self.live.mac.answered() && self.live.central.answered())
    }

    /// Run registrations the Mac sent Central.
    pub(in super::super) fn registrations(&self) -> usize {
        self.frames
            .iter()
            .filter(|wire| {
                wire.direction == FrameDirection::ToCentral
                    && matches!(
                        &wire.frame,
                        LinkFrame::Data(DataFrame::CallCentral { request, .. })
                            if matches!(request.as_ref(), CentralCall::RegisterRun(_))
                    )
            })
            .count()
    }

    /// Whether Central has answered every heartbeat the Mac sent on the open socket, so no
    /// heartbeat is waiting on its answer when a case moves the one clock.
    pub(in super::super) fn live_heartbeats_answered(&self) -> bool {
        self.connections <= self.closed || self.live.heartbeat.answered()
    }

    /// Token renewals the Mac sent.
    pub(in super::super) fn renewal_requests(&self) -> usize {
        self.renewal.requests
    }

    /// Whether Central has answered every token renewal the Mac sent.
    pub(in super::super) fn renewals_answered(&self) -> bool {
        self.renewal.answered()
    }

    /// Machine-token renewals Central granted on the relayed sockets.
    pub(in super::super) fn renewals(&self) -> usize {
        self.granted
    }

    /// The correlation of every `CallMac` of `kind` Central sent, in wire order.
    pub(in super::super) fn mac_calls(&self, kind: MacCallKind) -> Vec<CorrelationId> {
        self.frames
            .iter()
            .filter_map(|wire| match &wire.frame {
                LinkFrame::Data(DataFrame::CallMac {
                    correlation_id,
                    request,
                }) if wire.direction == FrameDirection::ToRouter
                    && request.announceable_kind() == Some(kind) =>
                {
                    Some(correlation_id.clone())
                }
                LinkFrame::Ping | LinkFrame::Pong | LinkFrame::Data(_) => None,
            })
            .collect()
    }

    /// Copy the exact grant-bearing request while the original is held on this link.
    pub(in super::super) fn create_request(
        &self,
        operation_id: &str,
    ) -> Option<(CreateSessionTarget, ExecuteCreateSession)> {
        self.live_frames().find_map(|wire| {
            let LinkFrame::Data(DataFrame::CallMac { request, .. }) = &wire.frame else {
                return None;
            };
            let MacCall::CreateSession(call) = request.as_ref() else {
                return None;
            };
            (wire.direction == FrameDirection::ToRouter && call.body.operation_id == operation_id)
                .then(|| (call.target.clone(), call.body.clone()))
        })
    }

    /// The request an `ApprovalNotice` call under `correlation` named.
    pub(in super::super) fn notice_request(
        &self,
        correlation: &CorrelationId,
    ) -> Option<ApprovalRequestId> {
        self.frames.iter().find_map(|wire| match &wire.frame {
            LinkFrame::Data(DataFrame::CallMac {
                correlation_id,
                request,
            }) if correlation_id == correlation => match request.as_ref() {
                MacCall::ApprovalNotice(envelope) => Some(envelope.body.request_id.clone()),
                _ => None,
            },
            LinkFrame::Ping | LinkFrame::Pong | LinkFrame::Data(_) => None,
        })
    }

    /// Every reply the Mac wrote for `correlation`, in wire order.
    pub(in super::super) fn mac_replies(
        &self,
        correlation: &CorrelationId,
    ) -> Vec<TypedCallResult<MacCallReply>> {
        self.frames
            .iter()
            .filter_map(|wire| match &wire.frame {
                LinkFrame::Data(DataFrame::MacCallReply {
                    correlation_id,
                    result,
                }) if wire.direction == FrameDirection::ToCentral
                    && correlation_id == correlation =>
                {
                    Some(result.as_ref().clone())
                }
                LinkFrame::Ping | LinkFrame::Pong | LinkFrame::Data(_) => None,
            })
            .collect()
    }

    /// The one reply the Mac wrote for `correlation`, if it has written one.
    pub(in super::super) fn mac_reply(
        &self,
        correlation: &CorrelationId,
    ) -> Option<TypedCallResult<MacCallReply>> {
        let mut replies = self.mac_replies(correlation);
        assert!(
            replies.len() <= 1,
            "the Mac answered {correlation:?} more than once: {replies:?}"
        );
        replies.pop()
    }
}

/// Hold one session's registration on the wire until the test inspects the local launch.
pub(crate) struct RegistrationHold {
    pub(crate) session: workspace_ids::SessionId,
    pub(crate) reached: CancellationToken,
    pub(crate) release: CancellationToken,
}

impl RegistrationHold {
    async fn before_forwarding(&self, frame: &LinkFrame) {
        if let LinkFrame::Data(DataFrame::CallCentral { request, .. }) = frame
            && let CentralCall::RegisterFleetSession(envelope) = request.as_ref()
            && envelope.body.agent_session_id == self.session
        {
            self.reached.cancel();
            self.release.cancelled().await;
        }
    }
}

/// The tap: a loopback listener relaying each accepted socket to Central.
pub(crate) struct WireTap {
    address: SocketAddr,
    upstream_origin: String,
    log: Arc<watch::Sender<WireLog>>,
    accepting: JoinHandle<()>,
}

impl WireTap {
    /// Starts relaying to the Central link served at `upstream_origin` (`http://host:port`),
    /// passing on the Mac's vocabulary header by default.
    pub(super) async fn start(upstream_origin: &str) -> Self {
        Self::start_with_options(upstream_origin, None, false).await
    }

    /// Starts relaying to `upstream_origin` while dropping `x-switchboard-mac-vocabulary`
    /// so Central sees the connected Mac as a `v0.1.257` Mac (no vocabulary header).
    pub(super) async fn start_dropping_vocabulary_header(upstream_origin: &str) -> Self {
        Self::start_with_options(upstream_origin, None, true).await
    }

    pub(crate) async fn start_with_hold(
        upstream_origin: &str,
        registration_hold: Option<Arc<RegistrationHold>>,
    ) -> Self {
        Self::start_with_options(upstream_origin, registration_hold, false).await
    }

    async fn start_with_options(
        upstream_origin: &str,
        registration_hold: Option<Arc<RegistrationHold>>,
        drop_vocabulary_header: bool,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|error| panic!("the wire tap could not bind: {error}"));
        let address = listener
            .local_addr()
            .unwrap_or_else(|error| panic!("the wire tap has no address: {error}"));
        let upstream = upstream_origin
            .strip_prefix("http://")
            .unwrap_or_else(|| panic!("Central's origin is not loopback HTTP: {upstream_origin}"))
            .to_owned();
        let log = Arc::new(watch::channel(WireLog::default()).0);
        let accepting = tokio::spawn(accept(
            listener,
            upstream,
            Arc::clone(&log),
            registration_hold,
            drop_vocabulary_header,
        ));
        Self {
            address,
            upstream_origin: upstream_origin.to_owned(),
            log,
            accepting,
        }
    }

    /// The tap's own address for Central's link URL `central_url`.
    pub(crate) fn dial_url(&self, central_url: &str) -> String {
        let path = central_url
            .strip_prefix(&self.upstream_origin)
            .unwrap_or_else(|| panic!("{central_url} is not served at {}", self.upstream_origin));
        format!("ws://{}{path}", self.address)
    }

    /// What the tap has relayed so far.
    pub(in super::super) fn log(&self) -> WireLog {
        self.log.borrow().clone()
    }

    /// Every later change of the log.
    pub(in super::super) fn subscribe(&self) -> watch::Receiver<WireLog> {
        self.log.subscribe()
    }

    /// Resolves with the log once `reached` holds for it; never on time.
    pub(in super::super) async fn until(&self, reached: impl Fn(&WireLog) -> bool) -> WireLog {
        let mut log = self.log.subscribe();
        let seen = log
            .wait_for(|log| reached(log))
            .await
            .unwrap_or_else(|error| panic!("the wire tap stopped: {error}"));
        seen.clone()
    }
}

impl Drop for WireTap {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

async fn accept(
    listener: TcpListener,
    upstream: String,
    log: Arc<watch::Sender<WireLog>>,
    registration_hold: Option<Arc<RegistrationHold>>,
    drop_vocabulary_header: bool,
) {
    while let Ok((socket, _)) = listener.accept().await {
        tokio::spawn(relay(
            socket,
            upstream.clone(),
            Arc::clone(&log),
            registration_hold.clone(),
            drop_vocabulary_header,
        ));
    }
}

/// Completes the Mac's upgrade, dials Central with the same path, bearer and (unless
/// `drop_vocabulary_header` is set) vocabulary number, and relays until either side closes.
/// A refused upstream dial closes the Mac's socket.
async fn relay(
    socket: TcpStream,
    upstream: String,
    log: Arc<watch::Sender<WireLog>>,
    registration_hold: Option<Arc<RegistrationHold>>,
    drop_vocabulary_header: bool,
) {
    let mut path = None;
    let mut bearer: Option<HeaderValue> = None;
    let mut vocabulary: Option<HeaderValue> = None;
    #[expect(
        clippy::result_large_err,
        reason = "tungstenite's server handshake callback fixes this signature"
    )]
    let recorded = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
        path = Some(request.uri().path().to_owned());
        bearer = request.headers().get(AUTHORIZATION).cloned();
        vocabulary = request.headers().get(MAC_VOCABULARY_HEADER).cloned();
        Ok(response)
    };
    let Ok(mut router) = tokio_tungstenite::accept_hdr_async(socket, recorded).await else {
        return;
    };
    let Some(path) = path else { return };
    let Ok(mut request) = format!("ws://{upstream}{path}").into_client_request() else {
        return;
    };
    if let Some(bearer) = bearer {
        request.headers_mut().insert(AUTHORIZATION, bearer);
    }
    let saw_vocabulary = vocabulary.is_some();
    let forwarded_vocabulary = !drop_vocabulary_header && saw_vocabulary;
    let dropped_vocabulary = drop_vocabulary_header && saw_vocabulary;
    if !drop_vocabulary_header && let Some(vocabulary) = vocabulary {
        request
            .headers_mut()
            .insert(MAC_VOCABULARY_HEADER, vocabulary);
    }
    let Ok((mut central, _)) = tokio_tungstenite::connect_async(request).await else {
        let _ = router.close(None).await;
        return;
    };
    let mut connection = 0;
    log.send_modify(|log| {
        log.connections += 1;
        log.live = ConnectionTraffic::default();
        if saw_vocabulary {
            log.vocabulary_headers_seen += 1;
        }
        if forwarded_vocabulary {
            log.vocabulary_headers_forwarded += 1;
        }
        if dropped_vocabulary {
            log.vocabulary_headers_dropped += 1;
        }
        connection = log.connections;
    });
    let cause = loop {
        let relayed = tokio::select! {
            from_router = router.next() => match from_router {
                Some(Ok(message)) => forward(&log, connection, &mut central, message, FrameDirection::ToCentral, registration_hold.as_deref()).await,
                Some(Err(error)) => Err(format!("the Mac's socket failed: {error}")),
                None => Err("the Mac's socket ended".to_owned()),
            },
            from_central = central.next() => match from_central {
                Some(Ok(message)) => forward(&log, connection, &mut router, message, FrameDirection::ToRouter, None).await,
                Some(Err(error)) => Err(format!("Central's socket failed: {error}")),
                None => Err("Central's socket ended".to_owned()),
            },
        };
        if let Err(cause) = relayed {
            break cause;
        }
    };
    log.send_modify(|log| {
        log.closed += 1;
        log.close_causes.push(cause);
    });
    let _ = router.close(None).await;
    let _ = central.close(None).await;
}

/// Relays and then records one message, so a recorded frame has already been handed on;
/// the cause once the relay should end.
async fn forward<Socket>(
    log: &watch::Sender<WireLog>,
    connection: usize,
    to: &mut WebSocketStream<Socket>,
    message: Message,
    direction: FrameDirection,
    registration_hold: Option<&RegistrationHold>,
) -> Result<(), String>
where
    WebSocketStream<Socket>:
        futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let relayed = match message {
        Message::Text(text) => {
            let decoded = decode_text(text.as_str(), direction);
            if let (Some(hold), Ok(frame)) = (registration_hold, &decoded) {
                hold.before_forwarding(frame).await;
            }
            let relayed = to.send(Message::Text(text)).await;
            if let Ok(frame) = decoded {
                log.send_modify(|log| {
                    log.record(WireFrame {
                        connection,
                        direction,
                        frame,
                    });
                });
            }
            relayed
        }
        Message::Binary(bytes) => to.send(Message::Binary(bytes)).await,
        Message::Close(close) => {
            let cause = format!("{direction:?} close {close:?}");
            let _ = to.send(Message::Close(close)).await;
            return Err(cause);
        }
        Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => Ok(()),
    };
    relayed.map_err(|error| format!("relaying {direction:?} failed: {error}"))
}
