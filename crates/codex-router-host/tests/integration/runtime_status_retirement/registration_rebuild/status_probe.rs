use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{collections::VecDeque, net::SocketAddr, path::Path};
use std::{
    future::Future as _,
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use switchboard_credentials_store::CREDENTIALS_DATABASE;
use switchboard_link_lease::{DiscoverySource, EnrollmentLeaseSource};
use switchboard_machine_enrollment::{
    DiscoveryAnswer, EnrollmentKey, SignInFailure, decode_discovery,
};

use central_link_protocol::{CentralCall, DataFrame, LinkFrame};
use codex_router_host::{
    HostCoordinationPaths, MessageSystemObservation, MessageSystemReason, MessageSystemStatus,
};
use futures_util::SinkExt;
use router_clock::{ManualClock, RuntimeClock};
use switchboard_central_link::{
    DialAddress,
    link_driver::{DriverSettings, LinkDriver},
    link_policy::LinkStatus,
};
use tokio::{
    io::AsyncWrite,
    net::TcpStream,
    sync::{oneshot, watch},
    task::JoinHandle,
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use super::{ORGANIZATION, Registration, TestResult, assert_operator_observation, read_frame};

mod renewal_read;

use self::renewal_read::RenewalReadCheckpoint;

#[derive(Clone)]
pub(super) struct RegistrationTransport {
    registration_hold: Arc<Mutex<Option<HeldRegistration>>>,
    renewal_read: RenewalReadCheckpoint,
}

pub(super) struct HeldRegistration {
    first_write: Option<oneshot::Sender<()>>,
    release: oneshot::Receiver<()>,
}

impl RegistrationTransport {
    pub(super) fn new() -> (Self, oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (first_write, observed) = oneshot::channel();
        let (release, released) = oneshot::channel();
        let hold = HeldRegistration {
            first_write: Some(first_write),
            release: released,
        };
        (
            Self {
                registration_hold: Arc::new(Mutex::new(Some(hold))),
                renewal_read: RenewalReadCheckpoint::default(),
            },
            observed,
            release,
        )
    }

    pub(super) fn wrap<Writer>(&self, writer: Writer) -> RegistrationHoldWriter<Writer> {
        RegistrationHoldWriter {
            hold: self
                .registration_hold
                .lock()
                .expect("registration hold")
                .take(),
            writer,
        }
    }
}

pub(super) struct RegistrationHoldWriter<Writer> {
    hold: Option<HeldRegistration>,
    writer: Writer,
}

impl<Writer: AsyncWrite + Unpin> AsyncWrite for RegistrationHoldWriter<Writer> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        // The real HTTP upgrade precedes this first masked WebSocket Text frame, the
        // run registration. Blocking it holds the welcomed, admitted driver unregistered.
        if bytes.first() == Some(&0x81)
            && let Some(hold) = &mut self.hold
        {
            if let Some(first) = hold.first_write.take() {
                let _ = first.send(());
            }
            match Pin::new(&mut hold.release).poll(context) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Ok(())) => self.hold = None,
                Poll::Ready(Err(_)) => {
                    return Poll::Ready(Err(io::Error::other("registration hold dropped")));
                }
            }
        }
        Pin::new(&mut self.writer).poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.writer).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.writer).poll_shutdown(context)
    }
}

#[derive(Default)]
pub(super) struct StatusHistory {
    pub(super) driver: Vec<LinkStatus>,
    pub(super) message_system: Vec<MessageSystemObservation>,
}

pub(super) fn collect_status(
    mut driver: watch::Receiver<LinkStatus>,
    mut message_system: watch::Receiver<MessageSystemObservation>,
) -> (
    oneshot::Sender<()>,
    oneshot::Receiver<()>,
    JoinHandle<StatusHistory>,
) {
    let (stop, mut stopping) = oneshot::channel();
    let (ready, started) = oneshot::channel();
    let collector = tokio::spawn(async move {
        let mut history = StatusHistory {
            driver: vec![driver.borrow_and_update().clone()],
            message_system: vec![*message_system.borrow_and_update()],
        };
        let _ = ready.send(());
        loop {
            tokio::select! {
                biased;
                changed = driver.changed() => {
                    if changed.is_err() { break; }
                    history.driver.push(driver.borrow_and_update().clone());
                }
                changed = message_system.changed() => {
                    if changed.is_err() { break; }
                    history.message_system.push(*message_system.borrow_and_update());
                }
                _ = &mut stopping => break,
            }
        }
        history
    });
    (stop, started, collector)
}

impl StatusHistory {
    pub(super) fn saw_connected(&self) -> bool {
        self.driver
            .iter()
            .any(|status| matches!(status, LinkStatus::Connected { .. }))
            || self
                .message_system
                .iter()
                .any(|observation| observation.status == MessageSystemStatus::Connected)
    }
}

pub(super) async fn exercise_refusal_through_renewal(
    socket: &mut WebSocketStream<TcpStream>,
    registration: &Registration,
    paths: &HostCoordinationPaths,
    clock: &ManualClock,
    status: &mut watch::Receiver<MessageSystemObservation>,
    transport: &RegistrationTransport,
) -> TestResult {
    use central_link_protocol::{LinkCallRefusal, MachineLinkCloseCode};
    clock.advance(Duration::from_secs(5))?;
    let LinkFrame::Data(DataFrame::RenewMachineToken { correlation_id, .. }) =
        read_frame(socket).await?
    else {
        return Err("renewal must be in flight while the registration answer is held".into());
    };
    send_json(socket, serde_json::json!({
        "kind": "centralCallReply",
        "correlationId": registration.correlation,
        "result": { "kind": "refused", "reason": LinkCallRefusal::AuthorityLapsed { cause: MachineLinkCloseCode::Expired } }
    })).await?;
    status
        .wait_for(|status| status.reason == MessageSystemReason::AuthorityExpired)
        .await?;
    assert_operator_observation(
        paths,
        MessageSystemStatus::RegistrationFailed,
        MessageSystemReason::AuthorityExpired,
    )
    .await?;
    let renewal = serde_json::json!({
        "kind":"machineTokenRenewal",
        "correlationId":correlation_id,
        "result": {
            "kind":"renewed",
            "centralTime":"2030-01-01T00:00:05Z",
            "effectiveExpiresAt":"2030-01-01T00:10:05Z"
        }
    })
    .to_string();
    let resumed_read = transport.renewal_read.after_text(&renewal)?;
    socket.send(Message::Text(renewal.into())).await?;
    // The driver handles a complete text frame before polling the carrier again.
    // The test clock stays below the registration retry while we observe it.
    resumed_read.await?;
    assert_operator_observation(
        paths,
        MessageSystemStatus::RegistrationFailed,
        MessageSystemReason::AuthorityExpired,
    )
    .await?;
    Ok(())
}

pub(super) async fn answer_closed_session_lookup(
    socket: &mut WebSocketStream<TcpStream>,
) -> TestResult {
    let LinkFrame::Data(DataFrame::CallCentral {
        correlation_id,
        request,
    }) = read_frame(socket).await?
    else {
        return Err("expected session reconciliation after registration".into());
    };
    let CentralCall::ListClosedMachineSessions(request) = *request else {
        return Err("expected the registered link to list closed sessions".into());
    };
    assert_eq!(request.target.as_str(), ORGANIZATION);
    assert!(request.body.after_closed_at.is_none());
    assert!(request.body.after_session_id.is_none());
    send_json(
        socket,
        serde_json::json!({
            "kind": "centralCallReply",
            "correlationId": correlation_id,
            "result": { "kind": "answered", "reply": { "call": "listClosedMachineSessions",
                "envelope": { "target": request.target, "body": { "sessions": [], "next": null } }
            }}
        }),
    )
    .await
}

async fn send_json(
    socket: &mut WebSocketStream<TcpStream>,
    value: serde_json::Value,
) -> TestResult {
    socket.send(Message::Text(value.to_string().into())).await?;
    Ok(())
}

type DiscoveryAnswerReceiver = oneshot::Receiver<Result<DiscoveryAnswer, SignInFailure>>;

#[derive(Clone)]
pub(super) struct ScriptedDiscovery(Arc<Mutex<VecDeque<DiscoveryAnswerReceiver>>>);

impl DiscoverySource for ScriptedDiscovery {
    async fn discover(&self) -> Result<DiscoveryAnswer, SignInFailure> {
        let receiver = self.0.lock().expect("discovery script").pop_front();
        match receiver {
            Some(receiver) => receiver.await.expect("discovery answer"),
            None => Ok(discovered_address()),
        }
    }
}

pub(super) fn discovered_address() -> DiscoveryAnswer {
    decode_discovery(br#"{"client_id":"01890f2e-7b4c-7cc0-98c4-000000000091","link_url":"https://central.example/v1/organizations/{organization_id}/link"}"#)
        .expect("scripted discovery")
}

type DiscoveryAnswerSender = oneshot::Sender<Result<DiscoveryAnswer, SignInFailure>>;

impl ScriptedDiscovery {
    pub(super) fn held_then_retry() -> (Self, DiscoveryAnswerSender, DiscoveryAnswerSender) {
        let (unavailable, first_answer) = oneshot::channel();
        let (available, second_answer) = oneshot::channel();
        let discovery = Self(Arc::new(Mutex::new(VecDeque::from([
            first_answer,
            second_answer,
        ]))));
        (discovery, unavailable, available)
    }
}

// Hide the fixture table while the real store worker performs an immediate
// metadata reread. Its five-second failure retry differs from the driver join
// budget, which was armed before the one-second clock step below.
pub(super) async fn exercise_failed_metadata_read(
    root: &Path,
    paths: &HostCoordinationPaths,
    clock: &ManualClock,
    reread: &(dyn Fn() -> bool + Send),
) -> TestResult {
    clock.advance(Duration::from_secs(1))?;
    let options = SqliteConnectOptions::new().filename(root.join(CREDENTIALS_DATABASE));
    let mut connection = SqliteConnection::connect_with(&options).await?;
    sqlx::query("ALTER TABLE machine_identity RENAME TO fixture_hidden_identity")
        .execute(&mut connection)
        .await?;
    assert!(reread());
    let retry_at = clock.monotonic_now().after(Duration::from_secs(5));
    clock.not_due_check_now(retry_at).await;
    let result = assert_operator_observation(
        paths,
        MessageSystemStatus::Stopping,
        MessageSystemReason::EnrollmentRevoked,
    )
    .await;
    sqlx::query("ALTER TABLE fixture_hidden_identity RENAME TO machine_identity")
        .execute(&mut connection)
        .await?;
    connection.close().await?;
    result
}

pub(super) async fn run_loopback(
    mut driver: LinkDriver<EnrollmentKey, EnrollmentLeaseSource>,
    address: String,
    socket: SocketAddr,
    transport: RegistrationTransport,
) {
    let mut discovered = driver.settings.clone();
    let project = |settings: &DriverSettings<EnrollmentKey>| DriverSettings {
        binding: settings.binding.clone(),
        address: settings.address.as_ref().map_or_else(
            |error| Err(*error),
            |_| DialAddress::test_loopback(&address),
        ),
    };
    let (publish, received) = watch::channel(project(&discovered.borrow_and_update()));
    driver.settings = received;
    let running = driver.run_with_test_transport(move || {
        let transport = transport.clone();
        async move {
            let (reader, writer) = TcpStream::connect(socket).await?.into_split();
            Ok(tokio::io::join(
                transport.renewal_read.wrap(reader),
                transport.wrap(writer),
            ))
        }
    });
    tokio::pin!(running);
    loop {
        tokio::select! {
            biased;
            () = &mut running => return,
            update = discovered.changed() => {
                if update.is_err() {
                    drop(publish);
                    running.await;
                    return;
                }
                publish.send_replace(project(&discovered.borrow_and_update()));
            }
        }
    }
}
