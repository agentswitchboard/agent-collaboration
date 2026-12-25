use super::{ForkOpening, ForkReply, HarnessSessionId, fork_error, request_fork};
use crate::owner_wire::WriterReplySignals;
use agent_client_protocol::Error;
use switchboard_harness_contracts::OpenSetup;
use tokio_util::sync::CancellationToken;

#[test]
fn an_unmarked_error_is_a_refusal_only_on_a_live_transport() {
    let error = Error::internal_error();
    for method in ["session/fork", "session/set_mode"] {
        let retirement = CancellationToken::new();
        let ending = CancellationToken::new();
        let signals = WriterReplySignals::new(retirement.clone(), ending.clone());
        assert!(matches!(
            fork_error(&error, method, &signals, false),
            ForkReply::Refused
        ));
        assert!(matches!(
            fork_error(&error, method, &signals, true),
            ForkReply::Lost
        ));

        // Process exit can retire the connection while stdout remains open.
        retirement.cancel();
        assert!(matches!(
            fork_error(&error, method, &signals, false),
            ForkReply::Lost
        ));

        let signals = WriterReplySignals::new(CancellationToken::new(), ending.clone());
        ending.cancel();
        assert!(matches!(
            fork_error(&error, method, &signals, false),
            ForkReply::Lost
        ));
    }
}

#[test]
fn a_transport_marker_alone_makes_the_fork_uncertain() {
    let signals = WriterReplySignals::new(CancellationToken::new(), CancellationToken::new());
    let mut error = Error::internal_error();
    error.data = Some(serde_json::json!({
        "reason": "incoming_transport_closed",
        "method": "session/fork"
    }));
    assert!(matches!(
        fork_error(&error, "session/fork", &signals, false),
        ForkReply::Lost
    ));
}

fn opening() -> ForkOpening {
    ForkOpening {
        parent: HarnessSessionId("parent".into()),
        setup: OpenSetup {
            cwd: "/work".into(),
            work_roots: Default::default(),
            scratch_folder: None,
            mcp_session_auth: None,
        },
        mode: "auto".into(),
    }
}

#[tokio::test]
async fn a_closed_connection_does_not_receive_a_fork() {
    let (commands, receiver) = tokio::sync::mpsc::channel(1);
    drop(receiver);
    assert!(matches!(
        request_fork(&commands, opening()).await,
        ForkReply::NotAsked
    ));
}

#[tokio::test]
async fn a_taken_fork_without_a_reply_is_uncertain() {
    let (commands, mut receiver) = tokio::sync::mpsc::channel(1);
    let (reply, ()) = tokio::join!(request_fork(&commands, opening()), async {
        let command = receiver.recv().await.expect("fork delivered");
        assert!(matches!(command, super::ProviderCommand::Fork(..)));
        drop(command);
    });
    assert!(matches!(reply, ForkReply::Lost));
}
