//! Exhaustive unit checks of `older_form`, `RequestView::older_mac_form`, and
//! `check_answer_for_older_mac` for Macs below vocabulary 2 (`v0.1.256`/`v0.1.257`).

use approval_request_protocol::{
    AdmittedDestination, Answer, ApprovalWindow, CentralTime, ChoiceOption, ChoiceOptions,
    DecidedBy, DeliverEndingRequest, Delivery, Description, Ending, InvalidAnswer, Label,
    OLDER_MAC_DESCRIPTION_MAX_CHARACTERS, OLDER_MAC_LABEL_MAX_CHARACTERS,
    OLDER_MAC_MAX_FIELD_ORDINAL, OLDER_MAC_MAX_OPTION_ORDINAL, OLDER_MAC_NOTICE, OfferView,
    OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect, OptionLifetime, ProviderAnswer,
    ProviderHolder, QuestionAnswer, QuestionField, QuestionFieldId, QuestionFields, QuestionOffer,
    Raise, RequestView, ToolInput, ToolKind, ToolRequestOffer, ToolRequestOfferFields,
    check_answer_for_older_mac, older_form,
};
use serde_json::json;
use workspace_ids::{ApprovalRequestId, CentralSessionId, PersonId, RouterRunId};

const REQUEST_ID: &str = "01934a50-1000-7000-8000-000000001001";
const RUN_ID: &str = "01934a50-1000-7000-8000-000000001002";
const PERSON_ID: &str = "01934a50-1000-7000-8000-000000001003";
const SESSION_ID: &str = "01934a50-1000-7000-8000-000000001004";
const RAISED_AT: &str = "2026-11-22T10:00:00Z";
const DEADLINE: &str = "2026-11-22T11:00:00Z";

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

fn request_id() -> TestResult<ApprovalRequestId> {
    Ok(REQUEST_ID.parse()?)
}

fn session_id() -> TestResult<CentralSessionId> {
    Ok(SESSION_ID.parse()?)
}

fn person() -> TestResult<DecidedBy> {
    Ok(DecidedBy::Person {
        person_id: PERSON_ID.parse::<PersonId>()?,
    })
}

fn window() -> TestResult<ApprovalWindow> {
    let raised: CentralTime = serde_json::from_value(json!(RAISED_AT))?;
    let deadline: CentralTime = serde_json::from_value(json!(DEADLINE))?;
    Ok(ApprovalWindow::new(raised, deadline)?)
}

fn option(id: u8, label: &str, effect: OptionEffect) -> TestResult<OfferedOption> {
    Ok(OfferedOption {
        id: OfferedOptionId::new(id)?,
        label: Label::new(label)?,
        effect,
        lasts: OptionLifetime::ThisRequest {},
    })
}

#[test]
fn older_form_and_decide_guard_cover_tool_requests_and_every_question_limit() {
    // 1. Tool request with 17 Allow options (no Decline/Abort): substitute id falls back to 1
    //    because 1..=16 are all used; answering 1 MUST be refused (never triggers Allow 1).
    let seventeen_allows = OfferedOptions::new(
        (1..=17)
            .map(|id| option(id, &format!("Allow {id}"), OptionEffect::Allow).unwrap())
            .collect(),
    )
    .unwrap();
    let tool_offer = ToolRequestOffer::new(ToolRequestOfferFields {
        title: "Big command".to_owned(),
        tool: Some("x".repeat(250)),
        kind: ToolKind::Execute,
        input: ToolInput::NotReported {},
        changes: Vec::new(),
        texts: Vec::new(),
        locations: Vec::new(),
        attachments: Vec::new(),
        options: seventeen_allows,
    })
    .unwrap();
    let tool_view = OfferView::ToolRequest {
        offer: tool_offer.clone(),
    };
    let OfferView::ProviderApproval { offer: adapted } = older_form(&tool_view).unwrap().unwrap()
    else {
        panic!("expected adapted ProviderApproval");
    };
    assert_eq!(adapted.title().as_str(), "Tool request");
    assert_eq!(
        adapted.description().map(Description::as_str),
        Some(OLDER_MAC_NOTICE)
    );
    assert_eq!(adapted.options().as_slice().len(), 1);
    assert_eq!(adapted.options().as_slice()[0].id.get(), 1);
    assert_eq!(
        adapted.options().as_slice()[0].effect,
        OptionEffect::Decline
    );

    // Every answer on this tool request is refused with an old-safe option id (<= 16).
    for attempted in [1u8, 2, 17, 250] {
        let err = check_answer_for_older_mac(
            &tool_view,
            &Answer::Approval {
                option_id: OfferedOptionId::new(attempted).unwrap(),
            },
        )
        .expect_err("no real decline/abort option exists");
        assert!(matches!(
            err,
            InvalidAnswer::UnofferedOption { option_id } if option_id.get() <= OLDER_MAC_MAX_OPTION_ORDINAL
        ));
    }

    // 2. Tool request with Allow 1 + Decline 2: Decline 2 passes through, Allow 1 is refused.
    let mixed = OfferView::ToolRequest {
        offer: ToolRequestOffer::new(ToolRequestOfferFields {
            title: "Run ls".to_owned(),
            tool: Some("run_command".to_owned()),
            kind: ToolKind::Execute,
            input: ToolInput::NotReported {},
            changes: Vec::new(),
            texts: Vec::new(),
            locations: Vec::new(),
            attachments: Vec::new(),
            options: OfferedOptions::new(vec![
                option(1, "Allow", OptionEffect::Allow).unwrap(),
                option(2, "Deny", OptionEffect::Decline).unwrap(),
            ])
            .unwrap(),
        })
        .unwrap(),
    };
    assert!(
        check_answer_for_older_mac(
            &mixed,
            &Answer::Approval {
                option_id: OfferedOptionId::new(2).unwrap(),
            },
        )
        .is_ok()
    );
    assert!(
        check_answer_for_older_mac(
            &mixed,
            &Answer::Approval {
                option_id: OfferedOptionId::new(1).unwrap(),
            },
        )
        .is_err()
    );

    // 3. RequestView::older_mac_form converts Giver -> Standing so an older Mac never checks
    //    its own hidden Allow answer against the adapted Decline-only offer.
    let raise = Raise::ToolRequest {
        request_id: request_id().unwrap(),
        holder: ProviderHolder {
            session_id: session_id().unwrap(),
            router_run: RUN_ID.parse::<RouterRunId>().unwrap(),
        },
        offer: tool_offer,
    };
    let actor = person().unwrap();
    let members = [actor.clone()];
    let admitted = AdmittedDestination::for_request(&raise, &actor, &members).unwrap();
    let ending = DeliverEndingRequest::from_raise(
        &raise,
        Ending::Decided {
            answer: ProviderAnswer::Approval {
                option_id: OfferedOptionId::new(1).unwrap(),
            },
            by: actor.clone(),
        },
    )
    .unwrap();
    let win = window().unwrap();
    let giver_view = RequestView::ended(
        &admitted,
        win,
        &ending,
        win.raised_at(),
        Delivery::ReceivedByHolder {},
    )
    .unwrap()
    .for_recipient(&actor)
    .unwrap();
    let older_view = giver_view.older_mac_form().unwrap().unwrap();
    let older_json = serde_json::to_value(&older_view).unwrap();
    assert_eq!(older_json["kind"], "providerApproval");
    assert_eq!(older_json["state"]["kind"], "ended");
    assert_eq!(older_json["state"]["ending"]["kind"], "standing");
    assert_eq!(older_json["state"]["ending"]["ending"]["kind"], "decided");

    // 4. Oversized questions: every single old limit triggers older_form (including field.description > 2000),
    //    and check_answer_for_older_mac refuses Answered (even empty fields on all-optional!) with field_id <= 32,
    //    while allowing Declined.
    let fits_question = QuestionOffer::new(
        Description::new("p".repeat(OLDER_MAC_DESCRIPTION_MAX_CHARACTERS)).unwrap(),
        QuestionFields::new(vec![QuestionField::Text {
            field_id: QuestionFieldId::new(OLDER_MAC_MAX_FIELD_ORDINAL).unwrap(),
            label: Label::new("l".repeat(OLDER_MAC_LABEL_MAX_CHARACTERS)).unwrap(),
            description: Some(
                Description::new("d".repeat(OLDER_MAC_DESCRIPTION_MAX_CHARACTERS)).unwrap(),
            ),
            required: false,
        }])
        .unwrap(),
    )
    .unwrap();
    assert!(
        older_form(&OfferView::ProviderQuestion {
            offer: fits_question,
        })
        .unwrap()
        .is_none()
    );

    let over_field_description = OfferView::ProviderQuestion {
        offer: QuestionOffer::new(
            Description::new("Prompt").unwrap(),
            QuestionFields::new(vec![QuestionField::Text {
                field_id: QuestionFieldId::new(1).unwrap(),
                label: Label::new("Note").unwrap(),
                description: Some(
                    Description::new("d".repeat(OLDER_MAC_DESCRIPTION_MAX_CHARACTERS + 1)).unwrap(),
                ),
                required: false,
            }])
            .unwrap(),
        )
        .unwrap(),
    };
    let over_field_id_33 = OfferView::ProviderQuestion {
        offer: QuestionOffer::new(
            Description::new("Prompt").unwrap(),
            QuestionFields::new(vec![QuestionField::Text {
                field_id: QuestionFieldId::new(33).unwrap(),
                label: Label::new("Note").unwrap(),
                description: None,
                required: true,
            }])
            .unwrap(),
        )
        .unwrap(),
    };
    let over_choice_id_17 = OfferView::ProviderQuestion {
        offer: QuestionOffer::new(
            Description::new("Prompt").unwrap(),
            QuestionFields::new(vec![QuestionField::SingleChoice {
                field_id: QuestionFieldId::new(1).unwrap(),
                label: Label::new("Pick").unwrap(),
                description: None,
                required: false,
                options: ChoiceOptions::new(vec![ChoiceOption {
                    option_id: OfferedOptionId::new(17).unwrap(),
                    label: Label::new("Seventeen").unwrap(),
                }])
                .unwrap(),
            }])
            .unwrap(),
        )
        .unwrap(),
    };
    for oversized in [
        &over_field_description,
        &over_field_id_33,
        &over_choice_id_17,
    ] {
        let OfferView::ProviderQuestion { offer: adapted } =
            older_form(oversized).unwrap().unwrap()
        else {
            panic!("expected adapted ProviderQuestion");
        };
        assert_eq!(adapted.prompt().as_str(), OLDER_MAC_NOTICE);
        assert_eq!(adapted.fields().as_slice().len(), 1);
        assert_eq!(adapted.fields().as_slice()[0].field_id().get(), 1);

        assert!(
            check_answer_for_older_mac(
                oversized,
                &Answer::Question {
                    answer: QuestionAnswer::declined(),
                },
            )
            .is_ok()
        );
        let err = check_answer_for_older_mac(
            oversized,
            &Answer::Question {
                answer: QuestionAnswer::answered(Vec::new()).unwrap(),
            },
        )
        .expect_err("Answered on oversized question must be refused below v2");
        assert_eq!(
            err,
            InvalidAnswer::UnofferedField {
                field_id: QuestionFieldId::new(1).unwrap(),
            }
        );
    }
}
