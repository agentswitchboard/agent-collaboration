use super::{ClientError, format_client_error_diagnostic, report_client_error};
use std::io;

#[test]
fn timeout_distinguishes_an_uncertain_send_from_an_unavailable_socket() {
    let timeout = format_client_error_diagnostic(&ClientError::Timeout);
    assert!(timeout.contains("timed out"), "{timeout}");
    assert!(timeout.contains("no request was replayed"));
    assert!(timeout.contains("agent-collaboration message status"));
    let transport = format_client_error_diagnostic(&ClientError::Transport(
        io::ErrorKind::ConnectionRefused.into(),
    ));
    assert!(transport.contains("transport failed"));
    assert!(!transport.contains("timed out"));
    assert_eq!(report_client_error(&ClientError::Timeout, false), 3);
}

#[test]
fn actionable_diagnostics_keep_the_cause_without_echoing_remote_or_io_details() {
    let private = "fixture-sensitive-value";
    for (error, cause, detail) in [
        (
            ClientError::Overloaded {
                message: private.to_owned(),
            },
            "overloaded",
            "retryLater",
        ),
        (
            ClientError::Discovery {
                stage: "socket-connect",
                source: io::Error::new(io::ErrorKind::PermissionDenied, private),
            },
            "permissionDenied",
            "requestApproval",
        ),
        (
            ClientError::Transport(io::Error::other(private)),
            "transport failed",
            "unavailable",
        ),
        (
            ClientError::Protocol("invalid message result"),
            "unavailable",
            "invalid message result",
        ),
        (
            ClientError::Rejected {
                code: 401,
                data: Some(serde_json::json!(private)),
            },
            "rejected",
            "401",
        ),
    ] {
        let diagnostic = format_client_error_diagnostic(&error);
        assert!(
            diagnostic.contains(cause) && diagnostic.contains(detail),
            "{diagnostic}"
        );
        assert!(!diagnostic.contains(private));
    }
}

#[tokio::test]
async fn pending_inbox_call_hits_the_client_deadline_without_a_real_wait() {
    use collaboration_client::CollaborationClient;
    use collaboration_mcp::test_support::ServedCollaborationApi;
    use collaboration_service::ApplicationFixture;
    use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let app = ApplicationFixture::new(
        "019f0000-0000-7000-8000-000000000301",
        "019f0000-0000-7000-8000-000000000302",
    )
    .unwrap()
    .build();
    let api = ServedCollaborationApi::start(directory.path(), app).unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let client =
        CollaborationClient::connect_fixture(directory.path(), "message-timeout", clock.clone())
            .await
            .unwrap();
    // Poll on this single-thread runtime without yielding to the socket server.
    let mut call = std::pin::pin!(client.message_inbox(super::MessageInboxArguments {
        caller_session_id: Some("fixture".parse().unwrap()),
        limit: Some(1),
        message_id: None,
        link: None,
    }));
    assert!(futures_util::poll!(&mut call).is_pending());
    clock.advance(Duration::from_secs(30)).unwrap();
    let error = call.await.unwrap_err();
    assert!(matches!(error, ClientError::Timeout));
    assert!(format_client_error_diagnostic(&error).contains("timed out"));
    api.stop().await.unwrap();
}
