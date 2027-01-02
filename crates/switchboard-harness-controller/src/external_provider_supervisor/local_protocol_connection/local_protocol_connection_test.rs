use super::{
    ConnectionShutdown, ControlMethods, ForkOpening, ForkReply, HarnessConnection,
    LocalProtocolConnection, PromptRefusal, SideQuestionFailureReason, SideQuestionReply,
};
use crate::session_owner_scripted_harness_test_support::{ReplayCapture, ScriptedHarness};
use futures_util::FutureExt;
use std::{sync::Arc, time::Duration};
use switchboard_harness_contracts::{HarnessSessionId, OpenSetup};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn dropping_the_supervisor_wait_still_runs_the_cancelled_forks_deletion_hook() {
    let (started, ready) = oneshot::channel();
    let (deleting, cleanup) = oneshot::channel();
    let (release, released) = oneshot::channel();
    let (deleted, done) = oneshot::channel();
    let controls = ControlMethods {
        provider: (),
        fork: |_, _| Box::pin(std::future::ready(ForkReply::Unsupported)),
        discard: |_, _| Box::pin(std::future::ready(false)),
        delete: |_, _| Box::pin(std::future::ready(false)),
        ask: |_, _, _, _, cancel, on_forked, on_deleted| {
            Box::pin(async move {
                assert!(on_forked("child".into()).await);
                cancel.cancelled().await;
                assert!(on_deleted("child".into()).await);
                SideQuestionReply::Failed {
                    reason: SideQuestionFailureReason::Cancelled,
                }
            })
        },
    };
    let connection = LocalProtocolConnection::<()>::new(
        |tasks, _| ScriptedHarness::new(tasks, ReplayCapture::Complete).0,
        Default::default,
        |_| Err(PromptRefusal::Unclassified),
        CancellationToken::new(),
    )
    .with_controls(Arc::new(controls));
    let cancel = CancellationToken::new();
    let mut wait = connection.run_ephemeral_side_question(
        ForkOpening {
            parent: HarnessSessionId("parent".into()),
            cut_message_id: None,
            setup: OpenSetup {
                cwd: "/work".into(),
                requested_access: None,
                work_roots: Default::default(),
                scratch_folder: None,
                mcp_session_auth: None,
            },
            mode: "plan".into(),
        },
        "question".into(),
        Duration::from_secs(60),
        cancel.clone(),
        Box::new(move |child| Box::pin(async move { started.send(child).is_ok() })),
        Box::new(move |child| {
            Box::pin(async move {
                deleting.send(child).unwrap();
                released.await.unwrap();
                deleted.send(()).is_ok()
            })
        }),
    );
    tokio::select! {
        result = ready => assert_eq!(result.unwrap(), "child"),
        reply = &mut wait => panic!("answer before child registration: {reply:?}"),
    }
    cancel.cancel();
    drop(wait);
    assert_eq!(cleanup.await.unwrap(), "child");
    let mut shutdown = connection.shutdown();
    assert!(shutdown.as_mut().now_or_never().is_none());
    release.send(()).unwrap();
    assert!(matches!(shutdown.await, ConnectionShutdown::Stopped));
    done.await.unwrap();
}
