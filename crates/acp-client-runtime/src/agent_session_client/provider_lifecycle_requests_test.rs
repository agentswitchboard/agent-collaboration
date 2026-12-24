use super::{ForkOpening, ForkReply, HarnessSessionId, request_fork};
use switchboard_harness_contracts::OpenSetup;

#[tokio::test]
async fn a_closed_connection_loses_the_fork_without_reporting_an_unsupported_agent() {
    let (commands, receiver) = tokio::sync::mpsc::channel(1);
    drop(receiver);
    let opening = ForkOpening {
        parent: HarnessSessionId("parent".into()),
        setup: OpenSetup {
            cwd: "/work".into(),
            work_roots: Default::default(),
            scratch_folder: None,
            mcp_session_auth: None,
        },
        mode: "auto".into(),
    };
    assert!(matches!(
        request_fork(&commands, opening).await,
        ForkReply::Lost
    ));
}
