use super::{THREAD, TURN, Wire, command, context, read, resume, send};
use crate::{
    PromptCommand, PromptTaskCompletion, PromptTaskInputs, run_prompt_task,
    test_support::native_approval_peer::NativeApprovalPeer,
};
use serde_json::{Value, json};
use std::sync::Arc;
use switchboard_approval_ports::{MacWaitCause, ReplyHandoverKind, ReplySubmissionKind};
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;

const SENT: ReplySubmissionKind =
    ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection);
struct Prompt {
    wire: Wire,
    frames: mpsc::Receiver<crate::QueuedAcpFrame>,
    peer: NativeApprovalPeer,
    commands: mpsc::Sender<PromptCommand>,
    task: JoinHandle<PromptTaskCompletion>,
}

async fn start() -> Prompt {
    let ctx = context();
    let peer = NativeApprovalPeer::attach(
        &ctx.approvals,
        Arc::new(router_clock::ManualClock::new(
            "2030-01-01T10:00:00Z".parse().unwrap(),
        )),
    );
    let (session, mut wire) = resume(&ctx, None, None).await;
    let mut session = session.unwrap();
    session.approvals = Some(ctx.approvals);
    let (commands, receiver) = mpsc::channel(1);
    let (output, frames) = crate::bounded_acp_output(CancellationToken::new());
    let task = tokio::spawn(run_prompt_task(PromptTaskInputs {
        session,
        request_id: json!("prompt"),
        params: json!({"sessionId":THREAD,"prompt":[{"type":"text","text":"test"}]}),
        commands: receiver,
        output,
        retired: ctx.retired,
    }));
    let request = read(&mut wire).await;
    assert_eq!(request["method"], "thread/read");
    send(
        &mut wire,
        json!({"id":request["id"],"result":{"thread":{"id":THREAD,"status":{"type":"idle"}}}}),
    )
    .await;
    let request = read(&mut wire).await;
    assert_eq!(request["method"], "turn/start");
    send(
        &mut wire,
        json!({"id":request["id"],"result":{"turn":{"id":TURN}}}),
    )
    .await;
    Prompt {
        wire,
        frames,
        peer,
        commands,
        task,
    }
}

async fn final_read(wire: &mut Wire) -> Value {
    send(wire,json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed"}}})).await;
    let request = read(wire).await;
    assert_eq!(request["method"], "thread/read");
    request["id"].clone()
}

async fn receipt(wire: &mut Wire, id: Value) {
    send(wire,json!({"id":id,"result":{"thread":{"id":THREAD,"model":"fixture","reasoningEffort":"medium","createdAt":1,"updatedAt":1}}})).await;
}

#[tokio::test]
async fn file_approval_lists_every_path_before_a_long_diff_and_keeps_unknown_items_separate() {
    let mut p = start().await;
    send(
        &mut p.wire,
        json!({"method":"item/started","params":{"threadId":THREAD,"turnId":TURN,
        "item":{"type":"fileChange","id":"patch","status":"inProgress","changes":[
            {"path":"a.rs","kind":{"type":"add"},"diff":"+".repeat(3000)},
            {"path":"b.rs","kind":{"type":"update","move_path":null},"diff":"-old\n+new"},
            {"path":"c.rs","kind":{"type":"delete"},"diff":"-old"},
            {"path":"d.rs","kind":{"type":"update","move_path":"e.rs"},"diff":""}
        ]}}}),
    )
    .await;
    let update = p.frames.recv().await.unwrap();
    assert_eq!(update["params"]["update"]["toolCallId"], "patch");
    for (id, item) in [(1, "other"), (2, "patch")] {
        send(&mut p.wire,json!({"id":id,"method":"item/fileChange/requestApproval","params":{
            "threadId":THREAD,"turnId":TURN,"itemId":item,"reason":"Apply patch","grantRoot":"/work"
        }})).await;
        let ask = p.peer.asks.recv().await.unwrap();
        let offer = NativeApprovalPeer::approval_offer(&ask).unwrap();
        assert_eq!(
            offer.texts()[0],
            "Reason: Apply patch\nRequested write root: /work"
        );
        if item == "patch" {
            assert_eq!(
                offer
                    .locations()
                    .iter()
                    .map(|l| l.path.as_str())
                    .collect::<Vec<_>>(),
                ["a.rs", "b.rs", "c.rs", "d.rs"]
            );
            assert_eq!(offer.changes().len(), 1);
            assert_eq!(offer.changes()[0].new_text, "+".repeat(3000));
            assert_eq!(
                &offer.texts()[1..],
                [
                    "b.rs changed\n-old\n+new",
                    "c.rs deleted\n-old",
                    "d.rs moved to e.rs\n"
                ]
            );
        } else {
            assert_eq!(offer.texts()[1], "Codex did not say which files");
        }
        assert_eq!(p.peer.decide(&ask, 3), SENT);
        assert_eq!(
            read(&mut p.wire).await,
            json!({"id":id,"result":{"decision":"decline"}})
        );
    }
    let id = final_read(&mut p.wire).await;
    receipt(&mut p.wire, id).await;
    assert_eq!(
        p.task.await.unwrap().terminal.unwrap()["result"]["stopReason"],
        "end_turn"
    );
}

#[tokio::test]
async fn a_late_answer_while_final_thread_read_is_out_cannot_cut_it_or_reopen_the_wait() {
    let mut p = start().await;
    send(&mut p.wire, command(json!(1))).await;
    let ask = p.peer.asks.recv().await.unwrap();
    let id = final_read(&mut p.wire).await;
    assert_eq!(
        p.peer.ends.recv().await.unwrap(),
        (
            ask.waiting_request().clone(),
            MacWaitCause::AgentAskWithdrawn
        )
    );
    assert_eq!(
        p.peer.decide(&ask, 1),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );
    p.commands.try_send(PromptCommand::Cancel).unwrap();
    receipt(&mut p.wire, id).await;
    let result = p.task.await.unwrap();
    assert_eq!(result.terminal.unwrap()["result"]["stopReason"], "end_turn");
    assert!(result.binding.is_some());
    assert!(result.cancellation_barrier.is_none());
    drop(result.binding);
    super::closed_without_reply(&mut p.wire).await;
}

#[tokio::test]
async fn cancel_stops_open_waits_and_flushes_handed_answers_before_interrupt() {
    for before in [true, false] {
        let mut p = start().await;
        send(&mut p.wire, command(json!(1))).await;
        let ask = p.peer.asks.recv().await.unwrap();
        if !before {
            assert_eq!(p.peer.decide(&ask, 1), SENT);
        }
        p.commands.try_send(PromptCommand::Cancel).unwrap();
        let reply = read(&mut p.wire).await;
        if before {
            assert_eq!(
                p.peer.ends.recv().await.unwrap(),
                (
                    ask.waiting_request().clone(),
                    MacWaitCause::TurnStopRequested
                )
            );
            assert_eq!(
                reply,
                json!({"id":1,"error":{"code":-32000,"message":"Approval wait stopped"}})
            );
            assert_eq!(
                p.peer.decide(&ask, 1),
                ReplySubmissionKind::SlotGoneBeforeSubmission
            );
        } else {
            assert_eq!(reply, json!({"id":1,"result":{"decision":"accept"}}));
        }
        let interrupt = read(&mut p.wire).await;
        assert_eq!(interrupt["method"], "turn/interrupt");
        assert_eq!(
            interrupt["params"],
            json!({"threadId":THREAD,"turnId":TURN})
        );
        send(&mut p.wire, json!({"id":interrupt["id"],"result":{}})).await;
        let result = p.task.await.unwrap();
        assert_eq!(
            result.terminal.unwrap()["result"]["stopReason"],
            "cancelled"
        );
        assert!(p.peer.ends.try_recv().is_err());
    }
}

#[tokio::test]
async fn detach_leaves_two_waits_and_their_reverse_replies_on_the_original_socket() {
    let mut p = start().await;
    send(&mut p.wire, command(json!(7))).await;
    let first = p.peer.asks.recv().await.unwrap();
    drop(p.commands);
    send(&mut p.wire, command(json!("7"))).await;
    let second = p.peer.asks.recv().await.unwrap();
    assert_eq!(p.peer.decide(&second, 3), SENT);
    assert_eq!(p.peer.decide(&first, 1), SENT);
    assert_eq!(
        read(&mut p.wire).await,
        json!({"id":"7","result":{"decision":"decline"}})
    );
    assert_eq!(
        read(&mut p.wire).await,
        json!({"id":7,"result":{"decision":"accept"}})
    );
    let id = final_read(&mut p.wire).await;
    receipt(&mut p.wire, id).await;
    let result = p.task.await.unwrap();
    assert!(result.terminal.is_none());
    assert!(result.binding.is_some());
    assert!(p.peer.ends.try_recv().is_err());
}

#[tokio::test]
async fn resolution_and_socket_loss_retire_only_their_exact_waits() {
    let mut p = start().await;
    send(&mut p.wire, command(json!(7))).await;
    send(&mut p.wire, command(json!("7"))).await;
    let first = p.peer.asks.recv().await.unwrap();
    let second = p.peer.asks.recv().await.unwrap();
    send(
        &mut p.wire,
        json!({"method":"serverRequest/resolved","params":{"threadId":THREAD,"requestId":7}}),
    )
    .await;
    assert_eq!(
        p.peer.ends.recv().await.unwrap(),
        (
            first.waiting_request().clone(),
            MacWaitCause::AgentAskWithdrawn
        )
    );
    assert_eq!(
        p.peer.decide(&first, 1),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );
    drop(p.wire);
    assert_eq!(
        p.peer.ends.recv().await.unwrap(),
        (
            second.waiting_request().clone(),
            MacWaitCause::AgentConnectionLost
        )
    );
    assert_eq!(
        p.peer.decide(&second, 1),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );
    assert!(p.task.await.unwrap().binding.is_none());
}

#[tokio::test]
async fn stop_after_a_written_decline_only_interrupts_the_turn() {
    let mut p = start().await;
    send(&mut p.wire, command(json!(8))).await;
    let ask = p.peer.asks.recv().await.unwrap();
    assert_eq!(p.peer.decide(&ask, 3), SENT);
    assert_eq!(
        read(&mut p.wire).await,
        json!({"id":8,"result":{"decision":"decline"}})
    );
    p.commands.try_send(PromptCommand::Cancel).unwrap();
    let interrupt = read(&mut p.wire).await;
    assert_eq!(interrupt["method"], "turn/interrupt");
    assert_eq!(
        interrupt["params"],
        json!({"threadId":THREAD,"turnId":TURN})
    );
    send(&mut p.wire, json!({"id":interrupt["id"],"result":{}})).await;
    let result = p.task.await.unwrap();
    assert_eq!(
        result.terminal.unwrap()["result"]["stopReason"],
        "cancelled"
    );
    assert!(p.peer.ends.try_recv().is_err());
    drop(result.binding);
    super::closed_without_reply(&mut p.wire).await;
}

#[tokio::test]
async fn a_timeout_and_an_unbound_form_fail_separately_then_a_new_ask_can_be_answered() {
    let mut p = start().await;
    send(&mut p.wire, command(json!(1))).await;
    let first = p.peer.asks.recv().await.unwrap();
    assert_eq!(p.peer.expire(&first), SENT);
    assert_eq!(
        read(&mut p.wire).await,
        json!({"id":1,"error":{"code":-32000,"message":"Approval request timed out"}})
    );
    send(&mut p.wire,json!({"id":"form","method":"mcpServer/elicitation/request","params":{"threadId":THREAD,"turnId":null,"mode":"form","serverName":"test","message":"private","requestedSchema":{"type":"object","properties":{"a":{"type":"string"}}}}})).await;
    assert_eq!(
        read(&mut p.wire).await,
        json!({"id":"form","error":{"code":-32000,"message":"Approval request has no turn"}})
    );
    assert!(p.peer.asks.try_recv().is_err());
    send(&mut p.wire, command(json!(2))).await;
    let second = p.peer.asks.recv().await.unwrap();
    assert_eq!(p.peer.decide(&second, 1), SENT);
    assert_eq!(
        read(&mut p.wire).await,
        json!({"id":2,"result":{"decision":"accept"}})
    );
    let id = final_read(&mut p.wire).await;
    receipt(&mut p.wire, id).await;
    assert_eq!(
        p.task.await.unwrap().terminal.unwrap()["result"]["stopReason"],
        "end_turn"
    );
}

/// Codex asks every client to refresh a sign-in, and an error from the Router would end it.
#[tokio::test]
async fn a_sign_in_refresh_during_a_turn_is_left_to_the_other_clients() {
    let mut p = start().await;
    send(
        &mut p.wire,
        json!({"id":5,"method":"account/chatgptAuthTokens/refresh","params":{"reason":"unauthorized"}}),
    )
    .await;
    // Its next frame is the read after the turn's end, so nothing was written back.
    let id = final_read(&mut p.wire).await;
    receipt(&mut p.wire, id).await;
    let result = p.task.await.unwrap();
    assert_eq!(result.terminal.unwrap()["result"]["stopReason"], "end_turn");
    assert!(p.peer.asks.try_recv().is_err());
    drop(result.binding);
    super::closed_without_reply(&mut p.wire).await;
}
