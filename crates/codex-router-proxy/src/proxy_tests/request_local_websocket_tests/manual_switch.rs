//! Real loopback upgrade, account selection, SQLite writes and upstream frame boundaries.
use super::*;
use tokio_tungstenite::tungstenite::stream::MaybeTlsStream;
type Client = WebSocket<MaybeTlsStream<TcpStream>>;
pub(super) const SESSION: &str = "manual-switch-session";
const SECOND: &str = r#"{"type":"response.create","model":"gpt-5","input":"second turn"}"#;
const DELTA: &str = r#"{"type":"response.output_text.delta","delta":"still streaming"}"#;

pub(super) fn pin(fixture: &AuthRejectionFixture, account: &AccountRecord) {
    let runtime = must_ok(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build(),
    );
    runtime.block_on(async {
        let state = must_ok(AsyncSqliteStateStore::open(&fixture.database_path).await);
        let pin = must_ok(
            state
                .force_rebind_session_account_affinity(
                    Provider::Openai,
                    SESSION,
                    account.account_id(),
                    1030,
                )
                .await,
        )
        .expect("manual pin");
        assert_eq!(pin.account_id(), Some(account.account_id()));
        must_ok(state.close().await);
    });
}

#[expect(
    clippy::result_large_err,
    reason = "The handshake callback returns tungstenite's response type."
)]
fn open_turn(
    listener: &TcpListener,
    router: std::net::SocketAddr,
    session: &'static str,
    account: &str,
    frame: &'static str,
) -> (Client, WebSocket<TcpStream>) {
    let mut request = format!("ws://{router}/v1/responses")
        .into_client_request()
        .expect("request");
    request.headers_mut().insert(
        "x-codex-router-token",
        HeaderValue::from_static("current-token"),
    );
    request
        .headers_mut()
        .insert("session-id", HeaderValue::from_static(session));
    let (mut client, _) = connect(request).expect("local upgrade");
    if let MaybeTlsStream::Plain(stream) = client.get_mut() {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read bound");
    }
    client.send(Message::text(frame)).expect("start turn");
    let stream = accept_upstream_before_deadline(listener).expect("provider handshake");
    let mut provider = accept_hdr(stream, |request: &Request, response: Response| {
        assert_eq!(
            request
                .headers()
                .get("chatgpt-account-id")
                .expect("selected provider"),
            account
        );
        Ok(response)
    })
    .expect("provider upgrade");
    assert_eq!(provider.read().expect("first frame"), Message::text(frame));
    (client, provider)
}

fn forward(provider: &mut WebSocket<TcpStream>, client: &mut Client, text: &'static str) {
    provider.send(Message::text(text)).expect("provider sends");
    assert_eq!(client.read().expect("client receives"), Message::text(text));
}
fn reconnect(client: &mut Client) {
    let signal = client.read().expect("reconnect signal");
    let body: serde_json::Value =
        serde_json::from_str(signal.to_text().expect("text")).expect("json");
    assert_eq!(body["error"]["code"], "websocket_connection_limit_reached");
    assert!(matches!(client.read(), Ok(Message::Close(_))));
}
#[test]
fn next_create_after_manual_switch_reconnects_and_uses_new_account() {
    let fixture = AuthRejectionFixture::new("switch_between_turns");
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let runtime = fixture.start(listener.local_addr().expect("address"));
    let address = runtime.local_addr();
    let serving = thread::spawn(move || runtime.serve_protocol_connections(2));
    let (mut client, mut a) = open_turn(
        &listener,
        address,
        SESSION,
        "synthetic-openai-primary",
        ORIGINAL_FRAME,
    );
    forward(&mut a, &mut client, COMPLETED_RESPONSE);
    pin(&fixture, &fixture.fallback);
    client.send(Message::text(SECOND)).expect("turn two");
    reconnect(&mut client);
    assert!(!matches!(
        a.read(),
        Ok(Message::Text(_) | Message::Binary(_))
    ));
    let (mut retry, mut b) = open_turn(
        &listener,
        address,
        SESSION,
        "synthetic-openai-fallback",
        SECOND,
    );
    forward(&mut b, &mut retry, COMPLETED_RESPONSE);
    retry.close(None).expect("close");
    drop(b);
    assert_eq!(must_ok(serving.join().expect("router")), 2);
}

#[test]
fn weekly_floor_interrupts_only_the_automatic_socket() {
    let fixture = AuthRejectionFixture::new("manual_floor");
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let runtime = fixture.start(listener.local_addr().expect("address"));
    let address = runtime.local_addr();
    let notifier = runtime.websocket_quota_floor_notifier();
    let serving = thread::spawn(move || runtime.serve_protocol_connections(2));
    let (mut automatic, mut other) = open_turn(
        &listener,
        address,
        "automatic",
        "synthetic-openai-primary",
        ORIGINAL_FRAME,
    );
    forward(&mut other, &mut automatic, DELTA);
    let account = fixture.primary.account_id();
    seed_computable_weekly_margin_for_test(
        &fixture.database_path,
        account,
        1030,
        600,
        8,
        4,
        604800,
    );
    set_weekly_floor_for_test(&fixture.database_path, "primary", 1200);
    pin(&fixture, &fixture.primary);
    let (mut manual, mut provider) = open_turn(
        &listener,
        address,
        SESSION,
        "synthetic-openai-primary",
        ORIGINAL_FRAME,
    );
    forward(&mut provider, &mut manual, DELTA);
    notifier.request_weekly_quota_floor_switch(account);
    notifier.signal_weekly_quota_floor_reached(account);
    reconnect(&mut automatic);
    forward(&mut provider, &mut manual, COMPLETED_RESPONSE);
    manual.send(Message::text(SECOND)).expect("turn two");
    assert_eq!(provider.read().expect("same socket"), Message::text(SECOND));
    forward(&mut provider, &mut manual, COMPLETED_RESPONSE);
    manual.close(None).expect("close");
    drop((provider, other));
    assert_eq!(must_ok(serving.join().expect("router")), 2);
}
