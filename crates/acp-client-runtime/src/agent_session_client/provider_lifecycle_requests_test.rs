use super::{ForkOpening, ForkReply, HarnessSessionId, request_fork};
use switchboard_harness_contracts::OpenSetup;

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
