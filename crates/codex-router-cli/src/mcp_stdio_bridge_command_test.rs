use super::{rex_target, run_bridge};
use crate::session_test_host::{operator_socket_root, snapshot};
use codex_router_host::{
    HostTerminalResponse, OperatorFrame, OperatorRequest, TerminalClassification,
    decode_operator_request, encode_operator_frame,
};
use router_clock::ManualClock;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, duplex};
use tokio::net::{TcpListener, UnixListener};

#[tokio::test]
async fn bridge_announces_its_pane_without_blocking_or_mixing_operator_and_rpc_replies() {
    crate::install_tls_provider_for_test();
    let root = operator_socket_root();
    let operator = UnixListener::bind(root.path().join("host.sock")).unwrap();
    let target = rex_target(
        |name| match name {
            "ANTIGRAVITY_CONVERSATION_ID" => Some("chat-1".into()),
            "REX_BLOCK" => Some("block:1".into()),
            "REX_SERVER" => Some("unix:///test".into()),
            _ => None,
        },
        || Some(root.path().into()),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp/session", listener.local_addr().unwrap());
    let (mut client, input) = duplex(4096);
    let (output, reader) = duplex(4096);
    let mut lines = BufReader::new(reader).lines();
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let bridge = run_bridge(&url, false, None, target, clock, input, output);
    let exchanges = async {
        let (mut stream, _) = operator.accept().await.unwrap();
        let mut frame = Vec::new();
        stream.read_to_end(&mut frame).await.unwrap();
        let request = decode_operator_request(&frame).unwrap();
        assert_eq!(
            request,
            OperatorRequest::BindRexSurface {
                session_id: "chat-1".into(),
                harness: "antigravity".into(),
                rex_block: "block:1".into(),
                rex_server: "unix:///test".into(),
            }
        );

        // Keep the bind unanswered while the HTTP peer closes without a reply.
        let rpc = json!({"jsonrpc":"2.0","method":"tools/list","id":7});
        client
            .write_all(format!("{rpc}\n").as_bytes())
            .await
            .unwrap();
        let (mut http, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 256];
        assert!(http.read(&mut buffer).await.unwrap() > 0);
        drop(http);
        let reply: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["error"]["code"], -32603);

        let bound = OperatorFrame::terminal(HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot(),
            "bound".into(),
        ));
        stream
            .write_all(&encode_operator_frame(&bound).unwrap())
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        drop(client);
        assert!(lines.next_line().await.unwrap().is_none());
    };
    let (exit, ()) = tokio::join!(bridge, exchanges);
    assert_eq!(exit, 0);
}
