use futures_util::SinkExt;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Error, Message, protocol::Role},
};

use super::{MAX_OUTBOUND_TEXT_BYTES, socket_config};

#[path = "http_upgrade_budget_test.rs"]
mod http_upgrade_budget;

#[path = "socket_upgrade_tls_matrix_test.rs"]
mod tls_matrix;

#[tokio::test]
async fn default_connector_opens_raw_tcp_for_the_https_layer() {
    use hyper_util::{client::legacy::connect::HttpConnector, rt::TokioIo};
    use tokio::net::{TcpListener, TcpStream};
    use tower_service::Service;

    use crate::wire_write_fence::default_http_connector;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut connector: HttpConnector = default_http_connector();
    let (stream, (_, peer)): (TokioIo<TcpStream>, _) = tokio::join!(
        async {
            connector
                .call(format!("https://{address}/link").parse().unwrap())
                .await
                .unwrap()
        },
        async { listener.accept().await.unwrap() },
    );
    assert_eq!(stream.inner().peer_addr().unwrap(), address);
    assert_eq!(stream.inner().local_addr().unwrap(), peer);
}

#[tokio::test]
async fn masked_write_buffer_accepts_its_exact_limit_and_refuses_one_more_byte() {
    for difference in [0, 1] {
        let (stream, _blocked_peer) = tokio::io::duplex(1);
        let mut socket =
            WebSocketStream::from_raw_socket(stream, Role::Client, Some(socket_config())).await;
        let result = socket.start_send_unpin(Message::Text(
            "a".repeat(MAX_OUTBOUND_TEXT_BYTES + difference).into(),
        ));
        if difference == 0 {
            assert!(
                result.is_ok(),
                "the write buffer holds exactly one capped masked frame"
            );
        } else {
            assert!(
                matches!(result, Err(Error::WriteBufferFull(_))),
                "a masked frame one byte over the buffer cap must be refused before buffering"
            );
        }
    }
}

#[cfg(feature = "test-support")]
#[tokio::test]
async fn oversized_bearer_fails_before_the_http_upgrade() {
    use central_link_protocol::MachineTokenText;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::{DialAddress, DialFailure, MAX_CREDENTIAL_BYTES};
    use crate::wire_write_fence::default_http_connector;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dial =
        DialAddress::test_loopback(&format!("ws://{}/fixture", listener.local_addr().unwrap()))
            .unwrap();
    let peer = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut first_byte = [0_u8];
        stream.read_exact(&mut first_byte).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
    });
    let token = MachineTokenText::try_from("a".repeat(MAX_CREDENTIAL_BYTES + 1)).unwrap();
    let clock = std::sync::Arc::new(router_clock::ManualClock::new(
        "2030-01-01T00:00:00Z".parse().unwrap(),
    ));
    let outcome = dial.dial(&token, clock, &default_http_connector).await;
    peer.abort();
    let _ = peer.await;
    assert!(
        matches!(outcome, Err(DialFailure::Unauthorized)),
        "an oversized bearer must fail locally before opening the HTTP upgrade"
    );
}

#[cfg(feature = "test-support")]
#[tokio::test]
async fn dial_sends_current_mac_vocabulary_header() {
    use central_link_protocol::{MAC_VOCABULARY_HEADER, MacVocabulary, MachineTokenText};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::{DialAddress, DialFailure};
    use crate::wire_write_fence::default_http_connector;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dial =
        DialAddress::test_loopback(&format!("ws://{}/fixture", listener.local_addr().unwrap()))
            .unwrap();
    let peer = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut chunk = [0_u8; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = stream.read(&mut chunk).await.unwrap();
            assert!(read > 0, "peer closed before sending HTTP upgrade headers");
            request.extend_from_slice(&chunk[..read]);
        }
        stream
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
        String::from_utf8(request).unwrap()
    });
    let token = MachineTokenText::try_from("fixture-bearer-token".to_owned()).unwrap();
    let clock = std::sync::Arc::new(router_clock::ManualClock::new(
        "2030-01-01T00:00:00Z".parse().unwrap(),
    ));
    let outcome = dial.dial(&token, clock, &default_http_connector).await;
    assert!(matches!(outcome, Err(DialFailure::InvalidAddress)));
    let raw_request = peer.await.unwrap();
    let expected = format!(
        "{MAC_VOCABULARY_HEADER}: {}",
        MacVocabulary::CURRENT.header_value()
    );
    assert!(
        raw_request
            .lines()
            .any(|line| line.eq_ignore_ascii_case(&expected)),
        "expected `{expected}` in Mac upgrade request, got:\n{raw_request}"
    );
}
