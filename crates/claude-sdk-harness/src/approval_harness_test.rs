use super::*;
use crate::process::Outbound;
use approval_request_protocol::{
    APPROVAL_OFFER_MAX_BYTES, DecidedBy, Location, ProposedChange, ProviderCancellation,
    QuestionFieldAnswer, ToolInput, ToolKind,
};
use router_clock::ManualClock;
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalTurnId, LocalApprovalRefusal, MacWaitEnded, ReplyHandleUnavailable,
    approval_value_builders,
};
use switchboard_harness_contracts::{OwnerIncarnation, SessionGeneration};

#[test]
fn only_the_exact_router_tool_on_an_injected_server_is_eligible() {
    let catalog = [("router".to_owned(), "inspect".to_owned())].into();
    let call = |source: &str, tool: &str| json!({"mcpServer":{"name":"router","source":source},"tool":tool});
    for source in ["sdk", "dynamic"] {
        assert!(injected_router_tool(
            &call(source, "mcp__router__inspect"),
            &catalog
        ));
        assert!(!injected_router_tool(
            &call(source, "mcp__router__inspect_more"),
            &catalog
        ));
        assert!(!injected_router_tool(
            &call(source, "mcp__other__inspect"),
            &catalog
        ));
    }
    for source in [
        "user", "project", "local", "plugin", "managed", "", "unknown",
    ] {
        assert!(!injected_router_tool(
            &call(source, "mcp__router__inspect"),
            &catalog
        ));
    }
    for data in [
        json!({"mcpServer":{"name":"router"},"tool":"mcp__router__inspect"}),
        json!({"mcpServer":{"name":"other","source":"dynamic"},"tool":"mcp__router__inspect"}),
        Value::Null,
    ] {
        assert!(!injected_router_tool(&data, &catalog));
    }
}

#[derive(Default)]
struct CapturedAsk(Mutex<Option<ApprovalAsk>>);
impl ApprovalCustodyPort for CapturedAsk {
    fn admit_ask(&self, ask: ApprovalAsk) {
        assert!(locked(&self.0).replace(ask).is_none());
    }
    fn wait_ended(&self, _: MacWaitEnded) {
        panic!("unexpected wait end");
    }
    fn reply_handle_unavailable(&self, _: ReplyHandleUnavailable) {
        panic!("lost responder");
    }
}

/// Inspect what custody receives and the exact decision handed to the bridge writer.
fn round_trip(
    tool: &str,
    input: Value,
    reply: Option<ReplyKind>,
) -> (Option<ProviderAskOffer>, Value) {
    let (values, custody, owner) = approval_value_builders();
    let captured = Arc::new(CapturedAsk::default());
    let attachment = ClaudeSdkApprovalAttachment {
        harness: Arc::new(ClaudeSdkApprovalHarness::new(values)),
        custody: captured.clone(),
        router_tools: BTreeSet::new(),
    };
    let (writer, mut outgoing) = Writer::test_channel(Arc::new(ManualClock::new(
        "2026-01-01T00:00:00Z".parse().unwrap(),
    )));
    let run = TransportRun {
        incarnation: OwnerIncarnation(Uuid::now_v7()),
        generation: SessionGeneration::from_number(1),
    };
    let scope = ApprovalScope::from_admitted_turn(
        owner.allocate_session_binding(Uuid::now_v7().to_string().parse().unwrap()),
        std::num::NonZeroU64::MIN,
        ApprovalTurnId::parse(&Uuid::now_v7().to_string()).unwrap(),
    );
    let note = Notification {
        method: if tool == "AskUserQuestion" {
            Notice::Question
        } else {
            Notice::Approval
        },
        params: json!({"tool":tool,"input":input,"toolUseID":"call","requestId":"request"}),
    };
    assert!(attachment.admit(run, Some(scope), &writer, &note));
    let ask = locked(&captured.0).take();
    let offer = if let Some(reply) = reply {
        let (_, waiting, offer) = ask.unwrap().into_parts();
        assert!(outgoing.try_recv().is_err());
        let submission = custody.started_reply_submission(waiting, reply);
        assert_eq!(
            attachment.harness.submit_started_reply(submission).kind(),
            ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
        );
        Some(offer)
    } else {
        assert!(ask.is_none());
        None
    };
    let Outbound(mut response, _) = outgoing.try_recv().unwrap();
    assert!(matches!(response.method, Method::ApprovalResponse));
    assert_eq!(response.params["requestId"], "request");
    (offer, response.params["decision"].take())
}

fn decided_by() -> DecidedBy {
    DecidedBy::Person {
        person_id: Uuid::now_v7().to_string().parse().unwrap(),
    }
}

fn select_option(id: u8) -> ReplyKind {
    ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
        ending: HolderEnding::Decided {
            answer: OfferedOptionId::new(id).unwrap(),
            by: decided_by(),
        },
    })
}

#[test]
fn whole_write_reaches_custody_and_only_option_one_allows_the_original_input() {
    let content = "a".repeat(4096);
    let input = json!({"file_path":"example.txt","content":content});
    let (offer, decision) = round_trip("Write", input.clone(), Some(select_option(1)));
    let Some(ProviderAskOffer::ToolRequest { offer }) = offer else {
        panic!("expected whole tool request")
    };
    assert_eq!(offer.tool(), Some("Write"));
    assert_eq!(offer.kind(), ToolKind::Edit);
    assert_eq!(
        offer.input(),
        &ToolInput::Reported {
            json: input.to_string()
        }
    );
    assert_eq!(
        offer.changes(),
        &[ProposedChange {
            path: "example.txt".into(),
            old_text: None,
            new_text: content
        }]
    );
    assert_eq!(
        offer.locations(),
        &[Location {
            path: "example.txt".into(),
            line: None
        }]
    );
    let [allow, deny] = offer.options().as_slice() else {
        panic!("expected two options")
    };
    assert_eq!(
        (allow.id.get(), allow.label.as_str(), &allow.effect),
        (1, "Allow once", &OptionEffect::Allow)
    );
    assert_eq!(
        (deny.id.get(), deny.label.as_str(), &deny.effect),
        (2, "Deny", &OptionEffect::Decline)
    );
    for option in [allow, deny] {
        assert_eq!(option.lasts, OptionLifetime::ThisRequest {});
    }
    assert_eq!(decision, json!({"behavior":"allow","updatedInput":input}));
}

#[test]
fn tool_offers_describe_edits_and_distinguish_missing_input() {
    for (name, kind) in [
        ("Bash", ToolKind::Execute),
        ("Read", ToolKind::Read),
        ("Glob", ToolKind::Search),
        ("Grep", ToolKind::Search),
        ("WebSearch", ToolKind::Search),
        ("WebFetch", ToolKind::Fetch),
        ("OtherTool", ToolKind::Other),
    ] {
        let (offer, decision) = round_trip(name, Value::Null, Some(select_option(1)));
        let Some(ProviderAskOffer::ToolRequest { offer }) = offer else {
            panic!("wrong offer")
        };
        assert_eq!(offer.kind(), kind);
        assert_eq!(offer.input(), &ToolInput::NotReported {});
        assert_eq!(decision, json!({"behavior":"allow"}));
    }
    let input = json!({"file_path":"edit","old_string":"before","new_string":"after"});
    let (offer, _) = round_trip("Edit", input, Some(select_option(2)));
    let Some(ProviderAskOffer::ToolRequest { offer }) = offer else {
        panic!("wrong offer")
    };
    assert_eq!(
        offer.changes(),
        &[ProposedChange {
            path: "edit".into(),
            old_text: Some("before".into()),
            new_text: "after".into()
        }]
    );
}

#[test]
fn a_tool_request_over_the_wire_budget_reports_its_actual_size_without_asking() {
    let (offer, _) = round_trip("Bash", json!({"command":""}), Some(select_option(2)));
    let Some(ProviderAskOffer::ToolRequest { offer }) = offer else {
        panic!("wrong offer")
    };
    let overhead = serde_json::to_vec(&offer).unwrap().len();
    let maximum = APPROVAL_OFFER_MAX_BYTES;
    let input = |size| json!({"command":"a".repeat(size - overhead)});
    let (at_limit, _) = round_trip("Bash", input(maximum), Some(select_option(2)));
    assert!(at_limit.is_some());
    let bytes = maximum + 1;
    let (_, decision) = round_trip("Bash", input(bytes), None);
    assert_eq!(
        decision,
        json!({"behavior":"deny","message":format!("Approval request too large ({bytes} bytes exceeds maximum {maximum} bytes)")})
    );
}

fn question_reply(answer: QuestionAnswer) -> ReplyKind {
    ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
        ending: HolderEnding::Decided {
            answer,
            by: decided_by(),
        },
    })
}
fn selection(field: u8, ids: &[u8]) -> QuestionFieldAnswer {
    QuestionFieldAnswer {
        field_id: QuestionFieldId::new(field).unwrap(),
        value: QuestionAnswerValue::SelectedOptions {
            selected_option_ids: ids
                .iter()
                .map(|id| OfferedOptionId::new(*id).unwrap())
                .collect(),
        },
    }
}
fn questions() -> Value {
    json!({"questions":[
        {"question":"Color?", "header":"Theme", "options":[{"label":"Blue","description":"Ocean"},{"label":"Red","description":""}]},
        {"question":"Shape?", "header":"Geometry", "multiSelect":true, "options":[{"label":"Circle","description":"Round"},{"label":"Box"}]}
    ]})
}

#[test]
fn question_displays_descriptions_and_returns_the_raw_labels() {
    let reply = question_reply(
        QuestionAnswer::answered(vec![selection(2, &[1, 2]), selection(1, &[1])]).unwrap(),
    );
    let (offer, decision) = round_trip("AskUserQuestion", questions(), Some(reply));
    let Some(ProviderAskOffer::ProviderQuestion { offer }) = offer else {
        panic!("expected question")
    };
    let [
        QuestionField::SingleChoice {
            description: first,
            options,
            ..
        },
        QuestionField::MultiChoice {
            description: second,
            selection,
            ..
        },
    ] = offer.fields().as_slice()
    else {
        panic!("expected both question kinds")
    };
    assert_eq!(first.as_ref().unwrap().as_str(), "Theme");
    assert_eq!(second.as_ref().unwrap().as_str(), "Geometry");
    let labels = |choices: &[ChoiceOption]| {
        choices
            .iter()
            .map(|c| c.label.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(labels(options.as_slice()), ["Blue – Ocean", "Red"]);
    assert_eq!(labels(selection.options()), ["Circle – Round", "Box"]);
    let mut expected = questions();
    expected["answers"] = json!({"Color?":"Blue","Shape?":"Circle, Box"});
    assert_eq!(
        decision,
        json!({"behavior":"allow","updatedInput":expected})
    );
}

#[test]
fn each_ending_tells_claude_why_no_answer_was_given() {
    let cases = [
        (
            "Bash",
            select_option(2),
            "Permission denied by the approver",
        ),
        ("Bash", select_option(3), "Invalid approval option"),
        (
            "AskUserQuestion",
            question_reply(QuestionAnswer::declined()),
            "The approver declined to answer the question",
        ),
        (
            "Bash",
            ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
                ending: HolderEnding::TimedOut {},
            }),
            "Approval request timed out",
        ),
        (
            "AskUserQuestion",
            ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
                ending: HolderEnding::Cancelled {
                    reason: ProviderCancellation::SessionEnded {},
                },
            }),
            "Request cancelled because the session ended",
        ),
        (
            "Bash",
            ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitNotSaved),
            "Local approval refusal: the wait's session log record could not be saved",
        ),
        (
            "AskUserQuestion",
            select_option(1),
            "Answer does not match the request",
        ),
    ];
    for (tool, reply, message) in cases {
        let (_, decision) = round_trip(tool, questions(), Some(reply));
        assert_eq!(decision, json!({"behavior":"deny","message":message}));
    }
}

#[test]
fn incomplete_or_invalid_answers_never_reach_claude_as_a_decision_to_allow() {
    for answers in [
        vec![selection(1, &[1])],
        vec![selection(1, &[1, 2]), selection(2, &[1])],
        vec![selection(1, &[3]), selection(2, &[1])],
        vec![selection(1, &[1]), selection(2, &[1, 1])],
        vec![selection(1, &[1]), selection(1, &[1]), selection(2, &[1])],
    ] {
        let reply = question_reply(QuestionAnswer::answered(answers).unwrap());
        let (_, decision) = round_trip("AskUserQuestion", questions(), Some(reply));
        assert_eq!(
            decision,
            json!({"behavior":"deny","message":"Invalid or incomplete question answer"})
        );
    }
}
