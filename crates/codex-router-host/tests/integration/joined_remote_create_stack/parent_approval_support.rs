//! What the parent-approval cases (`approvals/DEL-15`) drive around Mac A: a delegate child
//! held on Central's own fixture machine socket (the child's holder Mac is not under test),
//! Hop 1 calls to Mac A's `/mcp/coordination`, and read-only readbacks of Central's store.
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "Joined E2E helpers fail immediately on an unexpected wire or store state."
)]

use approval_request_protocol::{
    ApprovalOffer, DeliverEndingReply, DeliverEndingRequest, Label, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionEffect, OptionLifetime, Raise, RegisterRunReply,
};
use central_link_protocol::{
    CorrelationId, DataFrame, FrameDirection, LinkFrame, MacCallKind, TokenRenewalResult,
    approval_rpc::ApprovalHolderTarget, encode_text,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::{
    approval_link_scenarios::{
        announce_mac_calls, answer_ending, next_ending, raise, receive_frame, register_run,
        require_receipt,
    },
    approval_provider_scenarios::{ProviderAsk, create_bound, provider_raise},
    signin_fixtures::OWNER,
};
use collaboration_central_tokio::test_support::MACHINE_LINK_FIXTURE_MACHINE;
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, PositiveSeconds, ProviderIdentity, SessionRef,
};
use futures_util::SinkExt as _;
use reqwest_websocket::{Message, WebSocket};
use router_clock::RuntimeClock as _;
use serde_json::{Value, json};
use switchboard_coordination_ports::message_tools::AdmittedLocalSession;
use switchboard_message_system::wake_tool_port::{
    LocalSessionCentralProof, LocalSessionProofProvider as _,
};
use workspace_ids::{ApprovalRequestId, CentralSessionId};

use super::fixture::TwoMacRemoteCreateStack;

/// The child holder's Router run on the fixture machine.
const HOLDER_RUN: &str = "019f0000-0000-7000-8000-0000000d1501";
/// The correlation the holder socket renews its machine token under.
const HOLDER_RENEWAL: &str = "019f0000-0000-7000-8000-0000000d1502";

/// The supervisor takes the owner identity after transport authentication. The
/// bootstrap identity used at creation has no registered session of its own.
pub(super) fn parent_operator() -> ProviderIdentity {
    ProviderIdentity::try_human(OWNER.to_owned()).unwrap()
}

pub(super) async fn wait_for_parent_operation(
    stack: &TwoMacRemoteCreateStack,
    operation_id: OperationId,
) -> ConversationOperationSettlement {
    let result = stack
        .mac_a
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: PositiveSeconds::try_from(15).unwrap(),
        })
        .await
        .unwrap();
    let ConversationOperationWaitOutput::Available { settlement } = result.output else {
        panic!("missing parent operation settlement: {result:?}");
    };
    settlement
}

pub(super) async fn close_parent_session(
    stack: &TwoMacRemoteCreateStack,
    target: &SessionRef,
    close_operation: &str,
) {
    let operation_id = OperationId::try_from(close_operation.to_owned()).unwrap();
    stack
        .mac_a
        .supervisor
        .close(ConversationCloseRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: None,
            requested_by: parent_operator(),
            approver: parent_operator(),
        })
        .await
        .unwrap();
    let settlement = wait_for_parent_operation(stack, operation_id).await;
    assert!(
        matches!(&settlement, ConversationOperationSettlement::Closed { target: closed, .. } if closed == target),
        "{settlement:?}"
    );
}

/// A delegate child's holder Mac, as Central sees it: one registered machine socket.
pub(super) struct ChildHolder {
    socket: WebSocket,
    pub(super) target: ApprovalHolderTarget,
}

impl ChildHolder {
    pub(super) async fn open(stack: &TwoMacRemoteCreateStack) -> Self {
        let mut socket = stack.central.connect().await.unwrap();
        let welcome = receive_frame(&mut socket).await.unwrap();
        assert!(
            matches!(welcome, LinkFrame::Data(DataFrame::Welcome { .. })),
            "{welcome:?}"
        );
        announce_mac_calls(&mut socket, vec![MacCallKind::DeliverEnding])
            .await
            .unwrap();
        let target = ApprovalHolderTarget {
            organization_id: stack.central.organization_id.clone(),
            machine_id: MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap(),
            enrollment_id: stack.central.enrollment_id.clone(),
            router_run: HOLDER_RUN.parse().unwrap(),
        };
        assert_eq!(
            register_run(&mut socket, &target.organization_id, &target.router_run)
                .await
                .unwrap(),
            RegisterRunReply::Registered {}
        );
        Self { socket, target }
    }

    /// A delegate of `parent`. Central creates a delegate only from its parent's own Mac, and
    /// the child's Mac is not under test, so the child registers here as an ordinary session
    /// and its delegate edge is seeded as Central's own conformance seeds one.
    pub(super) async fn delegate_of(
        &mut self,
        stack: &TwoMacRemoteCreateStack,
        parent: &CentralSessionId,
    ) -> CentralSessionId {
        self.numbered_delegate_of(stack, parent, 1).await
    }

    /// A delegate of `parent` registered as this holder's provider session number `number`,
    /// so one holder can carry the children of several parents.
    pub(super) async fn numbered_delegate_of(
        &mut self,
        stack: &TwoMacRemoteCreateStack,
        parent: &CentralSessionId,
        number: u16,
    ) -> CentralSessionId {
        let (child, _secret) =
            create_bound(&mut self.socket, &self.target.organization_id, number, None)
                .await
                .unwrap();
        seed_delegate_edge(stack, &child, parent).await;
        child
    }

    /// Raises the child's provider approval number `ordinal`; Central routes it to the parent.
    pub(super) async fn raise(
        &mut self,
        child: &CentralSessionId,
        ordinal: u16,
    ) -> ApprovalRequestId {
        let request = provider_raise(&self.target, child, ordinal, ProviderAsk::Approval).unwrap();
        self.send_raise(request).await
    }

    /// Raises approval number `ordinal` whose one option (id 1) lasts `lasts`.
    pub(super) async fn raise_lasting(
        &mut self,
        child: &CentralSessionId,
        ordinal: u16,
        lasts: OptionLifetime,
    ) -> ApprovalRequestId {
        let Raise::ProviderApproval {
            request_id,
            holder,
            offer,
        } = provider_raise(&self.target, child, ordinal, ProviderAsk::Approval).unwrap()
        else {
            panic!("an approval raise");
        };
        let option = OfferedOption {
            id: OfferedOptionId::new(1).unwrap(),
            label: Label::new("Allow always").unwrap(),
            effect: OptionEffect::Allow,
            lasts,
        };
        let offer = ApprovalOffer::new(
            offer.title().clone(),
            offer.description().cloned(),
            offer.subject().cloned(),
            OfferedOptions::new(vec![option]).unwrap(),
        )
        .unwrap();
        self.send_raise(Raise::ProviderApproval {
            request_id,
            holder,
            offer,
        })
        .await
    }

    async fn send_raise(&mut self, request: Raise) -> ApprovalRequestId {
        let request_id = request.request_id().clone();
        require_receipt(
            raise(&mut self.socket, &self.target.organization_id, request)
                .await
                .unwrap(),
        )
        .unwrap();
        request_id
    }

    /// Renews the holder socket's machine token with a fresh signed grant, as a Router does
    /// before its bearer lapses, so the socket outlives a drive across Central's hour.
    pub(super) async fn renew(&mut self, stack: &TwoMacRemoteCreateStack) {
        let correlation: CorrelationId = HOLDER_RENEWAL.parse().unwrap();
        let token = stack.central.mint_machine_token().await.unwrap();
        let frame = LinkFrame::Data(DataFrame::RenewMachineToken {
            correlation_id: correlation.clone(),
            token: token.try_into().unwrap(),
        });
        self.socket
            .send(Message::Text(
                encode_text(&frame, FrameDirection::ToCentral).unwrap(),
            ))
            .await
            .unwrap();
        let renewed = receive_frame(&mut self.socket).await.unwrap();
        assert!(
            matches!(&renewed, LinkFrame::Data(DataFrame::MachineTokenRenewal {
                correlation_id, result: TokenRenewalResult::Renewed { .. },
            }) if *correlation_id == correlation),
            "{renewed:?}"
        );
    }

    /// The next ending Central owes this holder, answered `received`.
    pub(super) async fn take_ending(&mut self) -> DeliverEndingRequest {
        let (correlation, ending) = next_ending(&mut self.socket, &self.target).await.unwrap();
        answer_ending(
            &mut self.socket,
            self.target.clone(),
            correlation,
            DeliverEndingReply::Received {},
        )
        .await
        .unwrap();
        ending
    }
}

async fn seed_delegate_edge(
    stack: &TwoMacRemoteCreateStack,
    child: &CentralSessionId,
    parent: &CentralSessionId,
) {
    let write = |sql: &'static str| Statement {
        sql,
        args: vec![text(parent.as_str()), text(child.as_str())],
    };
    let outcome = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: [
                "UPDATE actor_machine_sessions SET session_kind='delegate',creator_kind='session',creator_actor_id=? WHERE central_session_id=?",
                "INSERT INTO actor_delegates(delegate_session_id,parent_session_id,created_at,updated_at) SELECT central_session_id,?,created_at,updated_at FROM actor_machine_sessions WHERE central_session_id=?",
            ]
            .into_iter()
            .map(|sql| GuardedStatement {
                statement: write(sql),
                expect: RowExpectation::Exactly(1),
            })
            .collect(),
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(
        matches!(outcome, BatchOutcome::Applied { .. }),
        "{outcome:?}"
    );
}

/// The parent's Central proof, exactly as Mac A's approval unit would present it.
pub(super) async fn parent_proof(
    stack: &TwoMacRemoteCreateStack,
    parent: &SessionRef,
) -> LocalSessionCentralProof {
    let admitted =
        AdmittedLocalSession::admitted_by_local_session_directory(workspace_ids::SessionRef {
            machine_id: stack.mac_a.machine_id.clone(),
            session_id: String::from(parent.session_id.clone()).parse().unwrap(),
        });
    stack
        .mac_a
        .supervisor
        .session_proof_for_test()
        .proof_for(&admitted)
        .await
        .unwrap()
        .expect("the parent's proof sits in credentials.sqlite")
}

/// One Hop 1 call to Mac A's `/mcp/coordination` listener.
#[derive(Debug)]
pub(super) enum ToolAnswer {
    /// The listener refused the request before any tool ran.
    Http(u16),
    Tool {
        is_error: bool,
        structured: Value,
        /// The whole response body, for credential canaries.
        raw: String,
    },
}

impl ToolAnswer {
    /// The returned outcome; panics on a refusal or HTTP failure.
    #[track_caller]
    pub(super) fn returned(&self) -> &Value {
        match self {
            Self::Tool {
                is_error: false,
                structured,
                ..
            } if structured["kind"] == "returned" => &structured["value"],
            other => panic!("expected a returned outcome: {other:?}"),
        }
    }

    /// The Hop 1 gate's own refusal, made before any approval unit ran.
    #[track_caller]
    pub(super) fn gate_refusal(&self) -> &Value {
        match self {
            Self::Tool {
                is_error: true,
                structured,
                ..
            } if structured["stage"] == "authentication" => structured,
            other => panic!("expected the Hop 1 gate's refusal: {other:?}"),
        }
    }

    /// The typed refusal; panics on a returned outcome or HTTP failure.
    #[track_caller]
    pub(super) fn refused(&self) -> &Value {
        match self {
            Self::Tool {
                is_error: true,
                structured,
                ..
            } if structured["kind"] == "refused" => &structured["value"],
            other => panic!("expected a refusal: {other:?}"),
        }
    }

    pub(super) fn raw(&self) -> &str {
        match self {
            Self::Tool { raw, .. } => raw,
            Self::Http(_) => "",
        }
    }
}

pub(super) async fn coordination(
    stack: &TwoMacRemoteCreateStack,
    bearer: Option<&str>,
    tool: &str,
    arguments: Value,
) -> ToolAnswer {
    coordination_at(stack.mac_a.mcp_addr, bearer, tool, arguments).await
}

pub(super) async fn coordination_at(
    address: std::net::SocketAddr,
    bearer: Option<&str>,
    tool: &str,
    arguments: Value,
) -> ToolAnswer {
    let mut request = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://{address}/mcp/coordination"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-11-25");
    if let Some(bearer) = bearer {
        request = request.bearer_auth(bearer);
    }
    let response = request
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":tool,"arguments":arguments}}))
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    if status != 200 {
        return ToolAnswer::Http(status);
    }
    let raw = response.text().await.unwrap();
    let body: Value = serde_json::from_str(&raw).unwrap_or_else(|error| panic!("{raw}: {error}"));
    ToolAnswer::Tool {
        is_error: body["result"]["isError"] == json!(true),
        structured: body["result"]["structuredContent"].clone(),
        raw,
    }
}

/// Resolves once Central has had `count` approval-notice offers answered (or refused) by a
/// Mac: Central's own count, never time.
pub(super) async fn notices_answered(stack: &TwoMacRemoteCreateStack, count: u64) {
    stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap()
        .runtime()
        .pause_points()
        .until_central_count(fleet_runtime::PausePoint::AfterMacNoticeOffer, count)
        .await;
}

/// Rows from Central's owning store, read-only.
pub(super) async fn central_rows(
    stack: &TwoMacRemoteCreateStack,
    sql: &'static str,
    args: &[&str],
) -> Vec<Vec<SqlValue>> {
    stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(Statement {
            sql,
            args: args
                .iter()
                .map(|arg| SqlValue::Text((*arg).to_owned()))
                .collect(),
        })
        .await
        .unwrap()
        .rows
}

/// Central's retained answer for one operation id: `(caller, content_digest, answer,
/// created_at)`, or no row.
pub(super) async fn retained_operation(
    stack: &TwoMacRemoteCreateStack,
    operation_id: &str,
) -> Vec<Vec<SqlValue>> {
    central_rows(
        stack,
        "SELECT caller,content_digest,answer,created_at FROM runtime_request_log WHERE request_id=?",
        &[operation_id],
    )
    .await
}

/// Ages Central's retained answer for `operation_id` so it was written `age` before Central's
/// current time, in the exact text form Central wrote. Central's own lookup then decides
/// whether the id is still retained (`created_at > now - 24h`), while the live link and every
/// clock stay where they are.
pub(super) async fn age_retained_operation(
    stack: &TwoMacRemoteCreateStack,
    operation_id: &str,
    age: chrono::TimeDelta,
) -> Vec<Vec<SqlValue>> {
    let rows = retained_operation(stack, operation_id).await;
    let [row] = rows.as_slice() else {
        panic!("expected one retained answer for {operation_id}");
    };
    let SqlValue::Text(stored) = &row[3] else {
        panic!("created_at is text: {row:?}");
    };
    let aged = stack.clock.utc_now() - age;
    let parsed = chrono::DateTime::parse_from_rfc3339(stored).unwrap();
    let written = if parsed.to_rfc3339() == *stored {
        aged.to_rfc3339()
    } else {
        let millis = aged.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        assert_eq!(
            parsed.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            *stored,
            "Central wrote created_at in an unexpected form"
        );
        millis
    };
    let outcome = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "UPDATE runtime_request_log SET created_at=? WHERE request_id=?",
                    args: vec![text(&written), text(operation_id)],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(
        matches!(outcome, BatchOutcome::Applied { .. }),
        "{outcome:?}"
    );
    retained_operation(stack, operation_id).await
}

pub(super) async fn request_log_size(stack: &TwoMacRemoteCreateStack) -> Vec<Vec<SqlValue>> {
    central_rows(stack, "SELECT COUNT(*) FROM runtime_request_log", &[]).await
}

/// `(record_state, delivery_state)` of one request.
pub(super) async fn request_state(
    stack: &TwoMacRemoteCreateStack,
    request: &ApprovalRequestId,
) -> Vec<Vec<SqlValue>> {
    central_rows(
        stack,
        "SELECT record_state,delivery_state FROM approval_lifecycle_requests WHERE request_id=?",
        &[request.as_str()],
    )
    .await
}

pub(super) fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}
