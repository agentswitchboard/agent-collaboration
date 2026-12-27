//! Proof 2 (Hegel round-trip), Proof 3 (exact size boundaries), and
//! older-Mac projection/guard unit tests for `ToolRequestOffer` and
//! `QuestionOffer`.

use approval_request_protocol::{
    APPROVAL_OFFER_MAX_BYTES, AdmittedDestination, ApprovalListReply, ApprovalWindow, Attachment,
    AttachmentKind, CentralTime, DecidedBy, DeliverEndingRequest, Delivery, Description, Ending,
    Label, Location, OfferView, OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect,
    OptionLifetime, ProposedChange, ProviderAnswer, ProviderHolder, QUESTION_ANSWER_MAX_BYTES,
    QUESTION_OFFER_MAX_BYTES, QuestionAnswer, QuestionAnswerValue, QuestionField,
    QuestionFieldAnswer, QuestionFieldId, QuestionFields, QuestionOffer, Raise, RequestView,
    ToolInput, ToolKind, ToolRequestOffer, ToolRequestOfferFields,
};
use hegel::{Hegel, Settings, TestCase, generators as gs};
use serde_json::json;
use workspace_ids::{ApprovalRequestId, CentralSessionId, PersonId, RouterRunId};

const APPROVAL_PAGE_BODY_BUDGET_BYTES: usize = 1_044_466;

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

fn holder() -> TestResult<ProviderHolder> {
    Ok(ProviderHolder {
        session_id: session_id()?,
        router_run: RUN_ID.parse::<RouterRunId>()?,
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

fn draw_tool_kind(case: &TestCase) -> ToolKind {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(9)) {
        0 => ToolKind::Read,
        1 => ToolKind::Edit,
        2 => ToolKind::Delete,
        3 => ToolKind::Move,
        4 => ToolKind::Search,
        5 => ToolKind::Execute,
        6 => ToolKind::Think,
        7 => ToolKind::Fetch,
        8 => ToolKind::SwitchMode,
        _ => ToolKind::Other,
    }
}

fn draw_attachment_kind(case: &TestCase) -> AttachmentKind {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(3)) {
        0 => AttachmentKind::Image,
        1 => AttachmentKind::Audio,
        2 => AttachmentKind::Resource,
        _ => AttachmentKind::Terminal,
    }
}

fn draw_tool_request_offer(case: &TestCase) -> TestResult<ToolRequestOffer> {
    let title = case.draw(gs::text().min_size(0).max_size(120));
    let tool = case.draw(gs::optional(gs::text().min_size(1).max_size(60)));
    let kind = draw_tool_kind(case);
    let input = if case.draw(gs::booleans()) {
        let number = case.draw(gs::integers::<i64>().min_value(-1_000).max_value(1_000));
        let scale = case.draw(gs::integers::<u16>().min_value(1).max_value(999));
        let arg = case.draw(gs::text().min_size(0).max_size(64));
        // Carry floats, arrays, objects, and an integer beyond 64 bits as raw JSON text.
        let json_text = format!(
            "{{\"argv\":[\"rm\",\"-rf\",{}],\"count\":{number},\"scale\":0.{scale},\"bigInt\":999999999999999999999999999999}}",
            serde_json::to_string(&arg)?,
        );
        ToolInput::Reported { json: json_text }
    } else {
        ToolInput::NotReported {}
    };
    let change_count = case.draw(gs::integers::<usize>().min_value(0).max_value(3));
    let changes = (0..change_count)
        .map(|i| ProposedChange {
            path: format!("/tmp/file-{i}.rs"),
            old_text: case.draw(gs::optional(gs::text().min_size(0).max_size(64))),
            new_text: case.draw(gs::text().min_size(0).max_size(64)),
        })
        .collect();
    let text_count = case.draw(gs::integers::<usize>().min_value(0).max_value(3));
    let texts = (0..text_count)
        .map(|_| case.draw(gs::text().min_size(0).max_size(64)))
        .collect();
    let loc_count = case.draw(gs::integers::<usize>().min_value(0).max_value(3));
    let locations = (0..loc_count)
        .map(|i| Location {
            path: format!("/tmp/loc-{i}.rs"),
            line: case.draw(gs::optional(
                gs::integers::<u32>().min_value(0).max_value(99_999),
            )),
        })
        .collect();
    let att_count = case.draw(gs::integers::<usize>().min_value(0).max_value(3));
    let attachments = (0..att_count)
        .map(|_| {
            let kind = draw_attachment_kind(case);
            let name = if kind == AttachmentKind::Terminal {
                None
            } else {
                case.draw(gs::optional(gs::text().min_size(1).max_size(32)))
            };
            let size = if kind == AttachmentKind::Terminal {
                None
            } else {
                case.draw(gs::optional(
                    gs::integers::<u64>().min_value(0).max_value(1_000_000),
                ))
            };
            Attachment { kind, name, size }
        })
        .collect();
    let opt_count = case.draw(gs::integers::<u8>().min_value(1).max_value(20));
    let options = OfferedOptions::new(
        (1..=opt_count)
            .map(|id| {
                let effect = match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
                    0 => OptionEffect::Allow,
                    1 => OptionEffect::Decline,
                    _ => OptionEffect::Abort,
                };
                let label = format!("Option {id}: {}", "a".repeat(usize::from(id) * 12));
                option(id, &label, effect)
            })
            .collect::<TestResult<Vec<_>>>()?,
    )?;
    Ok(ToolRequestOffer::new(ToolRequestOfferFields {
        title,
        tool,
        kind,
        input,
        changes,
        texts,
        locations,
        attachments,
        options,
    })?)
}

#[test]
fn hegel_tool_request_offer_round_trips_through_raise_digest_offer_and_request_view() {
    Hegel::new(|case| {
        let offer = draw_tool_request_offer(&case).unwrap();
        let raise = Raise::ToolRequest {
            request_id: request_id().unwrap(),
            holder: holder().unwrap(),
            offer: offer.clone(),
        };
        let digest = raise.contents_digest().unwrap();
        let raise_json = serde_json::to_string(&raise).unwrap();
        let decoded_raise: Raise = serde_json::from_str(&raise_json).unwrap();
        assert_eq!(decoded_raise, raise);
        assert_eq!(decoded_raise.contents_digest().unwrap(), digest);

        let offer_view = raise.offer_view();
        let offer_json = serde_json::to_string(&offer_view).unwrap();
        let decoded_offer: OfferView = serde_json::from_str(&offer_json).unwrap();
        assert_eq!(decoded_offer, offer_view);

        let actor = person().unwrap();
        let members = [actor.clone()];
        let admitted = AdmittedDestination::for_request(&raise, &actor, &members).unwrap();
        let first_option_id = offer.options().as_slice()[0].id.clone();
        let ending = DeliverEndingRequest::from_raise(
            &raise,
            Ending::Decided {
                answer: ProviderAnswer::Approval {
                    option_id: first_option_id,
                },
                by: actor.clone(),
            },
        )
        .unwrap();
        let win = window().unwrap();
        let view = RequestView::ended(
            &admitted,
            win,
            &ending,
            win.raised_at(),
            Delivery::ReceivedByHolder {},
        )
        .unwrap()
        .for_recipient(&actor)
        .unwrap();
        let view_json = serde_json::to_string(&view).unwrap();
        let decoded_view: RequestView = serde_json::from_str(&view_json).unwrap();
        assert_eq!(decoded_view, view);
        assert_eq!(decoded_view.provider_tool_request_offer(), Some(&offer));
    })
    .settings(Settings::new().test_cases(200).seed(Some(228)))
    .run();
}

#[test]
fn tool_request_offer_enforces_exact_max_bytes_and_fits_list_page() {
    let base = ToolRequestOffer::new(ToolRequestOfferFields {
        title: String::new(),
        tool: Some("run_command".to_owned()),
        kind: ToolKind::Execute,
        input: ToolInput::NotReported {},
        changes: Vec::new(),
        texts: Vec::new(),
        locations: Vec::new(),
        attachments: Vec::new(),
        options: OfferedOptions::new(vec![option(1, "Allow", OptionEffect::Allow).unwrap()])
            .unwrap(),
    })
    .unwrap();
    let base_bytes = serde_json::to_vec(&base).unwrap().len();
    let pad = APPROVAL_OFFER_MAX_BYTES - base_bytes;

    let exact = ToolRequestOffer::new(ToolRequestOfferFields {
        title: "a".repeat(pad),
        ..base.clone().into_fields()
    })
    .expect("exact APPROVAL_OFFER_MAX_BYTES must succeed");
    assert_eq!(
        serde_json::to_vec(&exact).unwrap().len(),
        APPROVAL_OFFER_MAX_BYTES
    );

    let too_big_err = ToolRequestOffer::new(ToolRequestOfferFields {
        title: "a".repeat(pad + 1),
        ..base.into_fields()
    })
    .expect_err("APPROVAL_OFFER_MAX_BYTES + 1 must fail");
    assert_eq!(too_big_err.bytes, APPROVAL_OFFER_MAX_BYTES + 1);
    assert_eq!(too_big_err.maximum, APPROVAL_OFFER_MAX_BYTES);

    // Wire decode also rejects APPROVAL_OFFER_MAX_BYTES + 1.
    let mut exact_val = serde_json::to_value(&exact).unwrap();
    exact_val["title"] = json!("a".repeat(pad + 1));
    assert!(serde_json::from_value::<ToolRequestOffer>(exact_val.clone()).is_err());
    assert!(
        serde_json::from_value::<Raise>(json!({
            "kind": "providerToolRequest",
            "requestId": REQUEST_ID,
            "holder": holder().unwrap(),
            "offer": exact_val,
        }))
        .is_err()
    );

    // An exact max-size offer still fits on an approval list page with its ended Giver view.
    let req_id = request_id().unwrap();
    let raise = Raise::ToolRequest {
        request_id: req_id.clone(),
        holder: holder().unwrap(),
        offer: exact,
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
    let view = RequestView::ended(
        &admitted,
        win,
        &ending,
        win.raised_at(),
        Delivery::ReceivedByHolder {},
    )
    .unwrap()
    .for_recipient(&actor)
    .unwrap();
    assert!(
        ApprovalListReply::fits_on_empty_page(&req_id, &view, APPROVAL_PAGE_BODY_BUDGET_BYTES)
            .unwrap()
    );
    let ApprovalListReply::Page { items, next } = ApprovalListReply::fill_within(
        vec![(req_id, Some(view))],
        false,
        APPROVAL_PAGE_BODY_BUDGET_BYTES,
    )
    .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(next, None);
}

#[test]
fn question_offer_and_answer_enforce_exact_max_bytes_while_stored_legacy_300k_answer_decodes() {
    let base_fields = QuestionFields::new(vec![QuestionField::Text {
        field_id: QuestionFieldId::new(1).unwrap(),
        label: Label::new("Notes").unwrap(),
        description: None,
        required: true,
    }])
    .unwrap();
    let base_offer =
        QuestionOffer::new(Description::new("p").unwrap(), base_fields.clone()).unwrap();
    let base_offer_bytes = serde_json::to_vec(&base_offer).unwrap().len();
    let offer_pad = QUESTION_OFFER_MAX_BYTES - base_offer_bytes + 1;

    let exact_offer = QuestionOffer::new(
        Description::new("q".repeat(offer_pad)).unwrap(),
        base_fields.clone(),
    )
    .expect("exact QUESTION_OFFER_MAX_BYTES must succeed");
    assert_eq!(
        serde_json::to_vec(&exact_offer).unwrap().len(),
        QUESTION_OFFER_MAX_BYTES
    );
    assert!(
        QuestionOffer::new(
            Description::new("q".repeat(offer_pad + 1)).unwrap(),
            base_fields,
        )
        .is_err()
    );

    // Raise::Deserialize rejects QUESTION_OFFER_MAX_BYTES + 1 on incoming wire,
    // while QuestionOffer::Deserialize still accepts stored 0.1.257 rows.
    let mut big_offer_val = serde_json::to_value(&exact_offer).unwrap();
    big_offer_val["prompt"] = json!("q".repeat(offer_pad + 1));
    assert!(serde_json::from_value::<QuestionOffer>(big_offer_val.clone()).is_ok());
    assert!(
        serde_json::from_value::<Raise>(json!({
            "kind": "providerQuestion",
            "requestId": REQUEST_ID,
            "holder": holder().unwrap(),
            "offer": big_offer_val,
        }))
        .is_err()
    );

    // Exact QUESTION_ANSWER_MAX_BYTES succeeds; +1 byte fails new(); stored 300 KiB decodes.
    let base_answer = QuestionAnswer::answered(vec![QuestionFieldAnswer {
        field_id: QuestionFieldId::new(1).unwrap(),
        value: QuestionAnswerValue::Text {
            value: String::new(),
        },
    }])
    .unwrap();
    let base_answer_bytes = serde_json::to_vec(&base_answer).unwrap().len();
    let ans_pad = QUESTION_ANSWER_MAX_BYTES - base_answer_bytes;

    let exact_answer = QuestionAnswer::answered(vec![QuestionFieldAnswer {
        field_id: QuestionFieldId::new(1).unwrap(),
        value: QuestionAnswerValue::Text {
            value: "v".repeat(ans_pad),
        },
    }])
    .expect("exact QUESTION_ANSWER_MAX_BYTES must succeed");
    assert!(exact_answer.check_new_size().is_ok());
    assert!(
        QuestionAnswer::answered(vec![QuestionFieldAnswer {
            field_id: QuestionFieldId::new(1).unwrap(),
            value: QuestionAnswerValue::Text {
                value: "v".repeat(ans_pad + 1),
            },
        }])
        .is_err()
    );

    // Combined max QuestionOffer + max QuestionAnswer fits on one list page.
    let req_id = request_id().unwrap();
    let raise = Raise::ProviderQuestion {
        request_id: req_id.clone(),
        holder: holder().unwrap(),
        offer: exact_offer,
    };
    let actor = person().unwrap();
    let members = [actor.clone()];
    let admitted = AdmittedDestination::for_request(&raise, &actor, &members).unwrap();
    let ending = DeliverEndingRequest::from_raise(
        &raise,
        Ending::Decided {
            answer: ProviderAnswer::Question {
                answer: exact_answer,
            },
            by: actor.clone(),
        },
    )
    .unwrap();
    let win = window().unwrap();
    let view = RequestView::ended(
        &admitted,
        win,
        &ending,
        win.raised_at(),
        Delivery::ReceivedByHolder {},
    )
    .unwrap()
    .for_recipient(&actor)
    .unwrap();
    assert!(
        ApprovalListReply::fits_on_empty_page(&req_id, &view, APPROVAL_PAGE_BODY_BUDGET_BYTES)
            .unwrap()
    );

    // A stored 0.1.257 question answer of 300 KiB still decodes cleanly, while
    // `check_new_size()` rejects it as a new answer.
    let legacy_300k: QuestionAnswer = serde_json::from_value(json!({
        "kind": "answered",
        "fields": [{"fieldId": 1, "value": {"kind": "text", "value": "x".repeat(300 * 1024)}}]
    }))
    .expect("stored 0.1.257 300 KiB answer must decode");
    assert!(legacy_300k.check_new_size().is_err());
}
