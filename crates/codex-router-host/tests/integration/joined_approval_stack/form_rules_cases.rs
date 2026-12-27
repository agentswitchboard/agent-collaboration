//! Proof 2 (T-0279) on the real joined stack (real Central + real WS link):
//! A form with number, integer, pattern, length, format, and default fields is raised:
//! - A parent session reads every field with its rule and answers -> the child agent
//!   gets exact JSON numbers and text, and its turn goes on.
//! - A person reads every field with its rule and answers -> the agent gets exact JSON
//!   numbers and text, and its turn goes on.
//! - When a person's answer breaks a form rule, Central saves the decision and the Mac
//!   delivers the reason with the person's exact words without cancelling the turn.

#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "integration test fixtures fail directly on unexpected wire or Central state"
)]

use std::sync::Arc;

use acp_client_runtime::{
    NoAnswerCarrier, PreparedCompact, ProviderBehavior, ProviderError, ProviderFacts,
    ProviderInitializationAuthentication, ProviderUpdate, UnansweredAskKind,
};
use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalReadReply, DecideApprovalAsSessionReply,
    ListApprovalsForSessionReply, ProviderAnswer, QuestionAnswer, QuestionAnswerValue,
    QuestionField, QuestionFieldAnswer, QuestionFieldId, QuestionNumber,
    ReadApprovalForSessionReply,
};
use central_person_link_client::approvals::ApprovalDecisionOutcome;
use provider_session_machines::{SessionGeneration, session_owner::OwnerIncarnation};
use serde_json::{Value, json};
use switchboard_coordination_ports::approval_tools::{
    AdmittedLocalSession, ApprovalCoordinationPort as _, ApprovalDecideCall,
};
use switchboard_harness_contracts::{TransportRun, TurnMembership};
use switchboard_message_system::approval_tool_port::ApprovalCoordinator;
use workspace_ids::RequestId;

use super::fixture::{AGENT_SESSION, JoinedApprovalStack, deterministic_turn_id};

const CHILD_SESSION: &str = "t0279-child-session";

struct ErrorCarrierBehavior;
impl ProviderBehavior for ErrorCarrierBehavior {
    fn initialization_authentication(&self) -> ProviderInitializationAuthentication {
        ProviderInitializationAuthentication::NotRequested
    }
    fn can_reuse_setting_confirmation(
        &self,
        _: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        true
    }
    fn model_metadata_source(&self) -> acp_client_runtime::ModelMetadataSource {
        acp_client_runtime::ModelMetadataSource::Unavailable
    }
    fn decode_model_metadata(
        &self,
        _: &Value,
    ) -> provider_session_machines::ModelReasoningMetadata {
        provider_session_machines::ModelReasoningMetadata::Unknown(
            provider_session_machines::ModelReasoningUnknown::UnsupportedSource,
        )
    }
    fn auto_permission_mode(&self) -> acp_client_runtime::AutoPermissionMode {
        acp_client_runtime::AutoPermissionMode::UNREALIZED
    }
    fn no_answer_carrier(&self, _ask: UnansweredAskKind) -> NoAnswerCarrier {
        NoAnswerCarrier::ErrorCarriesReason
    }
    fn observe(&self, _: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        Ok(ProviderFacts::default())
    }
    fn prepare(
        &self,
        submission: session_event_model::ProviderSubmission,
    ) -> Result<Vec<session_event_model::PromptContent>, ProviderError> {
        Ok(submission.content)
    }
    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        Err(ProviderError::Unsupported)
    }
}

fn rule_form_request(id: u64, session_id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "elicitation/create",
        "params": {
            "mode": "form",
            "sessionId": session_id,
            "message": "Configure deployment",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "a_port": {
                        "type": "integer",
                        "title": "Port",
                        "description": "TCP listen port",
                        "minimum": 1,
                        "maximum": 65535,
                        "default": 8080
                    },
                    "b_ratio": {
                        "type": "number",
                        "title": "Ratio",
                        "minimum": 0.1,
                        "maximum": 1.5
                    },
                    "c_slug": {
                        "type": "string",
                        "title": "Slug",
                        "minLength": 3,
                        "maxLength": 20,
                        "pattern": "^[a-z]+$"
                    },
                    "d_email": {
                        "type": "string",
                        "title": "Owner email",
                        "format": "email"
                    }
                },
                "required": ["a_port", "b_ratio", "c_slug", "d_email"]
            }
        }
    })
}

fn assert_form_fields_and_rules(fields: &[QuestionField]) {
    let [f0, f1, f2, f3] = fields else {
        assert_eq!(fields.len(), 4);
        return;
    };
    assert!(matches!(f0, QuestionField::Number { .. }));
    assert_eq!(
        f0.description().map(|d| d.as_str()),
        Some("TCP listen port\nA whole number.\nBetween 1 and 65535.\nThe agent suggests: 8080.")
    );
    assert!(matches!(f1, QuestionField::Number { .. }));
    assert_eq!(
        f1.description().map(|d| d.as_str()),
        Some("Between 0.1 and 1.5.")
    );
    assert!(matches!(f2, QuestionField::Text { .. }));
    assert_eq!(
        f2.description().map(|d| d.as_str()),
        Some("At least 3 and at most 20 characters.\nMust match: `^[a-z]+$`.")
    );
    assert!(matches!(f3, QuestionField::Text { .. }));
    assert_eq!(
        f3.description().map(|d| d.as_str()),
        Some("An email address.")
    );
}

fn valid_form_answers() -> Result<QuestionAnswer, Box<dyn std::error::Error>> {
    Ok(QuestionAnswer::answered(vec![
        QuestionFieldAnswer {
            field_id: QuestionFieldId::new(1)?,
            value: QuestionAnswerValue::Number {
                value: QuestionNumber::new("8080")?,
            },
        },
        QuestionFieldAnswer {
            field_id: QuestionFieldId::new(2)?,
            value: QuestionAnswerValue::Number {
                value: QuestionNumber::new("0.1")?,
            },
        },
        QuestionFieldAnswer {
            field_id: QuestionFieldId::new(3)?,
            value: QuestionAnswerValue::Text {
                value: "alpha".to_owned(),
            },
        },
        QuestionFieldAnswer {
            field_id: QuestionFieldId::new(4)?,
            value: QuestionAnswerValue::Text {
                value: "ops@example.test".to_owned(),
            },
        },
    ])?)
}

#[tokio::test]
async fn form_with_numbers_and_rules_reaches_parent_and_person_over_real_central_and_keeps_turn_live()
 {
    let mut stack = JoinedApprovalStack::start().await;
    let _parent_central = stack.register_session_with_central(AGENT_SESSION).await;
    let parent_target = stack.session_ref(AGENT_SESSION);
    let _child_central = stack
        .register_child_session_with_central(
            parent_target,
            CHILD_SESSION,
            "019f0000-0000-7000-8000-00000000c202",
        )
        .await;

    // Install turn leases for both the operator-owned session and the child session.
    let _parent_lease = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 1)
        .expect("parent turn lease");

    let child_run = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(22)),
        generation: SessionGeneration::from_number(1),
    };
    let child_turn = deterministic_turn_id(22);
    stack
        .client
        .owner_wire()
        .open_route(child_run, CHILD_SESSION.to_owned());
    assert!(stack.client.owner_wire().activate_route(child_run));
    stack.client.owner_wire().apply_membership(
        child_run.incarnation,
        TurnMembership::ObservedEligible {
            run: child_run.generation,
            turn: child_turn,
        },
    );
    let _child_lease = stack
        .client
        .owner_approval_bindings()
        .install(CHILD_SESSION.to_owned(), child_run, child_turn, 2)
        .expect("child turn lease");

    // 1. Child session raises the rule-bearing form -> Parent session reads every field and
    //    answers over Central's real session-approval RPCs -> child agent gets JSON numbers + text.
    let coordinator = ApprovalCoordinator::new(
        stack.mac.system.central_calls(),
        Arc::new(stack.registrar.clone()),
        stack.clock.clone(),
    );
    let parent_caller =
        AdmittedLocalSession::admitted_by_local_session_directory(workspace_ids::SessionRef {
            machine_id: stack.enrolled.address.machine_id.clone(),
            session_id: AGENT_SESSION.parse().unwrap(),
        });

    stack
        .agent
        .send(rule_form_request(7001, CHILD_SESSION))
        .await;
    let child_request_id = loop {
        let ListApprovalsForSessionReply::Page { items, .. } =
            coordinator.list(&parent_caller, None).await.unwrap();
        if let Some(first) = items.first() {
            break first.request_id.clone();
        }
        tokio::task::yield_now().await;
    };
    let ReadApprovalForSessionReply::Request { view: parent_view } = coordinator
        .read(&parent_caller, child_request_id.clone())
        .await
        .unwrap()
    else {
        panic!("parent could not read child's rule-bearing form");
    };
    let parent_offer = parent_view
        .provider_question_offer()
        .expect("parent reads QuestionOffer");
    assert_form_fields_and_rules(parent_offer.fields().as_slice());

    let parent_decide = coordinator
        .decide(
            &parent_caller,
            ApprovalDecideCall {
                request_id: child_request_id.clone(),
                operation_id: "019f0000-0000-7000-8000-00000000d701".parse().unwrap(),
                answer: ProviderAnswer::Question {
                    answer: valid_form_answers().expect("valid answers"),
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        parent_decide,
        DecideApprovalAsSessionReply::SavedDecision { .. }
    ));
    assert_eq!(
        stack.agent.read().await,
        json!({
            "jsonrpc": "2.0",
            "id": 7001,
            "result": {
                "action": "accept",
                "content": {
                    "a_port": 8080,
                    "b_ratio": 0.1,
                    "c_slug": "alpha",
                    "d_email": "ops@example.test"
                }
            }
        })
    );

    // 2. Operator-owned session raises the same form -> Person reads every field and answers
    //    -> agent gets exact JSON numbers + text, and the turn continues for a second ask.
    let mut person = stack.signin.client();
    stack
        .agent
        .send(rule_form_request(7002, AGENT_SESSION))
        .await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let person_req_id = waiting[0].request_id.clone();
    let ApprovalReadReply::Request { view: person_view } =
        person.read_approval(person_req_id.clone()).await.unwrap()
    else {
        panic!("person could not read rule-bearing form");
    };
    let person_offer = person_view
        .provider_question_offer()
        .expect("person reads QuestionOffer");
    assert_form_fields_and_rules(person_offer.fields().as_slice());

    let person_decide = person
        .decide_approval(
            person_req_id.clone(),
            "019f0000-0000-7000-8000-00000000d702"
                .parse::<RequestId>()
                .unwrap(),
            Answer::Question {
                answer: valid_form_answers().expect("valid answers"),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        person_decide,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    assert_eq!(
        stack.agent.read().await,
        json!({
            "jsonrpc": "2.0",
            "id": 7002,
            "result": {
                "action": "accept",
                "content": {
                    "a_port": 8080,
                    "b_ratio": 0.1,
                    "c_slug": "alpha",
                    "d_email": "ops@example.test"
                }
            }
        })
    );
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &person_req_id).await;

    // 3. Same live turn: a second endpoint with ErrorCarriesReason raises a port form, person
    //    answers 99999 (out of 1..=65535) -> Central saves it, Mac returns the rule reason with
    //    99999, records ReceivedByHolder, and the turn stays alive!
    let (bindings_err, attachment_err) =
        JoinedApprovalStack::build_endpoint_bindings(&stack.core, stack.clock.clone());
    let (client_err, mut agent_err) = JoinedApprovalStack::connect_acp_client_with_behavior(
        stack.clock.clone(),
        attachment_err,
        Arc::new(ErrorCarrierBehavior),
    )
    .await;
    let err_session = "t0279-err-carrier-session";
    let err_target = stack.session_ref_for_endpoint("claude-err", err_session);
    let _err_central = stack
        .register_target_with_authority(
            err_target.clone(),
            switchboard_session_registration::ProviderStartAuthority::Operator {
                workspace: switchboard_session_registration::OperatorWorkspaceSelection::Named(
                    stack.workspace.clone(),
                ),
            },
            "019f0000-0000-7000-8000-00000000c203",
        )
        .await;
    bindings_err.bind_session(&err_target, err_session.to_owned());
    let err_run = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(33)),
        generation: SessionGeneration::from_number(1),
    };
    let err_turn = deterministic_turn_id(33);
    client_err
        .owner_wire()
        .open_route(err_run, err_session.to_owned());
    assert!(client_err.owner_wire().activate_route(err_run));
    client_err.owner_wire().apply_membership(
        err_run.incarnation,
        TurnMembership::ObservedEligible {
            run: err_run.generation,
            turn: err_turn,
        },
    );
    let _err_lease = client_err
        .owner_approval_bindings()
        .install(err_session.to_owned(), err_run, err_turn, 3)
        .expect("err lease");

    agent_err
        .send(json!({
            "jsonrpc": "2.0",
            "id": 7003,
            "method": "elicitation/create",
            "params": {
                "mode": "form",
                "sessionId": err_session,
                "message": "Choose port",
                "requestedSchema": {
                    "type": "object",
                    "properties": {
                        "port": {
                            "type": "integer",
                            "title": "Port",
                            "minimum": 1,
                            "maximum": 65535
                        }
                    },
                    "required": ["port"]
                }
            }
        }))
        .await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let bad_port_id = waiting[0].request_id.clone();
    let bad_decide = person
        .decide_approval(
            bad_port_id.clone(),
            "019f0000-0000-7000-8000-00000000d703"
                .parse::<RequestId>()
                .unwrap(),
            Answer::Question {
                answer: QuestionAnswer::answered(vec![QuestionFieldAnswer {
                    field_id: QuestionFieldId::new(1).unwrap(),
                    value: QuestionAnswerValue::Number {
                        value: QuestionNumber::new("99999").unwrap(),
                    },
                }])
                .unwrap(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        bad_decide,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    let agent_reply = agent_err.read().await;
    assert_eq!(agent_reply["id"], 7003);
    assert_eq!(agent_reply["error"]["code"], -32000);
    assert_eq!(
        agent_reply["error"]["message"],
        "The answer to \"Port\" was 99999. The form allows 1 to 65535. Ask again with the rule in the question."
    );
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &bad_port_id).await;

    client_err.shutdown().await;
    drop(person);
    stack.close().await;
}
