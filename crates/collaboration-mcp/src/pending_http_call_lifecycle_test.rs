use super::*;

async fn until_active_calls(api: &ServedApi, expected: usize) {
    for _ in 0..100_000 {
        if api.active_calls() == expected {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!(
        "expected {expected} tracked calls, found {}",
        api.active_calls()
    );
}

#[tokio::test]
async fn disconnect_drops_only_its_own_pending_bind_wait() {
    let (_directory, registry, api, pending) = served_with_pending_token(None).await;
    let url = api.url(McpEndpoint::Session);
    let disconnected = spawn_post(
        url.clone(),
        pending.bearer_token(),
        tool_call(1, "endpoints_list", json!({})),
    );
    let retained = spawn_post(
        url,
        pending.bearer_token(),
        tool_call(2, "endpoints_list", json!({})),
    );
    until_requests_wait(&registry, &pending, 2).await;
    until_active_calls(&api, 2).await;

    disconnected.abort();
    assert!(
        disconnected
            .await
            .expect_err("caller disconnected")
            .is_cancelled()
    );
    until_requests_wait(&registry, &pending, 1).await;
    until_active_calls(&api, 1).await;
    assert!(!retained.is_finished());

    assert!(registry.bind_pending(&pending.handle(), test_session("retained-after-disconnect")));
    let (status, body) = retained.await.expect("retained HTTP request");
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["result"]["isError"], false, "{body}");
    api.stop().await;
}

#[tokio::test]
async fn listener_shutdown_aborts_and_releases_a_tracked_pending_bind_wait() {
    let (_directory, registry, api, pending) =
        served_with_pending_token(Some(Duration::ZERO)).await;
    let request = spawn_post(
        api.url(McpEndpoint::Session),
        pending.bearer_token(),
        tool_call(1, "endpoints_list", json!({})),
    );
    until_requests_wait(&registry, &pending, 1).await;
    until_active_calls(&api, 1).await;

    api.stop().await;

    let (status, body) = request.await.expect("abandoned HTTP tool call");
    // rmcp cancels its response wait at listener shutdown. Depending on the scheduling of
    // the abort, the client can receive the transport error or the handler's shutdown result.
    match status {
        StatusCode::INTERNAL_SERVER_ERROR => assert_eq!(
            body,
            "Encounter an error when empty response: no response message received from handler"
        ),
        StatusCode::OK => {
            assert_eq!(body["result"]["isError"], true, "{body}");
            assert_eq!(
                body["result"]["structuredContent"]["stage"], "shutdown",
                "{body}"
            );
        }
        _ => panic!("unexpected shutdown response {status}: {body}"),
    }
    assert_eq!(registry.pending_bind_waiters(&pending.handle()), 0);
    assert!(registry.bind_pending(
        &pending.handle(),
        test_session("retained-after-listener-shutdown")
    ));
}
