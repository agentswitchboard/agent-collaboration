use super::*;
use crate::{CentralCall, CentralCallReply, CorrelationId, MacCall, MacVocabulary};
use workspace_model::{ActorView, Identity, WorkspaceResult};

#[test]
fn oversized_workspace_page_gets_a_small_fault_with_the_same_correlation() {
    let correlation_id = "019f0000-0000-7000-8000-00000000e100".parse().unwrap();
    let actor = ActorView {
        actor_identity_id: "019f0000-0000-7000-8000-00000000e101".parse().unwrap(),
        session_liveness: Some(workspace_model::SessionActorLiveness::Active),
        identity: Identity::AgentSession {
            session: workspace_ids::SessionRef {
                machine_id: "019f0000-0000-7000-8000-00000000e102".parse().unwrap(),
                session_id: "é".repeat(2000).try_into().unwrap(),
            },
        },
    };
    let reply = workspace_model::WorkspaceReply {
        result: WorkspaceResult::Done(workspace_model::WorkspaceAnswer::Page {
            items: Vec::new(),
            next_cursor: None,
        }),
        actors: vec![actor; 260],
    };
    let frame = LinkFrame::Data(DataFrame::Reply {
        correlation_id,
        result: Box::new(ReplyPayload::Workspace(reply)),
    });
    let original = encode_text(&frame, FrameDirection::ToRouter).unwrap();
    assert!(original.len() > LINK_MAX_EGRESS_TEXT_BYTES);

    let checked =
        encode_central_egress(&frame, EgressReader::Mac(crate::MacVocabulary::CURRENT)).unwrap();
    let (text, original_bytes) = checked.into_parts();
    assert_eq!(original_bytes, Some(original.len()));
    assert!(text.len() < 1024);
    let LinkFrame::Data(DataFrame::Reply {
        correlation_id,
        result,
    }) = crate::decode_text(&text, FrameDirection::ToRouter).unwrap()
    else {
        panic!("expected the existing workspace reply shape");
    };
    assert_eq!(
        String::from(correlation_id),
        "019f0000-0000-7000-8000-00000000e100"
    );
    assert_eq!(
        *result,
        ReplyPayload::Workspace(workspace_model::WorkspaceReply {
            result: WorkspaceResult::CentralUnavailable,
            actors: Vec::new(),
        })
    );
}

#[test]
fn outbound_budget_reserves_the_longest_masked_header() {
    assert!(check_central_egress_length(1_048_562).is_ok());
    assert!(matches!(
        check_central_egress_length(1_048_563),
        Err(ProtocolError::EgressTooBig { bytes: 1_048_563 })
    ));
}

#[test]
fn max_size_tool_request_and_question_fit_every_central_and_router_link_frame() {
    use approval_request_protocol::{
        APPROVAL_OFFER_MAX_BYTES, AdmittedDestination, ApprovalListReply, ApprovalReadReply,
        ApprovalWindow, CentralTime, DecidedBy, DeliverEndingRequest, Delivery, Description,
        Ending, Label, OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect,
        OptionLifetime, ProviderAnswer, ProviderHolder, QUESTION_ANSWER_MAX_BYTES,
        QUESTION_OFFER_MAX_BYTES, QuestionAnswer, QuestionAnswerValue, QuestionField,
        QuestionFieldAnswer, QuestionFieldId, QuestionFields, QuestionOffer, Raise,
        ReadApprovalForSessionReply, RequestView, ToolInput, ToolKind, ToolRequestOffer,
        ToolRequestOfferFields,
    };
    const APPROVAL_PAGE_BODY_BUDGET_BYTES: usize = 1_044_466;
    use fleet_rpc::Envelope;
    use serde_json::json;

    let id = "019f0000-0000-7000-8000-00000000e201";
    let org: fleet_identity_protocol::OrganizationId = serde_json::from_value(json!(id)).unwrap();
    let correlation_id: CorrelationId = id.parse().unwrap();
    let request_id: workspace_ids::ApprovalRequestId = id.parse().unwrap();
    let session_id: workspace_ids::CentralSessionId = id.parse().unwrap();
    let run_id: workspace_ids::RouterRunId = id.parse().unwrap();
    let person_id: workspace_ids::PersonId = id.parse().unwrap();
    let machine_id: workspace_ids::MachineId = id.parse().unwrap();
    let enrollment_id: fleet_identity_protocol::EnrollmentId =
        serde_json::from_value(json!(id)).unwrap();
    let raised_at: CentralTime = serde_json::from_value(json!("2030-01-01T00:00:00Z")).unwrap();
    let deadline: CentralTime = serde_json::from_value(json!("2030-01-01T01:00:00Z")).unwrap();
    let window = ApprovalWindow::new(raised_at, deadline).unwrap();
    let actor = DecidedBy::Person { person_id };
    let holder = ProviderHolder {
        session_id,
        router_run: run_id.clone(),
    };

    // 1. Exact APPROVAL_OFFER_MAX_BYTES ToolRequestOffer.
    let base_tool = ToolRequestOffer::new(ToolRequestOfferFields {
        title: String::new(),
        tool: Some("run_command".to_owned()),
        kind: ToolKind::Execute,
        input: ToolInput::NotReported {},
        changes: Vec::new(),
        texts: Vec::new(),
        locations: Vec::new(),
        attachments: Vec::new(),
        options: OfferedOptions::new(vec![OfferedOption {
            id: OfferedOptionId::new(1).unwrap(),
            label: Label::new("Allow").unwrap(),
            effect: OptionEffect::Allow,
            lasts: OptionLifetime::ThisRequest {},
        }])
        .unwrap(),
    })
    .unwrap();
    let tool_pad = APPROVAL_OFFER_MAX_BYTES - serde_json::to_vec(&base_tool).unwrap().len();
    let max_tool = ToolRequestOffer::new(ToolRequestOfferFields {
        title: "t".repeat(tool_pad),
        ..base_tool.into_fields()
    })
    .unwrap();
    let tool_raise = Raise::ToolRequest {
        request_id: request_id.clone(),
        holder: holder.clone(),
        offer: max_tool,
    };
    let tool_ending = DeliverEndingRequest::from_raise(
        &tool_raise,
        Ending::Decided {
            answer: ProviderAnswer::Approval {
                option_id: OfferedOptionId::new(1).unwrap(),
            },
            by: actor.clone(),
        },
    )
    .unwrap();
    let members = [actor.clone()];
    let tool_admitted = AdmittedDestination::for_request(&tool_raise, &actor, &members).unwrap();
    let tool_view = RequestView::ended(
        &tool_admitted,
        window,
        &tool_ending,
        raised_at,
        Delivery::ReceivedByHolder {},
    )
    .unwrap()
    .for_recipient(&actor)
    .unwrap();

    // 2. Exact QUESTION_OFFER_MAX_BYTES QuestionOffer + QUESTION_ANSWER_MAX_BYTES QuestionAnswer.
    let q_fields = QuestionFields::new(vec![QuestionField::Text {
        field_id: QuestionFieldId::new(1).unwrap(),
        label: Label::new("Answer").unwrap(),
        description: None,
        required: true,
    }])
    .unwrap();
    let base_q = QuestionOffer::new(Description::new("q").unwrap(), q_fields.clone()).unwrap();
    let q_pad = QUESTION_OFFER_MAX_BYTES - serde_json::to_vec(&base_q).unwrap().len() + 1;
    let max_q = QuestionOffer::new(Description::new("q".repeat(q_pad)).unwrap(), q_fields).unwrap();

    let base_ans = QuestionAnswer::answered(vec![QuestionFieldAnswer {
        field_id: QuestionFieldId::new(1).unwrap(),
        value: QuestionAnswerValue::Text {
            value: String::new(),
        },
    }])
    .unwrap();
    let ans_pad = QUESTION_ANSWER_MAX_BYTES - serde_json::to_vec(&base_ans).unwrap().len();
    let max_ans = QuestionAnswer::answered(vec![QuestionFieldAnswer {
        field_id: QuestionFieldId::new(1).unwrap(),
        value: QuestionAnswerValue::Text {
            value: "a".repeat(ans_pad),
        },
    }])
    .unwrap();
    let q_raise = Raise::ProviderQuestion {
        request_id: request_id.clone(),
        holder,
        offer: max_q,
    };
    let q_ending = DeliverEndingRequest::from_raise(
        &q_raise,
        Ending::Decided {
            answer: ProviderAnswer::Question { answer: max_ans },
            by: actor.clone(),
        },
    )
    .unwrap();
    let q_admitted = AdmittedDestination::for_request(&q_raise, &actor, &members).unwrap();
    let q_view = RequestView::ended(
        &q_admitted,
        window,
        &q_ending,
        raised_at,
        Delivery::ReceivedByHolder {},
    )
    .unwrap()
    .for_recipient(&actor)
    .unwrap();

    for (label, raise, ending, view) in [
        ("toolRequest", tool_raise, tool_ending, tool_view),
        ("questionWithAnswer", q_raise, q_ending, q_view),
    ] {
        // ToCentral Raise frame fits within LINK_MAX_EGRESS_TEXT_BYTES.
        let raise_frame = LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation_id.clone(),
            request: Box::new(CentralCall::Raise(Envelope {
                target: crate::approval_rpc::ApprovalServiceTarget {
                    organization_id: org.clone(),
                },
                body: raise,
            })),
        });
        let raise_text = encode_text(&raise_frame, FrameDirection::ToCentral).unwrap();
        assert!(
            raise_text.len() <= LINK_MAX_EGRESS_TEXT_BYTES,
            "{label} Raise exceeded frame cap: {}",
            raise_text.len()
        );

        // ToRouter ReadPersonApproval, ListPersonApprovals, ReadApprovalForSession, DeliverEnding.
        let list_reply = ApprovalListReply::fill_within(
            vec![(request_id.clone(), Some(view.clone()))],
            false,
            APPROVAL_PAGE_BODY_BUDGET_BYTES,
        )
        .unwrap();
        let frames = [
            (
                "ReadPersonApproval",
                EgressReader::Person,
                LinkFrame::Data(DataFrame::CentralCallReply {
                    correlation_id: correlation_id.clone(),
                    result: Box::new(TypedCallResult::Answered {
                        reply: CentralCallReply::ReadPersonApproval(Envelope {
                            target: org.clone(),
                            body: Box::new(ApprovalReadReply::Request { view: view.clone() }),
                        }),
                    }),
                }),
            ),
            (
                "ListPersonApprovals",
                EgressReader::Person,
                LinkFrame::Data(DataFrame::CentralCallReply {
                    correlation_id: correlation_id.clone(),
                    result: Box::new(TypedCallResult::Answered {
                        reply: CentralCallReply::ListPersonApprovals(Envelope {
                            target: org.clone(),
                            body: list_reply,
                        }),
                    }),
                }),
            ),
            (
                "ReadApprovalForSession",
                EgressReader::Mac(MacVocabulary::CURRENT),
                LinkFrame::Data(DataFrame::CentralCallReply {
                    correlation_id: correlation_id.clone(),
                    result: Box::new(TypedCallResult::Answered {
                        reply: CentralCallReply::ReadApprovalForSession(Envelope {
                            target: crate::approval_rpc::ApprovalServiceTarget {
                                organization_id: org.clone(),
                            },
                            body: ReadApprovalForSessionReply::Request {
                                view: Box::new(view),
                            },
                        }),
                    }),
                }),
            ),
            (
                "DeliverEnding",
                EgressReader::Mac(MacVocabulary::CURRENT),
                LinkFrame::Data(DataFrame::CallMac {
                    correlation_id: correlation_id.clone(),
                    request: Box::new(MacCall::DeliverEnding(Envelope {
                        target: crate::approval_rpc::ApprovalHolderTarget {
                            organization_id: org.clone(),
                            machine_id: machine_id.clone(),
                            enrollment_id: enrollment_id.clone(),
                            router_run: run_id.clone(),
                        },
                        body: ending,
                    })),
                }),
            ),
        ];
        for (op, reader, frame) in frames {
            let (text, oversized) = encode_central_egress(&frame, reader).unwrap().into_parts();
            assert_eq!(
                oversized,
                None,
                "{label} {op} must not trip oversized fallback (bytes={})",
                text.len()
            );
            assert!(text.len() <= LINK_MAX_EGRESS_TEXT_BYTES);
        }
    }
}
