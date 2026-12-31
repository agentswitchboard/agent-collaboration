//! Relay the actual enrolled Mac WebSocket onto Tokio Central in test journeys.

use central_link_protocol::{
    CentralCall, CentralCallReply, DataFrame, FrameDirection, LinkFrame, TypedCallResult,
    approval_rpc::RegisterRunReply, decode_text,
};
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, RegisterFleetSessionReply, RegisterMode,
    SessionSettlement,
};
use futures_util::{SinkExt as _, StreamExt as _};
use switchboard_central_link::DialAddress;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::JoinHandle,
};
use tokio_tungstenite::{
    accept_hdr_async, connect_async,
    tungstenite::{
        Message,
        client::IntoClientRequest as _,
        handshake::server::{Request, Response},
        http::header::AUTHORIZATION,
    },
};
use workspace_ids::{CentralSessionId, SessionId, WorkspaceId};

#[derive(Clone, Default)]
pub(in crate::external_provider_supervisor::provider_conversation_backend) struct CentralWireCounts
{
    pub(in crate::external_provider_supervisor::provider_conversation_backend) register_run: usize,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) ended_since: usize,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) register_session:
        usize,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) initial_registers:
        usize,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) initial_workspaces:
        Vec<(SessionId, Option<WorkspaceId>)>,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) end_session: usize,
}

pub(in crate::external_provider_supervisor::provider_conversation_backend) struct RegisterReplyHold
{
    observed: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

impl RegisterReplyHold {
    pub(in crate::external_provider_supervisor::provider_conversation_backend) fn new()
    -> (Self, oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (observed, arrived) = oneshot::channel();
        let (resume, release) = oneshot::channel();
        (Self { observed, release }, arrived, resume)
    }
}

#[derive(Default)]
struct CarrierObservation {
    recovery_walk: Option<tokio::sync::mpsc::UnboundedSender<()>>,
    hold_register: Option<RegisterReplyHold>,
    hold_run_registration: Option<RegisterReplyHold>,
    drop_register: Option<oneshot::Sender<CommittedRegistration>>,
    drop_end: Option<oneshot::Sender<CommittedEnd>>,
    registered: Option<oneshot::Sender<()>>,
    end_request: Option<oneshot::Sender<EndFleetSession>>,
    cut: Option<oneshot::Receiver<()>>,
}

pub(in crate::external_provider_supervisor::provider_conversation_backend) struct CommittedRegistration
{
    pub(in crate::external_provider_supervisor::provider_conversation_backend) central_id:
        CentralSessionId,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) address:
        workspace_ids::SessionRef,
}

pub(in crate::external_provider_supervisor::provider_conversation_backend) struct CommittedEnd {
    pub(in crate::external_provider_supervisor::provider_conversation_backend) central_id:
        CentralSessionId,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) address:
        workspace_ids::SessionRef,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) settlement:
        SessionSettlement,
}

pub(in crate::external_provider_supervisor::provider_conversation_backend) struct ReconnectingRegisterTap
{
    pub(in crate::external_provider_supervisor::provider_conversation_backend) address: DialAddress,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) old_carrier_closed:
        oneshot::Receiver<CentralWireCounts>,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) second_registered:
        oneshot::Receiver<()>,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) replacement_end:
        oneshot::Receiver<EndFleetSession>,
    pub(in crate::external_provider_supervisor::provider_conversation_backend) counts:
        JoinHandle<(CentralWireCounts, CentralWireCounts)>,
}

pub(in crate::external_provider_supervisor::provider_conversation_backend) async fn start_register_wire_tap(
    upstream_url: String,
    organization: &str,
    register_reply_hold: Option<RegisterReplyHold>,
) -> (DialAddress, JoinHandle<CentralWireCounts>) {
    let (listener, address) = bind_wire_tap(organization).await;
    let wire_tap = tokio::spawn(async move {
        let (incoming, _) = listener.accept().await.unwrap();
        observe_carrier(
            incoming,
            &upstream_url,
            CarrierObservation {
                hold_register: register_reply_hold,
                ..Default::default()
            },
        )
        .await
    });
    (address, wire_tap)
}

pub(super) async fn start_reconnecting_register_wire_tap(
    upstream_url: String,
    organization: &str,
    hold_replacement: RegisterReplyHold,
) -> (
    ReconnectingRegisterTap,
    oneshot::Receiver<CommittedRegistration>,
) {
    let (drop_register, first_commit) = oneshot::channel();
    let tap = start_two_carrier_tap(
        upstream_url,
        organization,
        CarrierObservation {
            drop_register: Some(drop_register),
            ..Default::default()
        },
        Some(hold_replacement),
    )
    .await;
    (tap, first_commit)
}

pub(in crate::external_provider_supervisor::provider_conversation_backend) async fn start_cut_before_register_wire_tap(
    upstream_url: String,
    organization: &str,
) -> (ReconnectingRegisterTap, oneshot::Sender<()>) {
    let (cut_first, cut) = oneshot::channel();
    let tap = start_two_carrier_tap(
        upstream_url,
        organization,
        CarrierObservation {
            cut: Some(cut),
            ..Default::default()
        },
        None,
    )
    .await;
    (tap, cut_first)
}

pub(in crate::external_provider_supervisor::provider_conversation_backend) async fn start_dropped_end_reconnect_wire_tap(
    upstream_url: String,
    organization: &str,
) -> (
    ReconnectingRegisterTap,
    oneshot::Receiver<CommittedEnd>,
    oneshot::Sender<()>,
) {
    let (drop_end, committed_end) = oneshot::channel();
    let (cut_carrier, cut) = oneshot::channel();
    let tap = start_two_carrier_tap(
        upstream_url,
        organization,
        CarrierObservation {
            drop_end: Some(drop_end),
            cut: Some(cut),
            ..Default::default()
        },
        None,
    )
    .await;
    (tap, committed_end, cut_carrier)
}

async fn start_two_carrier_tap(
    upstream_url: String,
    organization: &str,
    first_observation: CarrierObservation,
    hold_replacement: Option<RegisterReplyHold>,
) -> ReconnectingRegisterTap {
    let (listener, address) = bind_wire_tap(organization).await;
    let (retired, old_carrier_closed) = oneshot::channel();
    let (registered, second_registered) = oneshot::channel();
    let (end_request, replacement_end) = oneshot::channel();
    let counts = tokio::spawn(async move {
        let (incoming, _) = listener.accept().await.unwrap();
        let first = observe_carrier(incoming, &upstream_url, first_observation).await;
        assert!(retired.send(first.clone()).is_ok());
        let (incoming, _) = listener.accept().await.unwrap();
        let second = observe_carrier(
            incoming,
            &upstream_url,
            CarrierObservation {
                hold_run_registration: hold_replacement,
                registered: Some(registered),
                end_request: Some(end_request),
                ..Default::default()
            },
        )
        .await;
        (first, second)
    });
    ReconnectingRegisterTap {
        address,
        old_carrier_closed,
        second_registered,
        replacement_end,
        counts,
    }
}

async fn bind_wire_tap(organization: &str) -> (TcpListener, DialAddress) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = DialAddress::test_loopback(&format!(
        "ws://{}/v1/organizations/{organization}/link",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    (listener, address)
}

#[expect(
    clippy::result_large_err,
    reason = "Tungstenite fixes the test relay's handshake callback error type."
)]
async fn observe_carrier(
    incoming: TcpStream,
    upstream_url: &str,
    mut observation: CarrierObservation,
) -> CentralWireCounts {
    let mut authorization = None;
    let mut vocabulary = None;
    let mut mac = accept_hdr_async(incoming, |request: &Request, response: Response| {
        authorization = request.headers().get(AUTHORIZATION).cloned();
        vocabulary = request
            .headers()
            .get(central_link_protocol::MAC_VOCABULARY_HEADER)
            .cloned();
        Ok(response)
    })
    .await
    .unwrap();
    let mut request = upstream_url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert(AUTHORIZATION, authorization.unwrap());
    if let Some(vocabulary) = vocabulary {
        request
            .headers_mut()
            .insert(central_link_protocol::MAC_VOCABULARY_HEADER, vocabulary);
    }
    let (mut central, _) = connect_async(request).await.unwrap();
    let mut counts = CentralWireCounts::default();
    loop {
        tokio::select! {
            () = await_transport_cut(&mut observation.cut) => break,
            from_mac = mac.next() => {
                let Some(Ok(frame)) = from_mac else { break };
                let end_seen = observation.observe_call(&frame, &mut counts);
                let closing = frame.is_close();
                central.send(frame).await.unwrap();
                if let Some((seen, end)) = end_seen { seen.send(end).unwrap(); }
                if closing { break }
            }
            from_central = central.next() => {
                let Some(Ok(frame)) = from_central else { break };
                let closing = frame.is_close();
                let ready = match observation.observe_answer(&frame).await {
                    AnswerForwarding::Discard => continue,
                    AnswerForwarding::Forward { ready } => ready,
                };
                mac.send(frame).await.unwrap();
                if let Some(ready) = ready { ready.send(()).unwrap(); }
                if closing { break }
            }
        }
    }
    counts
}

async fn await_transport_cut(cut: &mut Option<oneshot::Receiver<()>>) {
    match cut {
        Some(cut) => cut.await.unwrap(),
        None => std::future::pending().await,
    }
}

enum AnswerForwarding {
    Discard,
    Forward { ready: Option<oneshot::Sender<()>> },
}

impl CarrierObservation {
    fn observe_call(
        &mut self,
        frame: &Message,
        counts: &mut CentralWireCounts,
    ) -> Option<(oneshot::Sender<EndFleetSession>, EndFleetSession)> {
        let Message::Text(text) = frame else {
            return None;
        };
        let LinkFrame::Data(DataFrame::CallCentral { request, .. }) =
            decode_text(text.as_str(), FrameDirection::ToCentral).unwrap()
        else {
            return None;
        };
        match *request {
            CentralCall::ListClosedMachineSessions(_) => {
                if let Some(walk) = self.recovery_walk.take() {
                    walk.send(()).unwrap();
                }
            }
            CentralCall::RegisterRun(_) => counts.register_run += 1,
            CentralCall::EndedSessionsSince(_) => counts.ended_since += 1,
            CentralCall::RegisterFleetSession(register) => {
                counts.register_session += 1;
                if matches!(register.body.mode, RegisterMode::Initial {}) {
                    counts.initial_registers += 1;
                    counts
                        .initial_workspaces
                        .push((register.body.agent_session_id, register.body.workspace_id));
                }
            }
            CentralCall::EndFleetSession(end) => {
                counts.end_session += 1;
                return self.end_request.take().map(|seen| (seen, end.body));
            }
            _ => {}
        }
        None
    }

    async fn observe_answer(&mut self, frame: &Message) -> AnswerForwarding {
        let Message::Text(text) = frame else {
            return AnswerForwarding::Forward { ready: None };
        };
        let LinkFrame::Data(DataFrame::CentralCallReply { result, .. }) =
            decode_text(text.as_str(), FrameDirection::ToRouter).unwrap()
        else {
            return AnswerForwarding::Forward { ready: None };
        };
        if let TypedCallResult::Answered { reply } = *result {
            match reply {
                CentralCallReply::RegisterRun(answer)
                    if matches!(answer.body, RegisterRunReply::Registered {}) =>
                {
                    if let Some(hold) = self.hold_run_registration.take() {
                        hold.observed.send(()).unwrap();
                        hold.release.await.unwrap();
                    }
                    return AnswerForwarding::Forward {
                        ready: self.registered.take(),
                    };
                }
                CentralCallReply::RegisterFleetSession(answer) => {
                    if let RegisterFleetSessionReply::Registered {
                        central_session_id,
                        address,
                        ..
                    } = answer.body
                        && let Some(dropped) = self.drop_register.take()
                    {
                        assert!(
                            dropped
                                .send(CommittedRegistration {
                                    central_id: central_session_id,
                                    address,
                                })
                                .is_ok()
                        );
                        return AnswerForwarding::Discard;
                    }
                    if let Some(hold) = self.hold_register.take() {
                        hold.observed.send(()).unwrap();
                        hold.release.await.unwrap();
                    }
                }
                CentralCallReply::EndFleetSession(answer) => {
                    if let EndFleetSessionReply::Settled {
                        central_session_id,
                        address,
                        settlement,
                    } = answer.body
                        && let Some(dropped) = self.drop_end.take()
                    {
                        assert!(
                            dropped
                                .send(CommittedEnd {
                                    central_id: central_session_id,
                                    address,
                                    settlement,
                                })
                                .is_ok()
                        );
                        return AnswerForwarding::Discard;
                    }
                }
                _ => {}
            }
        }
        AnswerForwarding::Forward { ready: None }
    }
}

pub(in crate::external_provider_supervisor::provider_conversation_backend) async fn startup_recovery_tap(
    upstream: String,
    organization: &str,
) -> (
    DialAddress,
    tokio::sync::mpsc::UnboundedReceiver<()>,
    JoinHandle<CentralWireCounts>,
) {
    let (listener, address) = bind_wire_tap(organization).await;
    let (observed, walks) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let mut total = CentralWireCounts::default();
        for _ in 0..3 {
            let (incoming, _) = listener.accept().await.unwrap();
            let counts = observe_carrier(
                incoming,
                &upstream,
                CarrierObservation {
                    recovery_walk: Some(observed.clone()),
                    ..Default::default()
                },
            )
            .await;
            total.register_run += counts.register_run;
            total.register_session += counts.register_session;
            total.initial_registers += counts.initial_registers;
            total.end_session += counts.end_session;
        }
        total
    });
    (address, walks, task)
}
