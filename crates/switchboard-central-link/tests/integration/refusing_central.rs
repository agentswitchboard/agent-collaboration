//! A Central that accepts this Mac and then refuses what it announces.
use std::time::Duration;

use futures_util::SinkExt;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};

use super::{
    Fixture,
    credential_diagnostics::{capture_trace, warnings},
    run_registration::pong,
    tick, welcome,
};

const REFUSED: &str = "Central closed the link with code 1002 (Protocol)";

async fn refuse(socket: &mut WebSocketStream<TcpStream>) {
    socket
        .send(Message::Close(Some(CloseFrame {
            code: CloseCode::Protocol,
            reason: "text from central".into(),
        })))
        .await
        .unwrap();
}

/// Lets the driver's pause of exactly `pause` seconds pass and takes its next connection.
async fn reconnect_after(
    fixture: &Fixture,
    now: &mut u64,
    pause: u64,
) -> WebSocketStream<TcpStream> {
    *now += pause;
    fixture.clock.not_due_check_now(tick(*now)).await;
    fixture.clock.advance(Duration::from_secs(pause)).unwrap();
    fixture.accept().await
}

#[tokio::test]
async fn a_central_that_registers_and_then_refuses_meets_a_growing_pause_and_one_warning() {
    let _diagnostics = capture_trace();
    let fixture = Fixture::new().await;
    let mut now = 0;
    let mut socket = fixture.accept().await;
    for pause in [1, 2, 4, 8, 16, 30, 30] {
        // Registration is answered and the announcement read before the refusal.
        welcome(&mut socket).await;
        refuse(&mut socket).await;
        socket = reconnect_after(&fixture, &mut now, pause).await;
        assert_eq!(warnings(), [REFUSED]);
    }

    // Another reason is told once more.
    welcome(&mut socket).await;
    socket.send(Message::Close(None)).await.unwrap();
    socket = reconnect_after(&fixture, &mut now, 30).await;
    let without_code = "Central closed the link without a code";
    assert_eq!(warnings(), [REFUSED, without_code]);

    // One answered heartbeat: the first pause again, and the end is news again.
    welcome(&mut socket).await;
    fixture.clock.not_due_check_now(tick(now + 20)).await;
    fixture.clock.advance(Duration::from_secs(20)).unwrap();
    now += 20;
    pong(&mut socket).await;
    socket.send(Message::Close(None)).await.unwrap();
    let _next = reconnect_after(&fixture, &mut now, 1).await;
    assert_eq!(warnings(), [REFUSED, without_code, without_code]);
    fixture.stop().await;
}
