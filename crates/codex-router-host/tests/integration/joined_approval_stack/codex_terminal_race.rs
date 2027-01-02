//! Broadcast the same two requests to both clients, changing which one answers first.
use super::{ParentTurn, Peer, THREAD, TURN, with_parent_turn};
use serde_json::{Value, json};
use switchboard_coordination_ports::approval_tools::{
    ApprovalCoordinationPort, ApprovalDecideCall, ApprovalRequestId, ApprovalSummaryEnding,
    ApprovalSummaryState, DecideApprovalAsSessionReply, ListApprovalsForSessionReply,
    OfferedOptionId, ProviderAnswer, ReadApprovalForSessionReply, RequestSummary,
};
use tokio::net::UnixStream;

fn command(id: u64) -> Value {
    json!({"id":id,"method":"item/commandExecution/requestApproval","params":{
        "threadId":THREAD,"turnId":TURN,"itemId":format!("command-{id}"),
        "command":format!("echo request-{id}"),"cwd":"/fixture","startedAtMs":1,
        "availableDecisions":["accept","decline"]
    }})
}

fn resolved(id: u64) -> Value {
    json!({"method":"serverRequest/resolved","params":{"threadId":THREAD,"requestId":id}})
}

impl ParentTurn<'_> {
    async fn waiting_request(&self, previous: Option<&ApprovalRequestId>) -> ApprovalRequestId {
        loop {
            let ListApprovalsForSessionReply::Page { items, .. } = self
                .approvals
                .list(self.caller, None)
                .await
                .expect("parent approval list");
            if let Some(item) = items
                .into_iter()
                .find(|item| item.session_id == self.central && Some(&item.request_id) != previous)
            {
                assert_eq!(item.state, ApprovalSummaryState::Waiting {});
                return item.request_id;
            }
        }
    }
    async fn state(&self, id: &ApprovalRequestId) -> ApprovalSummaryState {
        let ReadApprovalForSessionReply::Request { view } = self
            .approvals
            .read(self.caller, id.clone())
            .await
            .expect("parent approval read")
        else {
            panic!("parent lost access to the child request")
        };
        let row = RequestSummary::from(view.as_ref());
        assert_eq!(&row.request_id, id);
        assert_eq!(row.session_id, self.central);
        row.state
    }
    async fn decide(
        &self,
        id: &ApprovalRequestId,
        operation: &str,
        option: u8,
    ) -> DecideApprovalAsSessionReply {
        self.approvals
            .decide(
                self.caller,
                ApprovalDecideCall {
                    request_id: id.clone(),
                    operation_id: operation.parse().unwrap(),
                    answer: ProviderAnswer::Approval {
                        option_id: OfferedOptionId::new(option).unwrap(),
                    },
                },
            )
            .await
            .expect("parent decision")
    }
}

#[tokio::test]
async fn terminal_then_parent_win_distinct_command_approvals_in_one_turn() {
    with_parent_turn(async |turn| {
        let address = turn.listener.local_addr().unwrap();
        let terminal = UnixStream::connect(address.as_pathname().unwrap())
            .await
            .unwrap();
        let (client, server) = tokio::join!(
            tokio_tungstenite::client_async("ws://localhost/", terminal),
            async {
                tokio_tungstenite::accept_async(turn.listener.accept().await.unwrap().0)
                    .await
                    .unwrap()
            }
        );
        let mut terminal = Peer(client.unwrap().0);
        let mut remote = Peer(server);

        // Hold the terminal answer until the parent can see the real Central request.
        turn.peer.send(command(1)).await.unwrap();
        remote.send(command(1)).await.unwrap();
        assert_eq!(terminal.read().await.unwrap(), command(1));
        let first_slot = turn.waits.recv().await.unwrap();
        let first = turn.waiting_request(None).await;
        assert!(turn.harness.owns_wait(&first_slot));
        let answer = json!({"id":1,"result":{"decision":"accept"}});
        terminal.send(answer.clone()).await.unwrap();
        assert_eq!(remote.read().await.unwrap(), answer);
        turn.peer.send(resolved(1)).await.unwrap();
        remote.send(resolved(1)).await.unwrap();
        assert_eq!(terminal.read().await.unwrap(), resolved(1));
        let closed = ApprovalSummaryState::Ended {
            ending: ApprovalSummaryEnding::Cancelled,
        };
        loop {
            let state = turn.state(&first).await;
            if !matches!(state, ApprovalSummaryState::Waiting {}) {
                assert_eq!(state, closed);
                break;
            }
        }
        assert!(!turn.harness.owns_wait(&first_slot));

        // The stale refusal targets the first request while the next is live.
        turn.peer.send(command(2)).await.unwrap();
        remote.send(command(2)).await.unwrap();
        assert_eq!(terminal.read().await.unwrap(), command(2));
        let second_slot = turn.waits.recv().await.unwrap();
        let second = turn.waiting_request(Some(&first)).await;
        assert_ne!(first, second);
        assert_ne!(first_slot, second_slot);
        assert_eq!(
            turn.decide(&first, "019f0000-0000-7000-8000-00000000ce30", 2)
                .await,
            DecideApprovalAsSessionReply::TooLate {}
        );
        assert_eq!(turn.state(&first).await, closed);
        assert_eq!(turn.state(&second).await, ApprovalSummaryState::Waiting {});
        assert!(turn.harness.owns_wait(&second_slot));

        assert!(matches!(
            turn.decide(&second, "019f0000-0000-7000-8000-00000000ce31", 1)
                .await,
            DecideApprovalAsSessionReply::SavedDecision { .. }
        ));
        assert_eq!(
            turn.peer.read().await.unwrap(),
            json!({"id":2,"result":{"decision":"accept"}})
        );
        turn.peer.send(resolved(2)).await.unwrap();
        remote.send(resolved(2)).await.unwrap();
        assert_eq!(terminal.read().await.unwrap(), resolved(2));
        // A round trip on the same socket fences the resolution and detects duplicate replies.
        turn.peer
            .send(json!({"method":"unknown/request","id":"after-resolution","params":{"threadId":THREAD}}))
            .await
            .unwrap();
        let fence = turn.peer.read().await.unwrap();
        assert_eq!(fence["id"], "after-resolution");
        assert_eq!(fence["error"]["code"], -32601);
        assert!(!turn.harness.owns_wait(&second_slot));
        assert_eq!(
            turn.state(&second).await,
            ApprovalSummaryState::Ended {
                ending: ApprovalSummaryEnding::Decided
            }
        );
    })
    .await;
}
