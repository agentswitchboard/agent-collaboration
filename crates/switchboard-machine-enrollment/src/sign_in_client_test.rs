//! Header-first classification of transient sign-in statuses on a real loopback
//! socket. Each exchange answers one request with a raw status line and headers,
//! then either withholds every body byte while keeping the socket open, or
//! streams a body larger than the 64 KiB answer cap.
//!
//! The injected clock never moves, so an answer that arrives at all arrived
//! strictly before the 30-second sign-in wait. A client that waited for the
//! withheld body would never answer; the runner bounds these cases instead of a
//! Tokio timer (`.config/nextest.toml`, AGENTS.md "Time").

use router_clock::ClockNow as _;
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use url::Url;

use super::{EnrollmentRequest, HttpRefreshSource, SignInClient};
use crate::{
    InvalidReason, MachineId, PollAnswer, RefreshAnswer, RefreshCredential, RefreshSource,
    SecretValue, SignInFailure,
};

const TRANSIENT: [(u16, &str); 8] = [
    (429, "Too Many Requests"),
    (500, "Internal Server Error"),
    (501, "Not Implemented"),
    (502, "Bad Gateway"),
    (503, "Service Unavailable"),
    (504, "Gateway Timeout"),
    (505, "HTTP Version Not Supported"),
    (511, "Network Authentication Required"),
];
/// 70 KiB: above the 64 KiB answer cap.
const OVERSIZED_BODY: usize = 70 * 1024;
const ROUTER_CLIENT: &str = "019a0000-0000-7000-8000-000000000001";
const ENROLLMENT: &str = "019a0000-0000-7000-8000-000000000002";
const MACHINE: &str = "019a0000-0000-7000-8000-000000000005";
const ORGANIZATION: &str = "019a0000-0000-7000-8000-000000000006";

#[derive(Clone, Copy, Debug)]
enum Caller {
    Discover,
    Start,
    Poll,
    Refresh,
}

const CALLERS: [Caller; 4] = [
    Caller::Discover,
    Caller::Start,
    Caller::Poll,
    Caller::Refresh,
];

/// Each caller's answer, reduced to the classification under test.
#[derive(Debug, PartialEq, Eq)]
enum Classified {
    Unavailable(Option<Duration>),
    Oversized,
    Other(String),
}

#[derive(Clone, Copy, Debug)]
enum BodyPlan {
    /// Declare a body, write none of it, and keep the socket open.
    Withheld,
    /// Declare `Content-Length` and stream that many bytes of HTML.
    DeclaredHtml(usize),
    /// Stream that many bytes of HTML as chunks, with no declared length.
    ChunkedHtml(usize),
}

/// What the scripted server saw after it answered.
#[derive(Debug, PartialEq, Eq)]
struct Served {
    body_bytes_written: usize,
    client_closed: bool,
}

struct Exchange {
    clock: Arc<ManualClock>,
    client: SignInClient,
    served: JoinHandle<Served>,
}

impl Exchange {
    async fn start(status: (u16, &str), retry_after: Option<&str>, body: BodyPlan) -> Self {
        // The sign-in client needs the TLS provider every process entry installs first.
        switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
        let origin: Url = format!("http://{}/", listener.local_addr().expect("address"))
            .parse()
            .expect("origin");
        let mut head = format!(
            "HTTP/1.1 {} {}\r\ncontent-type: text/html\r\n",
            status.0, status.1
        );
        match body {
            BodyPlan::Withheld => head.push_str("content-length: 512\r\n"),
            BodyPlan::DeclaredHtml(length) => {
                head.push_str(&format!("content-length: {length}\r\n"))
            }
            BodyPlan::ChunkedHtml(_) => head.push_str("transfer-encoding: chunked\r\n"),
        }
        if let Some(value) = retry_after {
            head.push_str(&format!("retry-after: {value}\r\n"));
        }
        head.push_str("\r\n");
        let served = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("request connection");
            read_request(&mut socket).await;
            socket
                .write_all(head.as_bytes())
                .await
                .expect("status and headers");
            let body_bytes_written = write_body(&mut socket, body).await;
            Served {
                body_bytes_written,
                client_closed: wait_for_client_close(&mut socket).await,
            }
        });
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let client = SignInClient::new_loopback_for_test(
            origin,
            Arc::clone(&clock) as Arc<dyn RuntimeClock + Send + Sync>,
            |_| {},
        )
        .expect("loopback client");
        Self {
            clock,
            client,
            served,
        }
    }

    /// Runs one caller against the scripted answer and checks no time passed.
    async fn call(self, caller: Caller) -> (Classified, Served) {
        let started = self.clock.monotonic_now();
        let classified = classify(&self.client, caller).await;
        assert_eq!(
            self.clock.monotonic_now(),
            started,
            "the answer must not wait on the injected clock"
        );
        assert_eq!(started, ClockInstant::ZERO);
        drop(self.client);
        (classified, self.served.await.expect("scripted server"))
    }
}

async fn classify(client: &SignInClient, caller: Caller) -> Classified {
    let failure = |failure: SignInFailure| match failure {
        SignInFailure::Unavailable { retry_after } => Classified::Unavailable(retry_after),
        SignInFailure::Invalid {
            reason: InvalidReason::OversizedAnswer,
        } => Classified::Oversized,
        SignInFailure::Invalid { reason } => Classified::Other(format!("{reason:?}")),
    };
    match caller {
        Caller::Discover => match client.discover().await {
            Ok(_) => Classified::Other("discovered".to_owned()),
            Err(error) => failure(error),
        },
        Caller::Start => {
            let machine_id: MachineId = MACHINE.parse().expect("machine");
            let request = EnrollmentRequest {
                machine_id: &machine_id,
                machine_label: "Test Mac",
                organization_id: ORGANIZATION.parse().expect("organization"),
            };
            match client
                .start(ROUTER_CLIENT.parse().expect("client"), request)
                .await
            {
                Ok(_) => Classified::Other("started".to_owned()),
                Err(error) => failure(error),
            }
        }
        Caller::Poll => {
            let device_code = SecretValue::new("device-code".to_owned()).expect("code");
            match client
                .poll(ROUTER_CLIENT.parse().expect("client"), &device_code)
                .await
            {
                PollAnswer::Unavailable { retry_after } => Classified::Unavailable(retry_after),
                PollAnswer::Invalid {
                    reason: InvalidReason::OversizedAnswer,
                } => Classified::Oversized,
                other => Classified::Other(format!("{other:?}")),
            }
        }
        Caller::Refresh => {
            let credential = RefreshCredential {
                enrollment_id: ENROLLMENT.parse().expect("enrollment"),
                refresh_token: SecretValue::new("refresh-token".to_owned()).expect("token"),
            };
            match HttpRefreshSource(client.clone()).refresh(&credential).await {
                RefreshAnswer::Unavailable { retry_after } => Classified::Unavailable(retry_after),
                RefreshAnswer::OversizedReply => Classified::Oversized,
                other => Classified::Other(format!("{other:?}")),
            }
        }
    }
}

async fn read_request(socket: &mut TcpStream) {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 1024];
    let header_end = loop {
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
        let read = socket.read(&mut chunk).await.expect("request bytes");
        assert_ne!(read, 0, "the client closed before sending its request");
        bytes.extend_from_slice(chunk.get(..read).expect("read length"));
    };
    let head = String::from_utf8_lossy(bytes.get(..header_end).expect("head")).to_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .map_or(0, |value| value.trim().parse::<usize>().expect("length"));
    while bytes.len() < header_end + length {
        let read = socket.read(&mut chunk).await.expect("form bytes");
        assert_ne!(read, 0, "the client closed before sending its form");
        bytes.extend_from_slice(chunk.get(..read).expect("read length"));
    }
}

/// Writes the planned body. The client may stop reading and close at any
/// point, so a failed write ends the body rather than the test.
async fn write_body(socket: &mut TcpStream, body: BodyPlan) -> usize {
    let html = |length: usize| "<p>upstream unavailable</p>".bytes().cycle().take(length);
    let mut written = 0;
    match body {
        BodyPlan::Withheld => {}
        BodyPlan::DeclaredHtml(length) => {
            for piece in html(length).collect::<Vec<_>>().chunks(1024) {
                if socket.write_all(piece).await.is_err() {
                    break;
                }
                written += piece.len();
            }
        }
        BodyPlan::ChunkedHtml(length) => {
            for piece in html(length).collect::<Vec<_>>().chunks(1024) {
                let mut frame = format!("{:x}\r\n", piece.len()).into_bytes();
                frame.extend_from_slice(piece);
                frame.extend_from_slice(b"\r\n");
                if socket.write_all(&frame).await.is_err() {
                    break;
                }
                written += piece.len();
            }
            let _ = socket.write_all(b"0\r\n\r\n").await;
        }
    }
    written
}

/// Holds the socket open until the client closes or resets it.
async fn wait_for_client_close(socket: &mut TcpStream) -> bool {
    let mut rest = [0_u8; 1024];
    loop {
        match socket.read(&mut rest).await {
            Ok(0) | Err(_) => return true,
            Ok(_) => {}
        }
    }
}

fn retry_after_cases() -> [(Option<String>, Option<Duration>); 3] {
    // The client anchors HTTP dates to the injected clock's UTC reading, which
    // starts at the Unix epoch here.
    let date = httpdate::fmt_http_date(SystemTime::UNIX_EPOCH + Duration::from_secs(40));
    [
        (None, None),
        (Some("17".to_owned()), Some(Duration::from_secs(17))),
        (Some(date), Some(Duration::from_secs(40))),
    ]
}

#[tokio::test]
async fn transient_statuses_answer_from_headers_while_every_body_byte_is_withheld() {
    for status in TRANSIENT {
        for (header, expected) in retry_after_cases() {
            for caller in CALLERS {
                let exchange = Exchange::start(status, header.as_deref(), BodyPlan::Withheld).await;
                let (classified, served) = exchange.call(caller).await;
                assert_eq!(
                    classified,
                    Classified::Unavailable(expected),
                    "{caller:?} {status:?} retry-after {header:?}"
                );
                assert_eq!(
                    served,
                    Served {
                        body_bytes_written: 0,
                        client_closed: true,
                    },
                    "{caller:?} {status:?}: the answer came with no body byte on the wire"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_seventy_kib_transient_page_is_unavailable_not_oversized() {
    for body in [
        BodyPlan::DeclaredHtml(OVERSIZED_BODY),
        BodyPlan::ChunkedHtml(OVERSIZED_BODY),
    ] {
        for status in [(503, "Service Unavailable"), (502, "Bad Gateway")] {
            for caller in CALLERS {
                let exchange = Exchange::start(status, Some("23"), body).await;
                let (classified, served) = exchange.call(caller).await;
                assert_eq!(
                    classified,
                    Classified::Unavailable(Some(Duration::from_secs(23))),
                    "{caller:?} {status:?} {body:?}"
                );
                assert!(served.client_closed, "{caller:?} {body:?}");
            }
        }
    }
}

#[tokio::test]
async fn non_transient_seventy_kib_answers_still_hit_the_answer_cap() {
    for body in [
        BodyPlan::DeclaredHtml(OVERSIZED_BODY),
        BodyPlan::ChunkedHtml(OVERSIZED_BODY),
    ] {
        for status in [(200, "OK"), (404, "Not Found"), (400, "Bad Request")] {
            for caller in CALLERS {
                let exchange = Exchange::start(status, Some("23"), body).await;
                let (classified, _) = exchange.call(caller).await;
                assert_eq!(
                    classified,
                    Classified::Oversized,
                    "{caller:?} {status:?} {body:?}"
                );
            }
        }
    }
}
